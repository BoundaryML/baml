//! MIR -> Cranelift CLIF lowering for a single [`CompiledFuncSpec`].
//!
//! ## Value Representation & GC Safety
//! Every MIR `Local` is a Cranelift `Variable` of type `types::I128` (16-byte
//! `bex2_heap_types::Value`: low 64 bits = `header`, high 64 bits = `payload`)
//! marked with `declare_var_needs_stack_map`. Every intermediate `I128` value
//! is also registered for stack-map tracking, and a pre-`finalize()` SSA
//! alias-resolution pass guarantees no resolved `I128` value escapes tracking
//! across any call safepoint.
//!
//! For closures, the incoming `closure_ptr` (`I64`) is stored in a
//! `declare_var_needs_stack_map` `I64` variable so Cheney GC relocates the
//! `ClosureObject*` via `forward_word` (`STACK_MAP_VALUE == 0`) across calls.

use baml_bcu::{
    FuncId, LocalTypeDecl, TypeDefId,
    mir::{
        AggregateKind, AllocHeapOp, BinOp, BlockId, CallHeapOp, CellId, Constant, FallibleHeapOp,
        InPlaceMutAllocHeapOp, InPlaceMutHeapOp, IndexKind, InlineHeapOp, Landing, Local,
        MirFunctionBody, MirFunctionKind, Operand, OperandKind, Place, PureHeapOp, RuntimeTy,
        Rvalue, StatementKind, SuspendHeapOp, SwitchKey, Terminator, TyTemplate, TypeTest, UnaryOp,
    },
};
use baml_mir_linker::LinkedMirProgram;
use baml_type::typetag;
use bex2_abi::{
    ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_STORAGE_DATA_OFFSET, BOUND_METHOD_ENTRY_OFFSET,
    BOUND_METHOD_RECEIVER_OFFSET, BYTES_LEN_OFFSET, CARD_SHIFT, CELL_VALUE_OFFSET,
    CLOSURE_CAPTURES_OFFSET, CLOSURE_ENTRY_OFFSET, ENUM_VARIANT_INDEX_OFFSET, FUTURE_STATE_OFFSET,
    FUTURE_VALUE_OFFSET, HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET, HOOK_STEP_DONE,
    HOOK_STEP_FN_PTR_OFFSET, HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET,
    HOOK_STEP_STATE_OR_RESULT_OFFSET, HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET,
    HOOK_STEP_TYPE_ARGS_ARR_OFFSET, INSTANCE_CLASS_OFFSET, INSTANCE_IDENTITY_ID_OFFSET,
    INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET, INSTANCE_TYPE_TAG_OFFSET,
    LARGE_OBJECT_THRESHOLD, MAP_LEN_OFFSET, OBJECT_HEADER_LAYOUT_OFFSET,
    OS_WORKER_ALLOCATION_CURSOR_OFFSET, OS_WORKER_ALLOCATION_LIMIT_OFFSET,
    OS_WORKER_ASYNC_FAST_RESULT_OFFSET, OS_WORKER_CARD_TABLE_BIAS_OFFSET,
    OS_WORKER_GLOBALS_PTR_OFFSET, OS_WORKER_HANDLING_CTX_OFFSET, OS_WORKER_HAS_EXCEPTION_OFFSET,
    OS_WORKER_STACK_LIMIT_OFFSET, OS_WORKER_THROWN_CONTEXT_OFFSET, OS_WORKER_THROWN_VALUE_OFFSET,
    PANIC_BIT, RAW_FUNCTION_ENTRY_OFFSET, RUST_INSTANCE_TYPE_TAG_OFFSET, RtTrap, TAG_OBJ_CELL,
    TAG_OBJ_FUNCTION, TAG_OBJ_STRING, TAG_OBJ_TYPE, TUPLE_DATA_OFFSET, TUPLE_LEN_OFFSET,
    TUPLE_SLOT_SIZE, TUPLE_SLOT_VALUE_OFFSET, TYPE_ID_MASK, VALUE_HEADER_OFFSET,
    VALUE_PAYLOAD_OFFSET, VALUE_SIZE, WORD_SIZE, instance_alloc_size, truncate_enum_tag,
};
use bex2_heap_types::{FUTURE_READY, ObjectLayout, TruncatedTypeTag, TypeTag};
use cranelift_codegen::{
    ir::{
        self, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind,
        condcodes::{FloatCC, IntCC},
        types,
    },
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataId, FuncId as CraneliftFuncId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    RuntimeProfile, UnsupportedMir,
    reach::{
        Bep092CallAbi, Bep092ScalarKind, CallValAbi, CompiledFuncKey, CompiledFuncSpec,
        ReachableSet, TypeKey, realized_ty_to_type_key, template_to_type_key,
    },
    rodata::{instance_value_header, nominal_type_tag},
    symbols::{CompiledSymbols, internal_baml_sig, trampoline_sig},
};

/// Zero-cost witness that an allocated heap pointer resides strictly in the
/// nursery (inline TLAB bump-allocation path, `alloc_size <= LARGE_OBJECT_THRESHOLD`),
/// whose cards are unconditionally pre-dirtied (`NB-06`). Only
/// [`FreshNurseryPtr`] may be initialized via unbarriered
/// [`FuncLowerer::store_fresh_nursery_slot`]; objects obtained from
/// `baml_rt_alloc_instance` (which may live in LOS or have clean cards) must
/// go through barriered [`FuncLowerer::store_value_atomic`].
#[derive(Clone, Copy)]
struct FreshNurseryPtr(ir::Value);

/// Zero-cost proof that an unwind handler block carries [`Landing`] metadata
/// (`NB-37`). Constructed exclusively via [`FuncLowerer::validate_unwind`], so
/// `emit_unwind_transfer` can never silently clear `has_exception` on a
/// landing-less handler block.
#[derive(Clone, Copy)]
struct ValidUnwindTarget {
    block: BlockId,
    landing: Landing,
}

/// Lowers one reachable MIR function (or flattened lambda) into a finalized
/// Cranelift [`ir::Function`].
pub(crate) fn lower_mir_function(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    spec: &CompiledFuncSpec,
    profile: RuntimeProfile,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    let cl_id = symbols.internal_func_id(spec.id);
    let sig = internal_baml_sig(spec);
    let mut func =
        ir::Function::with_name_signature(ir::UserFuncName::user(0, cl_id.as_u32()), sig);

    let body = spec.mir_body(program);
    let safepoints = analyze_safepoint_points(body);

    let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
    let mut lowerer = FuncLowerer {
        program,
        reach,
        symbols,
        spec,
        body,
        profile,
        builder: &mut builder,
        closure_var: None,
        type_arg_vars: Vec::with_capacity(spec.type_arity),
        local_vars: Vec::with_capacity(body.locals.len()),
        blocks: Vec::with_capacity(body.blocks.len()),
        func_refs: FxHashMap::default(),
        data_gvs: FxHashMap::default(),
        trampoline_sig_ref: None,
        safepoints,
        shielded_var: None,
        current_block_shielded: false,
        saved_handling_ctx_var: None,
    };

    lowerer.lower_body()?;

    // Pre-finalize SSA alias-resolution pass: ensure every resolved `I128`
    // (`Value`) in the function is registered in `stack_map_values` so no
    // GC-managed value can slip past Cranelift's safepoint spiller through
    // trivial-phi elimination / aliasing.
    resolve_and_register_stack_map_values(&mut builder);

    builder.finalize(frontend_config);
    Ok(func)
}

/// Ensures every non-alias `I128` value (representing a 16-byte `Value`) in
/// `builder.func` is registered with `declare_value_needs_stack_map`.
fn resolve_and_register_stack_map_values(builder: &mut FunctionBuilder<'_>) {
    let mut to_mark = Vec::new();
    let mut cursor = builder.func.layout.entry_block();
    while let Some(block) = cursor {
        for &param in builder.func.dfg.block_params(block) {
            if builder.func.dfg.value_type(param) == types::I128 {
                let resolved = builder.func.dfg.resolve_aliases(param);
                to_mark.push(resolved);
            }
        }
        let mut inst_opt = builder.func.layout.first_inst(block);
        while let Some(inst) = inst_opt {
            for &res in builder.func.dfg.inst_results(inst) {
                if builder.func.dfg.value_type(res) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(res);
                    to_mark.push(resolved);
                }
            }
            for &arg in builder.func.dfg.inst_args(inst) {
                if builder.func.dfg.value_type(arg) == types::I128 {
                    let resolved = builder.func.dfg.resolve_aliases(arg);
                    to_mark.push(resolved);
                }
            }
            inst_opt = builder.func.layout.next_inst(inst);
        }
        cursor = builder.func.layout.next_block(block);
    }
    for val in to_mark {
        builder.declare_value_needs_stack_map(val);
    }
}

/// Computed safepoint instrumentation plan for a single MIR function.
pub(crate) struct SafepointPlan {
    /// Emit `fp < worker.stack_limit` prologue check (skipped only for tiny pure
    /// leaf functions that contain no calls and no loops).
    pub(crate) needs_prologue_check: bool,
    /// All loop backedges `(src_bb, target_bb)` requiring an unconditional
    /// 2-instruction `worker.stack_limit < 0` safepoint poll.
    pub(crate) backedge_poll_edges: FxHashSet<(usize, usize)>,
}

/// Collects all outgoing CFG successor block indices of a MIR terminator.
fn terminator_successors(term: &Terminator, out: &mut Vec<usize>) {
    match term {
        Terminator::Goto { target } => out.push(target.0),
        Terminator::Branch {
            then_block,
            else_block,
            ..
        }
        | Terminator::NarrowBind {
            then_block,
            else_block,
            ..
        } => {
            out.push(then_block.0);
            out.push(else_block.0);
        }
        Terminator::Switch {
            arms, otherwise, ..
        } => {
            for &(_, target) in arms {
                out.push(target.0);
            }
            out.push(otherwise.0);
        }
        Terminator::Call { target, unwind, .. }
        | Terminator::CallValue { target, unwind, .. }
        | Terminator::VirtualCall { target, unwind, .. }
        | Terminator::Await { target, unwind, .. }
        | Terminator::HeapCall { target, unwind, .. } => {
            out.push(target.0);
            if let Some(u) = unwind {
                out.push(u.0);
            }
        }
        Terminator::Spawn { resume, .. } => out.push(resume.0),
        Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => {}
    }
}

/// Returns `true` if a MIR terminator performs a function/async call.
fn terminator_is_call(term: &Terminator) -> bool {
    matches!(
        term,
        Terminator::Call { .. }
            | Terminator::CallValue { .. }
            | Terminator::VirtualCall { .. }
            | Terminator::Spawn { .. }
            | Terminator::Await { .. }
            | Terminator::HeapCall { .. }
    )
}

/// Analyzes `body` to decide whether a function-prologue stack-limit/safepoint
/// check is needed and collects every loop backedge for an unconditional
/// 2-instruction `worker.stack_limit < 0` safepoint poll.
pub(crate) fn analyze_safepoint_points(body: &MirFunctionBody) -> SafepointPlan {
    let n = body.blocks.len();
    if n == 0 {
        return SafepointPlan {
            needs_prologue_check: false,
            backedge_poll_edges: FxHashSet::default(),
        };
    }

    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut any_call = false;

    for (idx, bb) in body.blocks.iter().enumerate() {
        if let Some(term) = &bb.terminator {
            terminator_successors(term, &mut succs[idx]);
            if terminator_is_call(term) {
                any_call = true;
            }
        }
        if let Some(u) = bb.unwind
            && !succs[idx].contains(&u.0)
        {
            succs[idx].push(u.0);
        }
    }

    // DFS from entry to detect all cycle-closing backedges `(src, target)`.
    let mut color = vec![0u8; n]; // 0 = unvisited, 1 = active on stack, 2 = finished
    let mut backedge_poll_edges = FxHashSet::default();
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let entry = body.entry.0;
    if entry < n {
        color[entry] = 1;
        stack.push((entry, 0));
        while let Some((u, next_i)) = stack.pop() {
            if next_i < succs[u].len() {
                stack.push((u, next_i + 1));
                let v = succs[u][next_i];
                if v < n {
                    match color[v] {
                        0 => {
                            color[v] = 1;
                            stack.push((v, 0));
                        }
                        1 => {
                            // Unconditionally poll on EVERY loop backedge (even when the
                            // loop contains calls, which may be pure leaf functions or
                            // non-allocating runtime helpers with no safepoint checks).
                            backedge_poll_edges.insert((u, v));
                        }
                        _ => {}
                    }
                }
            } else {
                color[u] = 2;
            }
        }
    }

    let has_loop = !backedge_poll_edges.is_empty();
    SafepointPlan {
        needs_prologue_check: any_call || has_loop,
        backedge_poll_edges,
    }
}

/// Storage representation for a MIR local variable inside Cranelift SSA construction.
///
/// Strictly scalar, non-captured, non-omittable locals (`int`, `float`, `bool`) stay
/// unboxed in native scalar registers with **no** GC stack-map entry, eliminating
/// `I128` boxing/spill/reload overhead around loops and safepoints.
#[derive(Clone, Copy)]
enum LocalVar {
    /// GC-tracked 16-byte `Value` (`types::I128` + `declare_var_needs_stack_map`).
    Boxed(Variable),
    /// Unboxed `int` (`types::I64`, no stack map).
    Int(Variable),
    /// Unboxed `float` (`types::F64`, no stack map).
    Float(Variable),
    /// Unboxed `bool` (`types::I64`, `0` or `1`, no stack map).
    Bool(Variable),
}

/// SSA result of lowering a MIR expression before deciding whether the destination
/// needs a boxed GC-tracked `I128` `Value` or an unboxed scalar register.
#[derive(Clone, Copy)]
enum LoweredVal {
    Boxed(ir::Value),
    Int(ir::Value),
    Float(ir::Value),
    /// `types::I8` or `types::I64` (`0` or `1`).
    Bool(ir::Value),
}

struct FuncLowerer<'a, 'b> {
    program: &'a LinkedMirProgram,
    reach: &'a ReachableSet,
    symbols: &'a CompiledSymbols,
    spec: &'a CompiledFuncSpec,
    body: &'a MirFunctionBody,
    profile: RuntimeProfile,
    builder: &'b mut FunctionBuilder<'a>,

    closure_var: Option<Variable>,
    type_arg_vars: Vec<Variable>,
    local_vars: Vec<LocalVar>,
    blocks: Vec<ir::Block>,

    func_refs: FxHashMap<CraneliftFuncId, ir::FuncRef>,
    data_gvs: FxHashMap<DataId, ir::GlobalValue>,
    trampoline_sig_ref: Option<ir::SigRef>,
    safepoints: SafepointPlan,
    /// Per-function `I8` state tracking whether this frame currently holds a
    /// `+1` `task.shielded_depth` increment (only allocated if any block has `shielded == true`).
    shielded_var: Option<Variable>,
    /// `true` while lowering a `BasicBlock` with `shielded == true`.
    current_block_shielded: bool,
    /// Per-function GC-tracked `I128` variable saving the caller's `worker.ext.handling_ctx`
    /// (only allocated when any block in this function has `block.handling.is_some()`).
    saved_handling_ctx_var: Option<Variable>,
}

impl<'a> FuncLowerer<'a, '_> {
    /// Reads the `mutator: *mut Mutator` pointer from the target pinned register
    /// (`x21` on `AArch64`, `r15` on `x86_64`) without keeping a live SSA value
    /// across calls.
    #[inline]
    fn mutator(&mut self) -> ir::Value {
        self.builder.ins().get_pinned_reg(types::I64)
    }

    fn unsupported(
        &self,
        construct: impl Into<String>,
        detail: impl Into<String>,
    ) -> UnsupportedMir {
        UnsupportedMir {
            function: self.spec.display_name.clone(),
            construct: construct.into(),
            detail: detail.into(),
        }
    }

    fn func_ref(&mut self, cl_id: CraneliftFuncId) -> ir::FuncRef {
        if let Some(&fref) = self.func_refs.get(&cl_id) {
            return fref;
        }
        let fref = self
            .symbols
            .decls
            .import_func_in_func(cl_id, self.builder.func);
        self.func_refs.insert(cl_id, fref);
        fref
    }

    fn data_addr(&mut self, data_id: DataId) -> ir::Value {
        let gv = if let Some(&gv) = self.data_gvs.get(&data_id) {
            gv
        } else {
            let gv = self
                .symbols
                .decls
                .import_data_in_func(data_id, self.builder.func);
            self.data_gvs.insert(data_id, gv);
            gv
        };
        self.builder.ins().symbol_value(types::I64, gv)
    }

    /// Loads an 8-byte thin pointer from a runtime `.bss` pointer table at slot `idx`.
    fn load_table_ptr(&mut self, table_did: DataId, idx: usize) -> ir::Value {
        let base = self.data_addr(table_did);
        let byte_off = i32::try_from(idx * WORD_SIZE).expect("table offset fits i32");
        self.builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), base, byte_off)
    }

    fn load_class_ptr(&mut self, tid: TypeDefId) -> ir::Value {
        let idx = self.symbols.static_meta_plan.class_idx[&tid] as usize;
        let did = self
            .symbols
            .classes_table_data
            .expect("classes table declared");
        self.load_table_ptr(did, idx)
    }

    fn load_optional_enum_ptr(&mut self, tid: Option<TypeDefId>) -> ir::Value {
        if let Some(idx) = tid.and_then(|t| self.symbols.static_meta_plan.enum_idx.get(&t).copied())
            && let Some(did) = self.symbols.enums_table_data
        {
            self.load_table_ptr(did, idx as usize)
        } else {
            self.builder.ins().iconst(types::I64, 0)
        }
    }

    fn load_variant_ptr(&mut self, enum_ref: TypeDefId, index: u32) -> ir::Value {
        let idx = self.symbols.static_meta_plan.variant_idx[&(enum_ref, index)] as usize;
        let did = self
            .symbols
            .variants_table_data
            .expect("variants table declared");
        self.load_table_ptr(did, idx)
    }

    fn load_interface_ptr(&mut self, tid: TypeDefId) -> ir::Value {
        let idx = self.symbols.static_meta_plan.interface_idx[&tid] as usize;
        let did = self
            .symbols
            .interfaces_table_data
            .expect("interfaces table declared");
        self.load_table_ptr(did, idx)
    }

    fn load_optional_interface_ptr(&mut self, tid: Option<TypeDefId>) -> ir::Value {
        if let Some(idx) =
            tid.and_then(|t| self.symbols.static_meta_plan.interface_idx.get(&t).copied())
            && let Some(did) = self.symbols.interfaces_table_data
        {
            self.load_table_ptr(did, idx as usize)
        } else {
            self.builder.ins().iconst(types::I64, 0)
        }
    }

    fn load_type_ptr(&mut self, key: &TypeKey) -> ir::Value {
        let idx = self.reach.type_index(key);
        let did = self.symbols.types_table_data.expect("types table declared");
        self.load_table_ptr(did, idx)
    }

    fn load_raw_func_ptr(&mut self, fid: FuncId) -> Option<ir::Value> {
        let idx = *self.symbols.static_meta_plan.raw_func_idx.get(&fid)? as usize;
        let did = self.symbols.funcs_table_data?;
        Some(self.load_table_ptr(did, idx))
    }

    fn load_lambda_func_ptr(
        &mut self,
        compiled_func_id: crate::reach::CompiledFuncId,
    ) -> Option<ir::Value> {
        let idx = *self
            .symbols
            .static_meta_plan
            .lambda_func_idx
            .get(&compiled_func_id)? as usize;
        let did = self.symbols.funcs_table_data?;
        Some(self.load_table_ptr(did, idx))
    }

    fn load_string_val(&mut self, s: &str) -> ir::Value {
        let idx = self.reach.string_index(s);
        if let Some(&small_did) = self.symbols.small_string_data.get(&idx) {
            let ptr = self.data_addr(small_did);
            self.ptr_val(TAG_OBJ_STRING.raw(), ptr)
        } else {
            let long_idx = self.symbols.static_meta_plan.long_string_idx[&idx] as usize;
            let did = self
                .symbols
                .strings_table_data
                .expect("strings table declared");
            let ptr = self.load_table_ptr(did, long_idx);
            self.ptr_val(TAG_OBJ_STRING.raw(), ptr)
        }
    }

    /// Returns an `i8` boolean (`1` / `0`) indicating whether `(hdr, ptr)` is a
    /// heap object whose [`ObjectHeader::layout`] matches `layout`.
    fn emit_is_object_with_layout(
        &mut self,
        hdr: ir::Value,
        ptr: ir::Value,
        layout: ObjectLayout,
    ) -> ir::Value {
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let is_obj = self.builder.ins().icmp_imm_s(
            IntCC::UnsignedGreaterThan,
            tid,
            i64::from(TruncatedTypeTag::OMITTED.raw()),
        );
        let check_bb = self.builder.create_block();
        let false_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I8);
        self.builder
            .ins()
            .brif(is_obj, check_bb, &[], false_bb, &[]);

        self.builder.switch_to_block(check_bb);
        let obj_layout = self.builder.ins().load(
            types::I8,
            MemFlagsData::trusted(),
            ptr,
            i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
        );
        let matched =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, obj_layout, i64::from(layout as u8));
        self.builder.ins().jump(merge_bb, &[matched.into()]);

        self.builder.switch_to_block(false_bb);
        let zero = self.builder.ins().iconst(types::I8, 0);
        self.builder.ins().jump(merge_bb, &[zero.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn trampoline_sig_ref(&mut self) -> ir::SigRef {
        if let Some(sr) = self.trampoline_sig_ref {
            return sr;
        }
        let sr = self
            .builder
            .import_signature(trampoline_sig(self.symbols.c_conv));
        self.trampoline_sig_ref = Some(sr);
        sr
    }

    /// Packs `(header: I64, payload: I64)` into a GC-tracked `I128` `Value`.
    fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> ir::Value {
        let v = self.builder.ins().iconcat(hdr, pay);
        self.builder.declare_value_needs_stack_map(v);
        v
    }

    /// Splits an `I128` `Value` into `(header: I64, payload: I64)`.
    fn unpack_val(&mut self, val: ir::Value) -> (ir::Value, ir::Value) {
        self.builder.ins().isplit(val)
    }

    fn null_val(&mut self) -> ir::Value {
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(z, z)
    }

    fn omitted_val(&mut self) -> ir::Value {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::OMITTED.raw()));
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(h, z)
    }

    fn bool_val(&mut self, b_i8_or_i64: ir::Value) -> ir::Value {
        let pay = if self.builder.func.dfg.value_type(b_i8_or_i64) == types::I64 {
            b_i8_or_i64
        } else {
            self.builder.ins().uextend(types::I64, b_i8_or_i64)
        };
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::BOOL.raw()));
        self.pack_val(h, pay)
    }

    fn int_val(&mut self, n: ir::Value) -> ir::Value {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::INT.raw()));
        self.pack_val(h, n)
    }

    fn float_val(&mut self, f: ir::Value) -> ir::Value {
        let bits = self
            .builder
            .ins()
            .bitcast(types::I64, MemFlagsData::new(), f);
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::FLOAT.raw()));
        self.pack_val(h, bits)
    }

    fn ptr_val(&mut self, type_tag: u32, ptr: ir::Value) -> ir::Value {
        let h = self.builder.ins().iconst(types::I64, i64::from(type_tag));
        self.pack_val(h, ptr)
    }

    /// Allocates a 16-byte-aligned stack slot for a single `Value` out-parameter.
    fn alloc_value_slot(&mut self) -> ir::StackSlot {
        self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(VALUE_SIZE).unwrap(),
            4,
        ))
    }

    /// Allocates a 16-byte-aligned stack buffer holding `count` `Value`s.
    fn alloc_value_array_slot(&mut self, count: usize) -> ir::StackSlot {
        let bytes = u32::try_from(count.max(1) * VALUE_SIZE).expect("stack buffer fits u32");
        self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            bytes,
            4,
        ))
    }

    fn load_value_from_slot(&mut self, slot: ir::StackSlot) -> ir::Value {
        let addr = self.builder.ins().stack_addr(types::I64, slot, 0);
        let mem = MemFlagsData::trusted();
        let h = self.builder.ins().load(
            types::I64,
            mem,
            addr,
            i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        let p = self.builder.ins().load(
            types::I64,
            mem,
            addr,
            i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
        self.pack_val(h, p)
    }

    fn store_value_at(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let (h, p) = self.unpack_val(val);
        let mem = MemFlagsData::trusted();
        self.builder.ins().store(
            mem,
            h,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        self.builder.ins().store(
            mem,
            p,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
    }

    /// Unbarriered slot initialization gated on [`FreshNurseryPtr`] (`NB-06`).
    fn store_fresh_nursery_slot(
        &mut self,
        base: FreshNurseryPtr,
        byte_offset: i32,
        val: ir::Value,
    ) {
        self.store_value_at(base.0, byte_offset, val);
    }

    fn load_value_at(&mut self, base: ir::Value, byte_offset: i32) -> ir::Value {
        let mem = MemFlagsData::trusted();
        let h = self.builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        let p = self.builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
        self.pack_val(h, p)
    }

    /// Atomically loads a 16-byte `Value` (`I128`) from a 16-byte-aligned,
    /// shared heap or global slot (`atomic_load.i128` with `relaxed` tear-free
    /// ordering: bare `ldp` on `AArch64` LSE2, bare `vmovdqa` on `x86_64` `+avx`).
    fn load_value_atomic(&mut self, base: ir::Value, byte_offset: i32) -> ir::Value {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        let val = self.builder.ins().atomic_load(
            types::I128,
            MemFlagsData::trusted().with_relaxed(true),
            addr,
        );
        self.builder.declare_value_needs_stack_map(val);
        val
    }

    /// Emits the generational 512-byte conditional card-table write barrier for
    /// a store to a GC-heap slot at `slot_addr`.
    ///
    /// Nursery cards are pre-dirtied to `0x00` (`CARD_DIRTY`), so writes into
    /// Nursery objects (and already-dirty Old/LOS cards) read `0x00` and skip
    /// the byte store with zero cache-line invalidation.
    fn emit_card_mark(&mut self, slot_addr: ir::Value) {
        let mem = MemFlagsData::trusted();
        let m = self.mutator();
        let ct_bias = self.builder.ins().load(
            types::I64,
            mem,
            m,
            i32::try_from(OS_WORKER_CARD_TABLE_BIAS_OFFSET).unwrap(),
        );
        let card_idx = self
            .builder
            .ins()
            .ushr_imm_s(slot_addr, i64::try_from(CARD_SHIFT).unwrap());
        let card_ptr = self.builder.ins().iadd(ct_bias, card_idx);
        let cur = self.builder.ins().load(types::I8, mem, card_ptr, 0);
        let is_dirty = self.builder.ins().icmp_imm_s(IntCC::Equal, cur, 0);

        let dirty_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();
        self.builder.set_cold_block(dirty_bb);
        self.builder
            .ins()
            .brif(is_dirty, done_bb, &[], dirty_bb, &[]);

        self.builder.switch_to_block(dirty_bb);
        let zero = self.builder.ins().iconst(types::I8, 0);
        self.builder.ins().store(mem, zero, card_ptr, 0);
        self.builder.ins().jump(done_bb, &[]);

        self.builder.switch_to_block(done_bb);
    }

    /// Atomically stores a 16-byte `Value` (`I128`) into a 16-byte-aligned,
    /// writable off-heap global slot (`Runtime::globals`), which is always
    /// scanned as a GC root and lives outside the card-table VA range.
    fn store_value_atomic_global(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        self.builder
            .ins()
            .atomic_store(MemFlagsData::trusted().with_relaxed(true), val, addr);
    }

    /// Atomically stores a 16-byte `Value` (`I128`) into a 16-byte-aligned,
    /// writable GC-heap slot (`atomic_store.i128` with `relaxed` publication-safe
    /// ordering) followed by the generational 512B conditional card-table write
    /// barrier.
    fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        self.builder
            .ins()
            .atomic_store(MemFlagsData::trusted().with_relaxed(true), val, addr);
        self.emit_card_mark(addr);
    }

    /// Calls a runtime `out: *mut Value` helper via its anchor stub and loads the result.
    fn call_rt_out(&mut self, cl_id: CraneliftFuncId, args_without_out: &[ir::Value]) -> ir::Value {
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let mut args = Vec::with_capacity(args_without_out.len() + 1);
        args.extend_from_slice(args_without_out);
        args.push(out_addr);
        let fref = self.func_ref(cl_id);
        let _ = self.builder.ins().call(fref, &args);
        self.load_value_from_slot(out_slot)
    }

    /// Invokes a resumable runtime operation (`baml_rt_*_start`) and, when a
    /// BAML hook or interface method must run, drives the zero-Rust-frame
    /// `call_indirect(TrampolineFn)` + `baml_rt_driver_resume` loop directly on
    /// the compiled BAML stack frame.
    fn emit_resumable_op_loop(
        &mut self,
        start_sym: CraneliftFuncId,
        args_without_step: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
    ) -> ir::Value {
        let mem = MemFlagsData::trusted();
        let step_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(HOOK_STEP_OUT_SIZE).unwrap(),
            4,
        ));
        let hook_out_slot = self.alloc_value_slot();
        let step_addr = self.builder.ins().stack_addr(types::I64, step_slot, 0);
        let hook_out_addr = self.builder.ins().stack_addr(types::I64, hook_out_slot, 0);

        let mut start_args = Vec::with_capacity(args_without_step.len() + 1);
        start_args.extend_from_slice(args_without_step);
        start_args.push(step_addr);
        let start_fref = self.func_ref(start_sym);
        let start_call = self.builder.ins().call(start_fref, &start_args);
        let status0 = self.builder.inst_results(start_call)[0];

        let check_bb = self.builder.create_block();
        let done_load_bb = self.builder.create_block();
        let call_bb = self.builder.create_block();
        let ta_load_bb = self.builder.create_block();
        let ta_merge_bb = self.builder.create_block();
        let resume_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();
        self.builder.set_cold_block(call_bb);
        self.builder.set_cold_block(ta_load_bb);
        self.builder.set_cold_block(ta_merge_bb);
        self.builder.set_cold_block(resume_bb);

        let status = self.builder.append_block_param(check_bb, types::I8);
        let ta_ptr_param = self.builder.append_block_param(ta_merge_bb, types::I64);
        let result_val = self.builder.append_block_param(done_bb, types::I128);
        self.builder.declare_value_needs_stack_map(result_val);

        self.builder.ins().jump(check_bb, &[status0.into()]);

        self.builder.switch_to_block(check_bb);
        let is_done =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_DONE));
        self.builder
            .ins()
            .brif(is_done, done_load_bb, &[], call_bb, &[]);

        self.builder.switch_to_block(done_load_bb);
        let done_val = self.load_value_at(
            step_addr,
            i32::try_from(HOOK_STEP_STATE_OR_RESULT_OFFSET).unwrap(),
        );
        self.builder.ins().jump(done_bb, &[done_val.into()]);

        self.builder.switch_to_block(call_bb);
        let state_val = self.load_value_at(
            step_addr,
            i32::try_from(HOOK_STEP_STATE_OR_RESULT_OFFSET).unwrap(),
        );
        let roots_val =
            self.load_value_at(step_addr, i32::try_from(HOOK_STEP_ROOTS_OFFSET).unwrap());
        let fn_ptr = self.builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_FN_PTR_OFFSET).unwrap(),
        );
        let argc = self.builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_ARGC_OFFSET).unwrap(),
        );
        let args_ptr = self
            .builder
            .ins()
            .iadd_imm_s(step_addr, i64::try_from(HOOK_STEP_ARGS_OFFSET).unwrap());
        let ntypeargs = self.builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_TYPE_ARG_COUNT_OFFSET).unwrap(),
        );
        let type_args_arr = self.load_value_at(
            step_addr,
            i32::try_from(HOOK_STEP_TYPE_ARGS_ARR_OFFSET).unwrap(),
        );
        let has_ta = self.builder.ins().icmp_imm_s(IntCC::NotEqual, ntypeargs, 0);
        let zero = self.builder.ins().iconst(types::I64, 0);
        self.builder
            .ins()
            .brif(has_ta, ta_load_bb, &[], ta_merge_bb, &[zero.into()]);

        self.builder.switch_to_block(ta_load_bb);
        let (_, ta_arr_ptr) = self.unpack_val(type_args_arr);
        let ta_storage = self.builder.ins().load(
            types::I64,
            mem,
            ta_arr_ptr,
            i32::try_from(ARRAY_PTR_OFFSET).unwrap(),
        );
        let ta_data = self.builder.ins().iadd_imm_s(
            ta_storage,
            i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap(),
        );
        self.builder.ins().jump(ta_merge_bb, &[ta_data.into()]);

        self.builder.switch_to_block(ta_merge_bb);
        let sig_ref = self.trampoline_sig_ref();
        let m_call = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            fn_ptr,
            &[
                m_call,
                args_ptr,
                argc,
                hook_out_addr,
                ta_ptr_param,
                ntypeargs,
            ],
        );
        let hook_ret = self.load_value_from_slot(hook_out_slot);
        let is_tail =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_TAIL_CALL));
        self.builder
            .ins()
            .brif(is_tail, done_bb, &[hook_ret.into()], resume_bb, &[]);

        self.builder.switch_to_block(resume_bb);
        let (sh, sp) = self.unpack_val(state_val);
        let (rh, rp) = self.unpack_val(roots_val);
        let (reth, retp) = self.unpack_val(hook_ret);
        let m_res = self.mutator();
        let resume_fref = self.func_ref(self.symbols.runtime.driver_resume.call_target());
        let resume_call = self
            .builder
            .ins()
            .call(resume_fref, &[m_res, sh, sp, rh, rp, reth, retp, step_addr]);
        let next_status = self.builder.inst_results(resume_call)[0];
        self.builder.ins().jump(check_bb, &[next_status.into()]);

        self.builder.switch_to_block(done_bb);
        self.emit_exception_check(unwind);
        result_val
    }

    fn box_lowered_val(&mut self, val: LoweredVal) -> ir::Value {
        match val {
            LoweredVal::Boxed(v) => v,
            LoweredVal::Int(n) => self.int_val(n),
            LoweredVal::Float(f) => self.float_val(f),
            LoweredVal::Bool(b) => self.bool_val(b),
        }
    }

    fn read_local_val(&mut self, l: Local) -> LoweredVal {
        match self.local_vars[l.0] {
            LocalVar::Boxed(v) => LoweredVal::Boxed(self.builder.use_var(v)),
            LocalVar::Int(v) => LoweredVal::Int(self.builder.use_var(v)),
            LocalVar::Float(v) => LoweredVal::Float(self.builder.use_var(v)),
            LocalVar::Bool(v) => LoweredVal::Bool(self.builder.use_var(v)),
        }
    }

    fn read_local_boxed(&mut self, l: Local) -> ir::Value {
        let lv = self.read_local_val(l);
        self.box_lowered_val(lv)
    }

    fn read_local_i64(&mut self, l: Local) -> ir::Value {
        match self.local_vars[l.0] {
            LocalVar::Int(v) | LocalVar::Bool(v) => self.builder.use_var(v),
            LocalVar::Float(v) => {
                let f = self.builder.use_var(v);
                self.builder
                    .ins()
                    .bitcast(types::I64, MemFlagsData::new(), f)
            }
            LocalVar::Boxed(v) => {
                let boxed = self.builder.use_var(v);
                self.unpack_val(boxed).1
            }
        }
    }

    fn read_local_f64(&mut self, l: Local) -> ir::Value {
        match self.local_vars[l.0] {
            LocalVar::Float(v) => self.builder.use_var(v),
            LocalVar::Int(v) | LocalVar::Bool(v) => {
                let bits = self.builder.use_var(v);
                self.builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), bits)
            }
            LocalVar::Boxed(v) => {
                let boxed = self.builder.use_var(v);
                let (_, rp) = self.unpack_val(boxed);
                self.builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), rp)
            }
        }
    }

    fn read_local_bool_i8(&mut self, l: Local) -> ir::Value {
        match self.local_vars[l.0] {
            LocalVar::Bool(v) => {
                let b64 = self.builder.use_var(v);
                self.builder.ins().ireduce(types::I8, b64)
            }
            LocalVar::Int(v) => {
                let n = self.builder.use_var(v);
                self.builder.ins().icmp_imm_s(IntCC::NotEqual, n, 0)
            }
            LocalVar::Float(v) => {
                let f = self.builder.use_var(v);
                let z = self.builder.ins().f64const(0.0);
                self.builder.ins().fcmp(FloatCC::NotEqual, f, z)
            }
            LocalVar::Boxed(v) => {
                let boxed = self.builder.use_var(v);
                let (_, rp) = self.unpack_val(boxed);
                self.builder.ins().ireduce(types::I8, rp)
            }
        }
    }

    fn write_local_boxed(&mut self, l: Local, val: ir::Value) {
        self.write_local_val(l, LoweredVal::Boxed(val));
    }

    fn write_local_val(&mut self, l: Local, val: LoweredVal) {
        match (self.local_vars[l.0], val) {
            (LocalVar::Boxed(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                self.builder.def_var(v, boxed);
            }
            (LocalVar::Int(v), LoweredVal::Int(n)) => {
                self.builder.def_var(v, n);
            }
            (LocalVar::Int(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                let (_, pay) = self.unpack_val(boxed);
                self.builder.def_var(v, pay);
            }
            (LocalVar::Float(v), LoweredVal::Float(f)) => {
                self.builder.def_var(v, f);
            }
            (LocalVar::Float(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                let (_, pay) = self.unpack_val(boxed);
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), pay);
                self.builder.def_var(v, f);
            }
            (LocalVar::Bool(v), LoweredVal::Bool(b)) => {
                let b64 = if self.builder.func.dfg.value_type(b) == types::I64 {
                    b
                } else {
                    self.builder.ins().uextend(types::I64, b)
                };
                self.builder.def_var(v, b64);
            }
            (LocalVar::Bool(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                let (_, pay) = self.unpack_val(boxed);
                self.builder.def_var(v, pay);
            }
        }
    }

    fn lower_body(&mut self) -> Result<(), UnsupportedMir> {
        // 1. Pre-create Cranelift blocks for every MIR basic block + one prologue entry block.
        let prologue = self.builder.create_block();
        self.builder
            .append_block_params_for_function_params(prologue);
        for _ in 0..self.body.blocks.len() {
            self.blocks.push(self.builder.create_block());
        }

        // Identify locals that must stay `LocalVar::Boxed` because they hold a
        // `CellObject`, participate in `Rvalue::IsOmitted`, or receive landing-pad values.
        let mut must_box = vec![false; self.body.locals.len()];
        for bb in &self.body.blocks {
            if let Some(landing) = bb.landing {
                if landing.error_local.0 < must_box.len() {
                    must_box[landing.error_local.0] = true;
                }
                if landing.context_local.0 < must_box.len() {
                    must_box[landing.context_local.0] = true;
                }
            }
            for stmt in &bb.statements {
                match &stmt.kind {
                    StatementKind::FreshCell { local, .. } => {
                        if local.0 < must_box.len() {
                            must_box[local.0] = true;
                        }
                    }
                    StatementKind::Assign {
                        value: Rvalue::IsOmitted(place),
                        ..
                    } => {
                        let mut cur = place;
                        loop {
                            match cur {
                                Place::Local(l) | Place::Deref(CellId::Local(l)) => {
                                    if l.0 < must_box.len() {
                                        must_box[l.0] = true;
                                    }
                                    break;
                                }
                                Place::Field { base, .. } | Place::Index { base, .. } => cur = base,
                                Place::Capture(_) | Place::Deref(CellId::Capture(_)) => break,
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        // 2. Declare GC-tracked `I128` variables for frame type args, and either
        // unboxed scalar (`I64`/`F64`) or GC-tracked `I128` variables for MIR locals.
        for _ in 0..self.spec.type_arity {
            let tvar = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(tvar);
            self.type_arg_vars.push(tvar);
        }
        for (idx, local) in self.body.locals.iter().enumerate() {
            let param_allows_unbox = if idx >= 1 && idx <= self.spec.arity {
                let p_abi = self.spec.param_abis[idx - 1];
                matches!(
                    (&local.ty, p_abi),
                    (RuntimeTy::Int, CallValAbi::Int)
                        | (RuntimeTy::Float, CallValAbi::Float)
                        | (RuntimeTy::Bool, CallValAbi::Bool)
                )
            } else {
                true
            };
            let lv = if !local.is_captured
                && !local.maybe_omitted
                && !must_box[idx]
                && param_allows_unbox
            {
                match local.ty {
                    RuntimeTy::Int => LocalVar::Int(self.builder.declare_var(types::I64)),
                    RuntimeTy::Float => LocalVar::Float(self.builder.declare_var(types::F64)),
                    RuntimeTy::Bool => LocalVar::Bool(self.builder.declare_var(types::I64)),
                    _ => {
                        let var = self.builder.declare_var(types::I128);
                        self.builder.declare_var_needs_stack_map(var);
                        LocalVar::Boxed(var)
                    }
                }
            } else {
                let var = self.builder.declare_var(types::I128);
                self.builder.declare_var_needs_stack_map(var);
                LocalVar::Boxed(var)
            };
            self.local_vars.push(lv);
        }

        // 3. Emit entry prologue.
        self.builder.switch_to_block(prologue);
        let params: Vec<ir::Value> = self.builder.block_params(prologue).to_vec();
        let mut param_cursor = 0usize;

        if self.spec.is_closure {
            let closure_ptr_param = params[param_cursor];
            param_cursor += 1;
            let cvar = self.builder.declare_var(types::I64);
            self.builder.declare_var_needs_stack_map(cvar);
            self.builder.def_var(cvar, closure_ptr_param);
            self.closure_var = Some(cvar);
        }

        // Copy incoming runtime type arguments into `type_arg_vars[0..type_arity]`.
        for t_idx in 0..self.spec.type_arity {
            let hdr = params[param_cursor];
            let pay = params[param_cursor + 1];
            param_cursor += 2;
            let tval = self.pack_val(hdr, pay);
            self.builder.def_var(self.type_arg_vars[t_idx], tval);
        }

        // Initialize all locals (`Value::NULL` for boxed GC slots, `0`/`0.0` for unboxed scalars).
        let mut null_cached: Option<ir::Value> = None;
        let mut zero_i64_cached: Option<ir::Value> = None;
        let mut zero_f64_cached: Option<ir::Value> = None;
        for idx in 0..self.local_vars.len() {
            match self.local_vars[idx] {
                LocalVar::Boxed(v) => {
                    let null = *null_cached.get_or_insert_with(|| self.null_val());
                    self.builder.def_var(v, null);
                }
                LocalVar::Int(v) | LocalVar::Bool(v) => {
                    let z = *zero_i64_cached
                        .get_or_insert_with(|| self.builder.ins().iconst(types::I64, 0));
                    self.builder.def_var(v, z);
                }
                LocalVar::Float(v) => {
                    let z =
                        *zero_f64_cached.get_or_insert_with(|| self.builder.ins().f64const(0.0));
                    self.builder.def_var(v, z);
                }
            }
        }

        // Copy incoming arguments into `Local(1..=arity)`, keeping unboxed scalar
        // parameters directly in unboxed `LocalVar`s with zero boxing.
        for p_idx in 0..self.spec.arity {
            let local_idx = 1 + p_idx;
            let incoming = match self.spec.param_abis[p_idx] {
                CallValAbi::Boxed => {
                    let hdr = params[param_cursor];
                    let pay = params[param_cursor + 1];
                    param_cursor += 2;
                    LoweredVal::Boxed(self.pack_val(hdr, pay))
                }
                CallValAbi::Int => {
                    let pay = params[param_cursor];
                    param_cursor += 1;
                    LoweredVal::Int(pay)
                }
                CallValAbi::Float => {
                    let f = params[param_cursor];
                    param_cursor += 1;
                    LoweredVal::Float(f)
                }
                CallValAbi::Bool => {
                    let b = params[param_cursor];
                    param_cursor += 1;
                    LoweredVal::Bool(b)
                }
            };
            if local_idx < self.local_vars.len() {
                self.write_local_val(Local(local_idx), incoming);
            }
        }
        debug_assert_eq!(param_cursor, params.len());

        // Wrap any captured parameter in a fresh `CellObject` (matching VM preamble semantics).
        for p_idx in 0..self.spec.arity {
            let local_idx = 1 + p_idx;
            if local_idx < self.body.locals.len() && self.body.locals[local_idx].is_captured {
                let incoming = self.read_local_boxed(Local(local_idx));
                let (ih, ip) = self.unpack_val(incoming);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.write_local_boxed(Local(local_idx), cell);
            }
        }

        // Emit combined function-prologue stack-limit / safepoint check after all
        // stack-map locals are initialized (skipped for tiny call-free leaf functions).
        if self.safepoints.needs_prologue_check {
            self.emit_prologue_safepoint_check();
        }

        if self.body.blocks.iter().any(|b| b.shielded) {
            let svar = self.builder.declare_var(types::I8);
            let zero_i8 = self.builder.ins().iconst(types::I8, 0);
            self.builder.def_var(svar, zero_i8);
            self.shielded_var = Some(svar);
        }

        if self.body.blocks.iter().any(|b| b.handling.is_some()) {
            let hvar = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(hvar);
            let m = self.mutator();
            let prev = self.load_value_at(m, i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap());
            self.builder.def_var(hvar, prev);
            self.saved_handling_ctx_var = Some(hvar);
        }

        let entry_bb = self.blocks[self.body.entry.0];
        self.builder.ins().jump(entry_bb, &[]);

        // 4. Lower every MIR basic block.
        for bb_idx in 0..self.body.blocks.len() {
            let mir_bb = &self.body.blocks[bb_idx];
            self.builder.switch_to_block(self.blocks[bb_idx]);
            self.current_block_shielded = mir_bb.shielded;
            self.emit_sync_shielded_state(mir_bb.shielded);
            self.emit_sync_handling_ctx(mir_bb.handling);
            let unwind = self.validate_unwind(mir_bb.unwind)?;

            // Detect modifier-free plain `spawn { body }` where `Plan.new` was
            // inlined into `Aggregate::Class(Plan, [body, _, [], [], false])`:
            // skip the dead Plan & empty-array allocations and emit direct C-ABI
            // `baml_rt_spawn_closure(worker, body_hdr, body_pay, out_ptr)`.
            let plain_spawn = self.try_match_plain_spawn_in_block(bb_idx);

            for (stmt_idx, stmt) in mir_bb.statements.iter().enumerate() {
                if let Some(ps) = &plain_spawn
                    && ps.skip_stmts.contains(&stmt_idx)
                {
                    continue;
                }
                self.lower_statement(&stmt.kind, unwind)?;
            }

            if let Some(term) = &mir_bb.terminator {
                if let (Some(ps), Terminator::Spawn { future, resume, .. }) = (&plain_spawn, term) {
                    self.lower_plain_spawn_closure(
                        &ps.body_operand,
                        ps.future_ty_template.as_ref(),
                        future,
                        *resume,
                        unwind,
                    )?;
                } else {
                    self.lower_terminator(bb_idx, term, unwind)?;
                }
            } else {
                self.builder.ins().trap(ir::TrapCode::unwrap_user(1));
            }
        }

        // 5. Seal all blocks once all CFG edges are emitted.
        self.builder.seal_all_blocks();
        Ok(())
    }

    /// Combined function-prologue stack-limit & Stop-The-World safepoint check:
    /// `if fp < worker.stack_limit` (unsigned) -> cold call `baml_rt_safepoint_or_overflow`.
    ///
    /// Normally `stack_limit == 0` (or `task.stack_lo + 16 KiB` in Phase 2), so
    /// `fp < stack_limit` is false. Poisoning `stack_limit = usize::MAX` triggers
    /// the cold safepoint handler with zero extra instructions on the fast path.
    fn emit_prologue_safepoint_check(&mut self) {
        let mem = MemFlagsData::trusted();
        let w = self.mutator();
        let limit = self.builder.ins().load(
            types::I64,
            mem,
            w,
            i32::try_from(OS_WORKER_STACK_LIMIT_OFFSET).unwrap(),
        );
        let fp = self.builder.ins().get_frame_pointer(types::I64);
        let tripped = self.builder.ins().icmp(IntCC::UnsignedLessThan, fp, limit);

        let slow_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(slow_bb);
        self.builder.ins().brif(tripped, slow_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(slow_bb);
        let w_slow = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.safepoint_or_overflow.call_target());
        let call = self.builder.ins().call(fref, &[w_slow]);
        let should_yield = self.builder.inst_results(call)[0];
        self.emit_exception_check(None);
        let do_yield = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, should_yield, 0);
        let yield_bb = self.builder.create_block();
        self.builder.set_cold_block(yield_bb);
        self.builder
            .ins()
            .brif(do_yield, yield_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(yield_bb);
        let yfref = self.func_ref(self.symbols.runtime.yield_task.call_target());
        let _ = self.builder.ins().call(yfref, &[]);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// 2-instruction loop backedge safepoint poll:
    /// tests the sign bit of `worker.stack_limit` (`limit < 0` signed -> cold call
    /// `baml_rt_safepoint_poll`). Poisoning `stack_limit = usize::MAX` sets bit 63
    /// without disturbing positive user-space stack limits, and `baml_rt_safepoint_poll`
    /// never throws `StackOverflow`. If cooperative preemption was requested, the cold
    /// block calls naked `baml_rt_yield()` directly from compiled code (zero Rust frames
    /// on `BexTaskStack`).
    fn emit_backedge_safepoint_poll(&mut self) {
        let mem = MemFlagsData::trusted();
        let w = self.mutator();
        let limit = self.builder.ins().load(
            types::I64,
            mem,
            w,
            i32::try_from(OS_WORKER_STACK_LIMIT_OFFSET).unwrap(),
        );
        let poisoned = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::SignedLessThan, limit, 0);

        let poll_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(poll_bb);
        self.builder
            .ins()
            .brif(poisoned, poll_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(poll_bb);
        let w_slow = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.safepoint_poll.call_target());
        let call = self.builder.ins().call(fref, &[w_slow]);
        let should_yield = self.builder.inst_results(call)[0];
        let do_yield = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, should_yield, 0);
        let yield_bb = self.builder.create_block();
        self.builder.set_cold_block(yield_bb);
        self.builder
            .ins()
            .brif(do_yield, yield_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(yield_bb);
        let yfref = self.func_ref(self.symbols.runtime.yield_task.call_target());
        let _ = self.builder.ins().call(yfref, &[]);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// Returns `(target_block, deferred_trampoline)` for edge `(cur_bb -> target_bb)`.
    ///
    /// When `(cur_bb, target_bb)` is a call-free loop backedge, allocates an
    /// intermediate trampoline block without switching away from the still-unfilled
    /// current block; the caller MUST invoke [`Self::fill_backedge_trampoline`]
    /// immediately after emitting the current block's terminating branch.
    fn edge_target_block(
        &mut self,
        cur_bb: usize,
        target_bb: usize,
    ) -> (ir::Block, Option<(ir::Block, ir::Block)>) {
        let dest = self.blocks[target_bb];
        if !self
            .safepoints
            .backedge_poll_edges
            .contains(&(cur_bb, target_bb))
        {
            return (dest, None);
        }
        let tramp_bb = self.builder.create_block();
        (tramp_bb, Some((tramp_bb, dest)))
    }

    /// Populates a deferred backedge safepoint trampoline block created by
    /// [`Self::edge_target_block`]. Must be called only after the current block
    /// has been terminated.
    fn fill_backedge_trampoline(&mut self, tramp: Option<(ir::Block, ir::Block)>) {
        if let Some((tramp_bb, dest)) = tramp {
            self.builder.switch_to_block(tramp_bb);
            self.emit_backedge_safepoint_poll();
            self.builder.ins().jump(dest, &[]);
        }
    }

    /// Validates an optional MIR unwind handler block, requiring [`Landing`]
    /// metadata so an exception can never be silently discarded (`NB-37`).
    fn validate_unwind(
        &self,
        raw_unwind: Option<BlockId>,
    ) -> Result<Option<ValidUnwindTarget>, UnsupportedMir> {
        raw_unwind
            .map(|block| {
                let landing = self.body.block(block).landing.ok_or_else(|| {
                    self.unsupported(
                        "UnwindHandler",
                        format!(
                            "unwind handler block bb{} has no Landing metadata (would discard exception)",
                            block.0
                        ),
                    )
                })?;
                Ok(ValidUnwindTarget { block, landing })
            })
            .transpose()
    }

    /// Emits a check for `worker.header.has_exception != 0`. On exception,
    /// routes to `unwind_block` (loading `thrown_value` & `thrown_context` into
    /// its landing locals and clearing the exception flag) or returns early.
    fn emit_exception_check(&mut self, unwind_block: Option<ValidUnwindTarget>) {
        let mem = MemFlagsData::trusted();
        let exc_off = i32::try_from(OS_WORKER_HAS_EXCEPTION_OFFSET).unwrap();
        let m = self.mutator();
        let has_exc = self.builder.ins().load(types::I64, mem, m, exc_off);
        let is_exc = self.builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);

        let exc_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder.set_cold_block(exc_bb);
        self.builder.ins().brif(is_exc, exc_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(exc_bb);
        self.emit_unwind_transfer(unwind_block);

        self.builder.switch_to_block(cont_bb);
    }

    /// Synchronizes `task.shielded_depth` upon entering a basic block with `want_shielded`.
    fn emit_sync_shielded_state(&mut self, want_shielded: bool) {
        let Some(svar) = self.shielded_var else {
            return;
        };
        let cur = self.builder.use_var(svar);
        let want_imm = i64::from(want_shielded);
        let needs_toggle = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, cur, want_imm);
        let toggle_bb = self.builder.create_block();
        let cont_bb = self.builder.create_block();
        self.builder
            .ins()
            .brif(needs_toggle, toggle_bb, &[], cont_bb, &[]);

        self.builder.switch_to_block(toggle_bb);
        let m = self.mutator();
        let target = if want_shielded {
            self.symbols.runtime.shield_enter.call_target()
        } else {
            self.symbols.runtime.shield_exit.call_target()
        };
        let fref = self.func_ref(target);
        let _ = self.builder.ins().call(fref, &[m]);
        let new_val = self.builder.ins().iconst(types::I8, want_imm);
        self.builder.def_var(svar, new_val);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// Ensures any `+1` `task.shielded_depth` held by this frame is released
    /// before returning or unwinding out of the function.
    fn emit_leave_shielded_if_needed(&mut self) {
        self.emit_sync_shielded_state(false);
    }

    /// Synchronizes `worker.ext.handling_ctx` for a basic block's lexical `handling` scope.
    fn emit_sync_handling_ctx(&mut self, handling: Option<BlockId>) {
        let Some(saved_var) = self.saved_handling_ctx_var else {
            return;
        };
        let desired = match handling.and_then(|h| self.body.block(h).landing) {
            Some(landing) => self.read_local_boxed(landing.context_local),
            None => self.builder.use_var(saved_var),
        };
        let m = self.mutator();
        self.store_value_at(
            m,
            i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap(),
            desired,
        );
    }

    /// Restores the caller's saved `worker.ext.handling_ctx` before returning or unwinding.
    fn emit_restore_handling_ctx_if_needed(&mut self) {
        let Some(saved_var) = self.saved_handling_ctx_var else {
            return;
        };
        let saved = self.builder.use_var(saved_var);
        let m = self.mutator();
        self.store_value_at(
            m,
            i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap(),
            saved,
        );
    }

    /// Transfers control on a known active exception to `unwind_block` or returns.
    fn emit_unwind_transfer(&mut self, unwind_block: Option<ValidUnwindTarget>) {
        if let Some(handler) = unwind_block {
            let mem = MemFlagsData::trusted();
            let m = self.mutator();
            let err_val =
                self.load_value_at(m, i32::try_from(OS_WORKER_THROWN_VALUE_OFFSET).unwrap());
            let ctx_val =
                self.load_value_at(m, i32::try_from(OS_WORKER_THROWN_CONTEXT_OFFSET).unwrap());
            self.write_local_boxed(handler.landing.error_local, err_val);
            self.write_local_boxed(handler.landing.context_local, ctx_val);
            // Clear pending exception on worker before entering catch handler.
            let null = self.null_val();
            self.store_value_at(
                m,
                i32::try_from(OS_WORKER_THROWN_VALUE_OFFSET).unwrap(),
                null,
            );
            self.store_value_at(
                m,
                i32::try_from(OS_WORKER_THROWN_CONTEXT_OFFSET).unwrap(),
                null,
            );
            let zero = self.builder.ins().iconst(types::I64, 0);
            self.builder.ins().store(
                mem,
                zero,
                m,
                i32::try_from(OS_WORKER_HAS_EXCEPTION_OFFSET).unwrap(),
            );
            self.builder.ins().jump(self.blocks[handler.block.0], &[]);
        } else {
            self.emit_leave_shielded_if_needed();
            self.emit_restore_handling_ctx_if_needed();
            match self.spec.ret_abi {
                CallValAbi::Boxed => {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().return_(&[zero, zero]);
                }
                CallValAbi::Int => {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().return_(&[zero]);
                }
                CallValAbi::Float => {
                    let zero = self.builder.ins().f64const(0.0);
                    self.builder.ins().return_(&[zero]);
                }
                CallValAbi::Bool => {
                    let zero = self.builder.ins().iconst(types::I8, 0);
                    self.builder.ins().return_(&[zero]);
                }
            }
        }
    }

    fn lower_statement(
        &mut self,
        kind: &StatementKind,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match kind {
            StatementKind::Assign { destination, value } => {
                let val = self.lower_rvalue_val(value, unwind)?;
                self.write_place_val(destination, val, unwind)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init_val = if *carry_value {
                    let cell_val = self.read_local_boxed(*local);
                    let (_, cell_ptr) = self.unpack_val(cell_val);
                    self.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                } else {
                    self.null_val()
                };
                let (ih, ip) = self.unpack_val(init_val);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.write_local_boxed(*local, cell);
            }
            StatementKind::StoreGlobal { global, value } => {
                let val = self.lower_operand(value, unwind)?;
                let mem = MemFlagsData::trusted();
                let m = self.mutator();
                let globals_ptr = self.builder.ins().load(
                    types::I64,
                    mem,
                    m,
                    i32::try_from(OS_WORKER_GLOBALS_PTR_OFFSET).unwrap(),
                );
                let slot_off = i32::try_from(global.as_usize() * VALUE_SIZE).unwrap();
                self.store_value_atomic_global(globals_ptr, slot_off, val);
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                value,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let val = self.lower_operand(value, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let (vh, vp) = self.unpack_val(val);
                let iface_ptr = self.load_interface_ptr(iface.name);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.virtual_field_set.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(fref, &[m, rh, rp, iface_ptr, fidx, vh, vp]);
                self.emit_exception_check(unwind);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::Intrinsic { op, args } => {
                match op {
                    baml_bcu::mir::IntrinsicOp::Log(_) => {
                        if let Some(first) = args.first() {
                            let val = self.lower_operand(first, unwind)?;
                            let (vh, vp) = self.unpack_val(val);
                            let m = self.mutator();
                            let _ = self.emit_resumable_op_loop(
                                self.symbols.runtime.eprintln.call_target(),
                                &[m, vh, vp],
                                unwind,
                            );
                        }
                    }
                    baml_bcu::mir::IntrinsicOp::BindType(slot) => {
                        let Some(first) = args.first() else {
                            return Err(self.unsupported(
                                "IntrinsicOp::BindType",
                                "BindType missing type operand",
                            ));
                        };
                        let slot_idx = *slot as usize;
                        if slot_idx >= self.type_arg_vars.len() {
                            return Err(self.unsupported(
                                "IntrinsicOp::BindType",
                                format!(
                                    "BindType slot {slot_idx} out of bounds for frame type_arity {}",
                                    self.type_arg_vars.len()
                                ),
                            ));
                        }
                        let tval = self.lower_operand(first, unwind)?;
                        self.builder.def_var(self.type_arg_vars[slot_idx], tval);
                    }
                    baml_bcu::mir::IntrinsicOp::ApplyTraceHook
                    | baml_bcu::mir::IntrinsicOp::BuiltinTraceHook(_) => {
                        // No-op in AOT native mode.
                    }
                }
            }
        }
        Ok(())
    }

    fn lower_operand(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.read_place(place, unwind),
            Operand::Constant(c) => self.lower_constant(c),
        }
    }

    fn lower_operand_val(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Int(n)) => {
                Ok(LoweredVal::Int(self.builder.ins().iconst(types::I64, *n)))
            }
            Operand::Constant(Constant::Float(f)) => {
                Ok(LoweredVal::Float(self.builder.ins().f64const(*f)))
            }
            Operand::Constant(Constant::Bool(b)) => Ok(LoweredVal::Bool(
                self.builder.ins().iconst(types::I8, i64::from(*b)),
            )),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                Ok(self.read_local_val(*l))
            }
            _ => self.lower_operand(op, unwind).map(LoweredVal::Boxed),
        }
    }

    fn eval_operand_i64(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Int(n)) => Ok(self.builder.ins().iconst(types::I64, *n)),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                Ok(self.read_local_i64(*l))
            }
            _ => {
                let v = self.lower_operand(op, unwind)?;
                Ok(self.unpack_val(v).1)
            }
        }
    }

    fn eval_operand_f64(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Float(f)) => Ok(self.builder.ins().f64const(*f)),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                Ok(self.read_local_f64(*l))
            }
            _ => {
                let v = self.lower_operand(op, unwind)?;
                let (_, p) = self.unpack_val(v);
                Ok(self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p))
            }
        }
    }

    fn eval_operand_bool_i8(
        &mut self,
        op: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Constant(Constant::Bool(b)) => {
                Ok(self.builder.ins().iconst(types::I8, i64::from(*b)))
            }
            Operand::Constant(Constant::Int(n)) => {
                Ok(self.builder.ins().iconst(types::I8, i64::from(*n != 0)))
            }
            Operand::Constant(Constant::Float(f)) => {
                Ok(self.builder.ins().iconst(types::I8, i64::from(*f != 0.0)))
            }
            Operand::Constant(Constant::Null | Constant::OmittedArg) => {
                Ok(self.builder.ins().iconst(types::I8, 0))
            }
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                match self.local_vars[l.0] {
                    LocalVar::Bool(v) => {
                        let b64 = self.builder.use_var(v);
                        Ok(self.builder.ins().icmp_imm_s(IntCC::NotEqual, b64, 0))
                    }
                    LocalVar::Int(v) => {
                        let n = self.builder.use_var(v);
                        Ok(self.builder.ins().icmp_imm_s(IntCC::NotEqual, n, 0))
                    }
                    LocalVar::Float(v) => {
                        let f = self.builder.use_var(v);
                        let z = self.builder.ins().f64const(0.0);
                        Ok(self.builder.ins().fcmp(FloatCC::NotEqual, f, z))
                    }
                    LocalVar::Boxed(_) => {
                        let v = self.lower_operand(op, unwind)?;
                        Ok(self.lower_is_truthy_i8(v, op))
                    }
                }
            }
            _ => {
                let v = self.lower_operand(op, unwind)?;
                Ok(self.lower_is_truthy_i8(v, op))
            }
        }
    }

    fn lower_constant(&mut self, c: &Constant) -> Result<ir::Value, UnsupportedMir> {
        match c {
            Constant::Null => Ok(self.null_val()),
            Constant::OmittedArg => Ok(self.omitted_val()),
            Constant::Bool(b) => {
                let v = self.builder.ins().iconst(types::I64, i64::from(*b));
                Ok(self.bool_val(v))
            }
            Constant::Int(n) => {
                let v = self.builder.ins().iconst(types::I64, *n);
                Ok(self.int_val(v))
            }
            Constant::Float(f) => {
                #[allow(clippy::cast_possible_wrap)]
                let bits = self.builder.ins().iconst(types::I64, f.to_bits() as i64);
                let h = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(TruncatedTypeTag::FLOAT.raw()));
                Ok(self.pack_val(h, bits))
            }
            Constant::String(s) => Ok(self.load_string_val(s)),
            Constant::EnumVariant { enum_ref, index } => {
                let ptr = self.load_variant_ptr(*enum_ref, *index);
                let tag = truncate_enum_tag(TypeTag::from_raw(nominal_type_tag(*enum_ref)));
                Ok(self.ptr_val(tag.raw(), ptr))
            }
            Constant::Function(fid) => {
                if let Some(ptr) = self.load_raw_func_ptr(*fid) {
                    Ok(self.ptr_val(TAG_OBJ_FUNCTION.raw(), ptr))
                } else {
                    Err(self.unsupported(
                        "Constant::Function",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ))
                }
            }
            Constant::GenericFunction {
                func: fid,
                type_args,
            } => {
                let Some(ptr) = self.load_raw_func_ptr(*fid) else {
                    return Err(self.unsupported(
                        "Constant::GenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
                    ));
                };
                if type_args.is_empty() {
                    Ok(self.ptr_val(TAG_OBJ_FUNCTION.raw(), ptr))
                } else {
                    let ta_slot = self.alloc_value_array_slot(type_args.len());
                    let ta_base = self.builder.ins().stack_addr(types::I64, ta_slot, 0);
                    for (i, ty) in type_args.iter().enumerate() {
                        let key = realized_ty_to_type_key(self.program, ty);
                        let tptr = self.load_type_ptr(&key);
                        let tv = self.ptr_val(TAG_OBJ_TYPE.raw(), tptr);
                        self.store_value_at(ta_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    let nta = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(type_args.len()).unwrap());
                    let m = self.mutator();
                    Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_realized_func.call_target(),
                        &[m, ptr, ta_base, nta],
                    ))
                }
            }
            Constant::GlobalItem(gid) => {
                let mem = MemFlagsData::trusted();
                let m = self.mutator();
                let globals_ptr = self.builder.ins().load(
                    types::I64,
                    mem,
                    m,
                    i32::try_from(OS_WORKER_GLOBALS_PTR_OFFSET).unwrap(),
                );
                let slot_off = i32::try_from(gid.as_usize() * VALUE_SIZE).unwrap();
                Ok(self.load_value_atomic(globals_ptr, slot_off))
            }
            Constant::GlobalInitializer(_) => Err(self.unsupported(
                "Constant::GlobalInitializer",
                "not usable as a runtime value",
            )),
            Constant::Bigint(bi) => {
                let m = self.mutator();
                if let Ok(n_i64) = i64::try_from(bi) {
                    let imm = self.builder.ins().iconst(types::I64, n_i64);
                    Ok(self.call_rt_out(
                        self.symbols.runtime.bigint_from_i64.call_target(),
                        &[m, imm],
                    ))
                } else {
                    let le_bytes = bi.to_signed_bytes_le();
                    let idx = self.reach.raw_bytes_index(&le_bytes);
                    let data_ptr = self.data_addr(self.symbols.raw_bytes_data[idx]);
                    let len_v = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(le_bytes.len()).unwrap());
                    Ok(self.call_rt_out(
                        self.symbols.runtime.bigint_from_le_bytes.call_target(),
                        &[m, data_ptr, len_v],
                    ))
                }
            }
        }
    }

    /// Computes the byte offset from `base_ptr` to field `field` on an
    /// `InstanceObject` (accounting for `generic_count`) or `TupleObject`.
    fn compute_field_byte_offset(
        &mut self,
        base_val: ir::Value,
        base_place: &Place,
        field: usize,
    ) -> ir::Value {
        // Fast path: if static MIR type tells us the exact class or tuple, avoid dynamic dispatch.
        if let Some(ty) = self.static_place_ty(base_place) {
            match ty {
                RuntimeTy::Class(cid, _) => {
                    if let LocalTypeDecl::Class(cls) = &self.program.type_def(*cid).1.decl {
                        let slot = (cls.generic_param_count as usize) + field;
                        let off = INSTANCE_SLOTS_OFFSET + slot * VALUE_SIZE;
                        return self
                            .builder
                            .ins()
                            .iconst(types::I64, i64::try_from(off).unwrap());
                    }
                }
                RuntimeTy::Tuple(_) => {
                    let off = TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET;
                    return self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(off).unwrap());
                }
                _ => {}
            }
        }

        // General path: inspect ObjectHeader::layout at runtime. If `Instance`, add `instance.type_args`.
        let (hdr, ptr) = self.unpack_val(base_val);
        let is_inst = self.emit_is_object_with_layout(hdr, ptr, ObjectLayout::Instance);

        let inst_bb = self.builder.create_block();
        let other_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        self.builder
            .ins()
            .brif(is_inst, inst_bb, &[], other_bb, &[]);

        self.builder.switch_to_block(inst_bb);
        let mem = MemFlagsData::trusted();
        let gcount16 = self.builder.ins().load(
            types::I16,
            mem,
            ptr,
            i32::try_from(INSTANCE_TYPE_ARGS_OFFSET).unwrap(),
        );
        let gcount = self.builder.ins().uextend(types::I64, gcount16);
        let slot = self
            .builder
            .ins()
            .iadd_imm_s(gcount, i64::try_from(field).unwrap());
        let slot_bytes = self
            .builder
            .ins()
            .imul_imm_s(slot, i64::try_from(VALUE_SIZE).unwrap());
        let inst_off = self
            .builder
            .ins()
            .iadd_imm_s(slot_bytes, i64::try_from(INSTANCE_SLOTS_OFFSET).unwrap());
        self.builder.ins().jump(merge_bb, &[inst_off.into()]);

        self.builder.switch_to_block(other_bb);
        let tup_off = self.builder.ins().iconst(
            types::I64,
            i64::try_from(TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET)
                .unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[tup_off.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn static_place_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(l) if !self.body.locals[l.0].is_captured => {
                Some(&self.body.locals[l.0].ty)
            }
            Place::Deref(CellId::Local(l)) => Some(&self.body.locals[l.0].ty),
            Place::Deref(CellId::Capture(idx)) => self.body.captures.get(*idx)?.as_ref(),
            Place::Field { base, field } => {
                if let Some(RuntimeTy::Class(cid, _)) = self.static_place_ty(base)
                    && let LocalTypeDecl::Class(cls) = &self.program.type_def(*cid).1.decl
                {
                    return cls.fields.get(*field).map(|f| &f.ty);
                }
                None
            }
            _ => None,
        }
    }

    fn read_cell_ptr(&mut self, cell: CellId) -> Result<ir::Value, UnsupportedMir> {
        match cell {
            CellId::Local(l) => {
                let cell_val = self.read_local_boxed(l);
                let (_, ptr) = self.unpack_val(cell_val);
                Ok(ptr)
            }
            CellId::Capture(idx) => {
                let Some(cvar) = self.closure_var else {
                    return Err(self.unsupported(
                        "CellId::Capture",
                        "capture cell read in non-closure function",
                    ));
                };
                let clo_ptr = self.builder.use_var(cvar);
                let off = i32::try_from(
                    CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE,
                )
                .unwrap();
                Ok(self
                    .builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), clo_ptr, off))
            }
        }
    }

    fn read_capture(&mut self, idx: usize) -> Result<ir::Value, UnsupportedMir> {
        let cell_ptr = self.read_cell_ptr(CellId::Capture(idx))?;
        Ok(self.ptr_val(TAG_OBJ_CELL.raw(), cell_ptr))
    }

    fn read_place(
        &mut self,
        place: &Place,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match place {
            Place::Local(l) => Ok(self.read_local_boxed(*l)),
            Place::Capture(idx) => self.read_capture(*idx),
            Place::Deref(cell) => {
                let cell_ptr = self.read_cell_ptr(*cell)?;
                Ok(self.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap()))
            }
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                let (_, base_ptr) = self.unpack_val(base_val);
                let field_addr = self.builder.ins().iadd(base_ptr, off);
                Ok(self.load_value_atomic(field_addr, 0))
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let idx_i64 = self.read_local_i64(*index);
                        Ok(self.emit_array_get_fast(base, base_val, idx_i64, unwind))
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let idx_val = self.read_local_boxed(*index);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let m = self.mutator();
                        Ok(self.emit_resumable_op_loop(
                            self.symbols.runtime.map_get.call_target(),
                            &[m, mh, mp, kh, kp],
                            unwind,
                        ))
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let idx_i64 = self.read_local_i64(*index);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(TUPLE_SLOT_SIZE).unwrap());
                        let elem_off = self.builder.ins().iadd_imm_s(
                            byte_off,
                            i64::try_from(TUPLE_DATA_OFFSET + TUPLE_SLOT_VALUE_OFFSET).unwrap(),
                        );
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        Ok(self.load_value_atomic(addr, 0))
                    }
                }
            }
        }
    }

    /// Inline wait-free fast path for `arr[idx]` on `ObjectLayout::Array` with
    /// non-negative in-bounds `idx`: checks `ObjectHeader::layout == Array`,
    /// snapshots `(len, storage_ptr)` via a single 128-bit atomic load + fence,
    /// checks `idx < len` (unsigned), and loads `storage.data[idx]` atomically.
    ///
    /// Negative indices, OOB errors, `uint8array`, and any other layout fall
    /// back to the cold `baml_rt_array_get` helper.
    fn emit_array_get_fast(
        &mut self,
        base: &Place,
        base_val: ir::Value,
        idx_i64: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) -> ir::Value {
        const _: () = assert!(VALUE_SIZE == 16);

        let (ah, ap) = self.unpack_val(base_val);
        let is_array = if matches!(self.static_place_ty(base), Some(RuntimeTy::List(_))) {
            let layout = self.builder.ins().load(
                types::I8,
                MemFlagsData::trusted(),
                ap,
                i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
            );
            self.builder.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::Array as u8),
            )
        } else {
            self.emit_is_object_with_layout(ah, ap, ObjectLayout::Array)
        };

        let bounds_bb = self.builder.create_block();
        let load_bb = self.builder.create_block();
        let slow_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.set_cold_block(slow_bb);
        let merge_val = self.builder.append_block_param(merge_bb, types::I128);
        self.builder.declare_value_needs_stack_map(merge_val);

        self.builder
            .ins()
            .brif(is_array, bounds_bb, &[], slow_bb, &[]);

        // Wait-free 128-bit snapshot of `(len, storage_ptr)` + fence (matches
        // `bex2_scheduler::snapshot_array_len_and_storage`).
        self.builder.switch_to_block(bounds_bb);
        let len_ptr_addr = self
            .builder
            .ins()
            .iadd_imm_s(ap, i64::try_from(ARRAY_LEN_OFFSET).unwrap());
        let raw_lp = self.builder.ins().atomic_load(
            types::I128,
            MemFlagsData::trusted().with_relaxed(true),
            len_ptr_addr,
        );
        self.builder.ins().fence();
        let (len_u64, storage_ptr) = self.builder.ins().isplit(raw_lp);
        let in_bounds = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, idx_i64, len_u64);
        self.builder
            .ins()
            .brif(in_bounds, load_bb, &[], slow_bb, &[]);

        // Fast wait-free element load (zero locks, zero calls, zero safepoints).
        self.builder.switch_to_block(load_bb);
        let byte_off = self.builder.ins().ishl_imm_u(idx_i64, 4);
        let elem_base = self.builder.ins().iadd_imm_s(
            storage_ptr,
            i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap(),
        );
        let elem_addr = self.builder.ins().iadd(elem_base, byte_off);
        let fast_val = self.load_value_atomic(elem_addr, 0);
        self.builder.ins().jump(merge_bb, &[fast_val.into()]);

        // Cold fallback: negative indices, OOB panics, `uint8array`, non-array layouts.
        self.builder.switch_to_block(slow_bb);
        let m = self.mutator();
        let slow_val = self.call_rt_out(
            self.symbols.runtime.array_get.call_target(),
            &[m, ah, ap, idx_i64],
        );
        self.emit_exception_check(unwind);
        self.builder.ins().jump(merge_bb, &[slow_val.into()]);

        self.builder.switch_to_block(merge_bb);
        merge_val
    }

    fn write_place_val(
        &mut self,
        place: &Place,
        val: LoweredVal,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        if let Place::Local(l) = place {
            self.write_local_val(*l, val);
            return Ok(());
        }
        let boxed = self.box_lowered_val(val);
        self.write_place(place, boxed, unwind)
    }

    fn write_place(
        &mut self,
        place: &Place,
        val: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match place {
            Place::Local(l) => {
                self.write_local_boxed(*l, val);
                Ok(())
            }
            Place::Capture(idx) => {
                let cell_ptr = self.read_cell_ptr(CellId::Capture(*idx))?;
                self.store_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap(), val);
                Ok(())
            }
            Place::Deref(cell) => {
                let cell_ptr = self.read_cell_ptr(*cell)?;
                self.store_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap(), val);
                Ok(())
            }
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                let (_, base_ptr) = self.unpack_val(base_val);
                let field_addr = self.builder.ins().iadd(base_ptr, off);
                self.store_value_atomic(field_addr, 0, val);
                Ok(())
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let (ah, ap) = self.unpack_val(base_val);
                        let idx_i64 = self.read_local_i64(*index);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.array_set.call_target());
                        let _ = self.builder.ins().call(fref, &[m, ah, ap, idx_i64, vh, vp]);
                        self.emit_exception_check(unwind);
                        Ok(())
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let idx_val = self.read_local_boxed(*index);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let _ = self.emit_resumable_op_loop(
                            self.symbols.runtime.map_set.call_target(),
                            &[m, mh, mp, kh, kp, vh, vp],
                            unwind,
                        );
                        Ok(())
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let idx_i64 = self.read_local_i64(*index);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(TUPLE_SLOT_SIZE).unwrap());
                        let elem_off = self.builder.ins().iadd_imm_s(
                            byte_off,
                            i64::try_from(TUPLE_DATA_OFFSET + TUPLE_SLOT_VALUE_OFFSET).unwrap(),
                        );
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        self.store_value_atomic(addr, 0, val);
                        Ok(())
                    }
                }
            }
        }
    }

    fn lower_rvalue_val(
        &mut self,
        rvalue: &Rvalue,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand_val(op, unwind)
            }
            Rvalue::Take(Place::Local(l)) => Ok(self.read_local_val(*l)),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let (h, _) = self.unpack_val(v);
                let tid = self
                    .builder
                    .ins()
                    .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                let is_om = self.builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    tid,
                    i64::from(TruncatedTypeTag::OMITTED.raw()),
                );
                Ok(LoweredVal::Bool(is_om))
            }
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => self.lower_binop(*op, *kind, left, right, unwind),
            Rvalue::UnaryOp { op, operand } => self.lower_unary(*op, operand, unwind),
            Rvalue::Convert {
                from: OperandKind::Int,
                to: OperandKind::Float,
                operand,
            } => {
                let pay = self.eval_operand_i64(operand, unwind)?;
                let f = self.builder.ins().fcvt_from_sint(types::F64, pay);
                Ok(LoweredVal::Float(f))
            }
            Rvalue::Convert {
                from: OperandKind::Int,
                to: OperandKind::Bigint,
                operand,
            } => {
                let pay = self.eval_operand_i64(operand, unwind)?;
                let m = self.mutator();
                Ok(LoweredVal::Boxed(self.call_rt_out(
                    self.symbols.runtime.bigint_from_i64.call_target(),
                    &[m, pay],
                )))
            }
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let (_, ptr) = self.unpack_val(val);
                let mem = MemFlagsData::trusted();
                let disc32 = self.builder.ins().load(
                    types::I32,
                    mem,
                    ptr,
                    i32::try_from(ENUM_VARIANT_INDEX_OFFSET).unwrap(),
                );
                let disc64 = self.builder.ins().uextend(types::I64, disc32);
                Ok(LoweredVal::Int(disc64))
            }
            Rvalue::TypeTag(place) => {
                let val = self.read_place(place, unwind)?;
                let t = self.emit_type_tag_i64(val);
                Ok(LoweredVal::Int(t))
            }
            Rvalue::IsTypeTag {
                operand,
                tag: target_tag,
            } => {
                let val = self.lower_operand(operand, unwind)?;
                if *target_tag == typetag::PANIC {
                    let is_panic = self.emit_is_panic_bool(val);
                    Ok(LoweredVal::Bool(is_panic))
                } else {
                    let actual = self.emit_type_tag_i64(val);
                    let eq = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, actual, *target_tag);
                    Ok(LoweredVal::Bool(eq))
                }
            }
            Rvalue::IsType { operand, test } => {
                let val = self.lower_operand(operand, unwind)?;
                let res_b = self.emit_type_test_bool(val, test)?;
                Ok(LoweredVal::Bool(res_b))
            }
            Rvalue::Len(place) => {
                let val = self.read_place(place, unwind)?;
                let len_i64 = self.emit_len_i64(val);
                Ok(LoweredVal::Int(len_i64))
            }
            _ => self.lower_rvalue(rvalue, unwind).map(LoweredVal::Boxed),
        }
    }

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand(op, unwind)
            }
            Rvalue::TraceHookSettings { .. } => Ok(self.null_val()),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let (h, _) = self.unpack_val(v);
                let tid = self
                    .builder
                    .ins()
                    .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                let is_om = self.builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    tid,
                    i64::from(TruncatedTypeTag::OMITTED.raw()),
                );
                Ok(self.bool_val(is_om))
            }
            Rvalue::Take(place) => self.read_place(place, unwind),
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => {
                let lv = self.lower_binop(*op, *kind, left, right, unwind)?;
                Ok(self.box_lowered_val(lv))
            }
            Rvalue::UnaryOp { op, operand } => {
                let lv = self.lower_unary(*op, operand, unwind)?;
                Ok(self.box_lowered_val(lv))
            }
            Rvalue::Convert { from, to, operand } => {
                let v = self.lower_operand(operand, unwind)?;
                match (from, to) {
                    (OperandKind::Int, OperandKind::Float) => {
                        let (_, pay) = self.unpack_val(v);
                        let f = self.builder.ins().fcvt_from_sint(types::F64, pay);
                        Ok(self.float_val(f))
                    }
                    (OperandKind::Int, OperandKind::Bigint) => {
                        let (_, pay) = self.unpack_val(v);
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.bigint_from_i64.call_target(),
                            &[m, pay],
                        ))
                    }
                    _ => Err(self.unsupported(
                        "Rvalue::Convert",
                        format!("unsupported conversion {from} -> {to}"),
                    )),
                }
            }
            Rvalue::ConcatStrings(operands) => {
                if operands.is_empty() {
                    let empty = self.builder.ins().iconst(types::I64, 0);
                    let m = self.mutator();
                    return Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_string.call_target(),
                        &[m, empty, empty],
                    ));
                }
                let mut vals = Vec::with_capacity(operands.len());
                for op in operands {
                    vals.push(self.lower_operand(op, unwind)?);
                }
                let mut acc = vals[0];
                for &rhs in &vals[1..] {
                    let (ah, ap) = self.unpack_val(acc);
                    let (bh, bp) = self.unpack_val(rhs);
                    let m = self.mutator();
                    acc = self.call_rt_out(
                        self.symbols.runtime.string_concat.call_target(),
                        &[m, ah, ap, bh, bp],
                    );
                }
                Ok(acc)
            }
            Rvalue::Array(elem_ty, elems) => {
                let elem_ty_val = self.eval_ty_template_val(elem_ty, "Rvalue::Array")?;
                let mut eval_elems = Vec::with_capacity(elems.len());
                for op in elems {
                    eval_elems.push(self.lower_operand(op, unwind)?);
                }
                // Unpack `elem_ty_val` ONLY after lowering all element operands so
                // Cranelift stack maps keep it rooted across any element GC safepoint.
                let (_, elem_ty_ptr) = self.unpack_val(elem_ty_val);
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let m = self.mutator();
                let arr = self.call_rt_out(
                    self.symbols.runtime.alloc_array.call_target(),
                    &[m, cap, elem_ty_ptr],
                );
                for elem in eval_elems {
                    let (ah, ap) = self.unpack_val(arr);
                    let (eh, ep) = self.unpack_val(elem);
                    let m = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.array_push.call_target());
                    let _ = self.builder.ins().call(fref, &[m, ah, ap, eh, ep]);
                }
                Ok(arr)
            }
            Rvalue::Map(key_ty, val_ty, entries) => {
                let k_val = self.eval_ty_template_val(key_ty, "Rvalue::Map")?;
                let v_val = self.eval_ty_template_val(val_ty, "Rvalue::Map")?;
                let mut eval_entries = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let kv = self.lower_operand(k, unwind)?;
                    let vv = self.lower_operand(v, unwind)?;
                    eval_entries.push((kv, vv));
                }
                // Unpack `k_val` and `v_val` ONLY after lowering all entry operands so
                // Cranelift stack maps keep both rooted across any entry GC safepoint.
                let (_, k_ptr) = self.unpack_val(k_val);
                let (_, v_ptr) = self.unpack_val(v_val);
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_entries.len()).unwrap());
                let m = self.mutator();
                let map = self.call_rt_out(
                    self.symbols.runtime.alloc_map.call_target(),
                    &[m, cap, k_ptr, v_ptr],
                );
                for (kv, vv) in eval_entries {
                    let (mh, mp) = self.unpack_val(map);
                    let (kh, kp) = self.unpack_val(kv);
                    let (vh, vp) = self.unpack_val(vv);
                    let m = self.mutator();
                    let _ = self.emit_resumable_op_loop(
                        self.symbols.runtime.map_set.call_target(),
                        &[m, mh, mp, kh, kp, vh, vp],
                        unwind,
                    );
                }
                Ok(map)
            }
            Rvalue::Aggregate { kind, fields } => self.lower_aggregate(kind, fields, unwind),
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let (_, ptr) = self.unpack_val(val);
                let mem = MemFlagsData::trusted();
                let disc32 = self.builder.ins().load(
                    types::I32,
                    mem,
                    ptr,
                    i32::try_from(ENUM_VARIANT_INDEX_OFFSET).unwrap(),
                );
                let disc64 = self.builder.ins().uextend(types::I64, disc32);
                Ok(self.int_val(disc64))
            }
            Rvalue::TypeTag(place) => {
                let val = self.read_place(place, unwind)?;
                let t = self.emit_type_tag_i64(val);
                Ok(self.int_val(t))
            }
            Rvalue::IsTypeTag {
                operand,
                tag: target_tag,
            } => {
                let val = self.lower_operand(operand, unwind)?;
                if *target_tag == typetag::PANIC {
                    let is_panic = self.emit_is_panic_bool(val);
                    Ok(self.bool_val(is_panic))
                } else {
                    let actual = self.emit_type_tag_i64(val);
                    let eq = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, actual, *target_tag);
                    Ok(self.bool_val(eq))
                }
            }
            Rvalue::IsType { operand, test } => {
                let val = self.lower_operand(operand, unwind)?;
                let res_b = self.emit_type_test_bool(val, test)?;
                Ok(self.bool_val(res_b))
            }
            Rvalue::Len(place) => {
                let val = self.read_place(place, unwind)?;
                let len_i64 = self.emit_len_i64(val);
                Ok(self.int_val(len_i64))
            }
            Rvalue::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                let (root_fid, mut child_path) = match &self.spec.key {
                    CompiledFuncKey::TopLevel(fid) => (*fid, Vec::new()),
                    CompiledFuncKey::Lambda { root, path } => (*root, path.clone()),
                };
                child_path.push(*lambda_idx);
                let lambda_compiled_func_id = self
                    .reach
                    .lambda_func_id(root_fid, &child_path)
                    .ok_or_else(|| {
                        self.unsupported(
                            "Rvalue::MakeClosure",
                            format!("lambda {child_path:?} not found in reachable set"),
                        )
                    })?;
                let lam_type_arity =
                    self.reach.funcs[lambda_compiled_func_id.0 as usize].type_arity;
                let tramp_cl_id = self.symbols.trampolines[&lambda_compiled_func_id];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);

                let mut eval_caps = Vec::with_capacity(captures.len());
                for c in captures {
                    eval_caps.push(self.lower_operand(c, unwind)?);
                }

                let mut eval_type_args = Vec::with_capacity(lam_type_arity);
                if lam_type_arity > 0 {
                    if !type_arg_templates.is_empty() {
                        if type_arg_templates.len() != lam_type_arity {
                            return Err(self.unsupported(
                                "Rvalue::MakeClosure",
                                format!(
                                    "closure expects {lam_type_arity} type argument(s), got {}",
                                    type_arg_templates.len()
                                ),
                            ));
                        }
                        for tmpl in type_arg_templates {
                            eval_type_args
                                .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeClosure")?);
                        }
                    } else if self.type_arg_vars.len() >= lam_type_arity {
                        for &var in &self.type_arg_vars[..lam_type_arity] {
                            eval_type_args.push(self.builder.use_var(var));
                        }
                    } else {
                        return Err(self.unsupported(
                            "Rvalue::MakeClosure",
                            format!(
                                "closure expects {lam_type_arity} type argument(s), but enclosing frame only has {}",
                                self.type_arg_vars.len()
                            ),
                        ));
                    }
                }

                let type_arg_count = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_type_args.len()).unwrap());
                let type_args_ptr = if eval_type_args.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(eval_type_args.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, tv) in eval_type_args.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), *tv);
                    }
                    base
                };

                let cap_count = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_caps.len()).unwrap());
                let caps_ptr = if eval_caps.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(eval_caps.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, cv) in eval_caps.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), *cv);
                    }
                    base
                };

                let raw_fn_ptr = self
                    .load_lambda_func_ptr(lambda_compiled_func_id)
                    .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0));
                let layout_id = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_closure.call_target(),
                    &[
                        m,
                        fn_ptr,
                        raw_fn_ptr,
                        layout_id,
                        type_args_ptr,
                        type_arg_count,
                        caps_ptr,
                        cap_count,
                    ],
                ))
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                let compiled_func_id = self.reach.compiled_func_id(*func).ok_or_else(|| {
                    self.unsupported(
                        "Rvalue::MakeBoundMethod",
                        format!(
                            "target method FuncId({}) is not a compiled bytecode function",
                            func.raw()
                        ),
                    )
                })?;
                let target_spec = &self.reach.funcs[compiled_func_id.0 as usize];
                let raw_fn_ptr = self.load_raw_func_ptr(*func).ok_or_else(|| {
                    self.unsupported(
                        "Rvalue::MakeBoundMethod",
                        format!("function FuncId({}) has no RawFunctionObject", func.raw()),
                    )
                })?;
                let recv = self.lower_operand(receiver, unwind)?;

                match frame {
                    baml_bcu::mir::BoundFrame::Explicit(ts) if !ts.is_empty() => {
                        let mut eval_tas = Vec::with_capacity(ts.len());
                        for tmpl in ts {
                            eval_tas
                                .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeBoundMethod")?);
                        }
                        // Unpack `recv` and spill `eval_tas` ONLY after all allocating
                        // `eval_ty_template_val` calls so Cranelift stack maps keep every
                        // `I128` `Value` rooted across GC safepoints.
                        let (rh, rp) = self.unpack_val(recv);
                        let slot = self.alloc_value_array_slot(eval_tas.len());
                        let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                        for (i, &tv) in eval_tas.iter().enumerate() {
                            self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                        }
                        let nta = self
                            .builder
                            .ins()
                            .iconst(types::I64, i64::try_from(eval_tas.len()).unwrap());
                        let use_recv = self.builder.ins().iconst(types::I8, 0);
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method_typed.call_target(),
                            &[m, raw_fn_ptr, rh, rp, base, nta, use_recv],
                        ))
                    }
                    baml_bcu::mir::BoundFrame::Receiver if target_spec.type_arity > 0 => {
                        let (rh, rp) = self.unpack_val(recv);
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        let use_recv = self.builder.ins().iconst(types::I8, 1);
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method_typed.call_target(),
                            &[m, raw_fn_ptr, rh, rp, zero, zero, use_recv],
                        ))
                    }
                    _ => {
                        let (rh, rp) = self.unpack_val(recv);
                        let tramp_cl_id = self.symbols.trampolines[&compiled_func_id];
                        let tramp_fref = self.func_ref(tramp_cl_id);
                        let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);
                        let layout_id = self.builder.ins().iconst(types::I64, 0);
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method.call_target(),
                            &[m, fn_ptr, raw_fn_ptr, layout_id, rh, rp],
                        ))
                    }
                }
            }
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let iface_ptr = self.load_interface_ptr(iface.name);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                let m = self.mutator();
                let res = self.call_rt_out(
                    self.symbols.runtime.virtual_field_get.call_target(),
                    &[m, rh, rp, iface_ptr, fidx],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }
            Rvalue::LoadType { template: tmpl, .. } => {
                self.eval_ty_template_val(tmpl, "Rvalue::LoadType")
            }
            Rvalue::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                let Some(ptr) = self.load_raw_func_ptr(*func) else {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", func.raw()),
                    ));
                };
                if type_arg_templates.is_empty() {
                    Ok(self.ptr_val(TAG_OBJ_FUNCTION.raw(), ptr))
                } else {
                    let mut eval_tas = Vec::with_capacity(type_arg_templates.len());
                    for tmpl in type_arg_templates {
                        eval_tas
                            .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeGenericFunction")?);
                    }
                    let ta_slot = self.alloc_value_array_slot(eval_tas.len());
                    let ta_base = self.builder.ins().stack_addr(types::I64, ta_slot, 0);
                    for (i, &tv) in eval_tas.iter().enumerate() {
                        self.store_value_at(ta_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    let nta = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_tas.len()).unwrap());
                    let m = self.mutator();
                    Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_realized_func.call_target(),
                        &[m, ptr, ta_base, nta],
                    ))
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                let val = self.lower_operand(value, unwind)?;
                if type_arg_templates.is_empty() {
                    Ok(val)
                } else {
                    let mut eval_tas = Vec::with_capacity(type_arg_templates.len());
                    for tmpl in type_arg_templates {
                        eval_tas.push(
                            self.eval_ty_template_val(
                                tmpl,
                                "Rvalue::MakeGenericFunctionFromValue",
                            )?,
                        );
                    }
                    let slot = self.alloc_value_array_slot(eval_tas.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &tv) in eval_tas.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    let nta = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_tas.len()).unwrap());
                    let (vh, vp) = self.unpack_val(val);
                    let m = self.mutator();
                    let res = self.call_rt_out(
                        self.symbols.runtime.specialize_callable.call_target(),
                        &[m, vh, vp, base, nta],
                    );
                    self.emit_exception_check(unwind);
                    Ok(res)
                }
            }
            Rvalue::Uint8Array(bytes) => {
                let len = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(bytes.len()).unwrap());
                let data_ptr = if bytes.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let idx = self.reach.raw_bytes_index(bytes);
                    self.data_addr(self.symbols.raw_bytes_data[idx])
                };
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.bytes_from_raw.call_target(),
                    &[m, data_ptr, len],
                ))
            }
            Rvalue::SatisfiesBound { ty, bound } => {
                let ty_val = self.lower_operand(ty, unwind)?;
                let bound_tmpl = TyTemplate::Interface(
                    bound.name,
                    bound.generics.clone(),
                    bound.associated_types.clone(),
                );
                let bound_val = self.eval_ty_template_val(&bound_tmpl, "Rvalue::SatisfiesBound")?;
                // Unpack AFTER `eval_ty_template_val` so `ty_val` stays GC-rooted across GC.
                let (th, tp) = self.unpack_val(ty_val);
                let (bh, bp) = self.unpack_val(bound_val);
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.satisfies_bound.call_target());
                let call = self.builder.ins().call(fref, &[m, th, tp, bh, bp]);
                let res_b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res_b))
            }
            Rvalue::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let iface_ptr = self.load_interface_ptr(iface.name);
                let method_idx = self.resolve_interface_method_index(iface.name, method)?;
                let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));

                let mut eval_iface_args = Vec::with_capacity(iface.generics.len());
                for tmpl in &iface.generics {
                    eval_iface_args
                        .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeVirtualBoundMethod")?);
                }
                let mut eval_tas = Vec::with_capacity(type_args.len());
                for tmpl in type_args {
                    eval_tas
                        .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeVirtualBoundMethod")?);
                }

                // Unpack `recv` and spill both arrays ONLY after all allocating
                // `eval_ty_template_val` calls so every `I128` `Value` stays GC-rooted.
                let (rh, rp) = self.unpack_val(recv);
                let (iface_buf_ptr, n_iface_val) = if eval_iface_args.is_empty() {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    (zero, zero)
                } else {
                    let slot = self.alloc_value_array_slot(eval_iface_args.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &iv) in eval_iface_args.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), iv);
                    }
                    let n = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_iface_args.len()).unwrap());
                    (base, n)
                };
                let (ta_buf_ptr, n_ta_val) = if eval_tas.is_empty() {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    (zero, zero)
                } else {
                    let slot = self.alloc_value_array_slot(eval_tas.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &tv) in eval_tas.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    let n = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_tas.len()).unwrap());
                    (base, n)
                };

                let m = self.mutator();
                let val = self.call_rt_out(
                    self.symbols.runtime.make_virtual_bound_method.call_target(),
                    &[
                        m,
                        rh,
                        rp,
                        iface_ptr,
                        iface_buf_ptr,
                        n_iface_val,
                        midx_val,
                        ta_buf_ptr,
                        n_ta_val,
                    ],
                );
                self.emit_exception_check(unwind);
                Ok(val)
            }
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                let self_ty_val =
                    self.eval_ty_template_val(self_ty, "Rvalue::MakeVirtualFunction")?;
                let iface_ptr = self.load_interface_ptr(iface.name);
                let method_idx = self.resolve_interface_method_index(iface.name, method)?;
                let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));

                let mut eval_iface_args = Vec::with_capacity(iface.generics.len());
                for tmpl in &iface.generics {
                    eval_iface_args
                        .push(self.eval_ty_template_val(tmpl, "Rvalue::MakeVirtualFunction")?);
                }
                let mut eval_tas = Vec::with_capacity(type_args.len());
                for op in type_args {
                    eval_tas.push(self.lower_operand(op, unwind)?);
                }

                // Unpack `self_ty_val` and spill both arrays ONLY after all allocating
                // calls so every `I128` `Value` stays GC-rooted across GC safepoints.
                let (sh, sp) = self.unpack_val(self_ty_val);
                let (iface_buf_ptr, n_iface_val) = if eval_iface_args.is_empty() {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    (zero, zero)
                } else {
                    let slot = self.alloc_value_array_slot(eval_iface_args.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &iv) in eval_iface_args.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), iv);
                    }
                    let n = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_iface_args.len()).unwrap());
                    (base, n)
                };
                let (ta_buf_ptr, n_ta_val) = if eval_tas.is_empty() {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    (zero, zero)
                } else {
                    let slot = self.alloc_value_array_slot(eval_tas.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, &tv) in eval_tas.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    let n = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(eval_tas.len()).unwrap());
                    (base, n)
                };

                let m = self.mutator();
                let val = self.call_rt_out(
                    self.symbols.runtime.make_virtual_func.call_target(),
                    &[
                        m,
                        sh,
                        sp,
                        iface_ptr,
                        iface_buf_ptr,
                        n_iface_val,
                        midx_val,
                        ta_buf_ptr,
                        n_ta_val,
                    ],
                );
                self.emit_exception_check(unwind);
                Ok(val)
            }
            Rvalue::CurrentPackage => {
                let root_fid = match &self.spec.key {
                    CompiledFuncKey::TopLevel(fid) => *fid,
                    CompiledFuncKey::Lambda { root, .. } => *root,
                };
                let (pkg_idx, _) = self.program.func(root_fid);
                let idx_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(pkg_idx.raw()));
                let m = self.mutator();
                let val = self.call_rt_out(
                    self.symbols.runtime.current_package.call_target(),
                    &[m, idx_val],
                );
                self.emit_exception_check(unwind);
                Ok(val)
            }
            Rvalue::Heap { op, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.lower_operand(a, unwind)?);
                }
                self.lower_inline_heap_op(*op, &eval_args)
            }
        }
    }

    fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match kind {
            AggregateKind::Class {
                class,
                type_arg_templates,
                finalizable,
            } => {
                let mut eval_type_args = Vec::with_capacity(type_arg_templates.len());
                for tmpl in type_arg_templates {
                    eval_type_args.push(self.eval_ty_template_val(tmpl, "AggregateKind::Class")?);
                }

                let mut eval_fields = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_fields.push(self.lower_operand(f, unwind)?);
                }

                let (generic_count, field_count, has_cleanup, is_panic) =
                    match &self.program.type_def(*class).1.decl {
                        LocalTypeDecl::Class(cls) => (
                            cls.generic_param_count as usize,
                            cls.fields.len(),
                            cls.cleanup.is_some(),
                            cls.is_panic,
                        ),
                        _ => (0, eval_fields.len(), false, false),
                    };

                if eval_fields.len() > field_count {
                    return Err(self.unsupported(
                        "AggregateKind::Class",
                        format!(
                            "field count mismatch: got {} field values for class with {field_count} declared fields",
                            eval_fields.len()
                        ),
                    ));
                }

                let slot_count = generic_count + field_count;
                let alloc_size = instance_alloc_size(slot_count);
                let class_ptr = self.load_class_ptr(*class);

                // Finalizable instances (or classes with cleanup hooks), oversized
                // instances (`alloc_size > LARGE_OBJECT_THRESHOLD`, which allocate in LOS),
                // and `RuntimeProfile::Checked` go through `baml_rt_alloc_instance`
                // and MUST initialize every slot through the card-table write
                // barrier (`store_value_atomic`). Only the inline TLAB nursery
                // bump-allocation path produces a `FreshNurseryPtr` witness
                // permitted to use unbarriered `store_fresh_nursery_slot` (`NB-06`).
                #[allow(clippy::items_after_statements)]
                enum InstAlloc {
                    FreshNursery {
                        val: ir::Value,
                        ptr: FreshNurseryPtr,
                    },
                    RuntimeAllocated {
                        val: ir::Value,
                    },
                }

                let alloc = if *finalizable
                    || has_cleanup
                    || alloc_size > LARGE_OBJECT_THRESHOLD
                    || self.profile == RuntimeProfile::Checked
                {
                    let m = self.mutator();
                    let val = self.call_rt_out(
                        self.symbols.runtime.alloc_instance.call_target(),
                        &[m, class_ptr],
                    );
                    InstAlloc::RuntimeAllocated { val }
                } else {
                    // Inline bump-allocation fast path -> `baml_anchor_alloc` slow path.
                    // Compute `rem = limit_ptr - cur_ptr` and check `rem >= alloc_size`
                    // (unsigned) to prevent pointer-addition overflow wrap-around.
                    let mem = MemFlagsData::trusted();
                    let m = self.mutator();
                    let cur_ptr = self.builder.ins().load(
                        types::I64,
                        mem,
                        m,
                        i32::try_from(OS_WORKER_ALLOCATION_CURSOR_OFFSET).unwrap(),
                    );
                    let limit_ptr = self.builder.ins().load(
                        types::I64,
                        mem,
                        m,
                        i32::try_from(OS_WORKER_ALLOCATION_LIMIT_OFFSET).unwrap(),
                    );
                    let alloc_sz_val = self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(alloc_size).unwrap());
                    let rem = self.builder.ins().isub(limit_ptr, cur_ptr);
                    let fits = self.builder.ins().icmp(
                        IntCC::UnsignedGreaterThanOrEqual,
                        rem,
                        alloc_sz_val,
                    );

                    let fast_bb = self.builder.create_block();
                    let slow_bb = self.builder.create_block();
                    let done_bb = self.builder.create_block();
                    self.builder.set_cold_block(slow_bb);
                    self.builder.append_block_param(done_bb, types::I64);

                    self.builder.ins().brif(fits, fast_bb, &[], slow_bb, &[]);

                    self.builder.switch_to_block(fast_bb);
                    let next_ptr = self.builder.ins().iadd(cur_ptr, alloc_sz_val);
                    self.builder.ins().store(
                        mem,
                        next_ptr,
                        m,
                        i32::try_from(OS_WORKER_ALLOCATION_CURSOR_OFFSET).unwrap(),
                    );
                    self.builder.ins().jump(done_bb, &[cur_ptr.into()]);

                    self.builder.switch_to_block(slow_bb);
                    let m_slow = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.alloc.call_target());
                    let call = self.builder.ins().call(fref, &[m_slow, alloc_sz_val]);
                    let slow_ptr = self.builder.inst_results(call)[0];
                    self.builder.ins().jump(done_bb, &[slow_ptr.into()]);

                    self.builder.switch_to_block(done_bb);
                    let raw_ptr = self.builder.block_params(done_bb)[0];

                    // Initialize 32-byte `InstanceObject` prefix:
                    // +0..+2: ObjectHeader(Instance, empty)
                    // +2..+4: type_args (u16)
                    // +4..+6: fields (u16)
                    // +6..+8: 0 (pad)
                    // +8..+16: type_tag (u64)
                    // +16..+24: class (ThinPtr<ClassObject>)
                    // +24..+32: identity_id (AtomicU32 = 0) + pad
                    let type_args_u16 =
                        u16::try_from(generic_count).expect("generic_count fits u16");
                    let fields_u16 = u16::try_from(field_count).expect("field_count fits u16");
                    let word0 = u64::from(ObjectLayout::Instance as u8)
                        | (u64::from(type_args_u16) << 16)
                        | (u64::from(fields_u16) << 32);
                    #[allow(clippy::cast_possible_wrap)]
                    let word0_val = self.builder.ins().iconst(types::I64, word0 as i64);
                    self.builder.ins().store(mem, word0_val, raw_ptr, 0);
                    #[allow(clippy::cast_possible_wrap)]
                    let type_tag_val = self
                        .builder
                        .ins()
                        .iconst(types::I64, nominal_type_tag(*class) as i64);
                    self.builder.ins().store(
                        mem,
                        type_tag_val,
                        raw_ptr,
                        i32::try_from(INSTANCE_TYPE_TAG_OFFSET).unwrap(),
                    );
                    self.builder.ins().store(
                        mem,
                        class_ptr,
                        raw_ptr,
                        i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
                    );
                    let zero_id = self.builder.ins().iconst(types::I64, 0);
                    self.builder.ins().store(
                        mem,
                        zero_id,
                        raw_ptr,
                        i32::try_from(INSTANCE_IDENTITY_ID_OFFSET).unwrap(),
                    );

                    #[allow(clippy::cast_possible_wrap)]
                    let val_hdr = instance_value_header(*class, is_panic) as i64;
                    let h = self.builder.ins().iconst(types::I64, val_hdr);
                    let val = self.pack_val(h, raw_ptr);
                    InstAlloc::FreshNursery {
                        val,
                        ptr: FreshNurseryPtr(raw_ptr),
                    }
                };

                // Write `[generics ++ fields]` into ALL `slot_count` instance slots
                // (explicitly zero-initializing any unwritten trailing slots to `Value::NULL`
                // so Cheney GC never reads uninitialized memory).
                let null = self.null_val();
                let (inst_val, nursery_ptr) = match alloc {
                    InstAlloc::FreshNursery { val, ptr } => (val, Some(ptr)),
                    InstAlloc::RuntimeAllocated { val } => (val, None),
                };
                let rt_ptr = nursery_ptr.is_none().then(|| self.unpack_val(inst_val).1);
                let slots = (0..generic_count)
                    .map(|gi| eval_type_args.get(gi).copied().unwrap_or(null))
                    .chain((0..field_count).map(|fi| eval_fields.get(fi).copied().unwrap_or(null)));
                for (slot_idx, slot_val) in slots.enumerate() {
                    let off = i32::try_from(INSTANCE_SLOTS_OFFSET + slot_idx * VALUE_SIZE).unwrap();
                    if let Some(ptr) = nursery_ptr {
                        self.store_fresh_nursery_slot(ptr, off, slot_val);
                    } else {
                        self.store_value_atomic(rt_ptr.unwrap(), off, slot_val);
                    }
                }

                Ok(inst_val)
            }
            AggregateKind::Tuple { element_templates } => {
                let mut eval_elems = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_elems.push(self.lower_operand(f, unwind)?);
                }
                let mut eval_tys = Vec::with_capacity(fields.len());
                for i in 0..fields.len() {
                    let tv = if let Some(tmpl) = element_templates.get(i) {
                        self.eval_ty_template_val(tmpl, "AggregateKind::Tuple")?
                    } else {
                        self.eval_ty_template_val(&TyTemplate::Unknown, "AggregateKind::Tuple")?
                    };
                    eval_tys.push(tv);
                }
                let len_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let (elems_ptr, tys_ptr) = if eval_elems.is_empty() {
                    (
                        self.builder.ins().iconst(types::I64, 0),
                        self.builder.ins().iconst(types::I64, 0),
                    )
                } else {
                    let elem_slot = self.alloc_value_array_slot(eval_elems.len());
                    let elem_base = self.builder.ins().stack_addr(types::I64, elem_slot, 0);
                    for (i, ev) in eval_elems.iter().enumerate() {
                        self.store_value_at(elem_base, i32::try_from(i * VALUE_SIZE).unwrap(), *ev);
                    }
                    let ty_slot = self.alloc_value_array_slot(eval_tys.len());
                    let ty_base = self.builder.ins().stack_addr(types::I64, ty_slot, 0);
                    for (i, tv) in eval_tys.iter().enumerate() {
                        self.store_value_at(ty_base, i32::try_from(i * VALUE_SIZE).unwrap(), *tv);
                    }
                    (elem_base, ty_base)
                };
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_tuple.call_target(),
                    &[m, elems_ptr, tys_ptr, len_val],
                ))
            }
            AggregateKind::Array => {
                let mut eval_elems = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_elems.push(self.lower_operand(f, unwind)?);
                }
                let cap = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let elem_ty_ptr = self.load_type_ptr(&TypeKey::Unknown);
                let m = self.mutator();
                let arr = self.call_rt_out(
                    self.symbols.runtime.alloc_array.call_target(),
                    &[m, cap, elem_ty_ptr],
                );
                for ev in eval_elems {
                    let (ah, ap) = self.unpack_val(arr);
                    let (eh, ep) = self.unpack_val(ev);
                    let m = self.mutator();
                    let fref = self.func_ref(self.symbols.runtime.array_push.call_target());
                    let _ = self.builder.ins().call(fref, &[m, ah, ap, eh, ep]);
                }
                Ok(arr)
            }
        }
    }

    fn lower_binop(
        &mut self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match kind {
            OperandKind::Int => {
                let l = self.eval_operand_i64(left, unwind)?;
                if matches!(op, BinOp::Shl | BinOp::Shr)
                    && let Operand::Constant(Constant::Int(k)) = right
                    && (0..64).contains(k)
                {
                    let res = if op == BinOp::Shl {
                        self.builder.ins().ishl_imm_s(l, *k)
                    } else {
                        self.builder.ins().sshr_imm_s(l, *k)
                    };
                    return Ok(LoweredVal::Int(res));
                }
                let r = self.eval_operand_i64(right, unwind)?;
                match op {
                    BinOp::Add => Ok(LoweredVal::Int(self.builder.ins().iadd(l, r))),
                    BinOp::Sub => Ok(LoweredVal::Int(self.builder.ins().isub(l, r))),
                    BinOp::Mul => Ok(LoweredVal::Int(self.builder.ins().imul(l, r))),
                    BinOp::BitAnd => Ok(LoweredVal::Int(self.builder.ins().band(l, r))),
                    BinOp::BitOr => Ok(LoweredVal::Int(self.builder.ins().bor(l, r))),
                    BinOp::BitXor => Ok(LoweredVal::Int(self.builder.ins().bxor(l, r))),
                    BinOp::Shl | BinOp::Shr => {
                        // Match `baml_type::int::{shl, shr}`:
                        // - Negative shift count raises a runtime panic.
                        // - `shl(_, >= 64) == 0`.
                        // - `shr(x, >= 64) == if x < 0 { -1 } else { 0 }` (i.e. `x >> 63`).
                        let is_neg = self.builder.ins().icmp_imm_s(IntCC::SignedLessThan, r, 0);
                        let neg_bb = self.builder.create_block();
                        let non_neg_bb = self.builder.create_block();
                        self.builder.set_cold_block(neg_bb);
                        self.builder
                            .ins()
                            .brif(is_neg, neg_bb, &[], non_neg_bb, &[]);

                        self.builder.switch_to_block(neg_bb);
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        self.emit_trap(RtTrap::NegativeBitShift, r, zero, unwind);

                        self.builder.switch_to_block(non_neg_bb);
                        let in_range =
                            self.builder
                                .ins()
                                .icmp_imm_u(IntCC::UnsignedLessThan, r, 64);
                        let shift_bb = self.builder.create_block();
                        let sat_bb = self.builder.create_block();
                        let merge_bb = self.builder.create_block();
                        self.builder.append_block_param(merge_bb, types::I64);
                        self.builder
                            .ins()
                            .brif(in_range, shift_bb, &[], sat_bb, &[]);

                        self.builder.switch_to_block(shift_bb);
                        let shifted = if op == BinOp::Shl {
                            self.builder.ins().ishl(l, r)
                        } else {
                            self.builder.ins().sshr(l, r)
                        };
                        self.builder.ins().jump(merge_bb, &[shifted.into()]);

                        self.builder.switch_to_block(sat_bb);
                        let sat = if op == BinOp::Shl {
                            self.builder.ins().iconst(types::I64, 0)
                        } else {
                            self.builder.ins().sshr_imm_s(l, 63)
                        };
                        self.builder.ins().jump(merge_bb, &[sat.into()]);

                        self.builder.switch_to_block(merge_bb);
                        let res = self.builder.block_params(merge_bb)[0];
                        Ok(LoweredVal::Int(res))
                    }
                    BinOp::Div | BinOp::Mod => {
                        let is_zero = self.builder.ins().icmp_imm_s(IntCC::Equal, r, 0);
                        let zero_bb = self.builder.create_block();
                        let nonzero_bb = self.builder.create_block();
                        self.builder.set_cold_block(zero_bb);
                        self.builder
                            .ins()
                            .brif(is_zero, zero_bb, &[], nonzero_bb, &[]);

                        self.builder.switch_to_block(zero_bb);
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        self.emit_trap(RtTrap::DivisionByZero, l, zero, unwind);

                        self.builder.switch_to_block(nonzero_bb);
                        // Guard against `i64::MIN / -1` trapping on x86_64.
                        let is_min = self.builder.ins().icmp_imm_s(IntCC::Equal, l, i64::MIN);
                        let is_neg1 = self.builder.ins().icmp_imm_s(IntCC::Equal, r, -1);
                        let is_ovf = self.builder.ins().band(is_min, is_neg1);
                        let ovf_bb = self.builder.create_block();
                        let normal_bb = self.builder.create_block();
                        let merge_bb = self.builder.create_block();
                        self.builder.set_cold_block(ovf_bb);
                        self.builder.append_block_param(merge_bb, types::I64);
                        self.builder.ins().brif(is_ovf, ovf_bb, &[], normal_bb, &[]);

                        self.builder.switch_to_block(ovf_bb);
                        let ovf_res = if op == BinOp::Div {
                            self.builder.ins().iconst(types::I64, i64::MIN)
                        } else {
                            self.builder.ins().iconst(types::I64, 0)
                        };
                        self.builder.ins().jump(merge_bb, &[ovf_res.into()]);

                        self.builder.switch_to_block(normal_bb);
                        let norm_res = if op == BinOp::Div {
                            self.builder.ins().sdiv(l, r)
                        } else {
                            self.builder.ins().srem(l, r)
                        };
                        self.builder.ins().jump(merge_bb, &[norm_res.into()]);

                        self.builder.switch_to_block(merge_bb);
                        let res = self.builder.block_params(merge_bb)[0];
                        Ok(LoweredVal::Int(res))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cc = match op {
                            BinOp::Eq => IntCC::Equal,
                            BinOp::Ne => IntCC::NotEqual,
                            BinOp::Lt => IntCC::SignedLessThan,
                            BinOp::Le => IntCC::SignedLessThanOrEqual,
                            BinOp::Gt => IntCC::SignedGreaterThan,
                            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().icmp(cc, l, r);
                        Ok(LoweredVal::Bool(cmp))
                    }
                }
            }
            OperandKind::Float => {
                let l = self.eval_operand_f64(left, unwind)?;
                let r = self.eval_operand_f64(right, unwind)?;
                match op {
                    BinOp::Add => Ok(LoweredVal::Float(self.builder.ins().fadd(l, r))),
                    BinOp::Sub => Ok(LoweredVal::Float(self.builder.ins().fsub(l, r))),
                    BinOp::Mul => Ok(LoweredVal::Float(self.builder.ins().fmul(l, r))),
                    BinOp::Div => Ok(LoweredVal::Float(self.builder.ins().fdiv(l, r))),
                    BinOp::Mod => {
                        let fref = self.func_ref(self.symbols.runtime.fmod.call_target());
                        let call = self.builder.ins().call(fref, &[l, r]);
                        let rem = self.builder.inst_results(call)[0];
                        Ok(LoweredVal::Float(rem))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        // BAML float comparison is reflexive (`NaN == NaN`) and
                        // total with `NaN` ordered above every number
                        // (`-inf < ... < +inf < NaN`), while `-0.0 == 0.0`.
                        let l_nan = self.builder.ins().fcmp(FloatCC::Unordered, l, l);
                        let r_nan = self.builder.ins().fcmp(FloatCC::Unordered, r, r);
                        let cmp = match op {
                            BinOp::Eq => {
                                let eq = self.builder.ins().fcmp(FloatCC::Equal, l, r);
                                let both_nan = self.builder.ins().band(l_nan, r_nan);
                                self.builder.ins().bor(eq, both_nan)
                            }
                            BinOp::Ne => {
                                let ne = self.builder.ins().fcmp(FloatCC::NotEqual, l, r);
                                let both_nan = self.builder.ins().band(l_nan, r_nan);
                                let one = self.builder.ins().iconst(types::I8, 1);
                                let not_both_nan = self.builder.ins().bxor(both_nan, one);
                                self.builder.ins().band(ne, not_both_nan)
                            }
                            BinOp::Lt => {
                                let lt = self.builder.ins().fcmp(FloatCC::LessThan, l, r);
                                let one = self.builder.ins().iconst(types::I8, 1);
                                let not_l_nan = self.builder.ins().bxor(l_nan, one);
                                let non_nan_lt_nan = self.builder.ins().band(not_l_nan, r_nan);
                                self.builder.ins().bor(lt, non_nan_lt_nan)
                            }
                            BinOp::Le => {
                                let le = self.builder.ins().fcmp(FloatCC::LessThanOrEqual, l, r);
                                self.builder.ins().bor(le, r_nan)
                            }
                            BinOp::Gt => {
                                let gt = self.builder.ins().fcmp(FloatCC::GreaterThan, l, r);
                                let one = self.builder.ins().iconst(types::I8, 1);
                                let not_r_nan = self.builder.ins().bxor(r_nan, one);
                                let nan_gt_non_nan = self.builder.ins().band(l_nan, not_r_nan);
                                self.builder.ins().bor(gt, nan_gt_non_nan)
                            }
                            BinOp::Ge => {
                                let ge = self.builder.ins().fcmp(FloatCC::GreaterThanOrEqual, l, r);
                                self.builder.ins().bor(ge, l_nan)
                            }
                            _ => unreachable!(),
                        };
                        Ok(LoweredVal::Bool(cmp))
                    }
                    _ => Err(self.unsupported("BinaryOp(Float)", format!("{op:?}"))),
                }
            }
            OperandKind::Bool => {
                let lb = self.eval_operand_bool_i8(left, unwind)?;
                let rb = self.eval_operand_bool_i8(right, unwind)?;
                let cmp = match op {
                    BinOp::Eq => self.builder.ins().icmp(IntCC::Equal, lb, rb),
                    BinOp::Ne => self.builder.ins().icmp(IntCC::NotEqual, lb, rb),
                    _ => return Err(self.unsupported("BinaryOp(Bool)", format!("{op:?}"))),
                };
                Ok(LoweredVal::Bool(cmp))
            }
            OperandKind::String => {
                let lv = self.lower_operand(left, unwind)?;
                let rv = self.lower_operand(right, unwind)?;
                let (lh, lp) = self.unpack_val(lv);
                let (rh, rp) = self.unpack_val(rv);
                match op {
                    BinOp::Add => {
                        let m = self.mutator();
                        Ok(LoweredVal::Boxed(self.call_rt_out(
                            self.symbols.runtime.string_concat.call_target(),
                            &[m, lh, lp, rh, rp],
                        )))
                    }
                    BinOp::Eq => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        Ok(LoweredVal::Bool(eq))
                    }
                    BinOp::Ne => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        let ne = self.builder.ins().icmp_imm_s(IntCC::Equal, eq, 0);
                        Ok(LoweredVal::Bool(ne))
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let fref = self.func_ref(self.symbols.runtime.string_cmp.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let ord = self.builder.inst_results(call)[0];
                        let cc = match op {
                            BinOp::Lt => IntCC::SignedLessThan,
                            BinOp::Le => IntCC::SignedLessThanOrEqual,
                            BinOp::Gt => IntCC::SignedGreaterThan,
                            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().icmp_imm_s(cc, ord, 0);
                        Ok(LoweredVal::Bool(cmp))
                    }
                    _ => Err(self.unsupported("BinaryOp(String)", format!("{op:?}"))),
                }
            }
            OperandKind::Bigint => {
                let lv = self.lower_operand(left, unwind)?;
                let rv = self.lower_operand(right, unwind)?;
                let (lh, lp) = self.unpack_val(lv);
                let (rh, rp) = self.unpack_val(rv);
                match op {
                    BinOp::Add
                    | BinOp::Sub
                    | BinOp::Mul
                    | BinOp::Div
                    | BinOp::Mod
                    | BinOp::BitAnd
                    | BinOp::BitOr
                    | BinOp::BitXor
                    | BinOp::Shl
                    | BinOp::Shr => {
                        let code: i64 = match op {
                            BinOp::Add => 0,
                            BinOp::Sub => 1,
                            BinOp::Mul => 2,
                            BinOp::Div => 3,
                            BinOp::Mod => 4,
                            BinOp::BitAnd => 5,
                            BinOp::BitOr => 6,
                            BinOp::BitXor => 7,
                            BinOp::Shl => 8,
                            BinOp::Shr => 9,
                            _ => unreachable!(),
                        };
                        let op_i32 = self.builder.ins().iconst(types::I32, code);
                        let m = self.mutator();
                        let res = self.call_rt_out(
                            self.symbols.runtime.bigint_binop.call_target(),
                            &[m, op_i32, lh, lp, rh, rp],
                        );
                        if matches!(op, BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr) {
                            self.emit_exception_check(unwind);
                        }
                        Ok(LoweredVal::Boxed(res))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let fref = self.func_ref(self.symbols.runtime.bigint_cmp.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let ord = self.builder.inst_results(call)[0];
                        let cc = match op {
                            BinOp::Eq => IntCC::Equal,
                            BinOp::Ne => IntCC::NotEqual,
                            BinOp::Lt => IntCC::SignedLessThan,
                            BinOp::Le => IntCC::SignedLessThanOrEqual,
                            BinOp::Gt => IntCC::SignedGreaterThan,
                            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().icmp_imm_s(cc, ord, 0);
                        Ok(LoweredVal::Bool(cmp))
                    }
                }
            }
        }
    }

    fn lower_is_truthy_i8(&mut self, val: ir::Value, operand: &Operand) -> ir::Value {
        let (h, p) = self.unpack_val(val);
        // Static type fast paths for known scalars (1 instruction, zero branching).
        match operand {
            Operand::Constant(Constant::Bool(_)) => {
                return self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
            }
            Operand::Constant(Constant::Int(_)) => {
                return self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
            }
            Operand::Constant(Constant::Float(_)) => {
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p);
                let fzero = self.builder.ins().f64const(0.0);
                return self.builder.ins().fcmp(FloatCC::NotEqual, f, fzero);
            }
            Operand::Constant(Constant::Null | Constant::OmittedArg) => {
                return self.builder.ins().iconst(types::I8, 0);
            }
            Operand::Copy(place) | Operand::Move(place) => match self.static_place_ty(place) {
                Some(RuntimeTy::Bool | RuntimeTy::Int) => {
                    return self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
                }
                Some(RuntimeTy::Float) => {
                    let f = self
                        .builder
                        .ins()
                        .bitcast(types::F64, MemFlagsData::new(), p);
                    let fzero = self.builder.ins().f64const(0.0);
                    return self.builder.ins().fcmp(FloatCC::NotEqual, f, fzero);
                }
                _ => {}
            },
            Operand::Constant(_) => {}
        }

        // General path: inline immediate scalar checks (`null`, `omitted`, `bool`, `int`,
        // `float`) and delegate object layouts (strings, arrays, maps, bytes, bigints,
        // cells, instances, etc.) to leaf non-allocating `baml_rt_is_truthy`.
        let tid = self
            .builder
            .ins()
            .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());

        let falsy_bb = self.builder.create_block();
        let chk_scalar_bb = self.builder.create_block();
        let scalar_bb = self.builder.create_block();
        let chk_float_bb = self.builder.create_block();
        let float_bb = self.builder.create_block();
        let obj_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I8);

        let is_null = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            tid,
            i64::from(TruncatedTypeTag::NULL.raw()),
        );
        let is_omitted = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            tid,
            i64::from(TruncatedTypeTag::OMITTED.raw()),
        );
        let is_falsy_imm = self.builder.ins().bor(is_null, is_omitted);
        self.builder
            .ins()
            .brif(is_falsy_imm, falsy_bb, &[], chk_scalar_bb, &[]);

        self.builder.switch_to_block(falsy_bb);
        let false_b = self.builder.ins().iconst(types::I8, 0);
        self.builder.ins().jump(merge_bb, &[false_b.into()]);

        self.builder.switch_to_block(chk_scalar_bb);
        let is_bool = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            tid,
            i64::from(TruncatedTypeTag::BOOL.raw()),
        );
        let is_int = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            tid,
            i64::from(TruncatedTypeTag::INT.raw()),
        );
        let is_scalar = self.builder.ins().bor(is_bool, is_int);
        self.builder
            .ins()
            .brif(is_scalar, scalar_bb, &[], chk_float_bb, &[]);

        self.builder.switch_to_block(scalar_bb);
        let pay_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
        self.builder.ins().jump(merge_bb, &[pay_nz.into()]);

        self.builder.switch_to_block(chk_float_bb);
        let is_float = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            tid,
            i64::from(TruncatedTypeTag::FLOAT.raw()),
        );
        self.builder
            .ins()
            .brif(is_float, float_bb, &[], obj_bb, &[]);

        self.builder.switch_to_block(float_bb);
        let f = self
            .builder
            .ins()
            .bitcast(types::F64, MemFlagsData::new(), p);
        let fzero = self.builder.ins().f64const(0.0);
        let f_nz = self.builder.ins().fcmp(FloatCC::NotEqual, f, fzero);
        self.builder.ins().jump(merge_bb, &[f_nz.into()]);

        self.builder.switch_to_block(obj_bb);
        let fref = self.func_ref(self.symbols.runtime.is_truthy.call_target());
        let call = self.builder.ins().call(fref, &[h, p]);
        let obj_t = self.builder.inst_results(call)[0];
        self.builder.ins().jump(merge_bb, &[obj_t.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match op {
            UnaryOp::Not => {
                let t = self.eval_operand_bool_i8(operand, unwind)?;
                let inv = self.builder.ins().bxor_imm_u(t, 1);
                Ok(LoweredVal::Bool(inv))
            }
            UnaryOp::Truthy => {
                let t = self.eval_operand_bool_i8(operand, unwind)?;
                Ok(LoweredVal::Bool(t))
            }
            UnaryOp::Neg(OperandKind::Int) => {
                let p = self.eval_operand_i64(operand, unwind)?;
                Ok(LoweredVal::Int(self.builder.ins().ineg(p)))
            }
            UnaryOp::Neg(OperandKind::Float) => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().fneg(f)))
            }
            UnaryOp::Neg(OperandKind::Bigint) => {
                let v = self.lower_operand(operand, unwind)?;
                let (h, p) = self.unpack_val(v);
                let m = self.mutator();
                Ok(LoweredVal::Boxed(self.call_rt_out(
                    self.symbols.runtime.bigint_neg.call_target(),
                    &[m, h, p],
                )))
            }
            UnaryOp::Neg(other) => Err(self.unsupported("UnaryOp::Neg", format!("{other}"))),
            UnaryOp::FloatAbs => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().fabs(f)))
            }
            UnaryOp::FloatSqrt => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().sqrt(f)))
            }
            UnaryOp::FloatFloor => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().floor(f)))
            }
            UnaryOp::FloatCeil => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().ceil(f)))
            }
            UnaryOp::FloatTrunc => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Float(self.builder.ins().trunc(f)))
            }
            UnaryOp::FloatTruncToInt => {
                let f = self.eval_operand_f64(operand, unwind)?;
                Ok(LoweredVal::Int(
                    self.builder.ins().fcvt_to_sint_sat(types::I64, f),
                ))
            }
            UnaryOp::IntClz => {
                let p = self.eval_operand_i64(operand, unwind)?;
                Ok(LoweredVal::Int(self.builder.ins().clz(p)))
            }
            UnaryOp::IntCtz => {
                let p = self.eval_operand_i64(operand, unwind)?;
                Ok(LoweredVal::Int(self.builder.ins().ctz(p)))
            }
            UnaryOp::IntPopcnt => {
                let p = self.eval_operand_i64(operand, unwind)?;
                Ok(LoweredVal::Int(self.builder.ins().popcnt(p)))
            }
        }
    }

    fn emit_tuple_bounds_check(
        &mut self,
        base_ptr: ir::Value,
        idx_i64: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let len32 = self.builder.ins().load(
            types::I32,
            MemFlagsData::trusted(),
            base_ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        let len = self.builder.ins().uextend(types::I64, len32);
        let in_bounds = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, idx_i64, len);
        let ok_bb = self.builder.create_block();
        let oob_bb = self.builder.create_block();
        self.builder.set_cold_block(oob_bb);
        self.builder.ins().brif(in_bounds, ok_bb, &[], oob_bb, &[]);

        self.builder.switch_to_block(oob_bb);
        self.emit_trap(RtTrap::IndexOutOfBounds, idx_i64, len, unwind);

        self.builder.switch_to_block(ok_bb);
    }

    fn emit_trap(
        &mut self,
        trap: RtTrap,
        arg0: ir::Value,
        arg1: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let m = self.mutator();
        let code = self.builder.ins().iconst(types::I8, i64::from(trap as u8));
        let fref = self.func_ref(self.symbols.runtime.trap.call_target());
        let _ = self.builder.ins().call(fref, &[m, code, arg0, arg1]);
        self.emit_unwind_transfer(unwind);
    }

    /// Computes the `baml_type::typetag::*` `i64` tag of any runtime `Value`.
    fn emit_type_tag_i64(&mut self, val: ir::Value) -> ir::Value {
        const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == RUST_INSTANCE_TYPE_TAG_OFFSET);

        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());

        let is_obj = self.builder.ins().icmp_imm_s(
            IntCC::UnsignedGreaterThan,
            tid,
            i64::from(TruncatedTypeTag::OMITTED.raw()),
        );

        let obj_bb = self.builder.create_block();
        let imm_bb = self.builder.create_block();
        let inst_bb = self.builder.create_block();
        let other_obj_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        self.builder.ins().brif(is_obj, obj_bb, &[], imm_bb, &[]);

        // Immediate scalar (`<= TAG_OMITTED`): map `TruncatedTypeTag` -> `typetag::*`.
        self.builder.switch_to_block(imm_bb);
        let mut imm_res = self.builder.ins().iconst(types::I64, typetag::UNKNOWN);
        let imm_pairs: &[(u32, i64)] = &[
            (TruncatedTypeTag::NULL.raw(), typetag::NULL),
            (TruncatedTypeTag::BOOL.raw(), typetag::BOOL),
            (TruncatedTypeTag::INT.raw(), typetag::INT),
            (TruncatedTypeTag::FLOAT.raw(), typetag::FLOAT),
        ];
        for &(rt_tag, mir_tag) in imm_pairs {
            let m = self
                .builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tid, i64::from(rt_tag));
            let c = self.builder.ins().iconst(types::I64, mir_tag);
            imm_res = self.builder.ins().select(m, c, imm_res);
        }
        self.builder.ins().jump(merge_bb, &[imm_res.into()]);

        // Heap object: inspect `ObjectHeader::layout` at `[ptr + 0]`.
        self.builder.switch_to_block(obj_bb);
        let mem = MemFlagsData::trusted();
        let layout = self.builder.ins().load(
            types::I8,
            mem,
            ptr,
            i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
        );
        let is_inst = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::Instance as u8),
        );
        let is_rust_inst = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::RustInstance as u8),
        );
        let is_inst_like = self.builder.ins().bor(is_inst, is_rust_inst);
        self.builder
            .ins()
            .brif(is_inst_like, inst_bb, &[], other_obj_bb, &[]);

        // Instance / RustInstance: read `type_tag` directly at offset +8 (zero class deref).
        self.builder.switch_to_block(inst_bb);
        let raw_tag = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(INSTANCE_TYPE_TAG_OFFSET).unwrap(),
        );
        let is_anon = self.builder.ins().icmp_imm_s(IntCC::Equal, raw_tag, 0);
        let unknown_tag = self.builder.ins().iconst(types::I64, typetag::UNKNOWN);
        let cls_tag = self.builder.ins().select(is_anon, unknown_tag, raw_tag);
        self.builder.ins().jump(merge_bb, &[cls_tag.into()]);

        // Other heap objects: map `ObjectLayout` -> `baml_type::typetag::*`.
        self.builder.switch_to_block(other_obj_bb);
        let mut res = self.builder.ins().iconst(types::I64, typetag::UNKNOWN);
        let obj_pairs: &[(ObjectLayout, i64)] = &[
            (ObjectLayout::String, typetag::STRING),
            (ObjectLayout::SmallString, typetag::STRING),
            (ObjectLayout::StringSlice, typetag::STRING),
            (ObjectLayout::EnumVariant, typetag::ENUM),
            (ObjectLayout::Array, typetag::LIST),
            (ObjectLayout::Map, typetag::MAP),
            (ObjectLayout::Closure, typetag::FUNCTION),
            (ObjectLayout::BoundMethod, typetag::FUNCTION),
            (ObjectLayout::RawFunction, typetag::FUNCTION),
            (ObjectLayout::RealizedFunction, typetag::FUNCTION),
            (ObjectLayout::HostClosure, typetag::FUNCTION),
            (ObjectLayout::Future, typetag::FUTURE),
            (ObjectLayout::Type, typetag::TYPE),
            (ObjectLayout::Bytes, typetag::UINT8ARRAY),
            (ObjectLayout::BigInt, typetag::BIGINT),
            (ObjectLayout::Tuple, typetag::TUPLE),
        ];
        for &(obj_layout, mir_tag) in obj_pairs {
            let m =
                self.builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(obj_layout as u8));
            let c = self.builder.ins().iconst(types::I64, mir_tag);
            res = self.builder.ins().select(m, c, res);
        }
        self.builder.ins().jump(merge_bb, &[res.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn emit_is_panic_bool(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, _) = self.unpack_val(val);
        #[allow(clippy::cast_possible_wrap)]
        let masked = self.builder.ins().band_imm_u(hdr, PANIC_BIT as i64);
        self.builder.ins().icmp_imm_s(IntCC::NotEqual, masked, 0)
    }

    /// Materializes a [`TyTemplate`] into a runtime `Value` (`tag::TYPE`).
    ///
    /// Resolves direct `TyTemplate::TypeArgRef(slot)` from the current frame's
    /// `type_arg_vars[slot]` and static ground templates from `__baml_types_table`.
    fn eval_ty_template_val(
        &mut self,
        tmpl: &TyTemplate,
        construct: &str,
    ) -> Result<ir::Value, UnsupportedMir> {
        if let TyTemplate::TypeArgRef(slot) = tmpl {
            let idx = *slot as usize;
            let Some(&var) = self.type_arg_vars.get(idx) else {
                return Err(self.unsupported(
                    construct,
                    format!(
                        "TypeArgRef({idx}) out of bounds for frame type_arity {}",
                        self.type_arg_vars.len()
                    ),
                ));
            };
            return Ok(self.builder.use_var(var));
        }
        let key = template_to_type_key(self.program, tmpl);
        if crate::reach::template_is_parametric(tmpl) {
            let ty_idx = self.reach.type_index(&key);
            let nta = self.type_arg_vars.len();
            let ta_ptr = if nta == 0 {
                self.builder.ins().iconst(types::I64, 0)
            } else {
                let slot = self.alloc_value_array_slot(nta);
                let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                for i in 0..nta {
                    let tv = self.builder.use_var(self.type_arg_vars[i]);
                    self.store_value_at(
                        base,
                        i32::try_from(i * VALUE_SIZE).expect("type_arg offset fits i32"),
                        tv,
                    );
                }
                base
            };
            let out_slot = self.alloc_value_slot();
            let out_ptr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
            let m = self.mutator();
            let idx_v = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(ty_idx).expect("ty_idx fits i64"));
            let nta_v = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(nta).expect("nta fits i64"));
            let fref = self.func_ref(self.symbols.runtime.eval_type_template.call_target());
            let _ = self
                .builder
                .ins()
                .call(fref, &[m, idx_v, ta_ptr, nta_v, out_ptr]);
            return Ok(self.load_value_from_slot(out_slot));
        }
        let ptr = self.load_type_ptr(&key);
        Ok(self.ptr_val(TAG_OBJ_TYPE.raw(), ptr))
    }

    fn emit_type_test_bool(
        &mut self,
        val: ir::Value,
        test: &TypeTest,
    ) -> Result<ir::Value, UnsupportedMir> {
        // Inline immediate primitive & trivial type tests (1-2 instructions, zero
        // `baml_rt_is_type` call and zero `___baml_types_table` load); all nominal,
        // union, container, and interface tests remain single-source-of-truth in Rust.
        if let TypeTest::Template(tmpl) = test {
            match tmpl {
                TyTemplate::Unknown => return Ok(self.builder.ins().iconst(types::I8, 1)),
                TyTemplate::Never => return Ok(self.builder.ins().iconst(types::I8, 0)),
                TyTemplate::Null | TyTemplate::Bool | TyTemplate::Int | TyTemplate::Float => {
                    let expected = match tmpl {
                        TyTemplate::Null => TruncatedTypeTag::NULL.raw(),
                        TyTemplate::Bool => TruncatedTypeTag::BOOL.raw(),
                        TyTemplate::Int => TruncatedTypeTag::INT.raw(),
                        TyTemplate::Float => TruncatedTypeTag::FLOAT.raw(),
                        _ => unreachable!(),
                    };
                    let (vh, _) = self.unpack_val(val);
                    let tid = self
                        .builder
                        .ins()
                        .band_imm_u(vh, i64::try_from(TYPE_ID_MASK).unwrap());
                    return Ok(self.builder.ins().icmp_imm_s(
                        IntCC::Equal,
                        tid,
                        i64::from(expected),
                    ));
                }
                _ => {}
            }
        }
        let ty_ptr = match test {
            TypeTest::Class { class, args } => {
                if args.is_empty() {
                    self.load_type_ptr(&TypeKey::Class(*class, Vec::new()))
                } else {
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    self.unpack_val(ty_val).1
                }
            }
            TypeTest::Enum(id) => {
                let key = TypeKey::Enum(*id);
                self.load_type_ptr(&key)
            }
            TypeTest::Template(tmpl) => {
                let ty_val = self.eval_ty_template_val(tmpl, "TypeTest::Template")?;
                self.unpack_val(ty_val).1
            }
        };
        let (vh, vp) = self.unpack_val(val);
        let m = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.is_type.call_target());
        let call = self.builder.ins().call(fref, &[m, vh, vp, ty_ptr]);
        Ok(self.builder.inst_results(call)[0])
    }

    fn emit_len_i64(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let mem = MemFlagsData::trusted();
        let layout = self.builder.ins().load(
            types::I8,
            mem,
            ptr,
            i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
        );

        let arr_bb = self.builder.create_block();
        let map_check_bb = self.builder.create_block();
        let map_bb = self.builder.create_block();
        let tup_check_bb = self.builder.create_block();
        let tup_bb = self.builder.create_block();
        let bytes_check_bb = self.builder.create_block();
        let bytes_bb = self.builder.create_block();
        let str_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        let is_arr = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::Array as u8),
        );
        self.builder
            .ins()
            .brif(is_arr, arr_bb, &[], map_check_bb, &[]);

        self.builder.switch_to_block(arr_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(map_check_bb);
        let is_map =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Map as u8));
        self.builder
            .ins()
            .brif(is_map, map_bb, &[], tup_check_bb, &[]);

        self.builder.switch_to_block(map_bb);
        let l32 =
            self.builder
                .ins()
                .load(types::I32, mem, ptr, i32::try_from(MAP_LEN_OFFSET).unwrap());
        let l = self.builder.ins().uextend(types::I64, l32);
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(tup_check_bb);
        let is_tup = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::Tuple as u8),
        );
        self.builder
            .ins()
            .brif(is_tup, tup_bb, &[], bytes_check_bb, &[]);

        self.builder.switch_to_block(tup_bb);
        let l32 = self.builder.ins().load(
            types::I32,
            mem,
            ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        let l = self.builder.ins().uextend(types::I64, l32);
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(bytes_check_bb);
        let is_bytes = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::Bytes as u8),
        );
        self.builder
            .ins()
            .brif(is_bytes, bytes_bb, &[], str_bb, &[]);

        self.builder.switch_to_block(bytes_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(BYTES_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(str_bb);
        let fref = self.func_ref(self.symbols.runtime.string_len.call_target());
        let call = self.builder.ins().call(fref, &[hdr, ptr]);
        let slen = self.builder.inst_results(call)[0];
        self.builder.ins().jump(merge_bb, &[slen.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn lower_terminator(
        &mut self,
        cur_bb: usize,
        term: &Terminator,
        block_unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match term {
            Terminator::Goto { target } => {
                if self
                    .safepoints
                    .backedge_poll_edges
                    .contains(&(cur_bb, target.0))
                {
                    self.emit_backedge_safepoint_poll();
                }
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let is_true = self.eval_operand_bool_i8(condition, block_unwind)?;
                let (then_dest, then_tramp) = self.edge_target_block(cur_bb, then_block.0);
                let (else_dest, else_tramp) = self.edge_target_block(cur_bb, else_block.0);
                self.builder
                    .ins()
                    .brif(is_true, then_dest, &[], else_dest, &[]);
                self.fill_backedge_trampoline(then_tramp);
                self.fill_backedge_trampoline(else_tramp);
            }
            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let src_val = self.lower_operand(source, block_unwind)?;
                let matched = self.emit_type_test_bool(src_val, test)?;
                let bind_bb = self.builder.create_block();
                let (else_dest, else_tramp) = self.edge_target_block(cur_bb, else_block.0);
                self.builder
                    .ins()
                    .brif(matched, bind_bb, &[], else_dest, &[]);
                self.fill_backedge_trampoline(else_tramp);

                self.builder.switch_to_block(bind_bb);
                self.write_local_boxed(*destination, src_val);
                if self
                    .safepoints
                    .backedge_poll_edges
                    .contains(&(cur_bb, then_block.0))
                {
                    self.emit_backedge_safepoint_poll();
                }
                self.builder.ins().jump(self.blocks[then_block.0], &[]);
            }
            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                ..
            } => {
                let disc_i64 = self.eval_operand_i64(discriminant, block_unwind)?;

                for &(key, target_bb) in arms {
                    let key_i64 = match key {
                        SwitchKey::Int(n) => n,
                        SwitchKey::Class(tid) => typetag::CLASS_BASE + i64::from(tid.raw()),
                    };
                    let eq = self
                        .builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, disc_i64, key_i64);
                    let next_bb = self.builder.create_block();
                    let (arm_dest, arm_tramp) = self.edge_target_block(cur_bb, target_bb.0);
                    self.builder.ins().brif(eq, arm_dest, &[], next_bb, &[]);
                    self.fill_backedge_trampoline(arm_tramp);
                    self.builder.switch_to_block(next_bb);
                }
                if self
                    .safepoints
                    .backedge_poll_edges
                    .contains(&(cur_bb, otherwise.0))
                {
                    self.emit_backedge_safepoint_poll();
                }
                self.builder.ins().jump(self.blocks[otherwise.0], &[]);
            }
            Terminator::Return => {
                self.emit_leave_shielded_if_needed();
                self.emit_restore_handling_ctx_if_needed();
                match self.spec.ret_abi {
                    CallValAbi::Boxed => {
                        let ret_val = self.read_local_boxed(Local(0));
                        let (rh, rp) = self.unpack_val(ret_val);
                        self.builder.ins().return_(&[rh, rp]);
                    }
                    CallValAbi::Int => {
                        let rp = self.read_local_i64(Local(0));
                        self.builder.ins().return_(&[rp]);
                    }
                    CallValAbi::Float => {
                        let f = self.read_local_f64(Local(0));
                        self.builder.ins().return_(&[f]);
                    }
                    CallValAbi::Bool => {
                        let b = self.read_local_bool_i8(Local(0));
                        self.builder.ins().return_(&[b]);
                    }
                }
            }
            Terminator::Unreachable => {
                self.builder.ins().trap(ir::TrapCode::unwrap_user(2));
            }
            Terminator::Throw { value } => {
                let val = self.lower_operand(value, block_unwind)?;
                let (vh, vp) = self.unpack_val(val);
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.throw.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Rethrow { value, context } => {
                let val = self.lower_operand(value, block_unwind)?;
                let ctx = self.lower_operand(context, block_unwind)?;
                let (vh, vp) = self.unpack_val(val);
                let (ch, cp) = self.unpack_val(ctx);
                let m = self.mutator();
                let fref = self.func_ref(self.symbols.runtime.rethrow.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp, ch, cp]);
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let type_arg_ops = &args[..(*ntypeargs).min(effective_len)];
                let value_arg_ops = &args[(*ntypeargs).min(effective_len)..effective_len];
                let tail_ctx = eff_unwind.is_none().then_some((destination, *target));

                let maybe_res = match callee {
                    Operand::Constant(Constant::GenericFunction {
                        func: fid,
                        type_args,
                    }) => {
                        let type_vals = if type_arg_ops.is_empty() && !type_args.is_empty() {
                            let mut vals = Vec::with_capacity(type_args.len());
                            for ta in type_args {
                                let key = realized_ty_to_type_key(self.program, ta);
                                let tptr = self.load_type_ptr(&key);
                                vals.push(self.ptr_val(TAG_OBJ_TYPE.raw(), tptr));
                            }
                            vals
                        } else {
                            let mut vals = Vec::with_capacity(type_arg_ops.len());
                            for op in type_arg_ops {
                                vals.push(self.lower_operand(op, eff_unwind)?);
                            }
                            vals
                        };
                        self.lower_direct_call(
                            *fid,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                            tail_ctx,
                        )?
                    }
                    Operand::Constant(
                        Constant::Function(fid) | Constant::GlobalInitializer(fid),
                    ) => {
                        let mut type_vals = Vec::with_capacity(type_arg_ops.len());
                        for op in type_arg_ops {
                            type_vals.push(self.lower_operand(op, eff_unwind)?);
                        }
                        self.lower_direct_call(
                            *fid,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                            tail_ctx,
                        )?
                    }
                    other => {
                        let mut type_vals = Vec::with_capacity(type_arg_ops.len());
                        for op in type_arg_ops {
                            type_vals.push(self.lower_operand(op, eff_unwind)?);
                        }
                        let callee_val = self.lower_operand(other, eff_unwind)?;
                        Some(LoweredVal::Boxed(self.lower_indirect_call(
                            callee_val,
                            &type_vals,
                            value_arg_ops,
                            eff_unwind,
                        )?))
                    }
                };
                if let Some(res) = maybe_res {
                    self.write_place_val(destination, res, eff_unwind)?;
                    self.builder.ins().jump(self.blocks[target.0], &[]);
                }
            }
            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    return Err(self.unsupported(
                        "Terminator::CallValue",
                        "named/optional keyword CallLayout on indirect call not yet supported in AOT",
                    ));
                }
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];
                let callee_val = self.lower_operand(callee, eff_unwind)?;
                let res = self.lower_indirect_call(callee_val, &[], value_arg_ops, eff_unwind)?;
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
                ..
            } => {
                if layout.0.iter().any(Option::is_some) {
                    return Err(self.unsupported(
                        "Terminator::VirtualCall",
                        "named/optional keyword CallLayout on virtual call not yet supported in AOT",
                    ));
                }
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let split = (*ntypeargs).min(effective_len);
                let type_arg_ops = &args[..split];
                let value_arg_ops = &args[split..effective_len];

                let mut eval_type_args = Vec::with_capacity(type_arg_ops.len());
                for op in type_arg_ops {
                    eval_type_args.push(self.lower_operand(op, eff_unwind)?);
                }

                let mut eval_iface_args = Vec::with_capacity(iface.generics.len());
                for tmpl in &iface.generics {
                    eval_iface_args
                        .push(self.eval_ty_template_val(tmpl, "Terminator::VirtualCall")?);
                }

                let mut eval_args = Vec::with_capacity(value_arg_ops.len());
                for op in value_arg_ops {
                    eval_args.push(self.lower_operand(op, eff_unwind)?);
                }

                let method_idx = self.resolve_interface_method_index(iface.name, method)?;
                let recv = *eval_args.get(*self_arg).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::VirtualCall",
                        format!(
                            "self_arg {self_arg} out of bounds for {} args",
                            eval_args.len()
                        ),
                    )
                })?;

                // Inline zero-Rust-frame dispatch for reachable nominal class
                // implementors (essential for `baml.io.Read`/`baml.io.Write`
                // on `File`/`TcpStream` so async I/O parks with zero Rust frames
                // on `task.stack` and builtin impl methods dispatch directly).
                let mut nominal_cases: Vec<(TypeDefId, FuncId)> = Vec::new();
                if *self_arg == 0
                    && eval_type_args.is_empty()
                    && let Some(rule_indices) = self.reach.interface_rules.get(&iface.name)
                {
                    let default_fid = {
                        let (_, itd) = self.program.type_def(iface.name);
                        if let LocalTypeDecl::Interface(idecl) = &itd.decl {
                            idecl
                                .methods
                                .iter()
                                .find(|m| m.name.as_str() == method.as_str())
                                .and_then(|m| {
                                    m.default.or_else(|| {
                                        idecl.structural_default.as_ref().and_then(
                                            |(_, methods)| {
                                                methods
                                                    .iter()
                                                    .find(|(n, _)| n == &m.name)
                                                    .map(|(_, fid)| *fid)
                                            },
                                        )
                                    })
                                })
                        } else {
                            None
                        }
                    };
                    for &rule_idx in rule_indices {
                        let rule = &self.program.impl_rules[rule_idx].1;
                        if rule.generic_arity != 0
                            || rule.interface_args.as_slice() != &*iface.generics
                        {
                            continue;
                        }
                        if let TyTemplate::Class(cid, _) = &rule.for_ty_pattern
                            && self.symbols.static_meta_plan.class_idx.contains_key(cid)
                        {
                            // Inline class-pointer dispatch is ONLY sound when:
                            // 1. The class is non-generic (`generic_param_count == 0`),
                            // 2. There is at most one matching impl rule for
                            //    `(iface, iface.generics, cid)` in `rule_indices`, and
                            // 3. The target method requires zero runtime type arguments
                            //    (`type_arity == 0`).
                            // Generic/specialized impls fall back to `baml_rt_virtual_call`.
                            let is_nongeneric_class = matches!(
                                &self.program.type_def(*cid).1.decl,
                                LocalTypeDecl::Class(cls) if cls.generic_param_count == 0
                            );
                            let has_unique_class_rule = rule_indices
                                .iter()
                                .filter(|&&ri| {
                                    let r = &self.program.impl_rules[ri].1;
                                    matches!(
                                        &r.for_ty_pattern,
                                        TyTemplate::Class(c, _) if c == cid
                                    ) && (r.generic_arity != 0
                                        || r.interface_args.as_slice() == &*iface.generics)
                                })
                                .count()
                                == 1;
                            if !is_nongeneric_class || !has_unique_class_rule {
                                continue;
                            }
                            let target_fid = rule
                                .methods
                                .iter()
                                .find(|(n, _)| n.as_str() == method.as_str())
                                .map(|&(_, fid)| fid)
                                .or(default_fid);
                            if let Some(tfid) = target_fid
                                && !nominal_cases.iter().any(|(c, _)| c == cid)
                            {
                                let target_has_zero_type_arity = {
                                    let (_, lf) = self.program.func(tfid);
                                    match &lf.body.kind {
                                        MirFunctionKind::Bytecode(_) => self
                                            .reach
                                            .compiled_func_id(tfid)
                                            .is_some_and(|compiled_func_id| {
                                                self.reach.funcs[compiled_func_id.as_usize()]
                                                    .type_arity
                                                    == 0
                                            }),
                                        MirFunctionKind::Builtin { .. } => lf
                                            .body
                                            .signature
                                            .as_ref()
                                            .is_none_or(|s| s.type_param_names.is_empty()),
                                    }
                                };
                                if target_has_zero_type_arity {
                                    nominal_cases.push((*cid, tfid));
                                }
                            }
                        }
                    }
                }

                let res = if !nominal_cases.is_empty() {
                    let merge_bb = self.builder.create_block();
                    let merge_res = self.builder.append_block_param(merge_bb, types::I128);
                    self.builder.declare_value_needs_stack_map(merge_res);

                    let fallback_bb = self.builder.create_block();
                    let check_cls_bb = self.builder.create_block();

                    let (rh0, rp0) = self.unpack_val(recv);
                    let is_inst = self.emit_is_object_with_layout(rh0, rp0, ObjectLayout::Instance);
                    self.builder
                        .ins()
                        .brif(is_inst, check_cls_bb, &[], fallback_bb, &[]);

                    self.builder.switch_to_block(check_cls_bb);
                    let inst_cls = self.builder.ins().load(
                        types::I64,
                        MemFlagsData::trusted(),
                        rp0,
                        i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
                    );

                    for &(cid, tfid) in &nominal_cases {
                        let target_cls = self.load_class_ptr(cid);
                        let matched = self.builder.ins().icmp(IntCC::Equal, inst_cls, target_cls);
                        let hit_bb = self.builder.create_block();
                        let next_bb = self.builder.create_block();
                        self.builder.ins().brif(matched, hit_bb, &[], next_bb, &[]);

                        self.builder.switch_to_block(hit_bb);
                        if let Some(hit_val) =
                            self.lower_direct_call_values(tfid, &[], &eval_args, eff_unwind, None)?
                        {
                            self.builder.ins().jump(merge_bb, &[hit_val.into()]);
                        }

                        self.builder.switch_to_block(next_bb);
                    }
                    self.builder.ins().jump(fallback_bb, &[]);

                    self.builder.switch_to_block(fallback_bb);
                    let fb_res = self.lower_virtual_call_resolve_and_invoke(
                        recv,
                        &eval_args,
                        &eval_type_args,
                        &eval_iface_args,
                        iface.name,
                        method_idx,
                        eff_unwind,
                    );
                    self.builder.ins().jump(merge_bb, &[fb_res.into()]);

                    self.builder.switch_to_block(merge_bb);
                    merge_res
                } else {
                    self.lower_virtual_call_resolve_and_invoke(
                        recv,
                        &eval_args,
                        &eval_type_args,
                        &eval_iface_args,
                        iface.name,
                        method_idx,
                        eff_unwind,
                    )
                };
                self.write_place(destination, res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::Spawn {
                plan,
                future,
                resume,
            } => {
                let eff_unwind = block_unwind;
                let plan_val = self.lower_operand(plan, eff_unwind)?;
                let packed_slots = self.resolve_plan_packed_slots()?;
                let (ph, pp) = self.unpack_val(plan_val);
                let packed_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, packed_slots.cast_signed());
                let m = self.mutator();
                let fut_val = self.call_rt_out(
                    self.symbols.runtime.spawn_plan_direct.call_target(),
                    &[m, ph, pp, packed_val],
                );
                self.emit_exception_check(eff_unwind);
                self.write_place(future, fut_val, eff_unwind)?;
                self.builder.ins().jump(self.blocks[resume.0], &[]);
            }
            Terminator::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let fut_val = self.read_place(future, eff_unwind)?;
                let (fh, fp) = self.unpack_val(fut_val);

                // Inline fast path: acquire-load `future.state` and compare directly
                // against `FUTURE_READY` (1). Pending futures (0 or aligned waiter
                // pointers), `FUTURE_ERROR` (2), and `FUTURE_CANCELLED` (3) all take
                // the cold `baml_rt_await_slow` path (which sets `FUTURE_FLAG_OBSERVED`).
                let state_addr = self
                    .builder
                    .ins()
                    .iadd_imm_s(fp, i64::try_from(FUTURE_STATE_OFFSET).unwrap());
                let raw_state =
                    self.builder
                        .ins()
                        .atomic_load(types::I64, MemFlagsData::trusted(), state_addr);
                let is_ready = self.builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    raw_state,
                    i64::try_from(FUTURE_READY).unwrap(),
                );

                let fast_bb = self.builder.create_block();
                let slow_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.set_cold_block(slow_bb);
                let merge_res = self.builder.append_block_param(merge_bb, types::I128);
                self.builder.declare_value_needs_stack_map(merge_res);

                self.builder
                    .ins()
                    .brif(is_ready, fast_bb, &[], slow_bb, &[]);

                // Fast path: load `future.value` via relaxed 128-bit atomic load (`load_value_atomic`).
                self.builder.switch_to_block(fast_bb);
                let fast_val =
                    self.load_value_atomic(fp, i32::try_from(FUTURE_VALUE_OFFSET).unwrap());
                self.builder.ins().jump(merge_bb, &[fast_val.into()]);

                // Cold slow path: call naked `baml_rt_await_slow(fh, fp, shielded_flag)`.
                self.builder.switch_to_block(slow_bb);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(self.symbols.runtime.await_slow.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp, shielded_imm]);
                let results = self.builder.inst_results(call);
                let slow_val = self.pack_val(results[0], results[1]);
                self.emit_exception_check(eff_unwind);
                self.builder.ins().jump(merge_bb, &[slow_val.into()]);

                self.builder.switch_to_block(merge_bb);
                self.write_place(destination, merge_res, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let mut type_arg_vals = Vec::with_capacity(type_args.len());
                for ta in type_args {
                    type_arg_vals.push(self.lower_operand(ta, eff_unwind)?);
                }
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.lower_operand(a, eff_unwind)?);
                }
                let result =
                    self.lower_call_heap_op(*op, &type_arg_vals, &eval_args, eff_unwind)?;
                self.write_place(destination, result, eff_unwind)?;
                if self
                    .safepoints
                    .backedge_poll_edges
                    .contains(&(cur_bb, target.0))
                {
                    self.emit_backedge_safepoint_poll();
                }
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
        }
        Ok(())
    }

    /// Dynamically resolves `baml.spawn.Plan<T, E>` slot indices (`body`,
    /// `semaphores`, `cancel_tokens`, `root`) from its `LocalClassDecl`, packing
    /// them into 4 x `u16` fields inside one `u64` for `baml_rt_spawn_plan_direct`.
    fn resolve_plan_packed_slots(&self) -> Result<u64, UnsupportedMir> {
        let Some(plan_tid) = self.reach.concurrency_types.plan_class else {
            return Err(self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` class definition not found in linked program",
            ));
        };
        let (_, td) = self.program.type_def(plan_tid);
        let LocalTypeDecl::Class(cls) = &td.decl else {
            return Err(self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` is not a class declaration",
            ));
        };
        let gen_offset = cls.generic_param_count as usize;
        let find_slot = |field_name: &str| -> Result<u64, UnsupportedMir> {
            cls.fields
                .iter()
                .position(|f| f.name.as_str() == field_name)
                .map(|i| u64::try_from(gen_offset + i).expect("slot index fits u64"))
                .ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Spawn",
                        format!("field `{field_name}` missing on `baml.spawn.Plan`"),
                    )
                })
        };
        let body_slot = find_slot("body")?;
        let sem_slot = find_slot("semaphores")?;
        let tok_slot = find_slot("cancel_tokens")?;
        let root_slot = find_slot("root")?;
        Ok((body_slot & 0xFFFF)
            | ((sem_slot & 0xFFFF) << 16)
            | ((tok_slot & 0xFFFF) << 32)
            | ((root_slot & 0xFFFF) << 48))
    }

    /// Detects a modifier-free `spawn { body }` where `Plan.new` was inlined in
    /// `bb_idx` as `AggregateKind::Class(Plan, [body, _, [], [], false])` and
    /// immediately consumed by `Terminator::Spawn { plan, .. }` with no other
    /// references to the `Plan` local (or its empty `[]` array locals) in the function.
    fn try_match_plain_spawn_in_block(&self, bb_idx: usize) -> Option<PlainSpawnMatch> {
        let mir_bb = &self.body.blocks[bb_idx];
        let Some(Terminator::Spawn { plan, .. }) = &mir_bb.terminator else {
            return None;
        };
        let plan_local = match plan {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => *l,
            _ => return None,
        };

        let plan_tid = self.reach.concurrency_types.plan_class?;
        let (_, td) = self.program.type_def(plan_tid);
        let LocalTypeDecl::Class(cls) = &td.decl else {
            return None;
        };
        let body_idx = cls.fields.iter().position(|f| f.name.as_str() == "body")?;
        let sem_idx = cls
            .fields
            .iter()
            .position(|f| f.name.as_str() == "semaphores")?;
        let tok_idx = cls
            .fields
            .iter()
            .position(|f| f.name.as_str() == "cancel_tokens")?;
        let root_idx = cls.fields.iter().position(|f| f.name.as_str() == "root")?;

        // Find the `Plan` construction statement in `bb_idx`, ensuring only `Nop`/`Drop`
        // statements follow it so evaluating `body_operand` at terminator time is exact.
        let mut plan_stmt_idx = None;
        for (i, stmt) in mir_bb.statements.iter().enumerate().rev() {
            match &stmt.kind {
                StatementKind::Nop | StatementKind::Drop(_) => {}
                StatementKind::Assign {
                    destination: Place::Local(l),
                    value:
                        Rvalue::Aggregate {
                            kind: AggregateKind::Class { class, .. },
                            fields,
                        },
                } if *l == plan_local
                    && *class == plan_tid
                    && fields.len() > body_idx.max(sem_idx).max(tok_idx).max(root_idx) =>
                {
                    plan_stmt_idx = Some(i);
                    break;
                }
                _ => return None,
            }
        }
        let plan_stmt_idx = plan_stmt_idx?;
        let StatementKind::Assign {
            value:
                Rvalue::Aggregate {
                    kind:
                        AggregateKind::Class {
                            type_arg_templates, ..
                        },
                    fields,
                },
            ..
        } = &mir_bb.statements[plan_stmt_idx].kind
        else {
            return None;
        };
        let future_ty_template = (type_arg_templates.len() >= 2).then(|| {
            TyTemplate::Future(
                Box::new(type_arg_templates[0].clone()),
                Box::new(type_arg_templates[1].clone()),
            )
        });

        // `plan_local` must be mentioned ONLY by its definition (`plan_stmt_idx`) and
        // by `bb_idx`'s `Terminator::Spawn` (and optionally `Drop(plan_local)`).
        if self.count_local_non_drop_mentions(plan_local) != 2 {
            return None;
        }

        // Verify `root == false`.
        let mut skip_stmts = vec![plan_stmt_idx];
        let is_root_false = match &fields[root_idx] {
            Operand::Constant(Constant::Bool(false)) => true,
            Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl)) => {
                if let Some(s_idx) =
                    self.find_single_use_bool_false_stmt(bb_idx, plan_stmt_idx, *rl)
                {
                    skip_stmts.push(s_idx);
                    true
                } else {
                    false
                }
            }
            _ => false,
        };
        if !is_root_false {
            return None;
        }

        // Verify `semaphores == []` and `cancel_tokens == []`.
        for arr_op in [&fields[sem_idx], &fields[tok_idx]] {
            let (Operand::Copy(Place::Local(al)) | Operand::Move(Place::Local(al))) = arr_op else {
                return None;
            };
            let arr_stmt_idx = self.find_single_use_empty_array_stmt(bb_idx, plan_stmt_idx, *al)?;
            skip_stmts.push(arr_stmt_idx);
        }

        Some(PlainSpawnMatch {
            body_operand: fields[body_idx].clone(),
            future_ty_template,
            skip_stmts,
        })
    }

    fn find_single_use_empty_array_stmt(
        &self,
        bb_idx: usize,
        before_stmt: usize,
        target: Local,
    ) -> Option<usize> {
        if self.count_local_non_drop_mentions(target) != 2 {
            return None;
        }
        let mir_bb = &self.body.blocks[bb_idx];
        for i in (0..before_stmt).rev() {
            match &mir_bb.statements[i].kind {
                StatementKind::Assign {
                    destination: Place::Local(l),
                    value:
                        Rvalue::Aggregate {
                            kind: AggregateKind::Array,
                            fields,
                        },
                } if *l == target && fields.is_empty() => return Some(i),
                StatementKind::Assign {
                    destination: Place::Local(l),
                    value: Rvalue::Array(_, elems),
                } if *l == target && elems.is_empty() => return Some(i),
                _ => {}
            }
        }
        None
    }

    fn find_single_use_bool_false_stmt(
        &self,
        bb_idx: usize,
        before_stmt: usize,
        target: Local,
    ) -> Option<usize> {
        if self.count_local_non_drop_mentions(target) != 2 {
            return None;
        }
        let mir_bb = &self.body.blocks[bb_idx];
        for i in (0..before_stmt).rev() {
            if let StatementKind::Assign {
                destination: Place::Local(l),
                value: Rvalue::Use(Operand::Constant(Constant::Bool(false))),
            } = &mir_bb.statements[i].kind
                && *l == target
            {
                return Some(i);
            }
        }
        None
    }

    fn count_local_non_drop_mentions(&self, target: Local) -> usize {
        fn count_place(p: &Place, target: Local) -> usize {
            match p {
                Place::Local(l) => usize::from(*l == target),
                Place::Capture(_) => 0,
                Place::Deref(cell) => usize::from(cell.local() == Some(target)),
                Place::Field { base, .. } => count_place(base, target),
                Place::Index { base, index, .. } => {
                    count_place(base, target) + usize::from(*index == target)
                }
            }
        }
        fn count_op(op: &Operand, target: Local) -> usize {
            match op {
                Operand::Copy(p) | Operand::Move(p) => count_place(p, target),
                Operand::Constant(_) => 0,
            }
        }
        let mut count = 0usize;
        for bb in &self.body.blocks {
            for stmt in &bb.statements {
                match &stmt.kind {
                    StatementKind::Nop | StatementKind::Drop(_) => {}
                    StatementKind::FreshCell { local, .. } => {
                        count += usize::from(*local == target);
                    }
                    StatementKind::StoreGlobal { value, .. } => {
                        count += count_op(value, target);
                    }
                    StatementKind::VirtualFieldStore {
                        receiver, value, ..
                    } => {
                        count += count_op(receiver, target) + count_op(value, target);
                    }
                    StatementKind::Intrinsic { args, .. } => {
                        for a in args {
                            count += count_op(a, target);
                        }
                    }
                    StatementKind::Assign { destination, value } => {
                        count += count_place(destination, target);
                        match value {
                            Rvalue::Use(op)
                            | Rvalue::Narrow(op)
                            | Rvalue::Widen(op)
                            | Rvalue::UnaryOp { operand: op, .. }
                            | Rvalue::Convert { operand: op, .. }
                            | Rvalue::IsType { operand: op, .. }
                            | Rvalue::IsTypeTag { operand: op, .. }
                            | Rvalue::SatisfiesBound { ty: op, .. }
                            | Rvalue::MakeBoundMethod { receiver: op, .. }
                            | Rvalue::MakeVirtualBoundMethod { receiver: op, .. }
                            | Rvalue::VirtualFieldAccess { receiver: op, .. }
                            | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => {
                                count += count_op(op, target);
                            }
                            Rvalue::IsOmitted(p)
                            | Rvalue::Take(p)
                            | Rvalue::Discriminant(p)
                            | Rvalue::TypeTag(p)
                            | Rvalue::Len(p) => {
                                count += count_place(p, target);
                            }
                            Rvalue::BinaryOp { left, right, .. } => {
                                count += count_op(left, target) + count_op(right, target);
                            }
                            Rvalue::ConcatStrings(ops)
                            | Rvalue::Array(_, ops)
                            | Rvalue::Aggregate { fields: ops, .. }
                            | Rvalue::MakeClosure { captures: ops, .. }
                            | Rvalue::MakeVirtualFunction { type_args: ops, .. }
                            | Rvalue::Heap { args: ops, .. } => {
                                for o in ops {
                                    count += count_op(o, target);
                                }
                            }
                            Rvalue::Map(_, _, entries) => {
                                for (k, v) in entries {
                                    count += count_op(k, target) + count_op(v, target);
                                }
                            }
                            Rvalue::TraceHookSettings { .. }
                            | Rvalue::Uint8Array(_)
                            | Rvalue::MakeGenericFunction { .. }
                            | Rvalue::LoadType { .. }
                            | Rvalue::CurrentPackage => {}
                        }
                    }
                }
            }
            if let Some(term) = &bb.terminator {
                match term {
                    Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
                    Terminator::Branch { condition, .. } => count += count_op(condition, target),
                    Terminator::NarrowBind {
                        source,
                        destination,
                        ..
                    } => {
                        count += count_op(source, target) + usize::from(*destination == target);
                    }
                    Terminator::Switch { discriminant, .. } => {
                        count += count_op(discriminant, target);
                    }
                    Terminator::Throw { value } => count += count_op(value, target),
                    Terminator::Rethrow { value, context } => {
                        count += count_op(value, target) + count_op(context, target);
                    }
                    Terminator::Call {
                        callee,
                        args,
                        destination,
                        ..
                    }
                    | Terminator::CallValue {
                        callee,
                        args,
                        destination,
                        ..
                    } => {
                        count += count_op(callee, target) + count_place(destination, target);
                        for a in args {
                            count += count_op(a, target);
                        }
                    }
                    Terminator::VirtualCall {
                        args, destination, ..
                    } => {
                        count += count_place(destination, target);
                        for a in args {
                            count += count_op(a, target);
                        }
                    }
                    Terminator::Spawn { plan, future, .. } => {
                        count += count_op(plan, target) + count_place(future, target);
                    }
                    Terminator::Await {
                        future,
                        destination,
                        ..
                    } => {
                        count += count_place(future, target) + count_place(destination, target);
                    }
                    Terminator::HeapCall {
                        type_args,
                        args,
                        destination,
                        ..
                    } => {
                        count += count_place(destination, target);
                        for ta in type_args {
                            count += count_op(ta, target);
                        }
                        for a in args {
                            count += count_op(a, target);
                        }
                    }
                }
            }
        }
        count
    }

    /// Lowers a modifier-free `spawn { body }` directly to C-ABI
    /// `baml_rt_spawn_closure_typed(worker, body_hdr, body_pay, ty_hdr, ty_pay, out_ptr)`
    /// (zero `Plan` allocation, zero `SwitchFrame` context switch!).
    fn lower_plain_spawn_closure(
        &mut self,
        body_operand: &Operand,
        future_ty_template: Option<&TyTemplate>,
        future: &Place,
        resume: BlockId,
        eff_unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        let body_val = self.lower_operand(body_operand, eff_unwind)?;
        let ty_val = if let Some(tmpl) = future_ty_template {
            self.eval_ty_template_val(tmpl, "Terminator::Spawn")?
        } else {
            self.null_val()
        };
        let (bh, bp) = self.unpack_val(body_val);
        let (th, tp) = self.unpack_val(ty_val);
        let m = self.mutator();
        let fut_val = self.call_rt_out(
            self.symbols.runtime.spawn_closure.call_target(),
            &[m, bh, bp, th, tp],
        );
        self.emit_exception_check(eff_unwind);
        self.write_place(future, fut_val, eff_unwind)?;
        self.builder.ins().jump(self.blocks[resume.0], &[]);
        Ok(())
    }

    fn optional_class_ptr(&mut self, tid: Option<TypeDefId>) -> ir::Value {
        if let Some(idx) =
            tid.and_then(|t| self.symbols.static_meta_plan.class_idx.get(&t).copied())
            && let Some(did) = self.symbols.classes_table_data
        {
            self.load_table_ptr(did, idx as usize)
        } else {
            self.builder.ins().iconst(types::I64, 0)
        }
    }

    fn resolve_interface_method_index(
        &self,
        iface_id: TypeDefId,
        method: &str,
    ) -> Result<u32, UnsupportedMir> {
        let (_, td) = self.program.type_def(iface_id);
        let LocalTypeDecl::Interface(decl) = &td.decl else {
            return Err(self.unsupported(
                "Terminator::VirtualCall",
                format!("TypeDefId({}) is not an interface", iface_id.raw()),
            ));
        };
        decl.methods
            .iter()
            .position(|m| m.name.as_str() == method)
            .map(|idx| u32::try_from(idx).expect("method index fits u32"))
            .ok_or_else(|| {
                self.unsupported(
                    "Terminator::VirtualCall",
                    format!("method `{method}` not found on interface `{}`", td.name),
                )
            })
    }

    fn block_trivially_returns(&self, mut bb_id: BlockId) -> bool {
        for _ in 0..8 {
            let bb = &self.body.blocks[bb_id.0];
            if bb.unwind.is_some()
                || !bb
                    .statements
                    .iter()
                    .all(|s| matches!(s.kind, StatementKind::Nop | StatementKind::Drop(_)))
            {
                return false;
            }
            match bb.terminator {
                Some(Terminator::Return) => return true,
                Some(Terminator::Goto { target }) => bb_id = target,
                _ => return false,
            }
        }
        false
    }

    fn block_copies_to_ret_and_returns(&self, bb_id: BlockId, src: Local) -> bool {
        let bb = &self.body.blocks[bb_id.0];
        if bb.unwind.is_some() {
            return false;
        }
        let mut copied = false;
        for stmt in &bb.statements {
            match &stmt.kind {
                StatementKind::Nop | StatementKind::Drop(_) => {}
                StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value:
                        Rvalue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
                } if !copied && *l == src => {
                    copied = true;
                }
                _ => return false,
            }
        }
        if !copied {
            return false;
        }
        match bb.terminator {
            Some(Terminator::Return) => true,
            Some(Terminator::Goto { target }) => self.block_trivially_returns(target),
            _ => false,
        }
    }

    /// Returns `true` when a direct bytecode call in `Terminator::Call` can be
    /// lowered to Cranelift `return_call` (true tail position, matching return
    /// ABI, no unwind handler, and zero incoming-args frame resize so GC stack
    /// walking's `fp + 2 * WORD_SIZE == caller_sp` invariant holds).
    fn is_eligible_tail_call(
        &self,
        callee_spec: &CompiledFuncSpec,
        destination: &Place,
        target: BlockId,
        eff_unwind: Option<ValidUnwindTarget>,
    ) -> bool {
        if eff_unwind.is_some()
            || self.shielded_var.is_some()
            || self.saved_handling_ctx_var.is_some()
            || callee_spec.ret_abi != self.spec.ret_abi
            || self.body.locals.is_empty()
            || self.body.locals[0].is_captured
        {
            return false;
        }
        if self.spec.id != callee_spec.id
            && !(self.spec.fits_in_tail_call_regs() && callee_spec.fits_in_tail_call_regs())
        {
            return false;
        }
        match destination {
            Place::Local(Local(0)) => self.block_trivially_returns(target),
            Place::Local(tmp) if !self.body.locals[tmp.0].is_captured => {
                self.block_copies_to_ret_and_returns(target, *tmp)
            }
            _ => false,
        }
    }

    /// Enforces exact type-argument arity at call boundaries so missing type
    /// arguments fail loudly at compile time instead of silently substituting
    /// `TypeKey::Unknown` (`NB-25` / `NB-100`).
    fn checked_call_type_args<'b>(
        &self,
        construct: &str,
        callee_name: &str,
        expected: usize,
        provided: &'b [ir::Value],
    ) -> Result<&'b [ir::Value], UnsupportedMir> {
        if provided.len() != expected {
            return Err(self.unsupported(
                construct,
                format!(
                    "call to `{callee_name}` passed {} type argument(s), expected {expected}",
                    provided.len()
                ),
            ));
        }
        Ok(provided)
    }

    /// Lowers a direct `Terminator::Call`, keeping unboxed scalar arguments and
    /// return values in native registers without boxing. Returns `Ok(None)` if
    /// lowered via `return_call` (which terminates the current block).
    fn lower_direct_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        value_arg_ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<LoweredVal>, UnsupportedMir> {
        let (_, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let compiled_func_id = self.reach.compiled_func_id(fid).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Call",
                        format!("callee FuncId({}) missing from reachable set", fid.raw()),
                    )
                })?;
                let callee_spec = &self.reach.funcs[compiled_func_id.as_usize()];
                // Evaluate ALL value operands FIRST while `type_arg_vals` and earlier
                // boxed arguments remain `I128` SSA `Value`s tracked in Cranelift GC
                // stack maps (an operand such as `Constant::GenericFunction` or
                // `Constant::Bigint` may allocate and trigger GC!).
                let mut evaluated_args: Vec<LoweredVal> = Vec::with_capacity(callee_spec.arity);
                let mut omitted_cached: Option<ir::Value> = None;
                for i in 0..callee_spec.arity {
                    match callee_spec.param_abis[i] {
                        CallValAbi::Boxed => {
                            let av = if let Some(op) = value_arg_ops.get(i) {
                                self.lower_operand(op, unwind)?
                            } else {
                                *omitted_cached.get_or_insert_with(|| self.omitted_val())
                            };
                            evaluated_args.push(LoweredVal::Boxed(av));
                        }
                        abi => {
                            let Some(op) = value_arg_ops.get(i) else {
                                return Err(self.unsupported(
                                    "Terminator::Call",
                                    format!(
                                        "omitted argument {i} for unboxed parameter of `{}`",
                                        callee_spec.display_name
                                    ),
                                ));
                            };
                            match abi {
                                CallValAbi::Int => {
                                    evaluated_args
                                        .push(LoweredVal::Int(self.eval_operand_i64(op, unwind)?));
                                }
                                CallValAbi::Float => {
                                    evaluated_args.push(LoweredVal::Float(
                                        self.eval_operand_f64(op, unwind)?,
                                    ));
                                }
                                CallValAbi::Bool => {
                                    evaluated_args.push(LoweredVal::Bool(
                                        self.eval_operand_bool_i8(op, unwind)?,
                                    ));
                                }
                                CallValAbi::Boxed => unreachable!(),
                            }
                        }
                    }
                }

                let mut call_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + (callee_spec.type_arity + callee_spec.arity) * 2,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    call_args.push(zero);
                }
                if callee_spec.type_arity > 0 || !type_arg_vals.is_empty() {
                    let type_args = self.checked_call_type_args(
                        "DirectCallTypeArgs",
                        &callee_spec.display_name,
                        callee_spec.type_arity,
                        type_arg_vals,
                    )?;
                    for &tv in type_args {
                        let (th, tp) = self.unpack_val(tv);
                        call_args.push(th);
                        call_args.push(tp);
                    }
                }
                for ev in evaluated_args {
                    match ev {
                        LoweredVal::Boxed(av) => {
                            let (ah, ap) = self.unpack_val(av);
                            call_args.push(ah);
                            call_args.push(ap);
                        }
                        LoweredVal::Int(v) | LoweredVal::Float(v) | LoweredVal::Bool(v) => {
                            call_args.push(v);
                        }
                    }
                }
                let cl_id = self.symbols.internal_func_id(compiled_func_id);
                let fref = self.func_ref(cl_id);

                if let Some((dest, target)) = tail_ctx
                    && self.is_eligible_tail_call(callee_spec, dest, target, unwind)
                {
                    self.builder.ins().return_call(fref, &call_args);
                    return Ok(None);
                }

                let call = self.builder.ins().call(fref, &call_args);
                let res = match callee_spec.ret_abi {
                    CallValAbi::Boxed => {
                        let rh = self.builder.inst_results(call)[0];
                        let rp = self.builder.inst_results(call)[1];
                        LoweredVal::Boxed(self.pack_val(rh, rp))
                    }
                    CallValAbi::Int => LoweredVal::Int(self.builder.inst_results(call)[0]),
                    CallValAbi::Float => LoweredVal::Float(self.builder.inst_results(call)[0]),
                    CallValAbi::Bool => LoweredVal::Bool(self.builder.inst_results(call)[0]),
                };
                if callee_spec.can_throw {
                    self.emit_exception_check(unwind);
                }
                Ok(Some(res))
            }
            MirFunctionKind::Builtin { .. } => {
                let mut eval_args = Vec::with_capacity(value_arg_ops.len());
                for op in value_arg_ops {
                    eval_args.push(self.lower_operand(op, unwind)?);
                }
                self.lower_direct_call_values(fid, type_arg_vals, &eval_args, unwind, tail_ctx)
                    .map(|opt| opt.map(LoweredVal::Boxed))
            }
        }
    }

    /// Lowers a direct call to `fid` with already-evaluated `eval_args`.
    fn lower_direct_call_values(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        eval_args: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<ir::Value>, UnsupportedMir> {
        let (_, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let compiled_func_id = self.reach.compiled_func_id(fid).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Call",
                        format!("callee FuncId({}) missing from reachable set", fid.raw()),
                    )
                })?;
                let callee_spec = &self.reach.funcs[compiled_func_id.as_usize()];
                let mut call_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + (callee_spec.type_arity + callee_spec.arity) * 2,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    call_args.push(zero);
                }
                if callee_spec.type_arity > 0 || !type_arg_vals.is_empty() {
                    let type_args = self.checked_call_type_args(
                        "DirectCallTypeArgs",
                        &callee_spec.display_name,
                        callee_spec.type_arity,
                        type_arg_vals,
                    )?;
                    for &tv in type_args {
                        let (th, tp) = self.unpack_val(tv);
                        call_args.push(th);
                        call_args.push(tp);
                    }
                }
                let omitted = self.omitted_val();
                for i in 0..callee_spec.arity {
                    match callee_spec.param_abis[i] {
                        CallValAbi::Boxed => {
                            let av = eval_args.get(i).copied().unwrap_or(omitted);
                            let (ah, ap) = self.unpack_val(av);
                            call_args.push(ah);
                            call_args.push(ap);
                        }
                        abi => {
                            let Some(&av) = eval_args.get(i) else {
                                return Err(self.unsupported(
                                    "Terminator::Call",
                                    format!(
                                        "omitted argument {i} for unboxed parameter of `{}`",
                                        callee_spec.display_name
                                    ),
                                ));
                            };
                            let (_, ap) = self.unpack_val(av);
                            match abi {
                                CallValAbi::Int => call_args.push(ap),
                                CallValAbi::Float => {
                                    let f = self.builder.ins().bitcast(
                                        types::F64,
                                        MemFlagsData::new(),
                                        ap,
                                    );
                                    call_args.push(f);
                                }
                                CallValAbi::Bool => {
                                    let b = self.builder.ins().ireduce(types::I8, ap);
                                    call_args.push(b);
                                }
                                CallValAbi::Boxed => unreachable!(),
                            }
                        }
                    }
                }
                let cl_id = self.symbols.internal_func_id(compiled_func_id);
                let fref = self.func_ref(cl_id);

                if let Some((dest, target)) = tail_ctx
                    && self.is_eligible_tail_call(callee_spec, dest, target, unwind)
                {
                    self.builder.ins().return_call(fref, &call_args);
                    return Ok(None);
                }

                let call = self.builder.ins().call(fref, &call_args);
                let res = match callee_spec.ret_abi {
                    CallValAbi::Boxed => {
                        let rh = self.builder.inst_results(call)[0];
                        let rp = self.builder.inst_results(call)[1];
                        self.pack_val(rh, rp)
                    }
                    CallValAbi::Int => {
                        let p = self.builder.inst_results(call)[0];
                        self.int_val(p)
                    }
                    CallValAbi::Float => {
                        let f = self.builder.inst_results(call)[0];
                        self.float_val(f)
                    }
                    CallValAbi::Bool => {
                        let b = self.builder.inst_results(call)[0];
                        self.bool_val(b)
                    }
                };
                if callee_spec.can_throw {
                    self.emit_exception_check(unwind);
                }
                Ok(Some(res))
            }
            MirFunctionKind::Builtin {
                native_key__vm_only,
                ..
            } => {
                if self.is_reflect_call_any(fid) {
                    self.lower_reflect_call_any(type_arg_vals, eval_args, unwind)
                        .map(Some)
                } else if self.reach.bep092_rust_fn_map.contains_key(&fid) {
                    self.lower_bep092_rust_call(fid, type_arg_vals, eval_args, unwind)
                        .map(Some)
                } else if self.reach.unmapped_bep092_rust_fns.contains(&fid) {
                    Err(self.unsupported(
                        "Bep092RustCall",
                        format!(
                            "BEP-092 rust function FuncId({}) has unsupported key `{:?}`",
                            fid.raw(),
                            lf.key
                        ),
                    ))
                } else {
                    let sym =
                        crate::reach::unimplemented_builtin_symbol(native_key__vm_only.as_deref());
                    if self.reach.try_raw_bytes_index(sym.as_bytes()).is_none() {
                        return Err(self.unsupported(
                            "BuiltinCall",
                            format!(
                                "unregistered builtin panic symbol for FuncId({}) (`{:?}`)",
                                fid.raw(),
                                lf.key
                            ),
                        ));
                    }
                    let val = self.emit_unimplemented_native_stdlib(sym, unwind);
                    Ok(Some(val))
                }
            }
        }
    }

    /// Returns `true` if `fid` is the `reflect.call_any` builtin function.
    fn is_reflect_call_any(&self, fid: FuncId) -> bool {
        let (pkg_idx, lf) = self.program.func(fid);
        matches!(
            self.program.package(*pkg_idx).kind,
            baml_mir_linker::PackageKind::Language(baml_base::LangPackage::Reflect)
        ) && matches!(
            &lf.key,
            baml_bcu::FuncKey::Free(ln)
                if ln.namespace().is_empty() && ln.name().as_str() == "call_any"
        )
    }

    /// Lowers `reflect.call_any<R, E>(f, args)` via our scheduler-safe 3-step sequence
    /// (ZERO Rust frames on `BexTaskStack` while `f` executes, so `spawn`/`await`/`sleep`/GC
    /// and `E` exception unwinding all work natively!):
    /// 1. `baml_rt_call_any_prepare(m, f, args, &out_args_arr, &out_ta_arr) -> trampoline_ptr`
    /// 2. Direct Cranelift `call_indirect(trampoline_sig, trampoline_ptr, &[m, argv_ptr, argc, &out_ret, ta_ptr, nta])`
    /// 3. `baml_rt_call_any_check_ret(m, out_ret, expected_R)`
    fn lower_reflect_call_any(
        &mut self,
        type_arg_vals: &[ir::Value],
        eval_args: &[ir::Value],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let f_val = *eval_args
            .first()
            .ok_or_else(|| self.unsupported("reflect.call_any", "missing callee argument `f`"))?;
        let args_val = *eval_args
            .get(1)
            .ok_or_else(|| self.unsupported("reflect.call_any", "missing `args` map argument"))?;
        let expected_r = type_arg_vals.first().copied().unwrap_or_else(|| {
            let up = self.load_type_ptr(&TypeKey::Unknown);
            self.ptr_val(TAG_OBJ_TYPE.raw(), up)
        });

        let args_arr_slot = self.alloc_value_slot();
        let args_arr_addr = self.builder.ins().stack_addr(types::I64, args_arr_slot, 0);
        let ta_arr_slot = self.alloc_value_slot();
        let ta_arr_addr = self.builder.ins().stack_addr(types::I64, ta_arr_slot, 0);
        let (fh, fp) = self.unpack_val(f_val);
        let (ah, ap) = self.unpack_val(args_val);
        let m1 = self.mutator();
        let prep_fref = self.func_ref(self.symbols.runtime.call_any_prepare.call_target());
        let prep_call = self
            .builder
            .ins()
            .call(prep_fref, &[m1, fh, fp, ah, ap, args_arr_addr, ta_arr_addr]);
        let trampoline_ptr = self.builder.inst_results(prep_call)[0];
        self.emit_exception_check(unwind);

        let args_arr_val = self.load_value_from_slot(args_arr_slot);
        let ta_arr_val = self.load_value_from_slot(ta_arr_slot);
        let argc_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            8,
            3,
        ));
        let argc_addr = self.builder.ins().stack_addr(types::I64, argc_slot, 0);
        let nta_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            8,
            3,
        ));
        let nta_addr = self.builder.ins().stack_addr(types::I64, nta_slot, 0);

        let slice_fref = self.func_ref(self.symbols.runtime.array_raw_slice.call_target());
        let (aah, aap) = self.unpack_val(args_arr_val);
        let argv_call = self.builder.ins().call(slice_fref, &[aah, aap, argc_addr]);
        let argv_ptr = self.builder.inst_results(argv_call)[0];
        let mem = MemFlagsData::trusted();
        let argc = self.builder.ins().load(types::I64, mem, argc_addr, 0);

        let (tah, tap) = self.unpack_val(ta_arr_val);
        let ta_call = self.builder.ins().call(slice_fref, &[tah, tap, nta_addr]);
        let ta_ptr = self.builder.inst_results(ta_call)[0];
        let nta = self.builder.ins().load(types::I64, mem, nta_addr, 0);

        let out_ret_slot = self.alloc_value_slot();
        let out_ret_addr = self.builder.ins().stack_addr(types::I64, out_ret_slot, 0);
        let sig_ref = self.trampoline_sig_ref();
        let m2 = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            trampoline_ptr,
            &[m2, argv_ptr, argc, out_ret_addr, ta_ptr, nta],
        );
        self.emit_exception_check(unwind);

        let ret_val = self.load_value_from_slot(out_ret_slot);
        let (rh, rp) = self.unpack_val(ret_val);
        let (eh, ep) = self.unpack_val(expected_r);
        let m3 = self.mutator();
        let check_fref = self.func_ref(self.symbols.runtime.call_any_check_ret.call_target());
        let _ = self.builder.ins().call(check_fref, &[m3, rh, rp, eh, ep]);
        self.emit_exception_check(unwind);

        Ok(ret_val)
    }

    /// Resolves a virtual method's `TrampolineFn` pointer AND unified leading
    /// `frame_type_args` via synchronous `baml_rt_virtual_resolve`, appends the
    /// call's method-level `eval_type_args`, and invokes the 6-arg `TrampolineFn`
    /// directly via `call_indirect` so ZERO Rust frames sit on `BexTaskStack`
    /// when the target method suspends or migrates across `OSWorker`s.
    ///
    /// All `I128` argument and type-argument SSA values stay live across
    /// `baml_rt_virtual_resolve` (GC-rooted via Cranelift stack maps), and
    /// `baml_rt_virtual_resolve` roots `iface_type_args` before any `TypeObject`
    /// allocation. Zero allocations occur between `baml_rt_virtual_resolve`
    /// returning and the target function rooting its parameters.
    #[allow(clippy::too_many_arguments)]
    fn lower_virtual_call_resolve_and_invoke(
        &mut self,
        recv: ir::Value,
        eval_args: &[ir::Value],
        eval_type_args: &[ir::Value],
        eval_iface_args: &[ir::Value],
        iface_id: TypeDefId,
        method_idx: u32,
        unwind: Option<ValidUnwindTarget>,
    ) -> ir::Value {
        // Size `type_buf_slot` tightly from the interface's actual max
        // `frame_type_args` across its default method (if any) and all
        // reachable implementors — 0 stack bytes for non-generic interfaces
        // with no default method (`NB-42`).
        let mut max_frame_type_args = 0usize;
        if let LocalTypeDecl::Interface(idecl) = &self.program.type_def(iface_id).1.decl
            && let Some(m) = idecl.methods.get(method_idx as usize)
        {
            let has_default = m.default.is_some()
                || idecl
                    .structural_default
                    .is_some_and(|(kind, _)| m.name.as_str() == kind.primary_method());
            if has_default {
                max_frame_type_args = max_frame_type_args.max(1 + eval_iface_args.len());
            }
        }
        if let Some(rule_indices) = self.reach.interface_rules.get(&iface_id) {
            for &ri in rule_indices {
                let rule = &self.program.impl_rules[ri].1;
                max_frame_type_args = max_frame_type_args.max(rule.generic_arity);
            }
        }

        let (rh, rp) = self.unpack_val(recv);
        let iface_ptr = self.load_interface_ptr(iface_id);
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));

        let (iface_buf_ptr, n_iface_val) = if eval_iface_args.is_empty() {
            let zero = self.builder.ins().iconst(types::I64, 0);
            (zero, zero)
        } else {
            let slot = self.alloc_value_array_slot(eval_iface_args.len());
            let base = self.builder.ins().stack_addr(types::I64, slot, 0);
            for (i, &iv) in eval_iface_args.iter().enumerate() {
                self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), iv);
            }
            let n = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(eval_iface_args.len()).unwrap());
            (base, n)
        };

        let total_type_buf_slots = max_frame_type_args + eval_type_args.len();
        let (type_buf_base, cap_val, n_frame_addr) = if total_type_buf_slots == 0 {
            let zero = self.builder.ins().iconst(types::I64, 0);
            (zero, zero, zero)
        } else if max_frame_type_args == 0 {
            let type_buf_slot = self.alloc_value_array_slot(eval_type_args.len());
            let base = self.builder.ins().stack_addr(types::I64, type_buf_slot, 0);
            let zero = self.builder.ins().iconst(types::I64, 0);
            (base, zero, zero)
        } else {
            let type_buf_slot = self.alloc_value_array_slot(total_type_buf_slots);
            let base = self.builder.ins().stack_addr(types::I64, type_buf_slot, 0);
            let cap = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(max_frame_type_args).unwrap());
            let n_frame_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                u32::try_from(WORD_SIZE).unwrap(),
                3,
            ));
            let n_frame_ptr = self.builder.ins().stack_addr(types::I64, n_frame_slot, 0);
            (base, cap, n_frame_ptr)
        };

        let m_resolve = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.virtual_resolve.call_target());
        let resolve_call = self.builder.ins().call(
            fref,
            &[
                m_resolve,
                rh,
                rp,
                iface_ptr,
                iface_buf_ptr,
                n_iface_val,
                midx_val,
                type_buf_base,
                cap_val,
                n_frame_addr,
            ],
        );
        let fn_ptr = self.builder.inst_results(resolve_call)[0];
        self.emit_exception_check(unwind);

        let total_type_arg_count = if max_frame_type_args == 0 {
            for (i, &tv) in eval_type_args.iter().enumerate() {
                self.store_value_at(type_buf_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
            }
            self.builder
                .ins()
                .iconst(types::I64, i64::try_from(eval_type_args.len()).unwrap())
        } else {
            let n_frame =
                self.builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), n_frame_addr, 0);
            if eval_type_args.is_empty() {
                n_frame
            } else {
                let frame_bytes = self
                    .builder
                    .ins()
                    .imul_imm_s(n_frame, i64::try_from(VALUE_SIZE).unwrap());
                let method_base = self.builder.ins().iadd(type_buf_base, frame_bytes);
                for (i, &tv) in eval_type_args.iter().enumerate() {
                    self.store_value_at(method_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                }
                self.builder
                    .ins()
                    .iadd_imm_s(n_frame, i64::try_from(eval_type_args.len()).unwrap())
            }
        };

        // Pass `eval_args` in their original positional order matching the
        // callee's declared signature (`NB-47`: `Self` need not be parameter 0).
        let val_arg_count = eval_args.len();
        let buf_base = if val_arg_count == 0 {
            self.builder.ins().iconst(types::I64, 0)
        } else {
            let buf_slot = self.alloc_value_array_slot(val_arg_count);
            let base = self.builder.ins().stack_addr(types::I64, buf_slot, 0);
            for (i, &av) in eval_args.iter().enumerate() {
                self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), av);
            }
            base
        };

        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let arg_count_val = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(val_arg_count).unwrap());
        let sig_ref = self.trampoline_sig_ref();
        let m_invoke = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            fn_ptr,
            &[
                m_invoke,
                buf_base,
                arg_count_val,
                out_addr,
                type_buf_base,
                total_type_arg_count,
            ],
        );
        self.emit_exception_check(unwind);
        self.load_value_at(out_addr, 0)
    }

    fn lower_indirect_call(
        &mut self,
        callee_val: ir::Value,
        type_arg_vals: &[ir::Value],
        value_arg_ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        const MAX_CALLABLE_TYPE_ARGS: usize = 16;

        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }

        let (_, cp) = self.unpack_val(callee_val);
        let mem = MemFlagsData::trusted();
        let layout = self.builder.ins().load(
            types::I8,
            mem,
            cp,
            i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
        );

        // Reserve a stack buffer big enough for `[prefix_arg, args...]` (max `eval_args.len() + 1`).
        let buf_slot = self.alloc_value_array_slot(eval_args.len() + 1);
        let buf_base = self.builder.ins().stack_addr(types::I64, buf_slot, 0);
        let ta_slot = self.alloc_value_array_slot(MAX_CALLABLE_TYPE_ARGS);
        let ta_base = self.builder.ins().stack_addr(types::I64, ta_slot, 0);
        let ta_cap = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(MAX_CALLABLE_TYPE_ARGS).unwrap());
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let (type_buf_base, type_arg_count_val) = if type_arg_vals.is_empty() {
            let zero = self.builder.ins().iconst(types::I64, 0);
            (zero, zero)
        } else {
            let slot = self.alloc_value_array_slot(type_arg_vals.len());
            let base = self.builder.ins().stack_addr(types::I64, slot, 0);
            for (i, &tv) in type_arg_vals.iter().enumerate() {
                self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
            }
            let n = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(type_arg_vals.len()).unwrap());
            (base, n)
        };
        let sig_ref = self.trampoline_sig_ref();

        let clo_bb = self.builder.create_block();
        let bm_check_bb = self.builder.create_block();
        let bm_bb = self.builder.create_block();
        let raw_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();

        let is_clo = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::Closure as u8),
        );
        self.builder
            .ins()
            .brif(is_clo, clo_bb, &[], bm_check_bb, &[]);

        // CLOSURE: `args = [callee_val, eval_args...]`
        self.builder.switch_to_block(clo_bb);
        self.store_value_at(buf_base, 0, callee_val);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from((i + 1) * VALUE_SIZE).unwrap(), av);
        }
        let clo_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(CLOSURE_ENTRY_OFFSET).unwrap(),
        );
        let clo_arg_count = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let m_clo = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            clo_fn,
            &[
                m_clo,
                buf_base,
                clo_arg_count,
                out_addr,
                type_buf_base,
                type_arg_count_val,
            ],
        );
        self.builder.ins().jump(done_bb, &[]);

        // BOUND_METHOD: `args = [bm.receiver, eval_args...]` + bound `type_args`
        self.builder.switch_to_block(bm_check_bb);
        let is_bm = self.builder.ins().icmp_imm_s(
            IntCC::Equal,
            layout,
            i64::from(ObjectLayout::BoundMethod as u8),
        );
        self.builder.ins().brif(is_bm, bm_bb, &[], raw_bb, &[]);

        self.builder.switch_to_block(bm_bb);
        let recv = self.load_value_atomic(cp, i32::try_from(BOUND_METHOD_RECEIVER_OFFSET).unwrap());
        self.store_value_at(buf_base, 0, recv);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from((i + 1) * VALUE_SIZE).unwrap(), av);
        }
        let ta_fref_bm = self.func_ref(self.symbols.runtime.callable_type_args.call_target());
        let bm_ta_call = self.builder.ins().call(ta_fref_bm, &[cp, ta_base, ta_cap]);
        let bm_nta = self.builder.inst_results(bm_ta_call)[0];
        let bm_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(BOUND_METHOD_ENTRY_OFFSET).unwrap(),
        );
        let bm_arg_count = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let (bm_ta_ptr, bm_ta_len) = if type_arg_vals.is_empty() {
            (ta_base, bm_nta)
        } else {
            let has_bound = self.builder.ins().icmp_imm(IntCC::NotEqual, bm_nta, 0);
            let ptr = self
                .builder
                .ins()
                .select(has_bound, ta_base, type_buf_base);
            let len = self
                .builder
                .ins()
                .select(has_bound, bm_nta, type_arg_count_val);
            (ptr, len)
        };
        let m_bm = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            bm_fn,
            &[m_bm, buf_base, bm_arg_count, out_addr, bm_ta_ptr, bm_ta_len],
        );
        self.builder.ins().jump(done_bb, &[]);

        // RAW_FUNCTION / REALIZED_FUNCTION: `args = [eval_args...]` + bound `type_args`
        self.builder.switch_to_block(raw_bb);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from(i * VALUE_SIZE).unwrap(), av);
        }
        let ta_fref_raw = self.func_ref(self.symbols.runtime.callable_type_args.call_target());
        let raw_ta_call = self.builder.ins().call(ta_fref_raw, &[cp, ta_base, ta_cap]);
        let raw_nta = self.builder.inst_results(raw_ta_call)[0];
        let raw_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(RAW_FUNCTION_ENTRY_OFFSET).unwrap(),
        );
        let raw_arg_count = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len()).unwrap());
        let (raw_ta_ptr, raw_ta_len) = if type_arg_vals.is_empty() {
            (ta_base, raw_nta)
        } else {
            let has_bound = self.builder.ins().icmp_imm(IntCC::NotEqual, raw_nta, 0);
            let ptr = self
                .builder
                .ins()
                .select(has_bound, ta_base, type_buf_base);
            let len = self
                .builder
                .ins()
                .select(has_bound, raw_nta, type_arg_count_val);
            (ptr, len)
        };
        let m_raw = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            raw_fn,
            &[
                m_raw,
                buf_base,
                raw_arg_count,
                out_addr,
                raw_ta_ptr,
                raw_ta_len,
            ],
        );
        self.builder.ins().jump(done_bb, &[]);

        self.builder.switch_to_block(done_bb);
        let res = self.load_value_from_slot(out_slot);
        self.emit_exception_check(unwind);
        Ok(res)
    }

    /// Helper for extracting positional arguments inside heap-op lowering.
    fn heap_arg(
        &self,
        op_name: &str,
        args: &[ir::Value],
        idx: usize,
    ) -> Result<ir::Value, UnsupportedMir> {
        args.get(idx).copied().ok_or_else(|| UnsupportedMir {
            function: self.spec.display_name.clone(),
            construct: format!("HeapOp({op_name})"),
            detail: format!(
                "expected at least {} argument(s), got {}",
                idx + 1,
                args.len()
            ),
        })
    }

    /// Emits a call to `baml_rt_unimplemented_native_stdlib(worker, name_ptr, name_len, out)`
    /// for core heap ops not yet backed by a dedicated `baml_rt_*` runtime symbol,
    /// and ALWAYS immediately checks & unwinds the raised panic.
    fn emit_unimplemented_native_stdlib(
        &mut self,
        op_name: &str,
        unwind: Option<ValidUnwindTarget>,
    ) -> ir::Value {
        let idx = self.reach.raw_bytes_index(op_name.as_bytes());
        let data_ptr = self.data_addr(self.symbols.raw_bytes_data[idx]);
        let len_v = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(op_name.len()).unwrap());
        let m = self.mutator();
        let val = self.call_rt_out(
            self.symbols
                .runtime
                .unimplemented_native_stdlib
                .call_target(),
            &[m, data_ptr, len_v],
        );
        self.emit_exception_check(unwind);
        val
    }

    /// Lowers a non-throwing, non-suspending [`InlineHeapOp`] from `Rvalue::Heap`.
    ///
    /// Lowers a non-suspending, infallible [`InlineHeapOp`].
    ///
    /// None of `Pure`, `InPlaceMut`, `Alloc`, or `InPlaceMutAlloc` can throw:
    /// GC finalizers run exclusively on the scheduler's `run_finalizer_queue` task and
    /// never throw onto mutator allocation sites.
    fn lower_inline_heap_op(
        &mut self,
        op: InlineHeapOp,
        args: &[ir::Value],
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            InlineHeapOp::Pure(sub) => self.lower_pure_heap_op(sub, args),
            InlineHeapOp::InPlaceMut(sub) => self.lower_in_place_mut_heap_op(sub, args),
            InlineHeapOp::Alloc(sub) => self.lower_alloc_heap_op(sub, args),
            InlineHeapOp::InPlaceMutAlloc(sub) => self.lower_in_place_mut_alloc_heap_op(sub, args),
        }
    }

    /// Lowers a read-only, zero-allocation, infallible [`PureHeapOp`].
    ///
    /// Takes no `unwind` target and emits zero exception checks.
    fn lower_pure_heap_op(
        &mut self,
        sub: PureHeapOp,
        args: &[ir::Value],
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            PureHeapOp::StringLen => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.string_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            PureHeapOp::StringByteLen => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.string_byte_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            PureHeapOp::FutureState => {
                let (fh, fp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let enum_ptr =
                    self.load_optional_enum_ptr(self.reach.concurrency_types.future_state_enum);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.future_state.call_target(), &[m, enum_ptr, fh, fp]))
            }
            PureHeapOp::FutureId => {
                let (fh, fp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.future_id.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let id = self.builder.inst_results(call)[0];
                Ok(self.int_val(id))
            }
            PureHeapOp::CancelTokenIsCancelled => {
                let (th, tp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.cancel_token_is_cancelled.call_target());
                let call = self.builder.ins().call(fref, &[th, tp]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }
            PureHeapOp::SemaphoreCapacity => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.semaphore_capacity.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            PureHeapOp::SemaphoreActiveCount => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.semaphore_active_count.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            PureHeapOp::SemaphoreQueuedCount => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.semaphore_queued_count.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            PureHeapOp::SyncAdmitted => {
                let (hh, hp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.semaphore_admitted.call_target());
                let call = self.builder.ins().call(fref, &[hh, hp]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }
            PureHeapOp::ArrayIsPrimitive => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.array_is_primitive.call_target());
                let call = self.builder.ins().call(fref, &[ah, ap]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }
        }
    }

    /// Lowers a read-only, infallible GC-allocating [`AllocHeapOp`].
    fn lower_alloc_heap_op(
        &mut self,
        sub: AllocHeapOp,
        args: &[ir::Value],
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            AllocHeapOp::StringChars => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_chars.call_target(), &[m, sh, sp]))
            }
            AllocHeapOp::StringSlice => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, start) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (_, end) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_slice.call_target(), &[m, sh, sp, start, end]))
            }
            AllocHeapOp::StringToUtf8 => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_to_utf8.call_target(), &[m, sh, sp]))
            }
            AllocHeapOp::ArrayConcat => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (bh, bp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_concat.call_target(), &[m, ah, ap, bh, bp]))
            }
            AllocHeapOp::ArrayReverse => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_reverse.call_target(), &[m, ah, ap]))
            }
            AllocHeapOp::ArraySlice => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, start) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (_, end) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_slice.call_target(), &[m, ah, ap, start, end]))
            }
            AllocHeapOp::BytesConcat => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (bh, bp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_concat.call_target(), &[m, ah, ap, bh, bp]))
            }
            AllocHeapOp::BytesSlice => {
                let (bh, bp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, start) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (_, end) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_slice.call_target(), &[m, bh, bp, start, end]))
            }
            AllocHeapOp::BytesToString => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_to_string_lossy.call_target(), &[m, vh, vp]))
            }
            AllocHeapOp::CancelTokenNew => {
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.cancel_token_new.call_target(), &[m, cls_ptr]))
            }
            AllocHeapOp::CancelTokenAny => {
                let (th, tp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.cancel_token_any.call_target(), &[m, cls_ptr, th, tp]))
            }
            AllocHeapOp::SyncHeld => {
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.sync_held.call_target(), &[m, kh, kp]))
            }
            AllocHeapOp::ArrayFilled => {
                let (_, len) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_filled.call_target(), &[m, len, vh, vp]))
            }
            AllocHeapOp::MapEntries => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_entries.call_target(), &[m, mh, mp]))
            }
            AllocHeapOp::MapEntryAt => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, idx) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_entry_at.call_target(), &[m, mh, mp, idx]))
            }
            AllocHeapOp::DeepCopy => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.deep_copy.call_target(), &[m, vh, vp]))
            }
        }
    }

    /// Lowers a zero-allocation, infallible in-place mutation [`InPlaceMutHeapOp`].
    ///
    /// Takes no `unwind` target and emits zero exception checks.
    fn lower_in_place_mut_heap_op(
        &mut self,
        sub: InPlaceMutHeapOp,
        args: &[ir::Value],
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            InPlaceMutHeapOp::ArrayPop => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_pop.call_target(), &[m, ah, ap]))
            }
            InPlaceMutHeapOp::ArrayClear => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_clear.call_target());
                let _ = self.builder.ins().call(fref, &[m, ah, ap]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::ArrayRemoveAt => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, idx) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_remove_at.call_target(), &[m, ah, ap, idx]))
            }
            InPlaceMutHeapOp::MapClear => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.map_clear.call_target());
                let _ = self.builder.ins().call(fref, &[m, mh, mp]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::BytesSort => {
                let (bh, bp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.bytes_sort.call_target());
                let _ = self.builder.ins().call(fref, &[m, bh, bp]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::FutureCancel => {
                let (fh, fp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.future_cancel.call_target());
                let call = self.builder.ins().call(fref, &[m, fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            InPlaceMutHeapOp::CancelTokenCancel => {
                let (th, tp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.cancel_token_cancel.call_target());
                let call = self.builder.ins().call(fref, &[m, th, tp]);
                let count = self.builder.inst_results(call)[0];
                Ok(self.int_val(count))
            }
            InPlaceMutHeapOp::PermitRelease => {
                let (ph, pp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.permit_release.call_target());
                let _ = self.builder.ins().call(fref, &[m, ph, pp]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::SyncExit => {
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.sync_exit.call_target());
                let _ = self.builder.ins().call(fref, &[m, kh, kp]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::PreserveErrorContext => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (dh, dp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.preserve_error_context.call_target());
                let _ = self.builder.ins().call(fref, &[m, sh, sp, dh, dp]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::CleanupBegin => {
                let (oh, op) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let fref = self.func_ref(rt.cleanup_begin.call_target());
                let call = self.builder.ins().call(fref, &[oh, op]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }
        }
    }

    /// Lowers an infallible GC-allocating in-place mutation [`InPlaceMutAllocHeapOp`].
    fn lower_in_place_mut_alloc_heap_op(
        &mut self,
        sub: InPlaceMutAllocHeapOp,
        args: &[ir::Value],
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            InPlaceMutAllocHeapOp::ArrayPush => {
                let arr = self.heap_arg(name, args, 0)?;
                let (ah, ap) = self.unpack_val(arr);
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_push.call_target());
                let _ = self.builder.ins().call(fref, &[m, ah, ap, vh, vp]);
                let (ah2, ap2) = self.unpack_val(arr);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah2, ap2]);
                let new_len = self.builder.inst_results(lcall)[0];
                Ok(self.int_val(new_len))
            }
            InPlaceMutAllocHeapOp::SyncEnter => {
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.sync_enter.call_target(), &[m, kh, kp]))
            }
            InPlaceMutAllocHeapOp::SemaphoreAdmit => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let permit_cls = self.optional_class_ptr(self.reach.concurrency_types.permit_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.semaphore_admit.call_target(), &[m, permit_cls, sh, sp]))
            }
        }
    }

    /// Lowers a fallible or suspending [`CallHeapOp`] from `Terminator::HeapCall`.
    fn lower_call_heap_op(
        &mut self,
        op: CallHeapOp,
        type_args: &[ir::Value],
        args: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            CallHeapOp::Fallible(sub) => {
                let v = self.lower_fallible_heap_op(sub, type_args, args, unwind)?;
                self.emit_exception_check(unwind);
                Ok(v)
            }
            CallHeapOp::Suspend(sub) => self.lower_suspend_heap_op(sub, args, unwind),
        }
    }

    /// Lowers a fallible (non-suspending) [`FallibleHeapOp`].
    ///
    /// The final exception check is emitted once by [`Self::lower_call_heap_op`];
    /// multi-step ops only emit intermediate checks between calls.
    fn lower_fallible_heap_op(
        &mut self,
        sub: FallibleHeapOp,
        type_args: &[ir::Value],
        args: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            FallibleHeapOp::StringFromUtf8 => {
                let (bh, bp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_from_utf8.call_target(), &[m, bh, bp]))
            }
            FallibleHeapOp::ArrayJoin => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.array_join.call_target(),
                    &[m, ah, ap, sh, sp],
                    unwind,
                ))
            }
            FallibleHeapOp::MapHas => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_has.call_target(),
                    &[m, mh, mp, kh, kp],
                    unwind,
                ))
            }
            FallibleHeapOp::MapGet => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_get_or_null.call_target(),
                    &[m, mh, mp, kh, kp],
                    unwind,
                ))
            }
            FallibleHeapOp::MapIndex => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_get.call_target(),
                    &[m, mh, mp, kh, kp],
                    unwind,
                ))
            }
            FallibleHeapOp::MapSet => {
                // Single-lookup `map_set_start` returns previous value (`NB-34`).
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_set.call_target(),
                    &[m, mh, mp, kh, kp, vh, vp],
                    unwind,
                ))
            }
            FallibleHeapOp::MapDelete => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_remove.call_target(),
                    &[m, mh, mp, kh, kp],
                    unwind,
                ))
            }
            FallibleHeapOp::BytesZeroes => {
                let (_, size) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_zeroes.call_target(), &[m, size]))
            }
            FallibleHeapOp::JsonDecode => {
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let ty_ptr = self.unpack_val(self.heap_arg(name, type_args, 0)?).1;
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse.call_target(),
                    &[m, sh, sp, ty_ptr],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonStringify => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_stringify.call_target(),
                    &[m, vh, vp, null_ty],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonFrom => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.emit_resumable_op_loop(
                    rt.json_stringify.call_target(),
                    &[m1, vh, vp, null_ty],
                    unwind,
                );
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self.load_type_ptr(&TypeKey::Unknown);
                let m2 = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse.call_target(),
                    &[m2, sh, sp, unknown_ty],
                    unwind,
                ))
            }
            FallibleHeapOp::ToJsonDefault => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.emit_resumable_op_loop(
                    rt.json_stringify_structural.call_target(),
                    &[m1, vh, vp, null_ty],
                    unwind,
                );
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self.load_type_ptr(&TypeKey::Unknown);
                let m2 = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse.call_target(),
                    &[m2, sh, sp, unknown_ty],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonTo => {
                let (jh, jp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.emit_resumable_op_loop(
                    rt.json_stringify.call_target(),
                    &[m1, jh, jp, null_ty],
                    unwind,
                );
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = self.unpack_val(self.heap_arg(name, type_args, 0)?).1;
                let m2 = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse.call_target(),
                    &[m2, sh, sp, ty_ptr],
                    unwind,
                ))
            }
            FallibleHeapOp::FromJsonStructuralDefault => {
                let (jh, jp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.emit_resumable_op_loop(
                    rt.json_stringify.call_target(),
                    &[m1, jh, jp, null_ty],
                    unwind,
                );
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = self.unpack_val(self.heap_arg(name, type_args, 0)?).1;
                let m2 = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse_structural.call_target(),
                    &[m2, sh, sp, ty_ptr],
                    unwind,
                ))
            }
            FallibleHeapOp::SemaphoreNew => {
                let (_, cap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let sem_cls = self.optional_class_ptr(self.reach.concurrency_types.semaphore_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.semaphore_new.call_target(), &[m, sem_cls, cap]))
            }
            FallibleHeapOp::ToStringDefault => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.value_to_string_default.call_target(),
                    &[m, vh, vp],
                    unwind,
                ))
            }
            FallibleHeapOp::StackTraceToString => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.stack_trace_to_string.call_target(), &[m, vh, vp]))
            }
            FallibleHeapOp::ErrorContextToString => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.error_context_to_string.call_target(),
                    &[m, vh, vp],
                    unwind,
                ))
            }
            FallibleHeapOp::ToStringPrimitive => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.value_to_string.call_target(),
                    &[m, vh, vp],
                    unwind,
                ))
            }
            FallibleHeapOp::EqualsStructuralDefault | FallibleHeapOp::EqualsEquals => {
                let (lh, lp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (rh, rp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.value_eq.call_target(),
                    &[m, lh, lp, rh, rp],
                    unwind,
                ))
            }
            FallibleHeapOp::ArrayInsert => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (ih, ip) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (_, idx) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_insert.call_target());
                let call = self.builder.ins().call(fref, &[m, ah, ap, ih, ip, idx]);
                let new_len = self.builder.inst_results(call)[0];
                Ok(self.int_val(new_len))
            }
            FallibleHeapOp::ArraySplice => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (_, start) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (_, count) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let (rh, rp) = self.unpack_val(self.heap_arg(name, args, 3)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_splice.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(fref, &[m, ah, ap, start, count, rh, rp]);
                Ok(self.null_val())
            }
            FallibleHeapOp::MapGetOrInsert => {
                let (mh, mp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (kh, kp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (dh, dp) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.map_get_or_insert.call_target(),
                    &[m, mh, mp, kh, kp, dh, dp],
                    unwind,
                ))
            }
            FallibleHeapOp::ArrayPrimitiveSort => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_primitive_sort.call_target(), &[m, ah, ap]))
            }
            FallibleHeapOp::CompareStructuralDefault => {
                let (lh, lp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (rh, rp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let ordering_enum = self.load_optional_enum_ptr(self.reach.ops_types.ordering_enum);
                let compare_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.compare_iface);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.compare_structural_default.call_target(),
                    &[m, ordering_enum, compare_iface, lh, lp, rh, rp],
                    unwind,
                ))
            }
            FallibleHeapOp::HashStructuralDefault => {
                let (vh, vp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (sh, sp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let hasher_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.hasher_iface);
                let equals_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.equals_iface);
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.hash_structural_default.call_target(),
                    &[m, hasher_iface, equals_iface, vh, vp, sh, sp],
                    unwind,
                ))
            }
            FallibleHeapOp::DispatchBinaryOp => {
                let (_, op_tag) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let (lh, lp) = self.unpack_val(self.heap_arg(name, args, 1)?);
                let (rh, rp) = self.unpack_val(self.heap_arg(name, args, 2)?);
                let slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    80,
                    3,
                ));
                let op_ifaces_ptr = self.builder.ins().stack_addr(types::I64, slot, 0);
                let mem = MemFlagsData::trusted();
                for (i, tid) in self
                    .reach
                    .ops_types
                    .binary_op_ifaces
                    .into_iter()
                    .enumerate()
                {
                    let ptr = self.load_optional_interface_ptr(tid);
                    #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                    let offset = (i * 8) as i32;
                    self.builder.ins().store(mem, ptr, op_ifaces_ptr, offset);
                }
                let m = self.mutator();
                Ok(self.emit_resumable_op_loop(
                    rt.dispatch_binary_op.call_target(),
                    &[m, op_ifaces_ptr, op_tag, lh, lp, rh, rp],
                    unwind,
                ))
            }
        }
    }

    /// Lowers a suspending [`SuspendHeapOp`] that may yield the current task.
    fn lower_suspend_heap_op(
        &mut self,
        sub: SuspendHeapOp,
        args: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            SuspendHeapOp::TaskReport => {
                let empty = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                let res = self.call_rt_out(rt.alloc_string.call_target(), &[m, empty, empty]);
                Ok(res)
            }
            SuspendHeapOp::TaskStack => Ok(self.null_val()),
            SuspendHeapOp::AwaitAny => {
                let (ah, ap) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(rt.await_any.call_target());
                let call = self.builder.ins().call(fref, &[ah, ap, shielded_imm]);
                let results = self.builder.inst_results(call);
                let idx_val = self.pack_val(results[0], results[1]);
                self.emit_exception_check(unwind);
                Ok(idx_val)
            }
            SuspendHeapOp::SyncWait => {
                let (th, tp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(rt.sync_atomic_wait.call_target());
                let call = self.builder.ins().call(fref, &[th, tp, shielded_imm]);
                let results = self.builder.inst_results(call);
                let res = self.pack_val(results[0], results[1]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SyncWaitPermit => {
                let (hh, hp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(rt.semaphore_wait_permit.call_target());
                let call = self.builder.ins().call(fref, &[hh, hp, shielded_imm]);
                let results = self.builder.inst_results(call);
                let res = self.pack_val(results[0], results[1]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SysSleep => {
                let (dh, dp) = self.unpack_val(self.heap_arg(name, args, 0)?);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(rt.sleep.call_target());
                let call = self.builder.ins().call(fref, &[dh, dp, shielded_imm]);
                let results = self.builder.inst_results(call);
                let res = self.pack_val(results[0], results[1]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SysCollectGarbage => {
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(rt.collect_garbage.call_target());
                let _ = self.builder.ins().call(fref, &[shielded_imm]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            SuspendHeapOp::CallHostValue => Ok(self.emit_unimplemented_native_stdlib(name, unwind)),
        }
    }

    /// Lowers a direct call to a BEP-092 `rust function` (bare scalar C ABI,
    /// marshaled `(ctx, argv, out)` sync / `//rust:gc` ABI, or direct-poll
    /// `(ctx, argv) -> *mut c_void` `//rust:async` ABI).
    fn lower_bep092_rust_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        eval_args: &[ir::Value],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let Some(&spec_idx) = self.reach.bep092_rust_fn_map.get(&fid) else {
            return Err(self.unsupported(
                "Bep092RustCall",
                format!(
                    "BEP-092 rust function FuncId({}) missing from reachable set",
                    fid.raw()
                ),
            ));
        };
        let spec = self.reach.bep092_rust_fns[spec_idx].clone();
        let call_target = self.symbols.bep092_rust_funcs[&fid].call_target();

        match spec.abi {
            Bep092CallAbi::BareScalar { params, ret } => {
                let mut call_args = Vec::with_capacity(params.len());
                for (i, kind) in params.into_iter().enumerate() {
                    let av = eval_args.get(i).copied().ok_or_else(|| {
                        self.unsupported(
                            "Bep092RustCall",
                            format!(
                                "missing argument {i} for bare-scalar rust fn `{}`",
                                spec.symbol_name
                            ),
                        )
                    })?;
                    let (_, pay) = self.unpack_val(av);
                    match kind {
                        Bep092ScalarKind::Int => call_args.push(pay),
                        Bep092ScalarKind::Float => {
                            let f =
                                self.builder
                                    .ins()
                                    .bitcast(types::F64, MemFlagsData::new(), pay);
                            call_args.push(f);
                        }
                        Bep092ScalarKind::Bool => {
                            let b = self.builder.ins().ireduce(types::I8, pay);
                            call_args.push(b);
                        }
                        Bep092ScalarKind::Null => unreachable!("Null excluded from bare params"),
                    }
                }
                let fref = self.func_ref(call_target);
                let call = self.builder.ins().call(fref, &call_args);
                let res = match ret {
                    Bep092ScalarKind::Int => {
                        let p = self.builder.inst_results(call)[0];
                        self.int_val(p)
                    }
                    Bep092ScalarKind::Float => {
                        let f = self.builder.inst_results(call)[0];
                        self.float_val(f)
                    }
                    Bep092ScalarKind::Bool => {
                        let b = self.builder.inst_results(call)[0];
                        self.bool_val(b)
                    }
                    Bep092ScalarKind::Null => self.null_val(),
                };
                Ok(res)
            }
            Bep092CallAbi::MarshaledSync { type_arity } => {
                let argv_ptr =
                    self.pack_bep092_argv(&spec.symbol_name, eval_args, type_arg_vals, type_arity)?;
                let out_slot = self.alloc_value_slot();
                let out_ptr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
                let w = self.mutator();
                let fref = self.func_ref(call_target);
                let _ = self.builder.ins().call(fref, &[w, argv_ptr, out_ptr]);
                self.emit_exception_check(unwind);
                Ok(self.load_value_from_slot(out_slot))
            }
            Bep092CallAbi::Async { type_arity } => {
                let argv_ptr =
                    self.pack_bep092_argv(&spec.symbol_name, eval_args, type_arg_vals, type_arity)?;
                let w = self.mutator();
                let start_fref = self.func_ref(call_target);
                let start_call = self.builder.ins().call(start_fref, &[w, argv_ptr]);
                let op_ptr = self.builder.inst_results(start_call)[0];
                self.emit_exception_check(unwind);

                // Optimistic immediate-completion fast path: if the start shim completed
                // synchronously (e.g., ready non-blocking `TcpStream._write_some` or
                // keep-alive `TcpStream._read`), it writes the result to
                // `worker.ext.async_fast_result` and returns null `op_ptr`, bypassing
                // `baml_rt_async_await` and `SwitchFrame` entirely!
                let fast_blk = self.builder.create_block();
                let slow_blk = self.builder.create_block();
                let done_blk = self.builder.create_block();
                self.builder.append_block_param(done_blk, types::I128);

                self.builder
                    .ins()
                    .brif(op_ptr, slow_blk, &[], fast_blk, &[]);

                self.builder.switch_to_block(fast_blk);
                self.builder.seal_block(fast_blk);
                let fast_off = i32::try_from(OS_WORKER_ASYNC_FAST_RESULT_OFFSET).unwrap();
                let fast_val = self.load_value_at(w, fast_off);
                let null_val = self.null_val();
                self.store_value_at(w, fast_off, null_val);
                self.builder.ins().jump(done_blk, &[fast_val.into()]);

                self.builder.switch_to_block(slow_blk);
                self.builder.seal_block(slow_blk);
                // Single stack-safe naked call: immediately switches to `OSWorker.scheduler_sp`
                // (8 MiB OS stack) BEFORE polling the Rust `Future` so `BexTaskStack` stays
                // 100% free of Rust frames and re-polls directly on `scheduler_sp` across wakeups!
                let native_rt = self
                    .symbols
                    .runtime
                    .native_abi
                    .as_ref()
                    .expect("native_abi runtime symbols declared");
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let await_fref = self.func_ref(native_rt.async_await.call_target());
                let call = self.builder.ins().call(await_fref, &[op_ptr, shielded_imm]);
                let results = self.builder.inst_results(call);
                let res_val = self.pack_val(results[0], results[1]);
                self.emit_exception_check(unwind);
                self.builder.ins().jump(done_blk, &[res_val.into()]);

                self.builder.switch_to_block(done_blk);
                self.builder.seal_block(done_blk);
                Ok(self.builder.block_params(done_blk)[0])
            }
        }
    }

    /// Packs `[eval_args..., type_arg_vals[..type_arity]...]` into a contiguous
    /// 16-byte-aligned stack buffer of `Value` slots for BEP-092 `argv`.
    fn pack_bep092_argv(
        &mut self,
        symbol_name: &str,
        eval_args: &[ir::Value],
        type_arg_vals: &[ir::Value],
        type_arity: usize,
    ) -> Result<ir::Value, UnsupportedMir> {
        let checked_type_args = if type_arity > 0 || !type_arg_vals.is_empty() {
            self.checked_call_type_args("Bep092TypeArgs", symbol_name, type_arity, type_arg_vals)?
        } else {
            &[]
        };
        let total = eval_args.len() + type_arity;
        if total == 0 {
            return Ok(self.builder.ins().iconst(types::I64, 0));
        }
        let slot = self.alloc_value_array_slot(total);
        let base = self.builder.ins().stack_addr(types::I64, slot, 0);
        let mem = MemFlagsData::trusted();
        let hdr_off = i32::try_from(VALUE_HEADER_OFFSET).unwrap();
        let pay_off = i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap();

        for (i, &av) in eval_args.iter().enumerate() {
            let off = i32::try_from(i * VALUE_SIZE).expect("argv offset fits i32");
            let (h, p) = self.unpack_val(av);
            self.builder.ins().store(mem, h, base, off + hdr_off);
            self.builder.ins().store(mem, p, base, off + pay_off);
        }
        for (ti, &tv) in checked_type_args.iter().enumerate() {
            let off =
                i32::try_from((eval_args.len() + ti) * VALUE_SIZE).expect("argv offset fits i32");
            let (h, p) = self.unpack_val(tv);
            self.builder.ins().store(mem, h, base, off + hdr_off);
            self.builder.ins().store(mem, p, base, off + pay_off);
        }
        Ok(base)
    }
}

struct PlainSpawnMatch {
    body_operand: Operand,
    future_ty_template: Option<TyTemplate>,
    skip_stmts: Vec<usize>,
}
