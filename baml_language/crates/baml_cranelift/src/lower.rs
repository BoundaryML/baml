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
        AggregateKind, BinOp, BlockId, CellId, Constant, IndexKind, Local, MirFunctionBody,
        MirFunctionKind, Operand, OperandKind, Place, RuntimeTy, Rvalue, StatementKind, SwitchKey,
        Terminator, TyTemplate, TypeTest, UnaryOp,
    },
};
use baml_mir_linker::LinkedMirProgram;
use baml_type::typetag;
use bex2_heap_types::{
    layout::{
        ARRAY_LEN_OFFSET, BOUND_METHOD_FN_PTR_OFFSET, BOUND_METHOD_RECEIVER_OFFSET,
        BYTES_LEN_OFFSET, CELL_VALUE_OFFSET, CLASS_GENERIC_COUNT_OFFSET, CLASS_HEADER_OFFSET,
        CLOSURE_CAPTURES_OFFSET, CLOSURE_FN_PTR_OFFSET, ENUM_VARIANT_DISCRIMINANT_OFFSET,
        FUTURE_READY, FUTURE_STATE_MASK, FUTURE_STATE_OFFSET, FUTURE_VALUE_OFFSET,
        INSTANCE_CLASS_OFFSET, INSTANCE_SLOTS_OFFSET, MAP_LEN_OFFSET,
        OS_WORKER_ALLOCATION_CURSOR_OFFSET, OS_WORKER_ALLOCATION_LIMIT_OFFSET,
        OS_WORKER_GLOBALS_PTR_OFFSET, OS_WORKER_HAS_EXCEPTION_OFFSET, OS_WORKER_STACK_LIMIT_OFFSET,
        OS_WORKER_THROWN_CONTEXT_OFFSET, OS_WORKER_THROWN_VALUE_OFFSET, RAW_FUNCTION_FN_PTR_OFFSET,
        STRING_BYTE_LEN_OFFSET, STRING_DATA_OFFSET, STRING_SLICE_BYTE_LEN_OFFSET, TUPLE_LEN_OFFSET,
        TUPLE_SLOTS_OFFSET, VALUE_HEADER_OFFSET, VALUE_PAYLOAD_OFFSET,
    },
    object::InstanceObject,
    value::{
        HEADER_PAYLOAD_MASK, HEADER_PAYLOAD_SHIFT, ObjectHeader, PANIC_BIT, TYPE_ID_MASK,
        VALUE_SIZE, tag,
    },
};
use cranelift_codegen::{
    ir::{
        self, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind,
        condcodes::{FloatCC, IntCC},
        types,
    },
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataId, FuncId as ClFuncId};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    RuntimeProfile, UnsupportedMir,
    reach::{
        CallValAbi, CompiledFuncKey, CompiledFuncSpec, RUNTIME_PANIC_DIV_BY_ZERO,
        RUNTIME_PANIC_NEG_SHIFT, RUNTIME_PANIC_TUPLE_OOB, ReachableSet, TypeKey,
        realized_ty_to_type_key, template_to_type_key,
    },
    symbols::{CompiledSymbols, internal_baml_sig, trampoline_sig},
};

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
        | Terminator::AwaitAny { target, unwind, .. } => {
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
            | Terminator::AwaitAny { .. }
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
    local_vars: Vec<Variable>,
    blocks: Vec<ir::Block>,

    func_refs: FxHashMap<ClFuncId, ir::FuncRef>,
    data_gvs: FxHashMap<DataId, ir::GlobalValue>,
    trampoline_sig_ref: Option<ir::SigRef>,
    safepoints: SafepointPlan,
    /// Per-function `I8` state tracking whether this frame currently holds a
    /// `+1` `task.shielded_depth` increment (only allocated if any block has `shielded == true`).
    shielded_var: Option<Variable>,
    /// `true` while lowering a `BasicBlock` with `shielded == true`.
    current_block_shielded: bool,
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

    fn func_ref(&mut self, cl_id: ClFuncId) -> ir::FuncRef {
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
            .iconst(types::I64, i64::from(tag::OMITTED));
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(h, z)
    }

    fn bool_val(&mut self, b_i8_or_i64: ir::Value) -> ir::Value {
        let pay = if self.builder.func.dfg.value_type(b_i8_or_i64) == types::I64 {
            b_i8_or_i64
        } else {
            self.builder.ins().uextend(types::I64, b_i8_or_i64)
        };
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::BOOL));
        self.pack_val(h, pay)
    }

    fn int_val(&mut self, n: ir::Value) -> ir::Value {
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::INT));
        self.pack_val(h, n)
    }

    fn float_val(&mut self, f: ir::Value) -> ir::Value {
        let bits = self
            .builder
            .ins()
            .bitcast(types::I64, MemFlagsData::new(), f);
        let h = self.builder.ins().iconst(types::I64, i64::from(tag::FLOAT));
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

    /// Atomically stores a 16-byte `Value` (`I128`) into a 16-byte-aligned,
    /// writable shared heap or global slot (`atomic_store.i128` with `relaxed`
    /// publication-safe ordering: `dmb ishst ; stp` on `AArch64` LSE2, bare
    /// `vmovdqa` on `x86_64` `+avx`).
    fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: ir::Value) {
        let addr = if byte_offset == 0 {
            base
        } else {
            self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
        };
        self.builder
            .ins()
            .atomic_store(MemFlagsData::trusted().with_relaxed(true), val, addr);
    }

    /// Calls a runtime `out: *mut Value` helper via its anchor stub and loads the result.
    fn call_rt_out(&mut self, cl_id: ClFuncId, args_without_out: &[ir::Value]) -> ir::Value {
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let mut args = Vec::with_capacity(args_without_out.len() + 1);
        args.extend_from_slice(args_without_out);
        args.push(out_addr);
        let fref = self.func_ref(cl_id);
        let _ = self.builder.ins().call(fref, &args);
        self.load_value_from_slot(out_slot)
    }

    fn lower_body(&mut self) -> Result<(), UnsupportedMir> {
        // 1. Pre-create Cranelift blocks for every MIR basic block + one prologue entry block.
        let prologue = self.builder.create_block();
        self.builder
            .append_block_params_for_function_params(prologue);
        for _ in 0..self.body.blocks.len() {
            self.blocks.push(self.builder.create_block());
        }

        // 2. Declare GC-tracked `I128` variables for frame type args and MIR locals.
        for _ in 0..self.spec.type_arity {
            let tvar = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(tvar);
            self.type_arg_vars.push(tvar);
        }
        for _ in 0..self.body.locals.len() {
            let var = self.builder.declare_var(types::I128);
            self.builder.declare_var_needs_stack_map(var);
            self.local_vars.push(var);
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

        // Initialize all locals to `Value::NULL` so every stack-map slot holds a valid Value.
        let null = self.null_val();
        for idx in 0..self.body.locals.len() {
            self.builder.def_var(self.local_vars[idx], null);
        }

        // Copy incoming arguments into `Local(1..=arity)`, boxing any unboxed
        // call-boundary scalar parameters into uniform GC-tracked `I128` locals.
        for p_idx in 0..self.spec.arity {
            let val = match self.spec.param_abis[p_idx] {
                CallValAbi::Boxed => {
                    let hdr = params[param_cursor];
                    let pay = params[param_cursor + 1];
                    param_cursor += 2;
                    self.pack_val(hdr, pay)
                }
                CallValAbi::Int => {
                    let pay = params[param_cursor];
                    param_cursor += 1;
                    self.int_val(pay)
                }
                CallValAbi::Float => {
                    let f = params[param_cursor];
                    param_cursor += 1;
                    self.float_val(f)
                }
                CallValAbi::Bool => {
                    let b = params[param_cursor];
                    param_cursor += 1;
                    self.bool_val(b)
                }
            };
            let local_idx = 1 + p_idx;
            if local_idx < self.local_vars.len() {
                self.builder.def_var(self.local_vars[local_idx], val);
            }
        }
        debug_assert_eq!(param_cursor, params.len());

        // Wrap any captured parameter in a fresh `CellObject` (matching VM preamble semantics).
        for p_idx in 0..self.spec.arity {
            let local_idx = 1 + p_idx;
            if local_idx < self.body.locals.len() && self.body.locals[local_idx].is_captured {
                let incoming = self.builder.use_var(self.local_vars[local_idx]);
                let (ih, ip) = self.unpack_val(incoming);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.builder.def_var(self.local_vars[local_idx], cell);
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

        let entry_bb = self.blocks[self.body.entry.0];
        self.builder.ins().jump(entry_bb, &[]);

        // 4. Lower every MIR basic block.
        for bb_idx in 0..self.body.blocks.len() {
            let mir_bb = &self.body.blocks[bb_idx];
            self.builder.switch_to_block(self.blocks[bb_idx]);
            self.current_block_shielded = mir_bb.shielded;
            self.emit_sync_shielded_state(mir_bb.shielded);
            let unwind = mir_bb.unwind;

            for stmt in &mir_bb.statements {
                self.lower_statement(&stmt.kind, unwind)?;
            }

            if let Some(term) = &mir_bb.terminator {
                self.lower_terminator(bb_idx, term, unwind)?;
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
        let _ = self.builder.ins().call(fref, &[w_slow]);
        self.emit_exception_check(None);
        self.builder.ins().jump(cont_bb, &[]);

        self.builder.switch_to_block(cont_bb);
    }

    /// 2-instruction loop backedge safepoint poll:
    /// tests the sign bit of `worker.stack_limit` (`limit < 0` signed -> cold call
    /// `baml_rt_safepoint_poll`). Poisoning `stack_limit = usize::MAX` sets bit 63
    /// without disturbing positive user-space stack limits, and `baml_rt_safepoint_poll`
    /// never throws `StackOverflow`.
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
        let _ = self.builder.ins().call(fref, &[w_slow]);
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

    /// Emits a check for `worker.header.has_exception != 0`. On exception,
    /// routes to `unwind_block` (loading `thrown_value` & `thrown_context` into
    /// its landing locals and clearing the exception flag) or returns early.
    fn emit_exception_check(&mut self, unwind_block: Option<BlockId>) {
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

    /// Transfers control on a known active exception to `unwind_block` or returns.
    fn emit_unwind_transfer(&mut self, unwind_block: Option<BlockId>) {
        if let Some(handler_id) = unwind_block {
            let mem = MemFlagsData::trusted();
            let m = self.mutator();
            let err_val =
                self.load_value_at(m, i32::try_from(OS_WORKER_THROWN_VALUE_OFFSET).unwrap());
            let ctx_val =
                self.load_value_at(m, i32::try_from(OS_WORKER_THROWN_CONTEXT_OFFSET).unwrap());
            if let Some(landing) = self.body.block(handler_id).landing {
                self.builder
                    .def_var(self.local_vars[landing.error_local.0], err_val);
                self.builder
                    .def_var(self.local_vars[landing.context_local.0], ctx_val);
            }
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
            self.builder.ins().jump(self.blocks[handler_id.0], &[]);
        } else {
            self.emit_leave_shielded_if_needed();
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
        unwind: Option<BlockId>,
    ) -> Result<(), UnsupportedMir> {
        match kind {
            StatementKind::Assign { destination, value } => {
                let val = self.lower_rvalue(value, unwind)?;
                self.write_place(destination, val, unwind)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init_val = if *carry_value {
                    let cell_val = self.builder.use_var(self.local_vars[local.0]);
                    let (_, cell_ptr) = self.unpack_val(cell_val);
                    self.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                } else {
                    self.null_val()
                };
                let (ih, ip) = self.unpack_val(init_val);
                let m = self.mutator();
                let cell =
                    self.call_rt_out(self.symbols.runtime.alloc_cell.call_target(), &[m, ih, ip]);
                self.builder.def_var(self.local_vars[local.0], cell);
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
                self.store_value_atomic(globals_ptr, slot_off, val);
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
                let iface_ptr = self.data_addr(self.symbols.interface_data[&iface.name]);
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
                            let fref = self.func_ref(self.symbols.runtime.eprintln.call_target());
                            let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                            self.emit_exception_check(unwind);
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
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match op {
            Operand::Copy(place) | Operand::Move(place) => self.read_place(place, unwind),
            Operand::Constant(c) => self.lower_constant(c),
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
                let h = self.builder.ins().iconst(types::I64, i64::from(tag::FLOAT));
                Ok(self.pack_val(h, bits))
            }
            Constant::String(s) => {
                let idx = self.reach.string_index(s);
                let ptr = self.data_addr(self.symbols.string_data[idx]);
                Ok(self.ptr_val(tag::STRING, ptr))
            }
            Constant::EnumVariant { enum_ref, index } => {
                let did = self.symbols.enum_variant_data[&(*enum_ref, *index)];
                let ptr = self.data_addr(did);
                Ok(self.ptr_val(tag::ENUM_VARIANT, ptr))
            }
            Constant::Function(fid) => {
                if let Some(&did) = self.symbols.raw_func_data.get(fid) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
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
                if !type_args.is_empty() {
                    return Err(self.unsupported(
                        "Constant::GenericFunction",
                        "specialized generic function values are not yet supported as first-class values in AOT",
                    ));
                }
                if let Some(&did) = self.symbols.raw_func_data.get(fid) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
                } else {
                    Err(self.unsupported(
                        "Constant::GenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", fid.raw()),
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
                // `i64` on the fast path; up to `i128` (what the runtime's bigint
                // arithmetic covers) as two halves. A wider literal used to become 0.
                if let Ok(n_i64) = i64::try_from(bi) {
                    let imm = self.builder.ins().iconst(types::I64, n_i64);
                    let m = self.mutator();
                    return Ok(self.call_rt_out(
                        self.symbols.runtime.bigint_from_i64.call_target(),
                        &[m, imm],
                    ));
                }
                let Ok(n) = i128::try_from(bi) else {
                    return Err(self
                        .unsupported("Constant::Bigint", "a bigint literal wider than 128 bits"));
                };
                // The low half's bits, read back as a signed immediate.
                #[allow(clippy::cast_possible_truncation)]
                let lo_bits = n.cast_unsigned() as u64;
                let lo = self.builder.ins().iconst(types::I64, lo_bits.cast_signed());
                #[allow(clippy::cast_possible_truncation)]
                let hi = self.builder.ins().iconst(types::I64, (n >> 64) as i64);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.bigint_from_i128_parts.call_target(),
                    &[m, lo, hi],
                ))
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
                    let off = TUPLE_SLOTS_OFFSET + field * VALUE_SIZE;
                    return self
                        .builder
                        .ins()
                        .iconst(types::I64, i64::try_from(off).unwrap());
                }
                _ => {}
            }
        }

        // General path: inspect tag at runtime. If `INSTANCE`, add `class.generic_count`.
        let (hdr, ptr) = self.unpack_val(base_val);
        let type_id = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let is_inst =
            self.builder
                .ins()
                .icmp_imm_s(IntCC::Equal, type_id, i64::from(tag::INSTANCE));

        let inst_bb = self.builder.create_block();
        let other_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        self.builder
            .ins()
            .brif(is_inst, inst_bb, &[], other_bb, &[]);

        self.builder.switch_to_block(inst_bb);
        let mem = MemFlagsData::trusted();
        let cls_ptr = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
        );
        let gcount32 = self.builder.ins().load(
            types::I32,
            mem,
            cls_ptr,
            i32::try_from(CLASS_GENERIC_COUNT_OFFSET).unwrap(),
        );
        let gcount = self.builder.ins().uextend(types::I64, gcount32);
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
            i64::try_from(TUPLE_SLOTS_OFFSET + field * VALUE_SIZE).unwrap(),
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
                let cell_val = self.builder.use_var(self.local_vars[l.0]);
                let (_, ptr) = self.unpack_val(cell_val);
                Ok(ptr)
            }
            CellId::Capture(idx) => {
                let cap_val = self.read_capture(idx)?;
                let (_, ptr) = self.unpack_val(cap_val);
                Ok(ptr)
            }
        }
    }

    fn read_capture(&mut self, idx: usize) -> Result<ir::Value, UnsupportedMir> {
        let Some(cvar) = self.closure_var else {
            return Err(self.unsupported("Place::Capture", "capture read in non-closure function"));
        };
        let clo_ptr = self.builder.use_var(cvar);
        let off = i32::try_from(CLOSURE_CAPTURES_OFFSET + idx * VALUE_SIZE).unwrap();
        Ok(self.load_value_atomic(clo_ptr, off))
    }

    fn read_place(
        &mut self,
        place: &Place,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        match place {
            Place::Local(l) => Ok(self.builder.use_var(self.local_vars[l.0])),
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
                let idx_val = self.builder.use_var(self.local_vars[index.0]);
                match kind {
                    IndexKind::Array => {
                        let (ah, ap) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        let m = self.mutator();
                        let res = self.call_rt_out(
                            self.symbols.runtime.array_get.call_target(),
                            &[m, ah, ap, idx_i64],
                        );
                        self.emit_exception_check(unwind);
                        Ok(res)
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let m = self.mutator();
                        let res = self.call_rt_out(
                            self.symbols.runtime.map_get.call_target(),
                            &[m, mh, mp, kh, kp],
                        );
                        self.emit_exception_check(unwind);
                        Ok(res)
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(VALUE_SIZE).unwrap());
                        let elem_off = self
                            .builder
                            .ins()
                            .iadd_imm_s(byte_off, i64::try_from(TUPLE_SLOTS_OFFSET).unwrap());
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        Ok(self.load_value_atomic(addr, 0))
                    }
                }
            }
        }
    }

    fn write_place(
        &mut self,
        place: &Place,
        val: ir::Value,
        unwind: Option<BlockId>,
    ) -> Result<(), UnsupportedMir> {
        match place {
            Place::Local(l) => {
                self.builder.def_var(self.local_vars[l.0], val);
                Ok(())
            }
            Place::Capture(idx) => {
                let Some(cvar) = self.closure_var else {
                    return Err(self.unsupported("Place::Capture", "capture write in non-closure"));
                };
                let clo_ptr = self.builder.use_var(cvar);
                let off = i32::try_from(CLOSURE_CAPTURES_OFFSET + idx * VALUE_SIZE).unwrap();
                self.store_value_atomic(clo_ptr, off, val);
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
                let idx_val = self.builder.use_var(self.local_vars[index.0]);
                match kind {
                    IndexKind::Array => {
                        let (ah, ap) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.array_set.call_target());
                        let _ = self.builder.ins().call(fref, &[m, ah, ap, idx_i64, vh, vp]);
                        self.emit_exception_check(unwind);
                        Ok(())
                    }
                    IndexKind::Map => {
                        let (mh, mp) = self.unpack_val(base_val);
                        let (kh, kp) = self.unpack_val(idx_val);
                        let (vh, vp) = self.unpack_val(val);
                        let m = self.mutator();
                        let fref = self.func_ref(self.symbols.runtime.map_set.call_target());
                        let _ = self.builder.ins().call(fref, &[m, mh, mp, kh, kp, vh, vp]);
                        self.emit_exception_check(unwind);
                        Ok(())
                    }
                    IndexKind::Tuple => {
                        let (_, base_ptr) = self.unpack_val(base_val);
                        let (_, idx_i64) = self.unpack_val(idx_val);
                        self.emit_tuple_bounds_check(base_ptr, idx_i64, unwind);
                        let byte_off = self
                            .builder
                            .ins()
                            .imul_imm_s(idx_i64, i64::try_from(VALUE_SIZE).unwrap());
                        let elem_off = self
                            .builder
                            .ins()
                            .iadd_imm_s(byte_off, i64::try_from(TUPLE_SLOTS_OFFSET).unwrap());
                        let addr = self.builder.ins().iadd(base_ptr, elem_off);
                        self.store_value_atomic(addr, 0, val);
                        Ok(())
                    }
                }
            }
        }
    }

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        unwind: Option<BlockId>,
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
                let is_om =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::OMITTED));
                Ok(self.bool_val(is_om))
            }
            Rvalue::Take(place) => self.read_place(place, unwind),
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => self.lower_binop(*op, *kind, left, right, unwind),
            Rvalue::UnaryOp { op, operand } => self.lower_unary(*op, operand, unwind),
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
                let (_, elem_ty_ptr) = self.unpack_val(elem_ty_val);
                let mut eval_elems = Vec::with_capacity(elems.len());
                for op in elems {
                    eval_elems.push(self.lower_operand(op, unwind)?);
                }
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
                let (_, k_ptr) = self.unpack_val(k_val);
                let (_, v_ptr) = self.unpack_val(v_val);
                let mut eval_entries = Vec::with_capacity(entries.len());
                for (k, v) in entries {
                    let kv = self.lower_operand(k, unwind)?;
                    let vv = self.lower_operand(v, unwind)?;
                    eval_entries.push((kv, vv));
                }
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
                    let fref = self.func_ref(self.symbols.runtime.map_set.call_target());
                    let _ = self.builder.ins().call(fref, &[m, mh, mp, kh, kp, vh, vp]);
                    self.emit_exception_check(unwind);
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
                    i32::try_from(ENUM_VARIANT_DISCRIMINANT_OFFSET).unwrap(),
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
                let lam_cfid = self
                    .reach
                    .lambda_func_id(root_fid, &child_path)
                    .ok_or_else(|| {
                        self.unsupported(
                            "Rvalue::MakeClosure",
                            format!("lambda {child_path:?} not found in reachable set"),
                        )
                    })?;
                let lam_type_arity = self.reach.funcs[lam_cfid.0 as usize].type_arity;
                let tramp_cl_id = self.symbols.trampolines[&lam_cfid];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);

                let mut eval_caps = Vec::with_capacity(captures.len() + lam_type_arity);
                for c in captures {
                    eval_caps.push(self.lower_operand(c, unwind)?);
                }
                // Append runtime TypeObject Values for generic closures at the tail of `captures`
                // so `Place::Capture(i)` indices remain unchanged and `build_trampoline` can
                // forward them into the lambda's `type_arg_vars`.
                if lam_type_arity > 0 {
                    let unknown_ptr = self.data_addr(
                        self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)],
                    );
                    let unknown_val = self.ptr_val(tag::TYPE, unknown_ptr);
                    for t_idx in 0..lam_type_arity {
                        let tv = if let Some(tmpl) = type_arg_templates.get(t_idx) {
                            self.eval_ty_template_val(tmpl, "Rvalue::MakeClosure")?
                        } else if let Some(&var) = self.type_arg_vars.get(t_idx) {
                            self.builder.use_var(var)
                        } else {
                            unknown_val
                        };
                        eval_caps.push(tv);
                    }
                }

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

                let frame_ptr = self.builder.ins().iconst(types::I64, 0);
                let layout_id = self.builder.ins().iconst(types::I32, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_closure.call_target(),
                    &[m, fn_ptr, frame_ptr, layout_id, caps_ptr, cap_count],
                ))
            }
            Rvalue::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                let cfid = self.reach.compiled_func_id(*func).ok_or_else(|| {
                    self.unsupported(
                        "Rvalue::MakeBoundMethod",
                        format!(
                            "target method FuncId({}) is not a compiled bytecode function",
                            func.raw()
                        ),
                    )
                })?;
                let target_spec = &self.reach.funcs[cfid.0 as usize];
                match frame {
                    baml_bcu::mir::BoundFrame::Explicit(ts) if !ts.is_empty() => {
                        return Err(self.unsupported(
                            "Rvalue::MakeBoundMethod",
                            "generic bound methods with explicit type arguments are not yet supported in AOT",
                        ));
                    }
                    baml_bcu::mir::BoundFrame::Receiver if target_spec.type_arity > 0 => {
                        return Err(self.unsupported(
                            "Rvalue::MakeBoundMethod",
                            "generic bound methods carrying receiver type frames are not yet supported in AOT",
                        ));
                    }
                    _ => {}
                }
                let tramp_cl_id = self.symbols.trampolines[&cfid];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);
                let recv = self.lower_operand(receiver, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let layout_id = self.builder.ins().iconst(types::I32, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_bound_method.call_target(),
                    &[m, fn_ptr, layout_id, rh, rp],
                ))
            }
            Rvalue::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                ..
            } => {
                let recv = self.lower_operand(receiver, unwind)?;
                let (rh, rp) = self.unpack_val(recv);
                let iface_ptr = self.data_addr(self.symbols.interface_data[&iface.name]);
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
                if !type_arg_templates.is_empty() {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        "runtime generic function instantiation with type arguments not yet supported in AOT",
                    ));
                }
                if let Some(&did) = self.symbols.raw_func_data.get(func) {
                    let ptr = self.data_addr(did);
                    Ok(self.ptr_val(tag::RAW_FUNCTION, ptr))
                } else {
                    Err(self.unsupported(
                        "Rvalue::MakeGenericFunction",
                        format!("function FuncId({}) has no RawFunctionObject", func.raw()),
                    ))
                }
            }
            Rvalue::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                if !type_arg_templates.is_empty() {
                    return Err(self.unsupported(
                        "Rvalue::MakeGenericFunctionFromValue",
                        "runtime generic function instantiation with type arguments not yet supported in AOT",
                    ));
                }
                self.lower_operand(value, unwind)
            }
            Rvalue::Uint8Array(bytes) => {
                let len = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(bytes.len()).unwrap());
                let data_ptr = if bytes.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else if let Ok(s) = std::str::from_utf8(bytes) {
                    let s_idx = self.reach.string_index(s);
                    let str_obj = self.data_addr(self.symbols.string_data[s_idx]);
                    self.builder
                        .ins()
                        .iadd_imm_s(str_obj, i64::try_from(STRING_DATA_OFFSET).unwrap())
                } else {
                    let slot = self.builder.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        u32::try_from(bytes.len()).expect("uint8array literal fits u32"),
                        0,
                    ));
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    let mem = MemFlagsData::trusted();
                    for (i, &b) in bytes.iter().enumerate() {
                        let byte_v = self.builder.ins().iconst(types::I8, i64::from(b));
                        self.builder
                            .ins()
                            .store(mem, byte_v, base, i32::try_from(i).unwrap());
                    }
                    base
                };
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.bytes_from_raw.call_target(),
                    &[m, data_ptr, len],
                ))
            }
            Rvalue::SatisfiesBound { .. } => Err(self.unsupported(
                "Rvalue::SatisfiesBound",
                "runtime bound check not yet supported",
            )),
            Rvalue::MakeVirtualBoundMethod { .. } => Err(self.unsupported(
                "Rvalue::MakeVirtualBoundMethod",
                "virtual bound methods not yet supported",
            )),
            Rvalue::MakeVirtualFunction { .. } => Err(self.unsupported(
                "Rvalue::MakeVirtualFunction",
                "virtual functions not yet supported",
            )),
            Rvalue::CurrentPackage => Err(self.unsupported(
                "Rvalue::CurrentPackage",
                "reflect.Package.current() not yet supported in AOT",
            )),
        }
    }

    fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[Operand],
        unwind: Option<BlockId>,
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
                        LocalTypeDecl::Class(cls) => {
                            let (pkg_idx, td) = self.program.type_def(*class);
                            let is_panic =
                                matches!(
                                    self.program.package(*pkg_idx).kind,
                                    baml_mir_linker::PackageKind::Language(
                                        baml_base::LangPackage::Baml
                                    )
                                ) && td.namespace.first().is_some_and(|n| n.as_str() == "panics");
                            (
                                cls.generic_param_count as usize,
                                cls.fields.len(),
                                cls.cleanup.is_some(),
                                is_panic,
                            )
                        }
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
                let alloc_size = InstanceObject::alloc_size(slot_count);
                let class_ptr = self.data_addr(self.symbols.class_data[class]);

                // Finalizable instances (or classes with cleanup hooks) and `RuntimeProfile::Checked`
                // go through the runtime slow path (`baml_rt_alloc_instance` registers cleanup
                // finalizers and fires `BAML_GC_STRESS=1` on every alloc).
                let inst_val =
                    if *finalizable || has_cleanup || self.profile == RuntimeProfile::Checked {
                        let m = self.mutator();
                        self.call_rt_out(
                            self.symbols.runtime.alloc_instance.call_target(),
                            &[m, class_ptr],
                        )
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

                        let mut obj_hdr = ObjectHeader::new(tag::INSTANCE);
                        if is_panic {
                            obj_hdr = obj_hdr.with_panic();
                        }
                        #[allow(clippy::cast_possible_wrap)]
                        let hdr_const = self.builder.ins().iconst(types::I64, obj_hdr.0 as i64);
                        self.builder.ins().store(mem, hdr_const, raw_ptr, 0);
                        self.builder.ins().store(
                            mem,
                            class_ptr,
                            raw_ptr,
                            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
                        );
                        self.ptr_val(tag::INSTANCE, raw_ptr)
                    };

                // Write `[generics ++ fields]` into ALL `slot_count` instance slots
                // (explicitly zero-initializing any unwritten trailing slots to `Value::NULL`
                // so Cheney GC never reads uninitialized memory).
                let (_, inst_ptr) = self.unpack_val(inst_val);
                let null = self.null_val();
                for gi in 0..generic_count {
                    let gval = eval_type_args.get(gi).copied().unwrap_or(null);
                    let off = i32::try_from(INSTANCE_SLOTS_OFFSET + gi * VALUE_SIZE).unwrap();
                    self.store_value_at(inst_ptr, off, gval);
                }
                for fi in 0..field_count {
                    let fval = eval_fields.get(fi).copied().unwrap_or(null);
                    let off =
                        i32::try_from(INSTANCE_SLOTS_OFFSET + (generic_count + fi) * VALUE_SIZE)
                            .unwrap();
                    self.store_value_at(inst_ptr, off, fval);
                }

                Ok(inst_val)
            }
            AggregateKind::Tuple { .. } => {
                let mut eval_elems = Vec::with_capacity(fields.len());
                for f in fields {
                    eval_elems.push(self.lower_operand(f, unwind)?);
                }
                let len_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
                let elems_ptr = if eval_elems.is_empty() {
                    self.builder.ins().iconst(types::I64, 0)
                } else {
                    let slot = self.alloc_value_array_slot(eval_elems.len());
                    let base = self.builder.ins().stack_addr(types::I64, slot, 0);
                    for (i, ev) in eval_elems.iter().enumerate() {
                        self.store_value_at(base, i32::try_from(i * VALUE_SIZE).unwrap(), *ev);
                    }
                    base
                };
                let m = self.mutator();
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_tuple.call_target(),
                    &[m, elems_ptr, len_val],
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
                let elem_ty_ptr = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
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
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let lv = self.lower_operand(left, unwind)?;
        let rv = self.lower_operand(right, unwind)?;

        match kind {
            OperandKind::Int => {
                let (_, l) = self.unpack_val(lv);
                let (_, r) = self.unpack_val(rv);
                match op {
                    BinOp::Add => {
                        let res = self.builder.ins().iadd(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::Sub => {
                        let res = self.builder.ins().isub(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::Mul => {
                        let res = self.builder.ins().imul(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitAnd => {
                        let res = self.builder.ins().band(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitOr => {
                        let res = self.builder.ins().bor(l, r);
                        Ok(self.int_val(res))
                    }
                    BinOp::BitXor => {
                        let res = self.builder.ins().bxor(l, r);
                        Ok(self.int_val(res))
                    }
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
                        self.emit_throw_static_msg(RUNTIME_PANIC_NEG_SHIFT, unwind);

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
                        Ok(self.int_val(res))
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
                        self.emit_throw_static_msg(RUNTIME_PANIC_DIV_BY_ZERO, unwind);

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
                        Ok(self.int_val(res))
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
                        Ok(self.bool_val(cmp))
                    }
                }
            }
            OperandKind::Float => {
                let (_, lp) = self.unpack_val(lv);
                let (_, rp) = self.unpack_val(rv);
                let l = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), lp);
                let r = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), rp);
                match op {
                    BinOp::Add => {
                        let res = self.builder.ins().fadd(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Sub => {
                        let res = self.builder.ins().fsub(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Mul => {
                        let res = self.builder.ins().fmul(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Div => {
                        let res = self.builder.ins().fdiv(l, r);
                        Ok(self.float_val(res))
                    }
                    BinOp::Mod => {
                        let fref = self.func_ref(self.symbols.runtime.fmod.call_target());
                        let call = self.builder.ins().call(fref, &[l, r]);
                        let rem = self.builder.inst_results(call)[0];
                        Ok(self.float_val(rem))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let cc = match op {
                            BinOp::Eq => FloatCC::Equal,
                            BinOp::Ne => FloatCC::NotEqual,
                            BinOp::Lt => FloatCC::LessThan,
                            BinOp::Le => FloatCC::LessThanOrEqual,
                            BinOp::Gt => FloatCC::GreaterThan,
                            BinOp::Ge => FloatCC::GreaterThanOrEqual,
                            _ => unreachable!(),
                        };
                        let cmp = self.builder.ins().fcmp(cc, l, r);
                        Ok(self.bool_val(cmp))
                    }
                    _ => Err(self.unsupported("BinaryOp(Float)", format!("{op:?}"))),
                }
            }
            OperandKind::Bool => {
                let (_, l) = self.unpack_val(lv);
                let (_, r) = self.unpack_val(rv);
                let lb = self.builder.ins().icmp_imm_s(IntCC::NotEqual, l, 0);
                let rb = self.builder.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                let cmp = match op {
                    BinOp::Eq => self.builder.ins().icmp(IntCC::Equal, lb, rb),
                    BinOp::Ne => self.builder.ins().icmp(IntCC::NotEqual, lb, rb),
                    _ => return Err(self.unsupported("BinaryOp(Bool)", format!("{op:?}"))),
                };
                Ok(self.bool_val(cmp))
            }
            OperandKind::String => {
                let (lh, lp) = self.unpack_val(lv);
                let (rh, rp) = self.unpack_val(rv);
                match op {
                    BinOp::Add => {
                        let m = self.mutator();
                        Ok(self.call_rt_out(
                            self.symbols.runtime.string_concat.call_target(),
                            &[m, lh, lp, rh, rp],
                        ))
                    }
                    BinOp::Eq => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        Ok(self.bool_val(eq))
                    }
                    BinOp::Ne => {
                        let fref = self.func_ref(self.symbols.runtime.string_eq.call_target());
                        let call = self.builder.ins().call(fref, &[lh, lp, rh, rp]);
                        let eq = self.builder.inst_results(call)[0];
                        let ne = self.builder.ins().icmp_imm_s(IntCC::Equal, eq, 0);
                        Ok(self.bool_val(ne))
                    }
                    _ => Err(self.unsupported("BinaryOp(String)", format!("{op:?}"))),
                }
            }
            OperandKind::Bigint => {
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
                        Ok(res)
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
                        Ok(self.bool_val(cmp))
                    }
                }
            }
        }
    }

    fn lower_unary(
        &mut self,
        op: UnaryOp,
        operand: &Operand,
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let v = self.lower_operand(operand, unwind)?;
        let (h, p) = self.unpack_val(v);
        match op {
            UnaryOp::Not => {
                let inv = self.builder.ins().icmp_imm_s(IntCC::Equal, p, 0);
                Ok(self.bool_val(inv))
            }
            UnaryOp::Neg(OperandKind::Int) => {
                let neg = self.builder.ins().ineg(p);
                Ok(self.int_val(neg))
            }
            UnaryOp::Neg(OperandKind::Float) => {
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p);
                let neg = self.builder.ins().fneg(f);
                Ok(self.float_val(neg))
            }
            UnaryOp::Neg(OperandKind::Bigint) => {
                let m = self.mutator();
                Ok(self.call_rt_out(self.symbols.runtime.bigint_neg.call_target(), &[m, h, p]))
            }
            UnaryOp::Neg(other) => Err(self.unsupported("UnaryOp::Neg", format!("{other}"))),
            UnaryOp::Truthy => {
                // Match `baml_compiler2_mir/src/optimize/values.rs`:
                // - Null -> false
                // - Bool / Int -> payload != 0
                // - Float -> f != 0.0 (true for NaN, false for ±0.0)
                // - String / StringSlice -> byte_len != 0
                // - All other values -> true
                let tid = self
                    .builder
                    .ins()
                    .band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                let mem = MemFlagsData::trusted();

                let null_bb = self.builder.create_block();
                let chk_scalar_bb = self.builder.create_block();
                let scalar_bb = self.builder.create_block();
                let chk_float_bb = self.builder.create_block();
                let float_bb = self.builder.create_block();
                let chk_str_bb = self.builder.create_block();
                let str_bb = self.builder.create_block();
                let chk_slice_bb = self.builder.create_block();
                let slice_bb = self.builder.create_block();
                let other_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.append_block_param(merge_bb, types::I8);

                let is_null =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::NULL));
                self.builder
                    .ins()
                    .brif(is_null, null_bb, &[], chk_scalar_bb, &[]);

                self.builder.switch_to_block(null_bb);
                let false_b = self.builder.ins().iconst(types::I8, 0);
                self.builder.ins().jump(merge_bb, &[false_b.into()]);

                self.builder.switch_to_block(chk_scalar_bb);
                let is_bool =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BOOL));
                let is_int = self
                    .builder
                    .ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::INT));
                let is_scalar = self.builder.ins().bor(is_bool, is_int);
                self.builder
                    .ins()
                    .brif(is_scalar, scalar_bb, &[], chk_float_bb, &[]);

                self.builder.switch_to_block(scalar_bb);
                let pay_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
                self.builder.ins().jump(merge_bb, &[pay_nz.into()]);

                self.builder.switch_to_block(chk_float_bb);
                let is_float =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::FLOAT));
                self.builder
                    .ins()
                    .brif(is_float, float_bb, &[], chk_str_bb, &[]);

                self.builder.switch_to_block(float_bb);
                let f = self
                    .builder
                    .ins()
                    .bitcast(types::F64, MemFlagsData::new(), p);
                let fzero = self.builder.ins().f64const(0.0);
                let f_nz = self.builder.ins().fcmp(FloatCC::NotEqual, f, fzero);
                self.builder.ins().jump(merge_bb, &[f_nz.into()]);

                self.builder.switch_to_block(chk_str_bb);
                let is_str =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::STRING));
                let is_ext_str = self.builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    tid,
                    i64::from(tag::EXTERNAL_STRING),
                );
                let is_direct_str = self.builder.ins().bor(is_str, is_ext_str);
                self.builder
                    .ins()
                    .brif(is_direct_str, str_bb, &[], chk_slice_bb, &[]);

                self.builder.switch_to_block(str_bb);
                let slen = self.builder.ins().load(
                    types::I64,
                    mem,
                    p,
                    i32::try_from(STRING_BYTE_LEN_OFFSET).unwrap(),
                );
                let slen_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, slen, 0);
                self.builder.ins().jump(merge_bb, &[slen_nz.into()]);

                self.builder.switch_to_block(chk_slice_bb);
                let is_slice =
                    self.builder
                        .ins()
                        .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::STRING_SLICE));
                self.builder
                    .ins()
                    .brif(is_slice, slice_bb, &[], other_bb, &[]);

                self.builder.switch_to_block(slice_bb);
                let sllen = self.builder.ins().load(
                    types::I64,
                    mem,
                    p,
                    i32::try_from(STRING_SLICE_BYTE_LEN_OFFSET).unwrap(),
                );
                let sllen_nz = self.builder.ins().icmp_imm_s(IntCC::NotEqual, sllen, 0);
                self.builder.ins().jump(merge_bb, &[sllen_nz.into()]);

                self.builder.switch_to_block(other_bb);
                let true_b = self.builder.ins().iconst(types::I8, 1);
                self.builder.ins().jump(merge_bb, &[true_b.into()]);

                self.builder.switch_to_block(merge_bb);
                let final_b = self.builder.block_params(merge_bb)[0];
                Ok(self.bool_val(final_b))
            }
        }
    }

    fn emit_tuple_bounds_check(
        &mut self,
        base_ptr: ir::Value,
        idx_i64: ir::Value,
        unwind: Option<BlockId>,
    ) {
        let len = self.builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            base_ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        let in_bounds = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedLessThan, idx_i64, len);
        let ok_bb = self.builder.create_block();
        let oob_bb = self.builder.create_block();
        self.builder.set_cold_block(oob_bb);
        self.builder.ins().brif(in_bounds, ok_bb, &[], oob_bb, &[]);

        self.builder.switch_to_block(oob_bb);
        self.emit_throw_static_msg(RUNTIME_PANIC_TUPLE_OOB, unwind);

        self.builder.switch_to_block(ok_bb);
    }

    fn emit_throw_static_msg(&mut self, msg: &str, unwind: Option<BlockId>) {
        // Every built-in panic message is registered in `reach::analyze`.
        let idx = *self
            .reach
            .string_map
            .get(msg)
            .expect("runtime panic message must be interned in reach::analyze");
        let s_ptr = self.data_addr(self.symbols.string_data[idx]);
        let data_ptr = self
            .builder
            .ins()
            .iadd_imm_s(s_ptr, i64::try_from(STRING_DATA_OFFSET).unwrap());
        let len_v = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(msg.len()).unwrap());
        let m = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.panic.call_target());
        let _ = self.builder.ins().call(fref, &[m, data_ptr, len_v]);
        self.emit_unwind_transfer(unwind);
    }

    /// Computes the `baml_type::typetag::*` `i64` tag of any runtime `Value`.
    fn emit_type_tag_i64(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());

        let inst_bb = self.builder.create_block();
        let other_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I64);

        let is_inst = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::INSTANCE));
        self.builder
            .ins()
            .brif(is_inst, inst_bb, &[], other_bb, &[]);

        // INSTANCE: read `class.header` bits 32..58 (`TypeDefId.raw()`) + CLASS_BASE.
        self.builder.switch_to_block(inst_bb);
        let mem = MemFlagsData::trusted();
        let cls_ptr = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
        );
        let cls_hdr = self.builder.ins().load(
            types::I64,
            mem,
            cls_ptr,
            i32::try_from(CLASS_HEADER_OFFSET).unwrap(),
        );
        let shifted = self
            .builder
            .ins()
            .ushr_imm_u(cls_hdr, i64::from(HEADER_PAYLOAD_SHIFT));
        let def_id = self
            .builder
            .ins()
            .band_imm_u(shifted, i64::try_from(HEADER_PAYLOAD_MASK).unwrap());
        let cls_tag = self.builder.ins().iadd_imm_s(def_id, typetag::CLASS_BASE);
        self.builder.ins().jump(merge_bb, &[cls_tag.into()]);

        // Non-instance: map runtime `tag::*` -> `baml_type::typetag::*`.
        self.builder.switch_to_block(other_bb);
        let mut res = self.builder.ins().iconst(types::I64, typetag::UNKNOWN);
        let pairs: &[(u32, i64)] = &[
            (tag::INT, typetag::INT),
            (tag::STRING, typetag::STRING),
            (tag::STRING_SLICE, typetag::STRING),
            (tag::EXTERNAL_STRING, typetag::STRING),
            (tag::BOOL, typetag::BOOL),
            (tag::NULL, typetag::NULL),
            (tag::FLOAT, typetag::FLOAT),
            (tag::ENUM_VARIANT, typetag::ENUM),
            (tag::ARRAY, typetag::LIST),
            (tag::MAP, typetag::MAP),
            (tag::CLOSURE, typetag::FUNCTION),
            (tag::BOUND_METHOD, typetag::FUNCTION),
            (tag::RAW_FUNCTION, typetag::FUNCTION),
            (tag::REALIZED_FUNCTION, typetag::FUNCTION),
            (tag::HOST_CLOSURE, typetag::FUNCTION),
            (tag::FUTURE, typetag::FUTURE),
            (tag::TYPE, typetag::TYPE),
            (tag::BYTES, typetag::UINT8ARRAY),
            (tag::BIGINT, typetag::BIGINT),
            (tag::TUPLE, typetag::TUPLE),
        ];
        for &(rt_tag, mir_tag) in pairs {
            let m = self
                .builder
                .ins()
                .icmp_imm_s(IntCC::Equal, tid, i64::from(rt_tag));
            let c = self.builder.ins().iconst(types::I64, mir_tag);
            res = self.builder.ins().select(m, c, res);
        }
        self.builder.ins().jump(merge_bb, &[res.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    fn emit_is_panic_bool(&mut self, val: ir::Value) -> ir::Value {
        let (hdr, ptr) = self.unpack_val(val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let is_heap = self.builder.ins().icmp_imm_u(
            IntCC::UnsignedGreaterThanOrEqual,
            tid,
            i64::from(tag::FIRST_HEAP_TAG),
        );

        let check_bb = self.builder.create_block();
        let false_bb = self.builder.create_block();
        let merge_bb = self.builder.create_block();
        self.builder.append_block_param(merge_bb, types::I8);
        self.builder
            .ins()
            .brif(is_heap, check_bb, &[], false_bb, &[]);

        self.builder.switch_to_block(check_bb);
        let obj_hdr = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), ptr, 0);
        #[allow(clippy::cast_possible_wrap)]
        let masked = self.builder.ins().band_imm_u(obj_hdr, PANIC_BIT as i64);
        let bit_set = self.builder.ins().icmp_imm_s(IntCC::NotEqual, masked, 0);
        self.builder.ins().jump(merge_bb, &[bit_set.into()]);

        self.builder.switch_to_block(false_bb);
        let z = self.builder.ins().iconst(types::I8, 0);
        self.builder.ins().jump(merge_bb, &[z.into()]);

        self.builder.switch_to_block(merge_bb);
        self.builder.block_params(merge_bb)[0]
    }

    /// Materializes a [`TyTemplate`] into a runtime `Value` (`tag::TYPE`).
    ///
    /// Resolves direct `TyTemplate::TypeArgRef(slot)` from the current frame's
    /// `type_arg_vars[slot]` and static ground templates from `.rodata`, while
    /// rejecting compound templates containing nested `TypeArgRef`s (which would
    /// require dynamic `TypeObject` allocation).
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
        // Note: compound templates containing `TypeArgRef` (e.g. `Success<T> | Failure<E>`)
        // map `TypeArgRef` to `TypeKey::Unknown` via `template_to_type_key`, matching `reach.rs`.
        let key = template_to_type_key(self.program, tmpl);
        let ptr = self.data_addr(self.symbols.type_data[self.reach.type_index(&key)]);
        Ok(self.ptr_val(tag::TYPE, ptr))
    }

    fn emit_type_test_bool(
        &mut self,
        val: ir::Value,
        test: &TypeTest,
    ) -> Result<ir::Value, UnsupportedMir> {
        let ty_ptr = match test {
            TypeTest::Class { class, args } => {
                let key = TypeKey::Class(
                    *class,
                    args.iter()
                        .map(|a| template_to_type_key(self.program, a))
                        .collect(),
                );
                self.data_addr(self.symbols.type_data[self.reach.type_index(&key)])
            }
            TypeTest::Enum(id) => {
                let key = TypeKey::Enum(*id);
                self.data_addr(self.symbols.type_data[self.reach.type_index(&key)])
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
        let tid = self
            .builder
            .ins()
            .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());
        let mem = MemFlagsData::trusted();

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

        let is_arr = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::ARRAY));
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
        let is_map = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::MAP));
        self.builder
            .ins()
            .brif(is_map, map_bb, &[], tup_check_bb, &[]);

        self.builder.switch_to_block(map_bb);
        let l =
            self.builder
                .ins()
                .load(types::I64, mem, ptr, i32::try_from(MAP_LEN_OFFSET).unwrap());
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(tup_check_bb);
        let is_tup = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::TUPLE));
        self.builder
            .ins()
            .brif(is_tup, tup_bb, &[], bytes_check_bb, &[]);

        self.builder.switch_to_block(tup_bb);
        let l = self.builder.ins().load(
            types::I64,
            mem,
            ptr,
            i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
        );
        self.builder.ins().jump(merge_bb, &[l.into()]);

        self.builder.switch_to_block(bytes_check_bb);
        let is_bytes = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BYTES));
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
        block_unwind: Option<BlockId>,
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
                let cond_val = self.lower_operand(condition, block_unwind)?;
                let (_, pay) = self.unpack_val(cond_val);
                let is_true = self.builder.ins().icmp_imm_s(IntCC::NotEqual, pay, 0);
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
                self.builder
                    .def_var(self.local_vars[destination.0], src_val);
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
                let disc_val = self.lower_operand(discriminant, block_unwind)?;
                let (_, disc_i64) = self.unpack_val(disc_val);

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
                let ret_val = self.builder.use_var(self.local_vars[0]);
                match self.spec.ret_abi {
                    CallValAbi::Boxed => {
                        let (rh, rp) = self.unpack_val(ret_val);
                        self.builder.ins().return_(&[rh, rp]);
                    }
                    CallValAbi::Int => {
                        let (_, rp) = self.unpack_val(ret_val);
                        self.builder.ins().return_(&[rp]);
                    }
                    CallValAbi::Float => {
                        let (_, rp) = self.unpack_val(ret_val);
                        let f = self
                            .builder
                            .ins()
                            .bitcast(types::F64, MemFlagsData::new(), rp);
                        self.builder.ins().return_(&[f]);
                    }
                    CallValAbi::Bool => {
                        let (_, rp) = self.unpack_val(ret_val);
                        let b = self.builder.ins().ireduce(types::I8, rp);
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
                let eff_unwind = (*unwind).or(block_unwind);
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
                                let tptr = self
                                    .data_addr(self.symbols.type_data[self.reach.type_index(&key)]);
                                vals.push(self.ptr_val(tag::TYPE, tptr));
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
                        if !type_arg_ops.is_empty() {
                            return Err(self.unsupported(
                                "Terminator::Call",
                                "indirect calls with runtime type arguments are not yet supported in AOT",
                            ));
                        }
                        let callee_val = self.lower_operand(other, eff_unwind)?;
                        Some(self.lower_indirect_call(callee_val, value_arg_ops, eff_unwind)?)
                    }
                };
                if let Some(res) = maybe_res {
                    self.write_place(destination, res, eff_unwind)?;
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
                let eff_unwind = (*unwind).or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];
                let callee_val = self.lower_operand(callee, eff_unwind)?;
                let res = self.lower_indirect_call(callee_val, value_arg_ops, eff_unwind)?;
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
                if *ntypeargs > 0 {
                    return Err(self.unsupported(
                        "Terminator::VirtualCall",
                        "virtual calls with runtime type arguments are not yet supported in AOT",
                    ));
                }
                let eff_unwind = (*unwind).or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];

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
                                    m.default.or(if idecl.methods.len() == 1 {
                                        idecl.structural_default.map(|(_, fid)| fid)
                                    } else {
                                        None
                                    })
                                })
                        } else {
                            None
                        }
                    };
                    for &rule_idx in rule_indices {
                        let rule = &self.program.impl_rules[rule_idx].1;
                        if let TyTemplate::Class(cid, _) = &rule.for_ty_pattern
                            && self.symbols.class_data.contains_key(cid)
                        {
                            // Inline class-pointer dispatch is ONLY sound when:
                            // 1. The class is non-generic (`generic_param_count == 0`),
                            // 2. There is at most one impl rule for `(iface, cid)` in
                            //    `rule_indices`, and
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
                                    matches!(
                                        &self.program.impl_rules[ri].1.for_ty_pattern,
                                        TyTemplate::Class(c, _) if c == cid
                                    )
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
                                        MirFunctionKind::Bytecode(_) => {
                                            self.reach.compiled_func_id(tfid).is_some_and(|cfid| {
                                                self.reach.funcs[cfid.as_usize()].type_arity == 0
                                            })
                                        }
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
                    let tid = self
                        .builder
                        .ins()
                        .band_imm_u(rh0, i64::try_from(TYPE_ID_MASK).unwrap());
                    let is_inst =
                        self.builder
                            .ins()
                            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::INSTANCE));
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
                        let target_cls = self.data_addr(self.symbols.class_data[&cid]);
                        let matched = self.builder.ins().icmp(IntCC::Equal, inst_cls, target_cls);
                        let hit_bb = self.builder.create_block();
                        let next_bb = self.builder.create_block();
                        self.builder.ins().brif(matched, hit_bb, &[], next_bb, &[]);

                        self.builder.switch_to_block(hit_bb);
                        let hit_val = self
                            .lower_direct_call_values(tfid, &[], &eval_args, eff_unwind, None)?
                            .expect("non-tail direct call returns value");
                        self.builder.ins().jump(merge_bb, &[hit_val.into()]);

                        self.builder.switch_to_block(next_bb);
                    }
                    self.builder.ins().jump(fallback_bb, &[]);

                    self.builder.switch_to_block(fallback_bb);
                    let fb_res = self.lower_virtual_call_resolve_and_invoke(
                        recv, &eval_args, *self_arg, iface.name, method_idx, eff_unwind,
                    );
                    self.builder.ins().jump(merge_bb, &[fb_res.into()]);

                    self.builder.switch_to_block(merge_bb);
                    merge_res
                } else {
                    self.lower_virtual_call_resolve_and_invoke(
                        recv, &eval_args, *self_arg, iface.name, method_idx, eff_unwind,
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
                let fref = self.func_ref(self.symbols.runtime.spawn_plan.call_target());
                let call = self.builder.ins().call(fref, &[ph, pp, packed_val]);
                let results = self.builder.inst_results(call);
                let fut_val = self.pack_val(results[0], results[1]);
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
                let eff_unwind = (*unwind).or(block_unwind);
                let fut_val = self.read_place(future, eff_unwind)?;
                let (fh, fp) = self.unpack_val(fut_val);

                // Inline fast path: acquire-load `future.state` and check
                // `(state & FUTURE_STATE_MASK) == FUTURE_READY`.
                //
                // Note on `FUTURE_OBSERVED_BIT`: `FUTURE_OBSERVED_BIT` is only needed
                // to suppress unobserved-error reporting on `FUTURE_ERROR` futures.
                // This inline fast path ONLY matches `FUTURE_READY` (and masks out
                // `FUTURE_OBSERVED_BIT` via `FUTURE_STATE_MASK` so re-awaiting a ready
                // future stays fast), while `FUTURE_ERROR`, `FUTURE_CANCELLED`, and
                // `FUTURE_PENDING` always take the cold `baml_rt_await_slow` path
                // which sets `FUTURE_OBSERVED_BIT`.
                let state_addr = self
                    .builder
                    .ins()
                    .iadd_imm_s(fp, i64::try_from(FUTURE_STATE_OFFSET).unwrap());
                let raw_state =
                    self.builder
                        .ins()
                        .atomic_load(types::I64, MemFlagsData::trusted(), state_addr);
                let status = self
                    .builder
                    .ins()
                    .band_imm_u(raw_state, i64::try_from(FUTURE_STATE_MASK).unwrap());
                let is_ready = self.builder.ins().icmp_imm_s(
                    IntCC::Equal,
                    status,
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
            Terminator::AwaitAny {
                futures,
                destination,
                target,
                unwind,
            } => {
                let eff_unwind = (*unwind).or(block_unwind);
                let futs_val = self.lower_operand(futures, eff_unwind)?;
                let (ah, ap) = self.unpack_val(futs_val);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let fref = self.func_ref(self.symbols.runtime.await_any.call_target());
                let call = self.builder.ins().call(fref, &[ah, ap, shielded_imm]);
                let results = self.builder.inst_results(call);
                let idx_val = self.pack_val(results[0], results[1]);
                self.emit_exception_check(eff_unwind);
                self.write_place(destination, idx_val, eff_unwind)?;
                self.builder.ins().jump(self.blocks[target.0], &[]);
            }
        }
        Ok(())
    }

    /// Dynamically resolves `baml.spawn.Plan<T, E>` slot indices (`body`,
    /// `semaphores`, `cancel_tokens`, `root`) from its `LocalClassDecl`, packing
    /// them into 4 x `u16` fields inside one `u64` for `baml_rt_spawn_plan`.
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

    fn optional_class_ptr(&mut self, tid: Option<TypeDefId>) -> ir::Value {
        if let Some(did) = tid.and_then(|t| self.symbols.class_data.get(&t).copied()) {
            self.data_addr(did)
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
        eff_unwind: Option<BlockId>,
    ) -> bool {
        if eff_unwind.is_some()
            || self.shielded_var.is_some()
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

    /// Lowers a direct `Terminator::Call`. Returns `Ok(None)` if lowered via
    /// `return_call` (which terminates the current block).
    fn lower_direct_call(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        value_arg_ops: &[Operand],
        unwind: Option<BlockId>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<ir::Value>, UnsupportedMir> {
        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }
        self.lower_direct_call_values(fid, type_arg_vals, &eval_args, unwind, tail_ctx)
    }

    /// Lowers a direct call to `fid` with already-evaluated `eval_args`.
    fn lower_direct_call_values(
        &mut self,
        fid: FuncId,
        type_arg_vals: &[ir::Value],
        eval_args: &[ir::Value],
        unwind: Option<BlockId>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<ir::Value>, UnsupportedMir> {
        let (_, lf) = self.program.func(fid);
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let cfid = self.reach.compiled_func_id(fid).ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Call",
                        format!("callee FuncId({}) missing from reachable set", fid.raw()),
                    )
                })?;
                let callee_spec = &self.reach.funcs[cfid.as_usize()];
                let mut call_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + (callee_spec.type_arity + callee_spec.arity) * 2,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    call_args.push(zero);
                }
                if callee_spec.type_arity > 0 {
                    let unknown_ptr = self.data_addr(
                        self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)],
                    );
                    let unknown_ty = self.ptr_val(tag::TYPE, unknown_ptr);
                    for ti in 0..callee_spec.type_arity {
                        let tv = type_arg_vals.get(ti).copied().unwrap_or(unknown_ty);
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
                let cl_id = self.symbols.internal_func_id(cfid);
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
            MirFunctionKind::Builtin { native_key, .. } => {
                // If a stdlib builtin has a BAML `loop_form` counterpart (e.g. `Array.map`
                // when compiled at O0 without inlining), call that directly.
                if let Some(loop_fid) = lf.body.loop_form
                    && self.reach.compiled_func_id(loop_fid).is_some()
                {
                    return self.lower_direct_call_values(
                        loop_fid,
                        type_arg_vals,
                        eval_args,
                        unwind,
                        tail_ctx,
                    );
                }
                let key = native_key.as_deref().unwrap_or("");
                self.lower_builtin_call(key, type_arg_vals, eval_args, unwind)
                    .map(Some)
            }
        }
    }

    /// Dispatches an indirect `CallValue` over `RAW_FUNCTION`, `REALIZED_FUNCTION`,
    /// `CLOSURE`, or `BOUND_METHOD` through uniform C-ABI `TrampolineFn`s.
    /// Resolves a virtual method's `TrampolineFn` pointer via synchronous
    /// `baml_rt_virtual_resolve` and invokes it directly via `call_indirect` so
    /// ZERO Rust frames sit on `BexTaskStack` when the target method suspends
    /// or migrates across `OSWorker`s.
    fn lower_virtual_call_resolve_and_invoke(
        &mut self,
        recv: ir::Value,
        eval_args: &[ir::Value],
        self_arg: usize,
        iface_id: TypeDefId,
        method_idx: u32,
        unwind: Option<BlockId>,
    ) -> ir::Value {
        let (rh, rp) = self.unpack_val(recv);
        let iface_ptr = self.data_addr(self.symbols.interface_data[&iface_id]);
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));
        let m_resolve = self.mutator();
        let fref = self.func_ref(self.symbols.runtime.virtual_resolve.call_target());
        let resolve_call = self
            .builder
            .ins()
            .call(fref, &[m_resolve, rh, rp, iface_ptr, midx_val]);
        let fn_ptr = self.builder.inst_results(resolve_call)[0];
        self.emit_exception_check(unwind);

        let extra_count = eval_args.len().saturating_sub(1);
        let total_argc = 1 + extra_count;
        let buf_slot = self.alloc_value_array_slot(total_argc);
        let buf_base = self.builder.ins().stack_addr(types::I64, buf_slot, 0);
        self.store_value_at(buf_base, 0, recv);
        let mut slot_i = 1usize;
        for (i, &av) in eval_args.iter().enumerate() {
            if i != self_arg {
                self.store_value_at(buf_base, i32::try_from(slot_i * VALUE_SIZE).unwrap(), av);
                slot_i += 1;
            }
        }
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let argc_val = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(total_argc).unwrap());
        let sig_ref = self.trampoline_sig_ref();
        let m_invoke = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            fn_ptr,
            &[m_invoke, buf_base, argc_val, out_addr],
        );
        self.emit_exception_check(unwind);
        self.load_value_at(out_addr, 0)
    }

    fn lower_indirect_call(
        &mut self,
        callee_val: ir::Value,
        value_arg_ops: &[Operand],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }

        let (ch, cp) = self.unpack_val(callee_val);
        let tid = self
            .builder
            .ins()
            .band_imm_u(ch, i64::try_from(TYPE_ID_MASK).unwrap());
        let mem = MemFlagsData::trusted();

        // Reserve a stack buffer big enough for `[prefix_arg, args...]` (max `eval_args.len() + 1`).
        let buf_slot = self.alloc_value_array_slot(eval_args.len() + 1);
        let buf_base = self.builder.ins().stack_addr(types::I64, buf_slot, 0);
        let out_slot = self.alloc_value_slot();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let sig_ref = self.trampoline_sig_ref();

        let clo_bb = self.builder.create_block();
        let bm_check_bb = self.builder.create_block();
        let bm_bb = self.builder.create_block();
        let raw_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();

        let is_clo = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::CLOSURE));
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
            i32::try_from(CLOSURE_FN_PTR_OFFSET).unwrap(),
        );
        let clo_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let m_clo = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            clo_fn,
            &[m_clo, buf_base, clo_argc, out_addr],
        );
        self.builder.ins().jump(done_bb, &[]);

        // BOUND_METHOD: `args = [bm.receiver, eval_args...]`
        self.builder.switch_to_block(bm_check_bb);
        let is_bm = self
            .builder
            .ins()
            .icmp_imm_s(IntCC::Equal, tid, i64::from(tag::BOUND_METHOD));
        self.builder.ins().brif(is_bm, bm_bb, &[], raw_bb, &[]);

        self.builder.switch_to_block(bm_bb);
        let recv = self.load_value_atomic(cp, i32::try_from(BOUND_METHOD_RECEIVER_OFFSET).unwrap());
        self.store_value_at(buf_base, 0, recv);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from((i + 1) * VALUE_SIZE).unwrap(), av);
        }
        let bm_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(BOUND_METHOD_FN_PTR_OFFSET).unwrap(),
        );
        let bm_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len() + 1).unwrap());
        let m_bm = self.mutator();
        let _ =
            self.builder
                .ins()
                .call_indirect(sig_ref, bm_fn, &[m_bm, buf_base, bm_argc, out_addr]);
        self.builder.ins().jump(done_bb, &[]);

        // RAW_FUNCTION / REALIZED_FUNCTION: `args = [eval_args...]`
        self.builder.switch_to_block(raw_bb);
        for (i, &av) in eval_args.iter().enumerate() {
            self.store_value_at(buf_base, i32::try_from(i * VALUE_SIZE).unwrap(), av);
        }
        let raw_fn = self.builder.ins().load(
            types::I64,
            mem,
            cp,
            i32::try_from(RAW_FUNCTION_FN_PTR_OFFSET).unwrap(),
        );
        let raw_argc = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(eval_args.len()).unwrap());
        let m_raw = self.mutator();
        let _ = self.builder.ins().call_indirect(
            sig_ref,
            raw_fn,
            &[m_raw, buf_base, raw_argc, out_addr],
        );
        self.builder.ins().jump(done_bb, &[]);

        self.builder.switch_to_block(done_bb);
        let res = self.load_value_from_slot(out_slot);
        self.emit_exception_check(unwind);
        Ok(res)
    }

    fn lower_builtin_call(
        &mut self,
        native_key: &str,
        type_args: &[ir::Value],
        args: &[ir::Value],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let fn_name = &self.spec.display_name;
        let arg = |idx: usize| -> Result<ir::Value, UnsupportedMir> {
            args.get(idx).copied().ok_or_else(|| UnsupportedMir {
                function: fn_name.clone(),
                construct: format!("BuiltinCall({native_key})"),
                detail: format!(
                    "expected at least {} argument(s), got {}",
                    idx + 1,
                    args.len()
                ),
            })
        };

        let rt = &self.symbols.runtime;

        match native_key {
            // ── Array builtins ────────────────────────────────────────────
            "baml.Array.length" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.array_len.call_target());
                let call = self.builder.ins().call(fref, &[ah, ap]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.Array.push" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let (vh, vp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.array_push.call_target());
                let _ = self.builder.ins().call(fref, &[m, ah, ap, vh, vp]);
                self.emit_exception_check(unwind);
                // `Array.push` returns the new array length.
                let (ah2, ap2) = self.unpack_val(arr);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah2, ap2]);
                let new_len = self.builder.inst_results(lcall)[0];
                Ok(self.int_val(new_len))
            }
            "baml.Array.pop" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.array_pop.call_target(), &[m, ah, ap]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Array.at" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let (_, idx_i64) = self.unpack_val(arg(1)?);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let neg_len = self.builder.ins().ineg(len);
                let ge_min =
                    self.builder
                        .ins()
                        .icmp(IntCC::SignedGreaterThanOrEqual, idx_i64, neg_len);
                let lt_max = self.builder.ins().icmp(IntCC::SignedLessThan, idx_i64, len);
                let ok = self.builder.ins().band(ge_min, lt_max);

                let in_bb = self.builder.create_block();
                let oob_bb = self.builder.create_block();
                let merge_bb = self.builder.create_block();
                self.builder.append_block_param(merge_bb, types::I128);
                self.builder.ins().brif(ok, in_bb, &[], oob_bb, &[]);

                self.builder.switch_to_block(in_bb);
                let (ah2, ap2) = self.unpack_val(arr);
                let m = self.mutator();
                let got = self.call_rt_out(rt.array_get.call_target(), &[m, ah2, ap2, idx_i64]);
                self.builder.ins().jump(merge_bb, &[got.into()]);

                self.builder.switch_to_block(oob_bb);
                let null = self.null_val();
                self.builder.ins().jump(merge_bb, &[null.into()]);

                self.builder.switch_to_block(merge_bb);
                let v = self.builder.block_params(merge_bb)[0];
                self.builder.declare_value_needs_stack_map(v);
                Ok(v)
            }
            "baml.Array.slice" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (_, start) = self.unpack_val(arg(1)?);
                let (_, end) = self.unpack_val(arg(2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_slice.call_target(), &[m, ah, ap, start, end]))
            }
            "baml.Array.join" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (sh, sp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.array_join.call_target(), &[m, ah, ap, sh, sp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Array.reverse" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_reverse.call_target(), &[m, ah, ap]))
            }
            "baml.Array.concat" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (bh, bp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_concat.call_target(), &[m, ah, ap, bh, bp]))
            }
            "baml.Array._copy" => {
                let arr = arg(0)?;
                let (ah, ap) = self.unpack_val(arr);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let zero = self.builder.ins().iconst(types::I64, 0);
                let (ah2, ap2) = self.unpack_val(arr);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.array_slice.call_target(), &[m, ah2, ap2, zero, len]))
            }
            "baml.Array._results" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let lref = self.func_ref(rt.array_len.call_target());
                let lcall = self.builder.ins().call(lref, &[ah, ap]);
                let len = self.builder.inst_results(lcall)[0];
                let elem_ty = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let m = self.mutator();
                let out = self.call_rt_out(rt.alloc_array.call_target(), &[m, len, elem_ty]);
                // Storage is already zeroed (`Value::NULL` per slot); set `out.len = len`.
                let (_, out_ptr) = self.unpack_val(out);
                self.builder.ins().store(
                    MemFlagsData::trusted(),
                    len,
                    out_ptr,
                    i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
                );
                Ok(out)
            }

            // ── Map builtins ──────────────────────────────────────────────
            "baml.Map.length" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.map_len.call_target());
                let call = self.builder.ins().call(fref, &[mh, mp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.Map.has" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.map_has.call_target());
                let call = self.builder.ins().call(fref, &[m, mh, mp, kh, kp]);
                let has = self.builder.inst_results(call)[0];
                Ok(self.bool_val(has))
            }
            "baml.Map.get" | "baml.json.field" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_get_or_null.call_target(), &[m, mh, mp, kh, kp]))
            }
            "baml.Map.index" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.map_get.call_target(), &[m, mh, mp, kh, kp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Map.set" => {
                let map = arg(0)?;
                let key = arg(1)?;
                let val = arg(2)?;
                let (mh, mp) = self.unpack_val(map);
                let (kh, kp) = self.unpack_val(key);
                // `Map.set` returns the previous value (or `null` if absent).
                let m1 = self.mutator();
                let prev =
                    self.call_rt_out(rt.map_get_or_null.call_target(), &[m1, mh, mp, kh, kp]);
                let (mh2, mp2) = self.unpack_val(map);
                let (kh2, kp2) = self.unpack_val(key);
                let (vh, vp) = self.unpack_val(val);
                let m2 = self.mutator();
                let fref = self.func_ref(rt.map_set.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(fref, &[m2, mh2, mp2, kh2, kp2, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(prev)
            }
            "baml.Map.delete" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let (kh, kp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.map_remove.call_target(), &[m, mh, mp, kh, kp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Map.keys" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_keys.call_target(), &[m, mh, mp]))
            }
            "baml.Map.values" => {
                let (mh, mp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.map_values.call_target(), &[m, mh, mp]))
            }

            // ── String builtins ───────────────────────────────────────────
            "baml.String.char_count" | "baml.String.length" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.string_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.String.byte_length" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.string_byte_len.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let len = self.builder.inst_results(call)[0];
                Ok(self.int_val(len))
            }
            "baml.String.slice" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let (_, start) = self.unpack_val(arg(1)?);
                let (_, end) = self.unpack_val(arg(2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_slice.call_target(), &[m, sh, sp, start, end]))
            }
            "baml.String.chars" => {
                let s_val = arg(0)?;
                let (sh, sp) = self.unpack_val(s_val);
                let lref = self.func_ref(rt.string_len.call_target());
                let lcall = self.builder.ins().call(lref, &[sh, sp]);
                let len = self.builder.inst_results(lcall)[0];
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m_arr = self.mutator();
                let arr = self.call_rt_out(rt.alloc_array.call_target(), &[m_arr, len, null_ty]);

                let idx_var = self.builder.declare_var(types::I64);
                let zero = self.builder.ins().iconst(types::I64, 0);
                self.builder.def_var(idx_var, zero);

                let loop_hdr = self.builder.create_block();
                let loop_body = self.builder.create_block();
                let loop_exit = self.builder.create_block();
                self.builder.ins().jump(loop_hdr, &[]);

                self.builder.switch_to_block(loop_hdr);
                let cur_i = self.builder.use_var(idx_var);
                let cond = self.builder.ins().icmp(IntCC::SignedLessThan, cur_i, len);
                self.builder
                    .ins()
                    .brif(cond, loop_body, &[], loop_exit, &[]);

                self.builder.switch_to_block(loop_body);
                let next_i = self.builder.ins().iadd_imm_s(cur_i, 1);
                let (sh2, sp2) = self.unpack_val(s_val);
                let m_sl = self.mutator();
                let ch = self.call_rt_out(
                    rt.string_slice.call_target(),
                    &[m_sl, sh2, sp2, cur_i, next_i],
                );
                let (ah, ap) = self.unpack_val(arr);
                let (ch_h, ch_p) = self.unpack_val(ch);
                let m_push = self.mutator();
                let push_ref = self.func_ref(rt.array_push.call_target());
                let _ = self
                    .builder
                    .ins()
                    .call(push_ref, &[m_push, ah, ap, ch_h, ch_p]);
                self.builder.def_var(idx_var, next_i);
                self.builder.ins().jump(loop_hdr, &[]);

                self.builder.switch_to_block(loop_exit);
                Ok(arr)
            }

            // ── Structural formatting & equality ──────────────────────────
            "baml._to_string_primitive" | "reflect.Type._to_string_impl" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.value_to_string.call_target(), &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Uint8Array._to_string_impl" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.bytes_to_string_lossy.call_target(), &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._to_string_default"
            | "baml.errors.StackTrace._to_string_impl"
            | "baml.errors.Context._to_string_impl" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.value_to_string_default.call_target(), &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._equals_structural_default" => {
                let (lh, lp) = self.unpack_val(arg(0)?);
                let (rh, rp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.value_eq.call_target());
                let call = self.builder.ins().call(fref, &[m, lh, lp, rh, rp]);
                let eq = self.builder.inst_results(call)[0];
                self.emit_exception_check(unwind);
                Ok(self.bool_val(eq))
            }
            "baml._cleanup_begin" => {
                let one = self.builder.ins().iconst(types::I64, 1);
                Ok(self.bool_val(one))
            }

            // ── JSON builtins ─────────────────────────────────────────────
            "baml.json.parse" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._decode" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m, sh, sp, ty_ptr]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._stringify" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                let res = self.call_rt_out(rt.json_stringify.call_target(), &[m, vh, vp, null_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._from" => {
                // Convert any BAML value (honoring custom `ToJson` hooks) to a dynamic `json` value.
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, vh, vp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._to_json_default" => {
                // Structural-only top-level conversion (bypasses top-level `to_json_fn`
                // so custom `ToJson` hooks can delegate without infinite recursion).
                let (vh, vp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(
                    rt.json_stringify_structural.call_target(),
                    &[m1, vh, vp, null_ty],
                );
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let unknown_ty = self
                    .data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)]);
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, unknown_ty]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.json._to" => {
                // Convert a dynamic `json` value into `T` (honoring custom `FromJson` hooks).
                let (jh, jp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, jh, jp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m2 = self.mutator();
                let res = self.call_rt_out(rt.json_parse.call_target(), &[m2, sh, sp, ty_ptr]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml._from_json_structural_default" => {
                // Structural-only top-level parse (bypasses top-level `from_json_fn`
                // so custom `FromJson` hooks can delegate without infinite recursion).
                let (jh, jp) = self.unpack_val(arg(0)?);
                let null_ty = self.builder.ins().iconst(types::I64, 0);
                let m1 = self.mutator();
                let s = self.call_rt_out(rt.json_stringify.call_target(), &[m1, jh, jp, null_ty]);
                self.emit_exception_check(unwind);
                let (sh, sp) = self.unpack_val(s);
                let ty_ptr = if let Some(&ta) = type_args.first() {
                    self.unpack_val(ta).1
                } else {
                    self.data_addr(self.symbols.type_data[self.reach.type_index(&TypeKey::Unknown)])
                };
                let m2 = self.mutator();
                let res = self.call_rt_out(
                    rt.json_parse_structural.call_target(),
                    &[m2, sh, sp, ty_ptr],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }

            // ── Core I/O, Sys & Env builtins ──────────────────────────────
            "baml.io.println" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.println.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            "baml.io.eprintln" => {
                let (vh, vp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.eprintln.call_target());
                let _ = self.builder.ins().call(fref, &[m, vh, vp]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            "baml.sys.collect_garbage" => {
                let m = self.mutator();
                let fref = self.func_ref(rt.collect.call_target());
                let _ = self.builder.ins().call(fref, &[m]);
                Ok(self.null_val())
            }
            "baml.sys.argv" => {
                let m = self.mutator();
                Ok(self.call_rt_out(rt.argv.call_target(), &[m]))
            }
            "baml.env.get" => {
                let (kh, kp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.env_get.call_target(), &[m, kh, kp]))
            }
            "baml.sys._sleep" => {
                let (dh, dp) = self.unpack_val(arg(0)?);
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

            // ── Future builtins (`baml.future.*`) ─────────────────────────
            "baml.future.Future.cancel" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.future_cancel.call_target());
                let call = self.builder.ins().call(fref, &[m, fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            "baml.future.Future.is_settled" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.future_is_settled.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            "baml.future.Future.is_cancelled" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.future_is_cancelled.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            "baml.future.Future.is_result" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.future_is_result.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            "baml.future.Future.is_error" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.future_is_error.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let res = self.builder.inst_results(call)[0];
                Ok(self.bool_val(res))
            }
            "baml.future.Future.state" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.future_state_enum);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.future_state.call_target(), &[m, cls_ptr, fh, fp]))
            }
            "baml.future.Future._id" => {
                let (fh, fp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.future_id.call_target());
                let call = self.builder.ins().call(fref, &[fh, fp]);
                let id = self.builder.inst_results(call)[0];
                Ok(self.int_val(id))
            }
            "baml.future._task_report" => {
                let empty = self.builder.ins().iconst(types::I64, 0);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.alloc_string.call_target(), &[m, empty, empty]))
            }
            "baml.future._task_stack" => Ok(self.null_val()),

            // ── CancelToken builtins (`baml.spawn.CancelToken.*`) ─────────
            "baml.spawn.CancelToken.new" => {
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.cancel_token_new.call_target(), &[m, cls_ptr]))
            }
            "baml.spawn.CancelToken.any" => {
                let (th, tp) = self.unpack_val(arg(0)?);
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.cancel_token_any.call_target(), &[m, cls_ptr, th, tp]))
            }
            "baml.spawn.CancelToken.cancel" => {
                let (th, tp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.cancel_token_cancel.call_target());
                let call = self.builder.ins().call(fref, &[m, th, tp]);
                let count = self.builder.inst_results(call)[0];
                Ok(self.int_val(count))
            }
            "baml.spawn.CancelToken.is_cancelled" => {
                let (th, tp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.cancel_token_is_cancelled.call_target());
                let call = self.builder.ins().call(fref, &[th, tp]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }

            // ── Semaphore & Permit builtins (`baml.sync.*`) ───────────────
            "baml.sync.Semaphore.new" => {
                let (_, cap) = self.unpack_val(arg(0)?);
                let sem_cls = self.optional_class_ptr(self.reach.concurrency_types.semaphore_class);
                let err_cls =
                    self.optional_class_ptr(self.reach.concurrency_types.invalid_arg_class);
                let m = self.mutator();
                let res =
                    self.call_rt_out(rt.semaphore_new.call_target(), &[m, sem_cls, err_cls, cap]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.sync.Semaphore.capacity" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.semaphore_capacity.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            "baml.sync.Semaphore.active_count" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.semaphore_active_count.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            "baml.sync.Semaphore.queued_count" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.semaphore_queued_count.call_target());
                let call = self.builder.ins().call(fref, &[sh, sp]);
                let v = self.builder.inst_results(call)[0];
                Ok(self.int_val(v))
            }
            "baml.sync.Semaphore._admit" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let permit_cls = self.optional_class_ptr(self.reach.concurrency_types.permit_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.semaphore_admit.call_target(), &[m, permit_cls, sh, sp]))
            }
            "baml.sync._admitted" => {
                let (hh, hp) = self.unpack_val(arg(0)?);
                let fref = self.func_ref(rt.semaphore_admitted.call_target());
                let call = self.builder.ins().call(fref, &[hh, hp]);
                let b = self.builder.inst_results(call)[0];
                Ok(self.bool_val(b))
            }
            "baml.sync._wait_permit" => {
                let (hh, hp) = self.unpack_val(arg(0)?);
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
            "baml.sync._permit" => {
                let (hh, hp) = self.unpack_val(arg(0)?);
                let permit_cls = self.optional_class_ptr(self.reach.concurrency_types.permit_class);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.semaphore_permit.call_target(), &[m, permit_cls, hh, hp]))
            }
            "baml.sync._release_permit" => {
                let (hh, hp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.semaphore_release_permit.call_target());
                let _ = self.builder.ins().call(fref, &[m, hh, hp]);
                Ok(self.null_val())
            }
            "baml.sync.Permit.release" => {
                let (ph, pp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.permit_release.call_target());
                let _ = self.builder.ins().call(fref, &[m, ph, pp]);
                Ok(self.null_val())
            }

            // ── baml.sync.atomic internals ────────────────────────────────
            "baml.sync._held" => {
                let (kh, kp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.sync_held.call_target(), &[m, kh, kp]))
            }
            "baml.sync._enter" => {
                let (kh, kp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.sync_enter.call_target(), &[m, kh, kp]))
            }
            "baml.sync._wait" => {
                let (th, tp) = self.unpack_val(arg(0)?);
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
            "baml.sync._exit" => {
                let (kh, kp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.sync_exit.call_target());
                let _ = self.builder.ins().call(fref, &[m, kh, kp]);
                Ok(self.null_val())
            }

            // ── Bigint builtins (`baml.Bigint.*`) ─────────────────────────
            "baml.Bigint.abs" => {
                let (bh, bp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bigint_abs.call_target(), &[m, bh, bp]))
            }
            "baml.Bigint.to_int" => {
                let (bh, bp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let fref = self.func_ref(rt.bigint_to_int.call_target());
                let call = self.builder.ins().call(fref, &[m, bh, bp]);
                let n = self.builder.inst_results(call)[0];
                self.emit_exception_check(unwind);
                Ok(self.int_val(n))
            }

            // ── Uint8Array & UTF-8 builtins ───────────────────────────────
            "baml.Uint8Array.length" => {
                let (_, bp) = self.unpack_val(arg(0)?);
                let len = self.builder.ins().load(
                    types::I64,
                    MemFlagsData::trusted(),
                    bp,
                    i32::try_from(BYTES_LEN_OFFSET).unwrap(),
                );
                Ok(self.int_val(len))
            }
            "baml.Uint8Array.zeroes" => {
                let (_, size) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.bytes_zeroes.call_target(), &[m, size]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            "baml.Uint8Array.concat" => {
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (bh, bp) = self.unpack_val(arg(1)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_concat.call_target(), &[m, ah, ap, bh, bp]))
            }
            "baml.Uint8Array.slice" => {
                let (bh, bp) = self.unpack_val(arg(0)?);
                let (_, start) = self.unpack_val(arg(1)?);
                let (_, end) = self.unpack_val(arg(2)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.bytes_slice.call_target(), &[m, bh, bp, start, end]))
            }
            "baml.String.to_utf8" => {
                let (sh, sp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                Ok(self.call_rt_out(rt.string_to_utf8.call_target(), &[m, sh, sp]))
            }
            "baml.String.from_utf8" => {
                let (bh, bp) = self.unpack_val(arg(0)?);
                let m = self.mutator();
                let res = self.call_rt_out(rt.string_from_utf8.call_target(), &[m, bh, bp]);
                self.emit_exception_check(unwind);
                Ok(res)
            }

            // ── Direct-Poll Async I/O Builtins (`bex2_io`) ────────────────
            key if crate::reach::is_bex2_io_builtin(key) => {
                self.lower_async_io_builtin(key, args, unwind)
            }

            other => Err(self.unsupported("BuiltinCall", format!("unsupported builtin `{other}`"))),
        }
    }

    /// Lowers a `bex2_io` (`$rust_io_function`) call using the compiled
    /// async-driver loop on `task.stack` (zero Rust frames across parks!):
    ///
    /// ```text
    /// op = baml_io_<op>_start(worker, class_ptrs..., args...)
    /// check has_exception -> unwind
    /// poll_bb:
    ///   status = baml_rt_async_poll(worker, op, &out_slot)
    ///   if status == 0 (DONE)  -> load out_slot
    ///   if status == 2 (THREW) -> unwind
    ///   baml_rt_io_wait(op, shielded_flag)
    ///   if worker.has_exception != 0 -> baml_rt_async_drop(op); unwind
    ///   jump poll_bb
    /// ```
    fn lower_async_io_builtin(
        &mut self,
        native_key: &str,
        args: &[ir::Value],
        unwind: Option<BlockId>,
    ) -> Result<ir::Value, UnsupportedMir> {
        let io = self.symbols.runtime.io.as_ref().ok_or_else(|| {
            self.unsupported(
                "AsyncIoBuiltin",
                format!("`{native_key}` reached lowering without needs_io_runtime"),
            )
        })?;

        let fn_name = &self.spec.display_name;
        let arg = |idx: usize| -> Result<ir::Value, UnsupportedMir> {
            args.get(idx).copied().ok_or_else(|| UnsupportedMir {
                function: fn_name.clone(),
                construct: format!("AsyncIoBuiltin({native_key})"),
                detail: format!(
                    "expected at least {} argument(s), got {}",
                    idx + 1,
                    args.len()
                ),
            })
        };

        let io_err_cls = self.optional_class_ptr(self.reach.io_types.io_error);
        let timeout_err_cls = self.optional_class_ptr(self.reach.io_types.timeout_error);
        let invalid_arg_cls = self.optional_class_ptr(self.reach.io_types.invalid_arg_error);
        let parse_err_cls = self.optional_class_ptr(self.reach.io_types.parse_error);
        let w = self.mutator();

        let (start_target, start_args): (ClFuncId, Vec<ir::Value>) = match native_key {
            // ── baml.fs ───────────────────────────────────────────────────
            "baml.fs.open" => {
                let target = io.fs_open_start.call_target();
                let file_cls = self.optional_class_ptr(self.reach.io_types.fs_file);
                let (ph, pp) = self.unpack_val(arg(0)?);
                let (mh, mp) = self.unpack_val(arg(1)?);
                (
                    target,
                    vec![w, file_cls, io_err_cls, invalid_arg_cls, ph, pp, mh, mp],
                )
            }
            "baml.fs.read" => {
                let target = io.fs_read_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, parse_err_cls, ph, pp])
            }
            "baml.fs.write" => {
                let target = io.fs_write_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                let (ch, cp) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, ph, pp, ch, cp])
            }
            "baml.fs.write_bytes" => {
                let target = io.fs_write_bytes_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                let (ch, cp) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, ph, pp, ch, cp])
            }
            "baml.fs.exists" => {
                let target = io.fs_exists_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.remove" => {
                let target = io.fs_remove_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.size" => {
                let target = io.fs_size_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.mkdir" => {
                let target = io.fs_mkdir_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                let (oh, op) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, ph, pp, oh, op])
            }
            "baml.fs.remove_dir" => {
                let target = io.fs_remove_dir_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.remove_dir_all" => {
                let target = io.fs_remove_dir_all_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.rename" => {
                let target = io.fs_rename_start.call_target();
                let (sh, sp) = self.unpack_val(arg(0)?);
                let (dh, dp) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, sh, sp, dh, dp])
            }
            "baml.fs.canonicalize" => {
                let target = io.fs_canonicalize_start.call_target();
                let (ph, pp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, ph, pp])
            }
            "baml.fs.baml.io.Read$for$File.read" => {
                let target = io.fs_file_read_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                let (_, limit) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, fh, fp, limit])
            }
            "baml.fs.baml.io.Read$for$File.bytes" => {
                let target = io.fs_file_bytes_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, fh, fp])
            }
            "baml.fs.baml.io.Write$for$File.write_some" => {
                let target = io.fs_file_write_some_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                let (dh, dp) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, fh, fp, dh, dp])
            }
            "baml.fs.baml.io.Write$for$File.flush" => {
                let target = io.fs_file_flush_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, fh, fp])
            }
            "baml.fs.File.close" => {
                let target = io.fs_file_close_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, fh, fp])
            }
            "baml.fs.File.seek_from" => {
                let target = io.fs_file_seek_from_start.call_target();
                let (fh, fp) = self.unpack_val(arg(0)?);
                let (wh, wp) = self.unpack_val(arg(1)?);
                let (_, offset) = self.unpack_val(arg(2)?);
                (
                    target,
                    vec![w, io_err_cls, invalid_arg_cls, fh, fp, wh, wp, offset],
                )
            }

            // ── baml.http ─────────────────────────────────────────────────
            "baml.http._fetch" => {
                let target = io.http_fetch_start.call_target();
                let resp_cls = self.optional_class_ptr(self.reach.io_types.http_response);
                let (uh, up) = self.unpack_val(arg(0)?);
                let (th, tp) = self.unpack_val(arg(1)?);
                let (ch, cp) = self.unpack_val(arg(2)?);
                (
                    target,
                    vec![
                        w,
                        resp_cls,
                        io_err_cls,
                        timeout_err_cls,
                        uh,
                        up,
                        th,
                        tp,
                        ch,
                        cp,
                    ],
                )
            }
            "baml.http._send" => {
                let target = io.http_send_start.call_target();
                let resp_cls = self.optional_class_ptr(self.reach.io_types.http_response);
                let (rh, rp) = self.unpack_val(arg(0)?);
                let (th, tp) = self.unpack_val(arg(1)?);
                let (ch, cp) = self.unpack_val(arg(2)?);
                (
                    target,
                    vec![
                        w,
                        resp_cls,
                        io_err_cls,
                        timeout_err_cls,
                        invalid_arg_cls,
                        rh,
                        rp,
                        th,
                        tp,
                        ch,
                        cp,
                    ],
                )
            }
            "baml.http.Response.text" => {
                let target = io.http_response_text_start.call_target();
                let (rh, rp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, timeout_err_cls, rh, rp])
            }
            "baml.http.Response.bytes" => {
                let target = io.http_response_bytes_start.call_target();
                let (rh, rp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, timeout_err_cls, rh, rp])
            }
            "baml.http.Response.new" => {
                let target = io.http_response_new_start.call_target();
                let resp_cls = self.optional_class_ptr(self.reach.io_types.http_response);
                let (_, status) = self.unpack_val(arg(0)?);
                let (hh, hp) = self.unpack_val(arg(1)?);
                let (bh, bp) = self.unpack_val(arg(2)?);
                (target, vec![w, resp_cls, status, hh, hp, bh, bp])
            }

            // ── baml.net ──────────────────────────────────────────────────
            "baml.net.TcpStream._connect" => {
                let target = io.net_tcp_connect_start.call_target();
                let stream_cls = self.optional_class_ptr(self.reach.io_types.net_tcp_stream);
                let (ah, ap) = self.unpack_val(arg(0)?);
                let (th, tp) = self.unpack_val(arg(1)?);
                (
                    target,
                    vec![w, stream_cls, io_err_cls, timeout_err_cls, ah, ap, th, tp],
                )
            }
            "baml.net.baml.io.Read$for$TcpStream.read" => {
                let target = io.net_tcp_read_start.call_target();
                let (sh, sp) = self.unpack_val(arg(0)?);
                let (_, limit) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, sh, sp, limit])
            }
            "baml.net.baml.io.Write$for$TcpStream.write_some" => {
                let target = io.net_tcp_write_some_start.call_target();
                let (sh, sp) = self.unpack_val(arg(0)?);
                let (dh, dp) = self.unpack_val(arg(1)?);
                (target, vec![w, io_err_cls, sh, sp, dh, dp])
            }
            "baml.net.TcpStream.close" => {
                let target = io.net_tcp_close_start.call_target();
                let (sh, sp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, sh, sp])
            }
            "baml.net.TcpListener.bind" => {
                let target = io.net_tcp_listener_bind_start.call_target();
                let listener_cls = self.optional_class_ptr(self.reach.io_types.net_tcp_listener);
                let (ah, ap) = self.unpack_val(arg(0)?);
                (target, vec![w, listener_cls, io_err_cls, ah, ap])
            }
            "baml.net.TcpListener.accept" => {
                let target = io.net_tcp_listener_accept_start.call_target();
                let stream_cls = self.optional_class_ptr(self.reach.io_types.net_tcp_stream);
                let (lh, lp) = self.unpack_val(arg(0)?);
                (target, vec![w, stream_cls, io_err_cls, lh, lp])
            }
            "baml.net.TcpListener.close" => {
                let target = io.net_tcp_listener_close_start.call_target();
                let (lh, lp) = self.unpack_val(arg(0)?);
                (target, vec![w, io_err_cls, lh, lp])
            }

            // ── baml.sys ──────────────────────────────────────────────────
            "baml.sys._shell" => {
                let target = io.sys_shell_start.call_target();
                let out_cls = self.optional_class_ptr(self.reach.io_types.sys_process_output);
                let (ch, cp) = self.unpack_val(arg(0)?);
                let (oh, op) = self.unpack_val(arg(1)?);
                (
                    target,
                    vec![
                        w,
                        out_cls,
                        io_err_cls,
                        timeout_err_cls,
                        invalid_arg_cls,
                        ch,
                        cp,
                        oh,
                        op,
                    ],
                )
            }
            "baml.sys._run" => {
                let target = io.sys_run_start.call_target();
                let out_cls = self.optional_class_ptr(self.reach.io_types.sys_process_output);
                let (ph, pp) = self.unpack_val(arg(0)?);
                let (ah, ap) = self.unpack_val(arg(1)?);
                let (oh, op) = self.unpack_val(arg(2)?);
                (
                    target,
                    vec![
                        w,
                        out_cls,
                        io_err_cls,
                        timeout_err_cls,
                        invalid_arg_cls,
                        ph,
                        pp,
                        ah,
                        ap,
                        oh,
                        op,
                    ],
                )
            }
            "baml.sys.pid" => (io.sys_pid_start.call_target(), vec![w]),
            "baml.sys.current_dir" => (io.sys_current_dir_start.call_target(), vec![w, io_err_cls]),
            "baml.sys.platform" => (io.sys_platform_start.call_target(), vec![w]),

            other => {
                return Err(self.unsupported(
                    "AsyncIoBuiltin",
                    format!("unsupported async I/O builtin `{other}`"),
                ));
            }
        };

        let start_fref = self.func_ref(start_target);
        let start_call = self.builder.ins().call(start_fref, &start_args);
        let op_ptr = self.builder.inst_results(start_call)[0];
        self.emit_exception_check(unwind);

        let poll_target = self
            .symbols
            .runtime
            .io
            .as_ref()
            .expect("io runtime symbols declared")
            .async_poll
            .call_target();
        let wait_target = self
            .symbols
            .runtime
            .io
            .as_ref()
            .expect("io runtime symbols declared")
            .io_wait
            .call_target();
        let drop_target = self
            .symbols
            .runtime
            .io
            .as_ref()
            .expect("io runtime symbols declared")
            .async_drop
            .call_target();

        let out_slot = self.alloc_value_slot();
        let poll_bb = self.builder.create_block();
        let not_done_bb = self.builder.create_block();
        let threw_bb = self.builder.create_block();
        let wait_bb = self.builder.create_block();
        let cancel_bb = self.builder.create_block();
        let done_bb = self.builder.create_block();
        self.builder.set_cold_block(threw_bb);
        self.builder.set_cold_block(cancel_bb);

        self.builder.ins().jump(poll_bb, &[]);

        // poll_bb: `status = baml_rt_async_poll(worker, op_ptr, &out_slot)`
        self.builder.switch_to_block(poll_bb);
        let w_poll = self.mutator();
        let out_addr = self.builder.ins().stack_addr(types::I64, out_slot, 0);
        let poll_fref = self.func_ref(poll_target);
        let poll_call = self
            .builder
            .ins()
            .call(poll_fref, &[w_poll, op_ptr, out_addr]);
        let status = self.builder.inst_results(poll_call)[0];
        let is_done = self.builder.ins().icmp_imm_s(IntCC::Equal, status, 0);
        self.builder
            .ins()
            .brif(is_done, done_bb, &[], not_done_bb, &[]);

        // not_done_bb: `status == 2 (THREW)` -> unwind, else `status == 1 (WAIT)` -> park
        self.builder.switch_to_block(not_done_bb);
        let is_threw = self.builder.ins().icmp_imm_s(IntCC::Equal, status, 2);
        self.builder
            .ins()
            .brif(is_threw, threw_bb, &[], wait_bb, &[]);

        // threw_bb: exception already set on worker and op_ptr already freed
        self.builder.switch_to_block(threw_bb);
        self.emit_unwind_transfer(unwind);

        // wait_bb: naked `baml_rt_io_wait(op_ptr, shielded_flag)` (zero Rust frames!)
        self.builder.switch_to_block(wait_bb);
        let shielded_imm = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(self.current_block_shielded));
        let wait_fref = self.func_ref(wait_target);
        let _ = self.builder.ins().call(wait_fref, &[op_ptr, shielded_imm]);
        // Re-read pinned `OSWorker` register after potential cross-worker migration!
        let w_after = self.mutator();
        let has_exc = self.builder.ins().load(
            types::I64,
            MemFlagsData::trusted(),
            w_after,
            i32::try_from(OS_WORKER_HAS_EXCEPTION_OFFSET).unwrap(),
        );
        let did_cancel = self.builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);
        self.builder
            .ins()
            .brif(did_cancel, cancel_bb, &[], poll_bb, &[]);

        // cancel_bb: drop in-flight AsyncOperation before unwinding Cancelled
        self.builder.switch_to_block(cancel_bb);
        let drop_fref = self.func_ref(drop_target);
        let _ = self.builder.ins().call(drop_fref, &[op_ptr]);
        self.emit_unwind_transfer(unwind);

        // done_bb: load result Value from `out_slot`
        self.builder.switch_to_block(done_bb);
        Ok(self.load_value_from_slot(out_slot))
    }
}
