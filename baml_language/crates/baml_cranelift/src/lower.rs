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
    ARRAY_LEN_OFFSET, ARRAY_PTR_OFFSET, ARRAY_SIZE, ARRAY_STORAGE_CAPACITY_OFFSET,
    ARRAY_STORAGE_DATA_OFFSET, ARRAY_TY_OFFSET, BOUND_METHOD_ENTRY_OFFSET,
    BOUND_METHOD_RECEIVER_OFFSET, BYTES_LEN_OFFSET, BYTES_TEXT_OFFSET, BigintOp, CARD_SHIFT,
    CELL_VALUE_OFFSET, CLOSURE_CAPTURES_OFFSET, CLOSURE_ENTRY_OFFSET, ENUM_VARIANT_INDEX_OFFSET,
    FUTURE_STATE_OFFSET, FUTURE_VALUE_OFFSET, HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET,
    HOOK_STEP_DONE, HOOK_STEP_FN_PTR_OFFSET, HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET,
    HOOK_STEP_STATE_OR_RESULT_OFFSET, HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET,
    HOOK_STEP_TYPE_ARGS_ARR_OFFSET, INSTANCE_CLASS_OFFSET, INSTANCE_IDENTITY_ID_OFFSET,
    INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET, INSTANCE_TYPE_TAG_OFFSET,
    LARGE_OBJECT_THRESHOLD, MAP_LEN_OFFSET, OBJECT_HEADER_FLAGS_OFFSET,
    OBJECT_HEADER_LAYOUT_OFFSET, OS_WORKER_ALLOCATION_CURSOR_OFFSET,
    OS_WORKER_ALLOCATION_LIMIT_OFFSET, OS_WORKER_ASYNC_FAST_RESULT_OFFSET,
    OS_WORKER_CARD_TABLE_BIAS_OFFSET, OS_WORKER_GLOBALS_PTR_OFFSET, OS_WORKER_HANDLING_CTX_OFFSET,
    OS_WORKER_HAS_EXCEPTION_OFFSET, OS_WORKER_STACK_LIMIT_OFFSET, OS_WORKER_THROWN_CONTEXT_OFFSET,
    OS_WORKER_THROWN_VALUE_OFFSET, PANIC_BIT, PREPARED_CALL_ARGS_ARG_COUNT_OFFSET,
    PREPARED_CALL_ARGS_ARGS_OFFSET, PREPARED_CALL_ARGS_SIZE,
    PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET, PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET,
    RAW_FUNCTION_ENTRY_OFFSET, RUST_INSTANCE_TYPE_TAG_OFFSET, RtTrap, TAG_OBJ_ARRAY, TAG_OBJ_CELL,
    TAG_OBJ_FUNCTION, TAG_OBJ_STRING, TAG_OBJ_TYPE, TUPLE_DATA_OFFSET, TUPLE_LEN_OFFSET,
    TUPLE_SLOT_SIZE, TUPLE_SLOT_VALUE_OFFSET, TYPE_ID_MASK, VALUE_HEADER_OFFSET,
    VALUE_PAYLOAD_OFFSET, VALUE_SIZE, WORD_SIZE, instance_alloc_size, truncate_enum_tag,
};
use bex2_heap_types::{
    FUTURE_READY, ObjectHeaderFlags, ObjectLayout, THIN_ARC_BYTES_DATA_OFFSET,
    THIN_ARC_STRONG_OFFSET, TruncatedTypeTag, TypeTag,
};
use cranelift_codegen::{
    ir::{
        self, AtomicRmwOp, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind,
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
/// `NoSafepoint::store_fresh_nursery_slot`; objects obtained from
/// `baml_rt_alloc_instance` (which may live in LOS or have clean cards) must
/// go through barriered `NoSafepoint::store_value_atomic`.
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

pub(crate) struct LoweredFunction {
    pub(crate) func: ir::Function,
    /// `I64` payloads produced by explicit known-scalar (`int`/`float`/`bool`)
    /// unboxing of an `I128` `Value`, exempted from GC-pointer taint in
    /// [`crate::gc_verify::verify_gc_safepoints`].
    #[cfg(any(debug_assertions, test))]
    pub(crate) known_scalar_values: rustc_hash::FxHashSet<ir::Value>,
    /// Calls that only write the `ExplicitSlot` they are given, never read what
    /// it held before, for [`crate::gc_verify::verify_gc_safepoints`].
    #[cfg(any(debug_assertions, test))]
    pub(crate) call_output_slots: rustc_hash::FxHashSet<(ir::Inst, ir::StackSlot)>,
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
) -> Result<LoweredFunction, UnsupportedMir> {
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
        #[cfg(any(debug_assertions, test))]
        known_scalar_values: rustc_hash::FxHashSet::default(),
        #[cfg(any(debug_assertions, test))]
        call_output_slots: rustc_hash::FxHashSet::default(),
    };

    lowerer.lower_body()?;
    #[cfg(any(debug_assertions, test))]
    let known_scalar_values = lowerer.known_scalar_values;
    #[cfg(any(debug_assertions, test))]
    let call_output_slots = lowerer.call_output_slots;

    // Pre-finalize SSA alias-resolution pass: ensure every resolved `I128`
    // (`Value`) in the function is registered in `stack_map_values` so no
    // GC-managed value can slip past Cranelift's safepoint spiller through
    // trivial-phi elimination / aliasing.
    resolve_and_register_stack_map_values(&mut builder);

    builder.finalize(frontend_config);
    Ok(LoweredFunction {
        func,
        #[cfg(any(debug_assertions, test))]
        known_scalar_values,
        #[cfg(any(debug_assertions, test))]
        call_output_slots,
    })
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

/// Type-level GC-rooting guard for MIR -> CLIF lowering.
///
/// [`GcVal`] wraps a GC-tracked 16-byte `Value` (`types::I128`) whose inner
/// `ir::Value` is private to this module, preventing `FuncLowerer` from
/// directly emitting `isplit` or retaining raw heap pointers across safepoints:
///
/// - Passing GC values or slices of GC values to calls goes through
///   `FuncLowerer::call_rt_*` / [`RtArg`], which performs every `isplit` and
///   `ExplicitSlot` spill back-to-back *immediately* before `ins().call` /
///   `ins().call_indirect`.
/// - Inline non-allocating IR fast paths enter [`FuncLowerer::no_safepoint`],
///   whose [`NoSafepoint`] handle does not expose allocating or safepoint ops.
/// - Known-scalar (`int`/`float`/`bool`) unboxes go through
///   `FuncLowerer::unpack_known_scalar`, which also registers the exempted
///   payload with [`crate::gc_verify::verify_gc_safepoints`].
mod gc_guard {
    #[cfg(any(debug_assertions, test))]
    use super::FxHashSet;
    use super::{
        ARRAY_PTR_OFFSET, ARRAY_STORAGE_DATA_OFFSET, CARD_SHIFT, FreshNurseryPtr, FunctionBuilder,
        HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET, HOOK_STEP_DONE, HOOK_STEP_FN_PTR_OFFSET,
        HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET, HOOK_STEP_STATE_OR_RESULT_OFFSET,
        HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET, HOOK_STEP_TYPE_ARGS_ARR_OFFSET,
        InstBuilder, IntCC, MemFlagsData, OBJECT_HEADER_LAYOUT_OFFSET,
        OS_WORKER_CARD_TABLE_BIAS_OFFSET, ObjectLayout, PREPARED_CALL_ARGS_SIZE, StackSlotData,
        StackSlotKind, TYPE_ID_MASK, TruncatedTypeTag, VALUE_HEADER_OFFSET, VALUE_PAYLOAD_OFFSET,
        VALUE_SIZE, Variable, ir, types,
    };

    /// Zero-cost newtype wrapping a GC-tracked 16-byte `Value` (`types::I128`).
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    #[repr(transparent)]
    pub(super) struct GcVal(ir::Value);

    impl GcVal {
        /// Wraps a newly produced `I128` `ir::Value` and registers it with
        /// Cranelift's GC stack-map tracker.
        #[inline]
        pub(super) fn from_tracked(builder: &mut FunctionBuilder<'_>, val: ir::Value) -> Self {
            debug_assert_eq!(builder.func.dfg.value_type(val), types::I128);
            builder.declare_value_needs_stack_map(val);
            Self(val)
        }

        /// Wraps an already GC-tracked `I128` SSA value (from a stack-mapped
        /// `I128` `Variable` or `I128` block parameter).
        #[inline]
        pub(super) fn from_existing(val: ir::Value) -> Self {
            Self(val)
        }

        /// Converts to a `BlockArg` for jumping to an `I128` block parameter.
        #[inline]
        pub(super) fn as_block_arg(self) -> ir::BlockArg {
            self.0.into()
        }

        /// Returns the raw `I128` `ir::Value` for storing into a stack-mapped
        /// `I128` `Variable` or `select.i128`.
        #[inline]
        pub(super) fn as_tracked_i128(self) -> ir::Value {
            self.0
        }
    }

    /// Typed call argument for runtime, trampoline, and internal BAML calls.
    #[derive(Clone, Copy)]
    pub(super) enum RtArg<'a> {
        /// Loads the pinned `mutator: *mut OSWorker` register right before the call.
        Mutator,
        /// Unpacks a GC-tracked `Value` into `(header: I64, payload: I64)`.
        Val(GcVal),
        /// Unpacks ONLY `payload: I64` (e.g. `*const TypeObject`) right before the call.
        Payload(GcVal),
        /// Allocates a fresh 16-byte-aligned `ExplicitSlot`, spills all `GcVal`s
        /// into it right before the call, and passes the base pointer (or `0` if empty).
        ValSlice(&'a [GcVal]),
        /// Like [`Self::ValSlice`], passing TWO args: `(ptr: I64, len: I64)`.
        ValSliceWithLen(&'a [GcVal]),
        /// Passes a non-GC scalar (`I64`, `I32`, `I8`, `F64`, or `.rodata` pointer).
        Raw(ir::Value),
    }

    #[inline]
    pub(super) fn pack_val(
        builder: &mut FunctionBuilder<'_>,
        hdr: ir::Value,
        pay: ir::Value,
    ) -> GcVal {
        let v = builder.ins().iconcat(hdr, pay);
        GcVal::from_tracked(builder, v)
    }

    #[inline]
    pub(super) fn unpack_known_scalar(
        builder: &mut FunctionBuilder<'_>,
        val: GcVal,
        #[cfg(any(debug_assertions, test))] known_scalar_values: &mut FxHashSet<ir::Value>,
    ) -> ir::Value {
        let (_, pay) = builder.ins().isplit(val.0);
        #[cfg(any(debug_assertions, test))]
        known_scalar_values.insert(pay);
        pay
    }

    #[inline]
    fn alloc_value_slot(builder: &mut FunctionBuilder<'_>) -> ir::StackSlot {
        builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(VALUE_SIZE).unwrap(),
            4,
        ))
    }

    /// Allocates a 16-byte-aligned `ExplicitSlot` buffer for call-populated
    /// `out: *mut Value` arrays (`virtual_resolve`).
    #[inline]
    pub(super) fn alloc_out_value_array_slot(
        builder: &mut FunctionBuilder<'_>,
        count: usize,
    ) -> ir::StackSlot {
        let bytes = u32::try_from(count.max(1) * VALUE_SIZE).expect("stack buffer fits u32");
        builder.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, bytes, 4))
    }

    #[inline]
    pub(super) fn load_value_from_slot(
        builder: &mut FunctionBuilder<'_>,
        slot: ir::StackSlot,
    ) -> GcVal {
        let addr = builder.ins().stack_addr(types::I64, slot, 0);
        load_value_at(builder, addr, 0)
    }

    #[inline]
    pub(super) fn load_value_at(
        builder: &mut FunctionBuilder<'_>,
        base: ir::Value,
        byte_offset: i32,
    ) -> GcVal {
        let mem = MemFlagsData::trusted();
        let h = builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        let p = builder.ins().load(
            types::I64,
            mem,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
        pack_val(builder, h, p)
    }

    #[inline]
    fn zero_value_slot(builder: &mut FunctionBuilder<'_>, addr: ir::Value) {
        let zero = builder.ins().iconst(types::I64, 0);
        let mem = MemFlagsData::trusted();
        builder
            .ins()
            .store(mem, zero, addr, i32::try_from(VALUE_HEADER_OFFSET).unwrap());
        builder.ins().store(
            mem,
            zero,
            addr,
            i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
    }

    #[inline]
    fn store_value_at(
        builder: &mut FunctionBuilder<'_>,
        base: ir::Value,
        byte_offset: i32,
        val: GcVal,
    ) {
        let (h, p) = builder.ins().isplit(val.0);
        let mem = MemFlagsData::trusted();
        builder.ins().store(
            mem,
            h,
            base,
            byte_offset + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
        );
        builder.ins().store(
            mem,
            p,
            base,
            byte_offset + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
        );
    }

    fn expand_rt_args(builder: &mut FunctionBuilder<'_>, args: &[RtArg<'_>]) -> Vec<ir::Value> {
        let mut raw = Vec::with_capacity(args.len() * 2);
        for &arg in args {
            match arg {
                RtArg::Mutator => {
                    raw.push(builder.ins().get_pinned_reg(types::I64));
                }
                RtArg::Val(v) => {
                    let (h, p) = builder.ins().isplit(v.0);
                    raw.push(h);
                    raw.push(p);
                }
                RtArg::Payload(v) => {
                    let (_, p) = builder.ins().isplit(v.0);
                    raw.push(p);
                }
                RtArg::ValSlice(vs) => {
                    if vs.is_empty() {
                        raw.push(builder.ins().iconst(types::I64, 0));
                    } else {
                        let slot = alloc_out_value_array_slot(builder, vs.len());
                        let base = builder.ins().stack_addr(types::I64, slot, 0);
                        for (i, &v) in vs.iter().enumerate() {
                            store_value_at(
                                builder,
                                base,
                                i32::try_from(i * VALUE_SIZE).expect("slice offset fits i32"),
                                v,
                            );
                        }
                        raw.push(base);
                    }
                }
                RtArg::ValSliceWithLen(vs) => {
                    if vs.is_empty() {
                        let z = builder.ins().iconst(types::I64, 0);
                        raw.push(z);
                        raw.push(z);
                    } else {
                        let slot = alloc_out_value_array_slot(builder, vs.len());
                        let base = builder.ins().stack_addr(types::I64, slot, 0);
                        for (i, &v) in vs.iter().enumerate() {
                            store_value_at(
                                builder,
                                base,
                                i32::try_from(i * VALUE_SIZE).expect("slice offset fits i32"),
                                v,
                            );
                        }
                        let n = builder
                            .ins()
                            .iconst(types::I64, i64::try_from(vs.len()).unwrap());
                        raw.push(base);
                        raw.push(n);
                    }
                }
                RtArg::Raw(r) => {
                    raw.push(r);
                }
            }
        }
        raw
    }

    pub(super) fn emit_call(
        builder: &mut FunctionBuilder<'_>,
        fref: ir::FuncRef,
        args: &[RtArg<'_>],
        is_tail: bool,
    ) -> ir::Inst {
        let raw = expand_rt_args(builder, args);
        if is_tail {
            builder.ins().return_call(fref, &raw)
        } else {
            builder.ins().call(fref, &raw)
        }
    }

    pub(super) fn emit_call_out(
        builder: &mut FunctionBuilder<'_>,
        fref: ir::FuncRef,
        args_without_out: &[RtArg<'_>],
    ) -> GcVal {
        let out_slot = alloc_value_slot(builder);
        let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
        zero_value_slot(builder, out_addr);
        let mut raw = expand_rt_args(builder, args_without_out);
        raw.push(out_addr);
        let _ = builder.ins().call(fref, &raw);
        load_value_from_slot(builder, out_slot)
    }

    /// Calls `baml_rt_call_{any,value}_prepare`, returning the trampoline pointer and the
    /// `PreparedCallArgs` slot it filled (only written when no exception was raised).
    pub(super) fn emit_call_prepare(
        builder: &mut FunctionBuilder<'_>,
        fref: ir::FuncRef,
        args_without_out: &[RtArg<'_>],
    ) -> (ir::Value, ir::StackSlot) {
        let slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(PREPARED_CALL_ARGS_SIZE).unwrap(),
            3,
        ));
        let mut raw = expand_rt_args(builder, args_without_out);
        raw.push(builder.ins().stack_addr(types::I64, slot, 0));
        let call = builder.ins().call(fref, &raw);
        (builder.inst_results(call)[0], slot)
    }

    pub(super) fn emit_call_indirect_trampoline(
        builder: &mut FunctionBuilder<'_>,
        sig_ref: ir::SigRef,
        fn_ptr: ir::Value,
        args_slice: &[GcVal],
        ta_ptr: ir::Value,
        nta: ir::Value,
    ) -> GcVal {
        let out_slot = alloc_value_slot(builder);
        let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
        zero_value_slot(builder, out_addr);
        let raw = expand_rt_args(
            builder,
            &[
                RtArg::Mutator,
                RtArg::ValSliceWithLen(args_slice),
                RtArg::Raw(out_addr),
                RtArg::Raw(ta_ptr),
                RtArg::Raw(nta),
            ],
        );
        let _ = builder.ins().call_indirect(sig_ref, fn_ptr, &raw);
        load_value_from_slot(builder, out_slot)
    }

    pub(super) fn emit_call_indirect_trampoline_raw(
        builder: &mut FunctionBuilder<'_>,
        sig_ref: ir::SigRef,
        fn_ptr: ir::Value,
        argv_ptr: ir::Value,
        argc: ir::Value,
        ta_ptr: ir::Value,
        nta: ir::Value,
    ) -> GcVal {
        let out_slot = alloc_value_slot(builder);
        let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
        zero_value_slot(builder, out_addr);
        let raw = expand_rt_args(
            builder,
            &[
                RtArg::Mutator,
                RtArg::Raw(argv_ptr),
                RtArg::Raw(argc),
                RtArg::Raw(out_addr),
                RtArg::Raw(ta_ptr),
                RtArg::Raw(nta),
            ],
        );
        let _ = builder.ins().call_indirect(sig_ref, fn_ptr, &raw);
        load_value_from_slot(builder, out_slot)
    }

    pub(super) fn emit_call_indirect_trampoline_with_targs(
        builder: &mut FunctionBuilder<'_>,
        sig_ref: ir::SigRef,
        fn_ptr: ir::Value,
        args_slice: &[GcVal],
        bound_ta: Option<(ir::Value, ir::Value)>,
        fallback_targs: &[GcVal],
    ) -> GcVal {
        let out_slot = alloc_value_slot(builder);
        let out_addr = builder.ins().stack_addr(types::I64, out_slot, 0);
        zero_value_slot(builder, out_addr);
        let (ta_ptr, nta) = if fallback_targs.is_empty() {
            bound_ta.unwrap_or_else(|| {
                let z = builder.ins().iconst(types::I64, 0);
                (z, z)
            })
        } else {
            let fb_slot = alloc_out_value_array_slot(builder, fallback_targs.len());
            let fb_base = builder.ins().stack_addr(types::I64, fb_slot, 0);
            for (i, &tv) in fallback_targs.iter().enumerate() {
                store_value_at(
                    builder,
                    fb_base,
                    i32::try_from(i * VALUE_SIZE).expect("targ offset fits i32"),
                    tv,
                );
            }
            let fb_len = builder
                .ins()
                .iconst(types::I64, i64::try_from(fallback_targs.len()).unwrap());
            if let Some((b_ptr, b_len)) = bound_ta {
                let has_bound = builder.ins().icmp_imm_s(IntCC::NotEqual, b_len, 0);
                let ptr = builder.ins().select(has_bound, b_ptr, fb_base);
                let len = builder.ins().select(has_bound, b_len, fb_len);
                (ptr, len)
            } else {
                (fb_base, fb_len)
            }
        };
        let raw = expand_rt_args(
            builder,
            &[
                RtArg::Mutator,
                RtArg::ValSliceWithLen(args_slice),
                RtArg::Raw(out_addr),
                RtArg::Raw(ta_ptr),
                RtArg::Raw(nta),
            ],
        );
        let _ = builder.ins().call_indirect(sig_ref, fn_ptr, &raw);
        load_value_from_slot(builder, out_slot)
    }

    pub(super) fn emit_resumable_op_loop(
        builder: &mut FunctionBuilder<'_>,
        start_fref: ir::FuncRef,
        resume_fref: ir::FuncRef,
        trampoline_sig_ref: ir::SigRef,
        args_without_step: &[RtArg<'_>],
    ) -> GcVal {
        let mem = MemFlagsData::trusted();
        let step_slot = builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            u32::try_from(HOOK_STEP_OUT_SIZE).unwrap(),
            4,
        ));
        let hook_out_slot = alloc_value_slot(builder);
        let step_addr = builder.ins().stack_addr(types::I64, step_slot, 0);
        let hook_out_addr = builder.ins().stack_addr(types::I64, hook_out_slot, 0);
        zero_value_slot(builder, hook_out_addr);

        let mut start_args = expand_rt_args(builder, args_without_step);
        start_args.push(step_addr);
        let start_call = builder.ins().call(start_fref, &start_args);
        let status0 = builder.inst_results(start_call)[0];

        let check_bb = builder.create_block();
        let done_load_bb = builder.create_block();
        let call_bb = builder.create_block();
        let ta_load_bb = builder.create_block();
        let ta_merge_bb = builder.create_block();
        let resume_bb = builder.create_block();
        let done_bb = builder.create_block();
        builder.set_cold_block(call_bb);
        builder.set_cold_block(ta_load_bb);
        builder.set_cold_block(ta_merge_bb);
        builder.set_cold_block(resume_bb);

        let status = builder.append_block_param(check_bb, types::I8);
        let ta_ptr_param = builder.append_block_param(ta_merge_bb, types::I64);
        let result_raw = builder.append_block_param(done_bb, types::I128);
        let result_val = GcVal::from_tracked(builder, result_raw);

        builder.ins().jump(check_bb, &[status0.into()]);

        builder.switch_to_block(check_bb);
        let is_done = builder
            .ins()
            .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_DONE));
        builder.ins().brif(is_done, done_load_bb, &[], call_bb, &[]);

        builder.switch_to_block(done_load_bb);
        let done_val = load_value_at(
            builder,
            step_addr,
            i32::try_from(HOOK_STEP_STATE_OR_RESULT_OFFSET).unwrap(),
        );
        builder.ins().jump(done_bb, &[done_val.as_block_arg()]);

        builder.switch_to_block(call_bb);
        let state_val = load_value_at(
            builder,
            step_addr,
            i32::try_from(HOOK_STEP_STATE_OR_RESULT_OFFSET).unwrap(),
        );
        let roots_val = load_value_at(
            builder,
            step_addr,
            i32::try_from(HOOK_STEP_ROOTS_OFFSET).unwrap(),
        );
        let fn_ptr = builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_FN_PTR_OFFSET).unwrap(),
        );
        let argc = builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_ARGC_OFFSET).unwrap(),
        );
        let args_ptr = builder
            .ins()
            .iadd_imm_s(step_addr, i64::try_from(HOOK_STEP_ARGS_OFFSET).unwrap());
        let ntypeargs = builder.ins().load(
            types::I64,
            mem,
            step_addr,
            i32::try_from(HOOK_STEP_TYPE_ARG_COUNT_OFFSET).unwrap(),
        );
        let type_args_arr = load_value_at(
            builder,
            step_addr,
            i32::try_from(HOOK_STEP_TYPE_ARGS_ARR_OFFSET).unwrap(),
        );
        let has_ta = builder.ins().icmp_imm_s(IntCC::NotEqual, ntypeargs, 0);
        let zero = builder.ins().iconst(types::I64, 0);
        builder
            .ins()
            .brif(has_ta, ta_load_bb, &[], ta_merge_bb, &[zero.into()]);

        builder.switch_to_block(ta_load_bb);
        let (_, ta_arr_ptr) = builder.ins().isplit(type_args_arr.0);
        let ta_storage = builder.ins().load(
            types::I64,
            mem,
            ta_arr_ptr,
            i32::try_from(ARRAY_PTR_OFFSET).unwrap(),
        );
        let ta_data = builder.ins().iadd_imm_s(
            ta_storage,
            i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap(),
        );
        builder.ins().jump(ta_merge_bb, &[ta_data.into()]);

        builder.switch_to_block(ta_merge_bb);
        zero_value_slot(builder, hook_out_addr);
        let m_call = builder.ins().get_pinned_reg(types::I64);
        let _ = builder.ins().call_indirect(
            trampoline_sig_ref,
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
        let hook_ret = load_value_from_slot(builder, hook_out_slot);
        let is_tail =
            builder
                .ins()
                .icmp_imm_s(IntCC::Equal, status, i64::from(HOOK_STEP_TAIL_CALL));
        builder
            .ins()
            .brif(is_tail, done_bb, &[hook_ret.as_block_arg()], resume_bb, &[]);

        builder.switch_to_block(resume_bb);
        let (sh, sp) = builder.ins().isplit(state_val.0);
        let (rh, rp) = builder.ins().isplit(roots_val.0);
        let (reth, retp) = builder.ins().isplit(hook_ret.0);
        let m_res = builder.ins().get_pinned_reg(types::I64);
        let resume_call = builder
            .ins()
            .call(resume_fref, &[m_res, sh, sp, rh, rp, reth, retp, step_addr]);
        let next_status = builder.inst_results(resume_call)[0];
        builder.ins().jump(check_bb, &[next_status.into()]);

        builder.switch_to_block(done_bb);
        result_val
    }

    /// Non-allocating IR scope handle passed to [`FuncLowerer::no_safepoint`].
    ///
    /// Deliberately exposes ONLY non-allocating IR operations and does NOT
    /// expose `FuncLowerer` or any allocating/safepoint call methods.
    pub(super) struct NoSafepoint<'a, 'b> {
        builder: &'b mut FunctionBuilder<'a>,
    }

    impl<'a, 'b> NoSafepoint<'a, 'b> {
        #[inline]
        pub(super) fn new(builder: &'b mut FunctionBuilder<'a>) -> Self {
            Self { builder }
        }

        #[inline]
        pub(super) fn unpack_val(&mut self, val: GcVal) -> (ir::Value, ir::Value) {
            self.builder.ins().isplit(val.0)
        }

        #[inline]
        pub(super) fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> GcVal {
            pack_val(self.builder, hdr, pay)
        }

        #[inline]
        pub(super) fn mutator(&mut self) -> ir::Value {
            self.builder.ins().get_pinned_reg(types::I64)
        }

        #[inline]
        pub(super) fn ins(&mut self) -> cranelift_frontend::FuncInstBuilder<'_, 'a> {
            self.builder.ins()
        }

        #[inline]
        pub(super) fn load_value_at(&mut self, base: ir::Value, byte_offset: i32) -> GcVal {
            load_value_at(self.builder, base, byte_offset)
        }

        #[inline]
        pub(super) fn store_value_at(&mut self, base: ir::Value, byte_offset: i32, val: GcVal) {
            store_value_at(self.builder, base, byte_offset, val);
        }

        /// Unbarriered slot initialization gated on [`FreshNurseryPtr`] (`NB-06`).
        #[inline]
        pub(super) fn store_fresh_nursery_slot(
            &mut self,
            base: FreshNurseryPtr,
            byte_offset: i32,
            val: GcVal,
        ) {
            store_value_at(self.builder, base.0, byte_offset, val);
        }

        #[inline]
        pub(super) fn load_value_atomic(&mut self, base: ir::Value, byte_offset: i32) -> GcVal {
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
            GcVal::from_tracked(self.builder, val)
        }

        #[inline]
        pub(super) fn store_value_atomic(&mut self, base: ir::Value, byte_offset: i32, val: GcVal) {
            let addr = if byte_offset == 0 {
                base
            } else {
                self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
            };
            self.builder.ins().atomic_store(
                MemFlagsData::trusted().with_relaxed(true),
                val.0,
                addr,
            );
            self.emit_card_mark(addr);
        }

        #[inline]
        pub(super) fn store_value_atomic_global(
            &mut self,
            base: ir::Value,
            byte_offset: i32,
            val: GcVal,
        ) {
            let addr = if byte_offset == 0 {
                base
            } else {
                self.builder.ins().iadd_imm_s(base, i64::from(byte_offset))
            };
            self.builder.ins().atomic_store(
                MemFlagsData::trusted().with_relaxed(true),
                val.0,
                addr,
            );
        }

        /// Stores a value known to be an `int`, `float` or `bool`. Nothing is
        /// behind such a value, so there are no writes to publish before it and
        /// no card to mark.
        #[inline]
        pub(super) fn store_scalar_atomic(&mut self, addr: ir::Value, val: GcVal) {
            let flags = MemFlagsData::trusted()
                .with_relaxed(true)
                .with_nopublish(true);
            self.builder.ins().atomic_store(flags, val.0, addr);
        }

        pub(super) fn emit_card_mark(&mut self, slot_addr: ir::Value) {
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

        pub(super) fn emit_is_object_with_layout(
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

        pub(super) fn create_block(&mut self) -> ir::Block {
            self.builder.create_block()
        }

        pub(super) fn switch_to_block(&mut self, block: ir::Block) {
            self.builder.switch_to_block(block);
        }

        pub(super) fn set_cold_block(&mut self, block: ir::Block) {
            self.builder.set_cold_block(block);
        }

        pub(super) fn append_block_param(&mut self, block: ir::Block, ty: ir::Type) -> ir::Value {
            self.builder.append_block_param(block, ty)
        }

        pub(super) fn block_params(&self, block: ir::Block) -> &[ir::Value] {
            self.builder.block_params(block)
        }

        pub(super) fn use_var(&mut self, var: Variable) -> ir::Value {
            self.builder.use_var(var)
        }
    }
}

use gc_guard::{GcVal, NoSafepoint, RtArg};

/// SSA result of lowering a MIR expression before deciding whether the destination
/// needs a boxed GC-tracked `I128` `Value` or an unboxed scalar register.
#[derive(Clone, Copy)]
enum LoweredVal {
    Boxed(GcVal),
    Int(ir::Value),
    Float(ir::Value),
    /// `types::I8` or `types::I64` (`0` or `1`).
    Bool(ir::Value),
}

/// The address of element `idx_i64` of an array, for a tear-free load or store.
///
/// Branches to `slow_bb` unless `base_val` is an `ObjectLayout::Array` and
/// `idx_i64` is non-negative and in bounds. Returns with the builder in the
/// block where the address is valid, which it is until the next safepoint.
///
/// An element load or store at the returned address needs no fence after the
/// snapshot. Every writer stores the elements, then `(len, storage)` as one
/// 16-byte store that rewrites both halves behind a publication barrier
/// (`dmb ishst; stp`, `stlxp`, or a TSO store). The element address depends on
/// the storage half of the snapshot, so on `AArch64` the address dependency, and
/// on x86-64 TSO, orders the element access after the snapshot. When only the
/// length changed, the storage half still comes from the same single-copy-atomic
/// 16-byte write as the length half, which the bounds check already relies on.
///
/// The layout is checked even if `known_list`: MIR can still give a value a
/// type it does not have (`retyping-copy` in the MIR contract is counted, not
/// asserted), and the fast path would read such an object as an array.
fn emit_array_slot_addr(
    ns: &mut NoSafepoint<'_, '_>,
    base_val: GcVal,
    known_list: bool,
    idx_i64: ir::Value,
    slow_bb: ir::Block,
) -> ir::Value {
    let (ah, ap) = ns.unpack_val(base_val);
    let is_array = if known_list {
        let layout = ns.ins().load(
            types::I8,
            MemFlagsData::trusted(),
            ap,
            i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
        );
        ns.ins()
            .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Array as u8))
    } else {
        ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array)
    };
    let bounds_bb = ns.create_block();
    ns.ins().brif(is_array, bounds_bb, &[], slow_bb, &[]);

    ns.switch_to_block(bounds_bb);

    // Wait-free 128-bit snapshot of `(len, storage_ptr)` (matches
    // `bex2_scheduler::snapshot_array_len_and_storage`).
    let len_ptr_addr = ns
        .ins()
        .iadd_imm_s(ap, i64::try_from(ARRAY_LEN_OFFSET).unwrap());
    let raw_lp = ns.ins().atomic_load(
        types::I128,
        MemFlagsData::trusted().with_relaxed(true),
        len_ptr_addr,
    );
    let (len_u64, storage_ptr) = ns.ins().isplit(raw_lp);
    let slot_bb = ns.create_block();
    let in_bounds = ns.ins().icmp(IntCC::UnsignedLessThan, idx_i64, len_u64);
    ns.ins().brif(in_bounds, slot_bb, &[], slow_bb, &[]);

    ns.switch_to_block(slot_bb);
    let byte_off = ns.ins().ishl_imm_u(idx_i64, 4);
    let elem_base = ns.ins().iadd_imm_s(
        storage_ptr,
        i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap(),
    );
    ns.ins().iadd(elem_base, byte_off)
}

/// Takes the container lock, bit 7 of the header flags byte at
/// `flags_addr`, and continues at `locked_bb`; a lock another thread holds
/// goes to `slow_bb` without it.
///
/// The lock is taken by an acquire compare-and-swap that stores the byte it
/// expects with bit 7 set, and expects a byte with bit 7 clear. It succeeds
/// only if the byte still holds that value, so it sets bit 7 from clear in one
/// atomic step and writes the other bits back unchanged: the same effect as the
/// runtime's `fetch_or(LOCKED, Acquire)` when that finds the lock free. The
/// expected byte comes from a plain load, which is only a guess: a stale or
/// changed byte makes the swap fail, and the loop retries with the byte the
/// swap returned. With `FEAT_LSE` this is `ldrb` and `casab`, which on Apple
/// cores runs a push loop faster than `ldsetab` does, though it is more
/// instructions.
fn emit_try_lock(
    ns: &mut NoSafepoint<'_, '_>,
    flags_addr: ir::Value,
    slow_bb: ir::Block,
    locked_bb: ir::Block,
) {
    const LOCKED: u8 = ObjectHeaderFlags::LOCKED.bits();
    let mem = MemFlagsData::trusted();
    let check_bb = ns.create_block();
    let expected = ns.append_block_param(check_bb, types::I8);
    let swap_bb = ns.create_block();
    let first = ns.ins().load(types::I8, mem, flags_addr, 0);
    ns.ins().jump(check_bb, &[first.into()]);

    ns.switch_to_block(check_bb);
    let held = ns.ins().band_imm_u(expected, i64::from(LOCKED));
    ns.ins().brif(held, slow_bb, &[], swap_bb, &[]);

    ns.switch_to_block(swap_bb);
    let locked = ns.ins().bor_imm_u(expected, i64::from(LOCKED));
    let found = ns
        .ins()
        .atomic_cas(mem.with_acquire(true), flags_addr, expected, locked);
    let swapped = ns.ins().icmp(IntCC::Equal, found, expected);
    ns.ins()
        .brif(swapped, locked_bb, &[], check_bb, &[found.into()]);
}

/// `bytes[idx] = val` for a `uint8array` in bounds, as `array_set` does it:
/// under the container lock, and only while the backing bytes are not shared.
///
/// The lock is what keeps a shared buffer unchanged. A native that borrows a
/// `uint8array` clones its `ThinArc` under the lock and reads the bytes as a
/// plain `&[u8]` (`BytesLease`), so a writer must see the clone and copy the
/// buffer instead of writing into it, and the clone must not happen between a
/// writer's check and its store. Taking the lock, checking that the strong
/// count is one (an acquire load, so a lease dropped on another thread
/// finished its reads first), storing the byte and releasing the lock is that
/// protocol. A shared buffer, a held lock, a value that is not an `int`, an
/// index out of bounds or an object that is not a `uint8array` goes to
/// `slow_bb` with the lock released. `payload` is the `int` when the value is
/// known to be one.
///
/// The byte store is a release store, as the runtime's is: a byte has nothing
/// to publish, but a reader that loads it with acquire may rely on seeing what
/// this thread wrote before it.
fn emit_bytes_set(
    ns: &mut NoSafepoint<'_, '_>,
    base_val: GcVal,
    idx_i64: ir::Value,
    val: GcVal,
    payload: Option<ir::Value>,
    slow_bb: ir::Block,
    done_bb: ir::Block,
) {
    const LOCKED: u8 = ObjectHeaderFlags::LOCKED.bits();
    let mem = MemFlagsData::trusted();
    let (ah, ap) = ns.unpack_val(base_val);
    let is_bytes = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Bytes);
    let lock_bb = ns.create_block();
    let locked_bb = ns.create_block();
    let check_bb = ns.create_block();
    let store_bb = ns.create_block();
    let unlock_slow_bb = ns.create_block();
    ns.set_cold_block(unlock_slow_bb);

    let byte = match payload {
        Some(n) => {
            ns.ins().brif(is_bytes, lock_bb, &[], slow_bb, &[]);
            n
        }
        None => {
            let int_bb = ns.create_block();
            ns.ins().brif(is_bytes, int_bb, &[], slow_bb, &[]);
            ns.switch_to_block(int_bb);
            let (vh, vp) = ns.unpack_val(val);
            let tid = ns
                .ins()
                .band_imm_u(vh, i64::try_from(TYPE_ID_MASK).unwrap());
            let is_int =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(TruncatedTypeTag::INT.raw()));
            ns.ins().brif(is_int, lock_bb, &[], slow_bb, &[]);
            vp
        }
    };

    ns.switch_to_block(lock_bb);
    let flags_addr = ns
        .ins()
        .iadd_imm_s(ap, i64::try_from(OBJECT_HEADER_FLAGS_OFFSET).unwrap());
    emit_try_lock(ns, flags_addr, slow_bb, locked_bb);

    // The backing bytes and the length change only under the lock.
    ns.switch_to_block(locked_bb);
    let text = ns.ins().load(
        types::I64,
        mem,
        ap,
        i32::try_from(BYTES_TEXT_OFFSET).unwrap(),
    );
    let len = ns.ins().load(
        types::I64,
        mem,
        ap,
        i32::try_from(BYTES_LEN_OFFSET).unwrap(),
    );
    let below_len = ns.ins().icmp(IntCC::UnsignedLessThan, idx_i64, len);
    let has_bytes = ns.ins().icmp_imm_s(IntCC::NotEqual, text, 0);
    let in_bounds = ns.ins().band(below_len, has_bytes);
    ns.ins().brif(in_bounds, check_bb, &[], unlock_slow_bb, &[]);

    ns.switch_to_block(check_bb);
    let strong_addr = ns
        .ins()
        .iadd_imm_s(text, i64::try_from(THIN_ARC_STRONG_OFFSET).unwrap());
    let strong = ns.ins().atomic_load(types::I64, mem, strong_addr);
    let unique = ns.ins().icmp_imm_s(IntCC::Equal, strong, 1);
    ns.ins().brif(unique, store_bb, &[], unlock_slow_bb, &[]);

    ns.switch_to_block(store_bb);
    let data = ns
        .ins()
        .iadd_imm_s(text, i64::try_from(THIN_ARC_BYTES_DATA_OFFSET).unwrap());
    let byte_addr = ns.ins().iadd(data, idx_i64);
    let byte8 = ns.ins().ireduce(types::I8, byte);
    ns.ins().atomic_store(mem, byte8, byte_addr);
    let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
    ns.ins().atomic_rmw(
        types::I8,
        mem.with_release(true),
        AtomicRmwOp::And,
        flags_addr,
        unlock_mask,
    );
    ns.ins().jump(done_bb, &[]);

    ns.switch_to_block(unlock_slow_bb);
    let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
    ns.ins().atomic_rmw(
        types::I8,
        mem.with_release(true),
        AtomicRmwOp::And,
        flags_addr,
        unlock_mask,
    );
    ns.ins().jump(slow_bb, &[]);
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
    /// `I64` payloads produced by explicit known-scalar unboxes (`int`/`float`/`bool`).
    #[cfg(any(debug_assertions, test))]
    known_scalar_values: rustc_hash::FxHashSet<ir::Value>,
    /// Calls that only write the `ExplicitSlot` they are given.
    #[cfg(any(debug_assertions, test))]
    call_output_slots: rustc_hash::FxHashSet<(ir::Inst, ir::StackSlot)>,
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

    fn load_lambda_func_ptr(&mut self, cfid: crate::reach::CompiledFuncId) -> Option<ir::Value> {
        let idx = *self.symbols.static_meta_plan.lambda_func_idx.get(&cfid)? as usize;
        let did = self.symbols.funcs_table_data?;
        Some(self.load_table_ptr(did, idx))
    }

    fn load_string_val(&mut self, s: &str) -> GcVal {
        let idx = self.reach.string_index(s);
        if let Some(&smol_did) = self.symbols.small_string_data.get(&idx) {
            let ptr = self.data_addr(smol_did);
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

    /// Runs a non-allocating inline IR sequence with access to unpacked raw
    /// pointers via [`NoSafepoint`]. Because `self` is borrowed for the closure's
    /// lifetime, Rust prevents invoking any allocating or safepoint method on
    /// `FuncLowerer` inside `f`.
    #[inline]
    fn no_safepoint<R>(&mut self, f: impl FnOnce(&mut NoSafepoint<'a, '_>) -> R) -> R {
        let mut guard = NoSafepoint::new(self.builder);
        f(&mut guard)
    }

    #[inline]
    fn def_gc_var(&mut self, var: Variable, val: GcVal) {
        self.builder.def_var(var, val.as_tracked_i128());
    }

    #[inline]
    fn use_gc_var(&mut self, var: Variable) -> GcVal {
        GcVal::from_existing(self.builder.use_var(var))
    }

    #[inline]
    fn append_gc_block_param(&mut self, block: ir::Block) -> GcVal {
        let p = self.builder.append_block_param(block, types::I128);
        GcVal::from_tracked(self.builder, p)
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
    #[inline]
    fn pack_val(&mut self, hdr: ir::Value, pay: ir::Value) -> GcVal {
        gc_guard::pack_val(self.builder, hdr, pay)
    }

    /// Unboxes the scalar payload (`I64`) of a known-scalar (`int`/`float`/`bool`)
    /// `I128` `Value`, marking it exempt from GC-pointer taint in the debug CLIF
    /// safepoint verifier.
    #[inline]
    fn unpack_known_scalar(&mut self, val: GcVal) -> ir::Value {
        gc_guard::unpack_known_scalar(
            self.builder,
            val,
            #[cfg(any(debug_assertions, test))]
            &mut self.known_scalar_values,
        )
    }

    fn null_val(&mut self) -> GcVal {
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(z, z)
    }

    fn omitted_val(&mut self) -> GcVal {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::OMITTED.raw()));
        let z = self.builder.ins().iconst(types::I64, 0);
        self.pack_val(h, z)
    }

    fn bool_val(&mut self, b_i8_or_i64: ir::Value) -> GcVal {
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

    fn int_val(&mut self, n: ir::Value) -> GcVal {
        let h = self
            .builder
            .ins()
            .iconst(types::I64, i64::from(TruncatedTypeTag::INT.raw()));
        self.pack_val(h, n)
    }

    fn float_val(&mut self, f: ir::Value) -> GcVal {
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

    fn ptr_val(&mut self, type_tag: u32, ptr: ir::Value) -> GcVal {
        let h = self.builder.ins().iconst(types::I64, i64::from(type_tag));
        self.pack_val(h, ptr)
    }

    /// Allocates a 16-byte-aligned `ExplicitSlot` for call-populated `out: *mut Value`
    /// arrays (`virtual_resolve`).
    #[inline]
    fn alloc_out_value_array_slot(&mut self, count: usize) -> ir::StackSlot {
        gc_guard::alloc_out_value_array_slot(self.builder, count)
    }

    /// Calls a runtime `out: *mut Value` helper via its anchor stub and loads the result.
    fn call_rt_out(&mut self, cl_id: CraneliftFuncId, args_without_out: &[RtArg<'_>]) -> GcVal {
        let fref = self.func_ref(cl_id);
        gc_guard::emit_call_out(self.builder, fref, args_without_out)
    }

    /// Invokes a resumable runtime operation (`baml_rt_*_start`) and, when a
    /// BAML hook or interface method must run, drives the zero-Rust-frame
    /// `call_indirect(TrampolineFn)` + `baml_rt_driver_resume` loop directly on
    /// the compiled BAML stack frame.
    fn emit_resumable_op_loop(
        &mut self,
        start_sym: CraneliftFuncId,
        args_without_step: &[RtArg<'_>],
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let start_fref = self.func_ref(start_sym);
        let resume_fref = self.func_ref(self.symbols.runtime.driver_resume.call_target());
        let sig_ref = self.trampoline_sig_ref();
        let res = gc_guard::emit_resumable_op_loop(
            self.builder,
            start_fref,
            resume_fref,
            sig_ref,
            args_without_step,
        );
        self.emit_exception_check(unwind);
        res
    }

    /// Calls a void-returning runtime helper via `RtArg`.
    fn call_rt_void(&mut self, cl_id: CraneliftFuncId, args: &[RtArg<'_>]) {
        let fref = self.func_ref(cl_id);
        let _ = gc_guard::emit_call(self.builder, fref, args, false);
    }

    /// Calls a runtime helper returning a single scalar (`I8`/`I64`/`F64`).
    fn call_rt_scalar(&mut self, cl_id: CraneliftFuncId, args: &[RtArg<'_>]) -> ir::Value {
        let fref = self.func_ref(cl_id);
        let call = gc_guard::emit_call(self.builder, fref, args, false);
        self.builder.inst_results(call)[0]
    }

    /// Calls a runtime helper returning `(header: I64, payload: I64)` and packs a `GcVal`.
    fn call_rt_pair(&mut self, cl_id: CraneliftFuncId, args: &[RtArg<'_>]) -> GcVal {
        let fref = self.func_ref(cl_id);
        let call = gc_guard::emit_call(self.builder, fref, args, false);
        let results = self.builder.inst_results(call);
        let (h, p) = (results[0], results[1]);
        self.pack_val(h, p)
    }

    /// Calls an internal `CallConv::Tail` BAML function (or tail-calls it) via `RtArg`.
    fn call_baml(&mut self, cl_id: CraneliftFuncId, args: &[RtArg<'_>], is_tail: bool) -> ir::Inst {
        let fref = self.func_ref(cl_id);
        gc_guard::emit_call(self.builder, fref, args, is_tail)
    }

    /// Calls a 6-arg `TrampolineFn` via `call_indirect`, spilling `args_slice` right before the call.
    fn call_indirect_trampoline(
        &mut self,
        fn_ptr: ir::Value,
        args_slice: &[GcVal],
        ta_ptr: ir::Value,
        nta: ir::Value,
    ) -> GcVal {
        let sig_ref = self.trampoline_sig_ref();
        gc_guard::emit_call_indirect_trampoline(
            self.builder,
            sig_ref,
            fn_ptr,
            args_slice,
            ta_ptr,
            nta,
        )
    }

    /// Calls a 6-arg `TrampolineFn` via `call_indirect`, spilling `args_slice` and optional
    /// call-site fallback `type_arg_vals` right before the call.
    fn call_indirect_trampoline_with_targs(
        &mut self,
        fn_ptr: ir::Value,
        args_slice: &[GcVal],
        bound_ta: Option<(ir::Value, ir::Value)>,
        fallback_targs: &[GcVal],
    ) -> GcVal {
        let sig_ref = self.trampoline_sig_ref();
        gc_guard::emit_call_indirect_trampoline_with_targs(
            self.builder,
            sig_ref,
            fn_ptr,
            args_slice,
            bound_ta,
            fallback_targs,
        )
    }

    /// Calls a 6-arg `TrampolineFn` via `call_indirect` using an existing raw `(argv_ptr, argc)` slice.
    fn call_indirect_trampoline_raw(
        &mut self,
        fn_ptr: ir::Value,
        argv_ptr: ir::Value,
        argc: ir::Value,
        ta_ptr: ir::Value,
        nta: ir::Value,
    ) -> GcVal {
        let sig_ref = self.trampoline_sig_ref();
        gc_guard::emit_call_indirect_trampoline_raw(
            self.builder,
            sig_ref,
            fn_ptr,
            argv_ptr,
            argc,
            ta_ptr,
            nta,
        )
    }

    fn box_lowered_val(&mut self, val: LoweredVal) -> GcVal {
        match val {
            LoweredVal::Boxed(v) => v,
            LoweredVal::Int(n) => self.int_val(n),
            LoweredVal::Float(f) => self.float_val(f),
            LoweredVal::Bool(b) => self.bool_val(b),
        }
    }

    fn read_local_val(&mut self, l: Local) -> LoweredVal {
        match self.local_vars[l.0] {
            LocalVar::Boxed(v) => LoweredVal::Boxed(self.use_gc_var(v)),
            LocalVar::Int(v) => LoweredVal::Int(self.builder.use_var(v)),
            LocalVar::Float(v) => LoweredVal::Float(self.builder.use_var(v)),
            LocalVar::Bool(v) => LoweredVal::Bool(self.builder.use_var(v)),
        }
    }

    fn read_local_boxed(&mut self, l: Local) -> GcVal {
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
                let boxed = self.use_gc_var(v);
                self.unpack_known_scalar(boxed)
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
                let boxed = self.use_gc_var(v);
                let rp = self.unpack_known_scalar(boxed);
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
                let boxed = self.use_gc_var(v);
                let rp = self.unpack_known_scalar(boxed);
                self.builder.ins().ireduce(types::I8, rp)
            }
        }
    }

    fn write_local_boxed(&mut self, l: Local, val: GcVal) {
        self.write_local_val(l, LoweredVal::Boxed(val));
    }

    fn write_local_val(&mut self, l: Local, val: LoweredVal) {
        match (self.local_vars[l.0], val) {
            (LocalVar::Boxed(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                self.def_gc_var(v, boxed);
            }
            (LocalVar::Int(v), LoweredVal::Int(n)) => {
                self.builder.def_var(v, n);
            }
            (LocalVar::Int(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                let pay = self.unpack_known_scalar(boxed);
                self.builder.def_var(v, pay);
            }
            (LocalVar::Float(v), LoweredVal::Float(f)) => {
                self.builder.def_var(v, f);
            }
            (LocalVar::Float(v), lv) => {
                let boxed = self.box_lowered_val(lv);
                let pay = self.unpack_known_scalar(boxed);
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
                let pay = self.unpack_known_scalar(boxed);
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
            self.def_gc_var(self.type_arg_vars[t_idx], tval);
        }

        // Initialize all locals (`Value::NULL` for boxed GC slots, `0`/`0.0` for unboxed scalars).
        let mut null_cached: Option<GcVal> = None;
        let mut zero_i64_cached: Option<ir::Value> = None;
        let mut zero_f64_cached: Option<ir::Value> = None;
        for idx in 0..self.local_vars.len() {
            match self.local_vars[idx] {
                LocalVar::Boxed(v) => {
                    let null = *null_cached.get_or_insert_with(|| self.null_val());
                    self.def_gc_var(v, null);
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
                let cell = self.call_rt_out(
                    self.symbols.runtime.alloc_cell.call_target(),
                    &[RtArg::Mutator, RtArg::Val(incoming)],
                );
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
            let prev = self.no_safepoint(|ns| {
                let m = ns.mutator();
                ns.load_value_at(m, i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap())
            });
            self.def_gc_var(hvar, prev);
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
        let should_yield = self.call_rt_scalar(
            self.symbols.runtime.safepoint_or_overflow.call_target(),
            &[RtArg::Mutator],
        );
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
        self.call_rt_void(self.symbols.runtime.yield_task.call_target(), &[]);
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
        let should_yield = self.call_rt_scalar(
            self.symbols.runtime.safepoint_poll.call_target(),
            &[RtArg::Mutator],
        );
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
        self.call_rt_void(self.symbols.runtime.yield_task.call_target(), &[]);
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
        let target = if want_shielded {
            self.symbols.runtime.shield_enter.call_target()
        } else {
            self.symbols.runtime.shield_exit.call_target()
        };
        self.call_rt_void(target, &[RtArg::Mutator]);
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
            None => self.use_gc_var(saved_var),
        };
        self.no_safepoint(|ns| {
            let m = ns.mutator();
            ns.store_value_at(
                m,
                i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap(),
                desired,
            );
        });
    }

    /// Restores the caller's saved `worker.ext.handling_ctx` before returning or unwinding.
    fn emit_restore_handling_ctx_if_needed(&mut self) {
        let Some(saved_var) = self.saved_handling_ctx_var else {
            return;
        };
        let saved = self.use_gc_var(saved_var);
        self.no_safepoint(|ns| {
            let m = ns.mutator();
            ns.store_value_at(
                m,
                i32::try_from(OS_WORKER_HANDLING_CTX_OFFSET).unwrap(),
                saved,
            );
        });
    }

    /// Transfers control on a known active exception to `unwind_block` or returns.
    fn emit_unwind_transfer(&mut self, unwind_block: Option<ValidUnwindTarget>) {
        if let Some(handler) = unwind_block {
            let (err_val, ctx_val) = self.no_safepoint(|ns| {
                let m = ns.mutator();
                let err_val =
                    ns.load_value_at(m, i32::try_from(OS_WORKER_THROWN_VALUE_OFFSET).unwrap());
                let ctx_val =
                    ns.load_value_at(m, i32::try_from(OS_WORKER_THROWN_CONTEXT_OFFSET).unwrap());
                (err_val, ctx_val)
            });
            self.write_local_boxed(handler.landing.error_local, err_val);
            self.write_local_boxed(handler.landing.context_local, ctx_val);
            // Clear pending exception on worker before entering catch handler.
            let null = self.null_val();
            let target_bb = self.blocks[handler.block.0];
            self.no_safepoint(|ns| {
                let mem = MemFlagsData::trusted();
                let m = ns.mutator();
                ns.store_value_at(
                    m,
                    i32::try_from(OS_WORKER_THROWN_VALUE_OFFSET).unwrap(),
                    null,
                );
                ns.store_value_at(
                    m,
                    i32::try_from(OS_WORKER_THROWN_CONTEXT_OFFSET).unwrap(),
                    null,
                );
                let zero = ns.ins().iconst(types::I64, 0);
                ns.ins().store(
                    mem,
                    zero,
                    m,
                    i32::try_from(OS_WORKER_HAS_EXCEPTION_OFFSET).unwrap(),
                );
                ns.ins().jump(target_bb, &[]);
            });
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
                let val = self.lower_rvalue_val(value, Some(destination), unwind)?;
                self.write_place(destination, val, unwind)?;
            }
            StatementKind::FreshCell { local, carry_value } => {
                let init_val = if *carry_value {
                    let cell_val = self.read_local_boxed(*local);
                    self.no_safepoint(|ns| {
                        let (_, cell_ptr) = ns.unpack_val(cell_val);
                        ns.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                    })
                } else {
                    self.null_val()
                };
                let cell = self.call_rt_out(
                    self.symbols.runtime.alloc_cell.call_target(),
                    &[RtArg::Mutator, RtArg::Val(init_val)],
                );
                self.write_local_boxed(*local, cell);
            }
            StatementKind::StoreGlobal { global, value } => {
                let val = self.lower_operand(value, unwind)?;
                let slot_off = i32::try_from(global.as_usize() * VALUE_SIZE).unwrap();
                self.no_safepoint(|ns| {
                    let mem = MemFlagsData::trusted();
                    let m = ns.mutator();
                    let globals_ptr = ns.ins().load(
                        types::I64,
                        mem,
                        m,
                        i32::try_from(OS_WORKER_GLOBALS_PTR_OFFSET).unwrap(),
                    );
                    ns.store_value_atomic_global(globals_ptr, slot_off, val);
                });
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
                let iface_ptr = self.load_interface_ptr(iface.name);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                self.call_rt_void(
                    self.symbols.runtime.virtual_field_set.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::Raw(fidx),
                        RtArg::Val(val),
                    ],
                );
                self.emit_exception_check(unwind);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::Intrinsic { op, args } => {
                match op {
                    baml_bcu::mir::IntrinsicOp::Log(_) => {
                        if let Some(first) = args.first() {
                            let val = self.lower_operand(first, unwind)?;
                            let _ = self.emit_resumable_op_loop(
                                self.symbols.runtime.eprintln.call_target(),
                                &[RtArg::Mutator, RtArg::Val(val)],
                                unwind,
                            );
                        }
                    }
                    baml_bcu::mir::IntrinsicOp::BindType { slot, .. } => {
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
                        self.def_gc_var(self.type_arg_vars[slot_idx], tval);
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
    ) -> Result<GcVal, UnsupportedMir> {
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
                Ok(self.unpack_known_scalar(v))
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
                let p = self.unpack_known_scalar(v);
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

    fn lower_constant(&mut self, c: &Constant) -> Result<GcVal, UnsupportedMir> {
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
                    let mut ta_vals = Vec::with_capacity(type_args.len());
                    for ty in type_args {
                        let key = realized_ty_to_type_key(self.program, ty);
                        let tptr = self.load_type_ptr(&key);
                        ta_vals.push(self.ptr_val(TAG_OBJ_TYPE.raw(), tptr));
                    }
                    Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_realized_func.call_target(),
                        &[
                            RtArg::Mutator,
                            RtArg::Raw(ptr),
                            RtArg::ValSliceWithLen(&ta_vals),
                        ],
                    ))
                }
            }
            Constant::GlobalItem(gid) => {
                let slot_off = i32::try_from(gid.as_usize() * VALUE_SIZE).unwrap();
                Ok(self.no_safepoint(|ns| {
                    let mem = MemFlagsData::trusted();
                    let m = ns.mutator();
                    let globals_ptr = ns.ins().load(
                        types::I64,
                        mem,
                        m,
                        i32::try_from(OS_WORKER_GLOBALS_PTR_OFFSET).unwrap(),
                    );
                    ns.load_value_atomic(globals_ptr, slot_off)
                }))
            }
            Constant::GlobalInitializer(_) => Err(self.unsupported(
                "Constant::GlobalInitializer",
                "not usable as a runtime value",
            )),
            Constant::Bigint(bi) => {
                if let Ok(n_i64) = i64::try_from(bi) {
                    let imm = self.builder.ins().iconst(types::I64, n_i64);
                    Ok(self.call_rt_out(
                        self.symbols.runtime.bigint_from_i64.call_target(),
                        &[RtArg::Mutator, RtArg::Raw(imm)],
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
                        &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len_v)],
                    ))
                }
            }
        }
    }

    /// Computes the byte offset from `base_ptr` to field `field` on an
    /// `InstanceObject` (accounting for `generic_count`) or `TupleObject`.
    fn compute_field_byte_offset(
        &mut self,
        base_val: GcVal,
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
        self.no_safepoint(|ns| {
            let (hdr, ptr) = ns.unpack_val(base_val);
            let is_inst = ns.emit_is_object_with_layout(hdr, ptr, ObjectLayout::Instance);

            let inst_bb = ns.create_block();
            let other_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I64);

            ns.ins().brif(is_inst, inst_bb, &[], other_bb, &[]);

            ns.switch_to_block(inst_bb);
            let mem = MemFlagsData::trusted();
            let gcount16 = ns.ins().load(
                types::I16,
                mem,
                ptr,
                i32::try_from(INSTANCE_TYPE_ARGS_OFFSET).unwrap(),
            );
            let gcount = ns.ins().uextend(types::I64, gcount16);
            let slot = ns.ins().iadd_imm_s(gcount, i64::try_from(field).unwrap());
            let slot_bytes = ns
                .ins()
                .imul_imm_s(slot, i64::try_from(VALUE_SIZE).unwrap());
            let inst_off = ns
                .ins()
                .iadd_imm_s(slot_bytes, i64::try_from(INSTANCE_SLOTS_OFFSET).unwrap());
            ns.ins().jump(merge_bb, &[inst_off.into()]);

            ns.switch_to_block(other_bb);
            let tup_off = ns.ins().iconst(
                types::I64,
                i64::try_from(
                    TUPLE_DATA_OFFSET + field * TUPLE_SLOT_SIZE + TUPLE_SLOT_VALUE_OFFSET,
                )
                .unwrap(),
            );
            ns.ins().jump(merge_bb, &[tup_off.into()]);

            ns.switch_to_block(merge_bb);
            ns.block_params(merge_bb)[0]
        })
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

    fn load_cell_value(&mut self, cell: CellId) -> Result<GcVal, UnsupportedMir> {
        match cell {
            CellId::Local(l) => {
                let cell_val = self.read_local_boxed(l);
                Ok(self.no_safepoint(|ns| {
                    let (_, ptr) = ns.unpack_val(cell_val);
                    ns.load_value_atomic(ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                }))
            }
            CellId::Capture(idx) => {
                let Some(cvar) = self.closure_var else {
                    return Err(self.unsupported(
                        "CellId::Capture",
                        "capture cell read in non-closure function",
                    ));
                };
                let off = i32::try_from(
                    CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE,
                )
                .unwrap();
                Ok(self.no_safepoint(|ns| {
                    let clo_ptr = ns.use_var(cvar);
                    let cell_ptr = ns
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), clo_ptr, off);
                    ns.load_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap())
                }))
            }
        }
    }

    fn store_cell_value(&mut self, cell: CellId, val: GcVal) -> Result<(), UnsupportedMir> {
        match cell {
            CellId::Local(l) => {
                let cell_val = self.read_local_boxed(l);
                self.no_safepoint(|ns| {
                    let (_, ptr) = ns.unpack_val(cell_val);
                    ns.store_value_atomic(ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap(), val);
                });
                Ok(())
            }
            CellId::Capture(idx) => {
                let Some(cvar) = self.closure_var else {
                    return Err(self.unsupported(
                        "CellId::Capture",
                        "capture cell write in non-closure function",
                    ));
                };
                let off = i32::try_from(
                    CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE,
                )
                .unwrap();
                self.no_safepoint(|ns| {
                    let clo_ptr = ns.use_var(cvar);
                    let cell_ptr = ns
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), clo_ptr, off);
                    ns.store_value_atomic(cell_ptr, i32::try_from(CELL_VALUE_OFFSET).unwrap(), val);
                });
                Ok(())
            }
        }
    }

    fn read_capture(&mut self, idx: usize) -> Result<GcVal, UnsupportedMir> {
        let Some(cvar) = self.closure_var else {
            return Err(self.unsupported(
                "CellId::Capture",
                "capture cell read in non-closure function",
            ));
        };
        let off = i32::try_from(CLOSURE_CAPTURES_OFFSET + (self.spec.type_arity + idx) * WORD_SIZE)
            .unwrap();
        Ok(self.no_safepoint(|ns| {
            let clo_ptr = ns.use_var(cvar);
            let cell_ptr = ns
                .ins()
                .load(types::I64, MemFlagsData::trusted(), clo_ptr, off);
            let h = ns.ins().iconst(types::I64, i64::from(TAG_OBJ_CELL.raw()));
            ns.pack_val(h, cell_ptr)
        }))
    }

    fn read_place(
        &mut self,
        place: &Place,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match place {
            Place::Local(l) => Ok(self.read_local_boxed(*l)),
            Place::Capture(idx) => self.read_capture(*idx),
            Place::Deref(cell) => self.load_cell_value(*cell),
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                Ok(self.no_safepoint(|ns| {
                    let (_, base_ptr) = ns.unpack_val(base_val);
                    let field_addr = ns.ins().iadd(base_ptr, off);
                    ns.load_value_atomic(field_addr, 0)
                }))
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let idx_i64 = self.read_local_i64(*index);
                        Ok(self.emit_array_get_fast(base, base_val, idx_i64, unwind))
                    }
                    IndexKind::Map => {
                        let idx_val = self.read_local_boxed(*index);
                        Ok(self.emit_resumable_op_loop(
                            self.symbols.runtime.map_get.call_target(),
                            &[RtArg::Mutator, RtArg::Val(base_val), RtArg::Val(idx_val)],
                            unwind,
                        ))
                    }
                }
            }
        }
    }

    /// Inline lock-free fast path for `arr[idx] = val` on `ObjectLayout::Array`
    /// with non-negative in-bounds `idx`.
    ///
    /// Memory safety does not depend on the container lock:
    /// - the length and the storage pointer come from one 128-bit load, so an
    ///   index below that length is inside that storage;
    /// - the element is one tear-free 128-bit store, and every other access to
    ///   an element (reads, growth, shifts, sorts) is tear-free too;
    /// - storage that another thread has just replaced stays allocated until the
    ///   next collection, and there is no safepoint between the load and the store;
    /// - the store orders the initialization of a new object before its pointer.
    ///
    /// A store that races with `push`, `insert`, `remove` or `sort` on the same
    /// array can be lost. Code that needs it kept must hold a lock of its own.
    ///
    /// An `int` stored into a `uint8array` in bounds is inline too, under the
    /// lock (`emit_bytes_set`). Negative indices, OOB errors, and any other
    /// layout fall back to the cold `baml_rt_array_set` helper.
    fn emit_array_set_fast(
        &mut self,
        base: &Place,
        base_val: GcVal,
        idx_i64: ir::Value,
        val: LoweredVal,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let base_ty = self.static_place_ty(base);
        let known_list = matches!(base_ty, Some(RuntimeTy::List(_)));
        let known_bytes = matches!(base_ty, Some(RuntimeTy::Uint8Array));
        let may_be_object = matches!(val, LoweredVal::Boxed(_));
        let byte_payload = match val {
            LoweredVal::Int(n) => Some(Some(n)),
            LoweredVal::Boxed(_) => Some(None),
            LoweredVal::Float(_) | LoweredVal::Bool(_) => None,
        };
        let val = self.box_lowered_val(val);
        let (slow_bb, done_bb) = self.no_safepoint(|ns| {
            let slow_bb = ns.create_block();
            let done_bb = ns.create_block();
            ns.set_cold_block(slow_bb);

            let bytes_bb = match byte_payload {
                Some(_) if !known_list => Some(ns.create_block()),
                _ => None,
            };
            if !known_bytes {
                // No fence: the store's address depends on the snapshot load,
                // which already orders the two.
                let miss_bb = bytes_bb.unwrap_or(slow_bb);
                let elem_addr = emit_array_slot_addr(ns, base_val, known_list, idx_i64, miss_bb);
                if may_be_object {
                    ns.store_value_atomic(elem_addr, 0, val);
                } else {
                    ns.store_scalar_atomic(elem_addr, val);
                }
                ns.ins().jump(done_bb, &[]);
            }
            match (bytes_bb, byte_payload) {
                (Some(bytes_bb), Some(payload)) => {
                    if known_bytes {
                        ns.ins().jump(bytes_bb, &[]);
                    }
                    ns.switch_to_block(bytes_bb);
                    emit_bytes_set(ns, base_val, idx_i64, val, payload, slow_bb, done_bb);
                }
                _ if known_bytes => {
                    ns.ins().jump(slow_bb, &[]);
                }
                _ => {}
            }
            (slow_bb, done_bb)
        });

        self.builder.switch_to_block(slow_bb);
        self.call_rt_void(
            self.symbols.runtime.array_set.call_target(),
            &[
                RtArg::Mutator,
                RtArg::Val(base_val),
                RtArg::Raw(idx_i64),
                RtArg::Val(val),
            ],
        );
        self.emit_exception_check(unwind);
        self.builder.ins().jump(done_bb, &[]);

        self.builder.switch_to_block(done_bb);
    }

    /// Inline wait-free fast path for `arr[idx]` on `ObjectLayout::Array` with
    /// non-negative in-bounds `idx`: checks `ObjectHeader::layout == Array`,
    /// snapshots `(len, storage_ptr)` via a single 128-bit atomic load,
    /// checks `idx < len` (unsigned), and loads `storage.data[idx]` atomically.
    ///
    /// A `uint8array` in bounds reads its byte inline too. Negative indices,
    /// OOB errors, and any other layout fall back to the cold
    /// `baml_rt_array_get` helper.
    fn emit_array_get_fast(
        &mut self,
        base: &Place,
        base_val: GcVal,
        idx_i64: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        const _: () = assert!(VALUE_SIZE == 16);

        let known_list = matches!(self.static_place_ty(base), Some(RuntimeTy::List(_)));
        let (slow_bb, merge_bb, merge_val) = self.no_safepoint(|ns| {
            let slow_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.set_cold_block(slow_bb);
            let merge_val = GcVal::from_existing(ns.append_block_param(merge_bb, types::I128));

            // Fast wait-free element load (zero locks, zero calls, zero safepoints).
            // No fence between the snapshot and this load: see `emit_array_slot_addr`.
            let miss_bb = ns.create_block();
            let elem_addr = emit_array_slot_addr(ns, base_val, known_list, idx_i64, miss_bb);
            let fast_val = ns.load_value_atomic(elem_addr, 0);
            ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

            // Not an array, or an array index out of bounds. A `uint8array`
            // byte is read as the runtime reads it: the backing bytes (acquire;
            // none when null), then the length, then the byte (acquire).
            // Replaced bytes are freed only after a stop-the-world collection,
            // which cannot finish while this thread is between safepoints.
            ns.switch_to_block(miss_bb);
            if known_list {
                ns.ins().jump(slow_bb, &[]);
            } else {
                let (ah, ap) = ns.unpack_val(base_val);
                let bytes_bb = ns.create_block();
                let byte_bb = ns.create_block();
                let is_bytes = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Bytes);
                ns.ins().brif(is_bytes, bytes_bb, &[], slow_bb, &[]);

                ns.switch_to_block(bytes_bb);
                let text_addr = ns
                    .ins()
                    .iadd_imm_s(ap, i64::try_from(BYTES_TEXT_OFFSET).unwrap());
                let text = ns
                    .ins()
                    .atomic_load(types::I64, MemFlagsData::trusted(), text_addr);
                let len = ns.ins().load(
                    types::I64,
                    MemFlagsData::trusted(),
                    ap,
                    i32::try_from(BYTES_LEN_OFFSET).unwrap(),
                );
                let below_len = ns.ins().icmp(IntCC::UnsignedLessThan, idx_i64, len);
                let has_bytes = ns.ins().icmp_imm_s(IntCC::NotEqual, text, 0);
                let in_bounds = ns.ins().band(below_len, has_bytes);
                ns.ins().brif(in_bounds, byte_bb, &[], slow_bb, &[]);

                ns.switch_to_block(byte_bb);
                let data = ns
                    .ins()
                    .iadd_imm_s(text, i64::try_from(THIN_ARC_BYTES_DATA_OFFSET).unwrap());
                let byte_addr = ns.ins().iadd(data, idx_i64);
                let byte = ns
                    .ins()
                    .atomic_load(types::I8, MemFlagsData::trusted(), byte_addr);
                let int = ns.ins().uextend(types::I64, byte);
                let tag = ns
                    .ins()
                    .iconst(types::I64, i64::from(TruncatedTypeTag::INT.raw()));
                let byte_val = ns.pack_val(tag, int);
                ns.ins().jump(merge_bb, &[byte_val.as_block_arg()]);
            }

            (slow_bb, merge_bb, merge_val)
        });
        self.builder
            .declare_value_needs_stack_map(merge_val.as_tracked_i128());

        // Cold fallback: negative indices, OOB panics, other layouts.
        self.builder.switch_to_block(slow_bb);
        let slow_val = self.call_rt_out(
            self.symbols.runtime.array_get.call_target(),
            &[RtArg::Mutator, RtArg::Val(base_val), RtArg::Raw(idx_i64)],
        );
        self.emit_exception_check(unwind);
        self.builder
            .ins()
            .jump(merge_bb, &[slow_val.as_block_arg()]);

        self.builder.switch_to_block(merge_bb);
        merge_val
    }

    /// Inline wait-free lowering for `PureHeapOp::ArrayAt` (`heap.array_at(arr, idx)`):
    /// atomically snapshots `(len, storage_ptr)` via ONE 128-bit load + fence, resolves
    /// negative indices against that same `len`, and returns `storage.data[resolved]` or
    /// `Value::NULL` on out-of-bounds (`NB-127`).
    fn emit_array_at_fast(&mut self, arr_val: GcVal, idx_i64: ir::Value) -> GcVal {
        const _: () = assert!(VALUE_SIZE == 16);

        let null_val = self.null_val();
        let merge_val = self.no_safepoint(|ns| {
            let (ah, ap) = ns.unpack_val(arr_val);
            let is_array = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array);

            let bounds_bb = ns.create_block();
            let load_bb = ns.create_block();
            let oob_bb = ns.create_block();
            let merge_bb = ns.create_block();
            let merge_val = GcVal::from_existing(ns.append_block_param(merge_bb, types::I128));

            ns.ins().brif(is_array, bounds_bb, &[], oob_bb, &[]);

            ns.switch_to_block(bounds_bb);
            let len_ptr_addr = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(ARRAY_LEN_OFFSET).unwrap());
            let raw_lp = ns.ins().atomic_load(
                types::I128,
                MemFlagsData::trusted().with_relaxed(true),
                len_ptr_addr,
            );
            // No fence before the element load: see `emit_array_slot_addr`.
            let (len_u64, storage_ptr) = ns.ins().isplit(raw_lp);

            // Resolve negative index against the same snapshotted `len_u64`.
            // For `idx < -len` (including `i64::MIN`), `idx + len` remains negative so
            // unsigned `< len_u64` is false.
            let is_neg = ns.ins().icmp_imm_s(IntCC::SignedLessThan, idx_i64, 0);
            let shifted = ns.ins().iadd(idx_i64, len_u64);
            let resolved = ns.ins().select(is_neg, shifted, idx_i64);
            let in_bounds = ns.ins().icmp(IntCC::UnsignedLessThan, resolved, len_u64);
            ns.ins().brif(in_bounds, load_bb, &[], oob_bb, &[]);

            ns.switch_to_block(load_bb);
            let byte_off = ns.ins().ishl_imm_u(resolved, 4);
            let elem_base = ns.ins().iadd_imm_s(
                storage_ptr,
                i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap(),
            );
            let elem_addr = ns.ins().iadd(elem_base, byte_off);
            let fast_val = ns.load_value_atomic(elem_addr, 0);
            ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

            ns.switch_to_block(oob_bb);
            ns.ins().jump(merge_bb, &[null_val.as_block_arg()]);

            ns.switch_to_block(merge_bb);
            merge_val
        });
        self.builder
            .declare_value_needs_stack_map(merge_val.as_tracked_i128());
        merge_val
    }

    fn write_place(
        &mut self,
        place: &Place,
        val: LoweredVal,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<(), UnsupportedMir> {
        match place {
            Place::Local(l) => {
                self.write_local_val(*l, val);
                Ok(())
            }
            Place::Capture(idx) => {
                let val = self.box_lowered_val(val);
                self.store_cell_value(CellId::Capture(*idx), val)
            }
            Place::Deref(cell) => {
                let val = self.box_lowered_val(val);
                self.store_cell_value(*cell, val)
            }
            Place::Field { base, field } => {
                let base_val = self.read_place(base, unwind)?;
                let off = self.compute_field_byte_offset(base_val, base, *field);
                let may_be_object = matches!(val, LoweredVal::Boxed(_));
                let val = self.box_lowered_val(val);
                self.no_safepoint(|ns| {
                    let (_, base_ptr) = ns.unpack_val(base_val);
                    let field_addr = ns.ins().iadd(base_ptr, off);
                    if may_be_object {
                        ns.store_value_atomic(field_addr, 0, val);
                    } else {
                        ns.store_scalar_atomic(field_addr, val);
                    }
                });
                Ok(())
            }
            Place::Index { base, index, kind } => {
                let base_val = self.read_place(base, unwind)?;
                match kind {
                    IndexKind::Array => {
                        let idx_i64 = self.read_local_i64(*index);
                        self.emit_array_set_fast(base, base_val, idx_i64, val, unwind);
                        Ok(())
                    }
                    IndexKind::Map => {
                        let idx_val = self.read_local_boxed(*index);
                        let val = self.box_lowered_val(val);
                        let _ = self.emit_resumable_op_loop(
                            self.symbols.runtime.map_set.call_target(),
                            &[
                                RtArg::Mutator,
                                RtArg::Val(base_val),
                                RtArg::Val(idx_val),
                                RtArg::Val(val),
                            ],
                            unwind,
                        );
                        Ok(())
                    }
                }
            }
        }
    }

    fn lower_rvalue_val(
        &mut self,
        rvalue: &Rvalue,
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<LoweredVal, UnsupportedMir> {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand_val(op, unwind)
            }
            Rvalue::Take(Place::Local(l)) => Ok(self.read_local_val(*l)),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let is_om = self.no_safepoint(|ns| {
                    let (h, _) = ns.unpack_val(v);
                    let tid = ns.ins().band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                    ns.ins().icmp_imm_s(
                        IntCC::Equal,
                        tid,
                        i64::from(TruncatedTypeTag::OMITTED.raw()),
                    )
                });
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
                Ok(LoweredVal::Boxed(self.call_rt_out(
                    self.symbols.runtime.bigint_from_i64.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(pay)],
                )))
            }
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let disc64 = self.no_safepoint(|ns| {
                    let (_, ptr) = ns.unpack_val(val);
                    let disc32 = ns.ins().load(
                        types::I32,
                        MemFlagsData::trusted(),
                        ptr,
                        i32::try_from(ENUM_VARIANT_INDEX_OFFSET).unwrap(),
                    );
                    ns.ins().uextend(types::I64, disc32)
                });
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
            _ => self
                .lower_rvalue(rvalue, dest_place, unwind)
                .map(LoweredVal::Boxed),
        }
    }

    fn lower_rvalue(
        &mut self,
        rvalue: &Rvalue,
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match rvalue {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => {
                self.lower_operand(op, unwind)
            }
            // Native backend does not yet run tracing hooks. Returning `null` matches the
            // exact VM disabled-tracing contract (`baml_compiler2_mir/src/lower.rs`:
            // `settings = trace_hook_settings(...); if settings == null { goto body }`);
            // throwing here would crash every traced function (`NB-35`).
            Rvalue::TraceHookSettings { .. } => Ok(self.null_val()),
            Rvalue::IsOmitted(place) => {
                let v = self.read_place(place, unwind)?;
                let is_om = self.no_safepoint(|ns| {
                    let (h, _) = ns.unpack_val(v);
                    let tid = ns.ins().band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());
                    ns.ins().icmp_imm_s(
                        IntCC::Equal,
                        tid,
                        i64::from(TruncatedTypeTag::OMITTED.raw()),
                    )
                });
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
                        let pay = self.unpack_known_scalar(v);
                        let f = self.builder.ins().fcvt_from_sint(types::F64, pay);
                        Ok(self.float_val(f))
                    }
                    (OperandKind::Int, OperandKind::Bigint) => {
                        let pay = self.unpack_known_scalar(v);
                        Ok(self.call_rt_out(
                            self.symbols.runtime.bigint_from_i64.call_target(),
                            &[RtArg::Mutator, RtArg::Raw(pay)],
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
                    return Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_string.call_target(),
                        &[RtArg::Mutator, RtArg::Raw(empty), RtArg::Raw(empty)],
                    ));
                }
                let mut vals = Vec::with_capacity(operands.len());
                for op in operands {
                    vals.push(self.lower_operand(op, unwind)?);
                }
                let mut acc = vals[0];
                for &rhs in &vals[1..] {
                    acc = self.call_rt_out(
                        self.symbols.runtime.string_concat.call_target(),
                        &[RtArg::Mutator, RtArg::Val(acc), RtArg::Val(rhs)],
                    );
                }
                Ok(acc)
            }
            Rvalue::Array(elem_ty, elems) => self.lower_array_literal(elem_ty, elems, unwind),
            Rvalue::Map(key_ty, val_ty, entries) => {
                let k_val = self.eval_ty_template_val(key_ty, "Rvalue::Map")?;
                let v_val = self.eval_ty_template_val(val_ty, "Rvalue::Map")?;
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
                let map = self.call_rt_out(
                    self.symbols.runtime.alloc_map.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(cap),
                        RtArg::Payload(k_val),
                        RtArg::Payload(v_val),
                    ],
                );
                for (kv, vv) in eval_entries {
                    let _ = self.emit_resumable_op_loop(
                        self.symbols.runtime.map_set.call_target(),
                        &[
                            RtArg::Mutator,
                            RtArg::Val(map),
                            RtArg::Val(kv),
                            RtArg::Val(vv),
                        ],
                        unwind,
                    );
                }
                Ok(map)
            }
            Rvalue::Aggregate { kind, fields } => {
                self.lower_aggregate(kind, fields, dest_place, unwind)
            }
            Rvalue::Discriminant(place) => {
                let val = self.read_place(place, unwind)?;
                let disc64 = self.no_safepoint(|ns| {
                    let (_, ptr) = ns.unpack_val(val);
                    let disc32 = ns.ins().load(
                        types::I32,
                        MemFlagsData::trusted(),
                        ptr,
                        i32::try_from(ENUM_VARIANT_INDEX_OFFSET).unwrap(),
                    );
                    ns.ins().uextend(types::I64, disc32)
                });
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
                let lam_spec = &self.reach.funcs[lam_cfid.0 as usize];
                let lam_type_arity = lam_spec.type_arity;
                let lam_required_incoming = lam_spec.required_incoming_type_args;
                let tramp_cl_id = self.symbols.trampolines[&lam_cfid];
                let tramp_fref = self.func_ref(tramp_cl_id);
                let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);

                let mut eval_caps = Vec::with_capacity(captures.len());
                for c in captures {
                    eval_caps.push(self.lower_operand(c, unwind)?);
                }

                let mut eval_type_args = Vec::with_capacity(lam_type_arity);
                let mut bound_type_args_count: usize = 0;
                if lam_type_arity > 0 {
                    if !type_arg_templates.is_empty() {
                        if type_arg_templates.len() < lam_required_incoming {
                            return Err(self.unsupported(
                                "Rvalue::MakeClosure",
                                format!(
                                    "closure expects at least {lam_required_incoming} type argument(s), got {}",
                                    type_arg_templates.len()
                                ),
                            ));
                        }
                        bound_type_args_count = type_arg_templates.len().min(lam_type_arity);
                        let mut unknown_ty: Option<GcVal> = None;
                        for ti in 0..lam_type_arity {
                            let tv = if let Some(tmpl) = type_arg_templates.get(ti) {
                                self.eval_ty_template_val(tmpl, "Rvalue::MakeClosure")?
                            } else {
                                *unknown_ty.get_or_insert_with(|| self.unknown_type_val())
                            };
                            eval_type_args.push(tv);
                        }
                    } else if self.type_arg_vars.len() >= lam_required_incoming {
                        bound_type_args_count = self.type_arg_vars.len().min(lam_type_arity);
                        let mut unknown_ty: Option<GcVal> = None;
                        for ti in 0..lam_type_arity {
                            let tv = if let Some(&var) = self.type_arg_vars.get(ti) {
                                self.use_gc_var(var)
                            } else {
                                *unknown_ty.get_or_insert_with(|| self.unknown_type_val())
                            };
                            eval_type_args.push(tv);
                        }
                    } else {
                        return Err(self.unsupported(
                            "Rvalue::MakeClosure",
                            format!(
                                "closure expects at least {lam_required_incoming} type argument(s), but enclosing frame only has {}",
                                self.type_arg_vars.len()
                            ),
                        ));
                    }
                }

                let raw_fn_ptr = self
                    .load_lambda_func_ptr(lam_cfid)
                    .unwrap_or_else(|| self.builder.ins().iconst(types::I64, 0));
                let encoded_layout =
                    i64::from(u16::try_from(bound_type_args_count).unwrap_or(u16::MAX))
                        | (1i64 << 16);
                let layout_id = self.builder.ins().iconst(types::I64, encoded_layout);
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_closure.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(fn_ptr),
                        RtArg::Raw(raw_fn_ptr),
                        RtArg::Raw(layout_id),
                        RtArg::ValSliceWithLen(&eval_type_args),
                        RtArg::ValSliceWithLen(&eval_caps),
                    ],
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
                        let use_recv = self.builder.ins().iconst(types::I8, 0);
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method_typed.call_target(),
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(raw_fn_ptr),
                                RtArg::Val(recv),
                                RtArg::ValSliceWithLen(&eval_tas),
                                RtArg::Raw(use_recv),
                            ],
                        ))
                    }
                    baml_bcu::mir::BoundFrame::Receiver if target_spec.type_arity > 0 => {
                        let zero = self.builder.ins().iconst(types::I64, 0);
                        let use_recv = self.builder.ins().iconst(types::I8, 1);
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method_typed.call_target(),
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(raw_fn_ptr),
                                RtArg::Val(recv),
                                RtArg::Raw(zero),
                                RtArg::Raw(zero),
                                RtArg::Raw(use_recv),
                            ],
                        ))
                    }
                    _ => {
                        let tramp_cl_id = self.symbols.trampolines[&cfid];
                        let tramp_fref = self.func_ref(tramp_cl_id);
                        let fn_ptr = self.builder.ins().func_addr(types::I64, tramp_fref);
                        let layout_id = self.builder.ins().iconst(types::I64, 0);
                        Ok(self.call_rt_out(
                            self.symbols.runtime.alloc_bound_method.call_target(),
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(fn_ptr),
                                RtArg::Raw(raw_fn_ptr),
                                RtArg::Raw(layout_id),
                                RtArg::Val(recv),
                            ],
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
                let iface_ptr = self.load_interface_ptr(iface.name);
                let fidx = self
                    .builder
                    .ins()
                    .iconst(types::I32, i64::from(*field_index));
                let res = self.call_rt_out(
                    self.symbols.runtime.virtual_field_get.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::Raw(fidx),
                    ],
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
                    Ok(self.call_rt_out(
                        self.symbols.runtime.alloc_realized_func.call_target(),
                        &[
                            RtArg::Mutator,
                            RtArg::Raw(ptr),
                            RtArg::ValSliceWithLen(&eval_tas),
                        ],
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
                    let res = self.call_rt_out(
                        self.symbols.runtime.specialize_callable.call_target(),
                        &[
                            RtArg::Mutator,
                            RtArg::Val(val),
                            RtArg::ValSliceWithLen(&eval_tas),
                        ],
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
                Ok(self.call_rt_out(
                    self.symbols.runtime.bytes_from_raw.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len)],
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
                let res_b = self.call_rt_scalar(
                    self.symbols.runtime.satisfies_bound.call_target(),
                    &[RtArg::Mutator, RtArg::Val(ty_val), RtArg::Val(bound_val)],
                );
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

                let val = self.call_rt_out(
                    self.symbols.runtime.make_virtual_bound_method.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(recv),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&eval_iface_args),
                        RtArg::Raw(midx_val),
                        RtArg::ValSliceWithLen(&eval_tas),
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

                let val = self.call_rt_out(
                    self.symbols.runtime.make_virtual_func.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(self_ty_val),
                        RtArg::Raw(iface_ptr),
                        RtArg::ValSliceWithLen(&eval_iface_args),
                        RtArg::Raw(midx_val),
                        RtArg::ValSliceWithLen(&eval_tas),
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
                let val = self.call_rt_out(
                    self.symbols.runtime.current_package.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(idx_val)],
                );
                self.emit_exception_check(unwind);
                Ok(val)
            }
            // `push` sees the pushed value unboxed, to know when it is a scalar.
            Rvalue::Heap {
                op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                args,
            } if args.len() == 2 => {
                let arr = self.lower_operand(&args[0], unwind)?;
                let val = self.lower_operand_val(&args[1], unwind)?;
                Ok(self.emit_array_push(arr, val))
            }
            Rvalue::Heap { op, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.lower_operand(a, unwind)?);
                }
                self.lower_inline_heap_op(*op, &eval_args, dest_place, unwind)
            }
        }
    }

    fn dest_list_elem_template(
        &self,
        dest_place: Option<&Place>,
        fallback_type_arg0: bool,
    ) -> TyTemplate {
        let type_param_names = self
            .spec
            .mir_func(self.program)
            .signature
            .as_ref()
            .map_or(&[][..], |s| s.type_param_names.as_slice());
        let fallback = if fallback_type_arg0 && !self.type_arg_vars.is_empty() {
            TyTemplate::TypeArgRef(0)
        } else {
            TyTemplate::Unknown
        };
        dest_place
            .and_then(|p| crate::reach::dest_list_elem_template(self.body, p, type_param_names))
            .unwrap_or(fallback)
    }

    /// Bump-allocates `alloc_size` bytes (at most [`LARGE_OBJECT_THRESHOLD`])
    /// from the worker's nursery TLAB, calling `baml_rt_alloc` when the TLAB
    /// is exhausted. Both paths return nursery memory, since the runtime
    /// serves sizes under the threshold only from a TLAB.
    fn emit_nursery_alloc(&mut self, alloc_size: usize) -> FreshNurseryPtr {
        debug_assert!(alloc_size <= LARGE_OBJECT_THRESHOLD);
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
        let fits = self
            .builder
            .ins()
            .icmp(IntCC::UnsignedGreaterThanOrEqual, rem, alloc_sz_val);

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
        let slow_ptr = self.call_rt_scalar(
            self.symbols.runtime.alloc.call_target(),
            &[RtArg::Mutator, RtArg::Raw(alloc_sz_val)],
        );
        self.builder.ins().jump(done_bb, &[slow_ptr.into()]);

        self.builder.switch_to_block(done_bb);
        FreshNurseryPtr(self.builder.block_params(done_bb)[0])
    }

    /// Builds the array literal `[elems...]` of element type `elem_tmpl`.
    ///
    /// The storage (capacity `elems.len()`) and the array object come from
    /// one nursery bump, storage first, and are initialized with plain stores.
    /// Neither needs the lock, a fence, an atomic publication or a card mark:
    /// no other thread can reach the array until its value is stored into
    /// shared memory, and that store is barriered and fenced like the one
    /// that publishes a fresh class instance; no collection can run between
    /// the bump and the last initializing store (`no_safepoint`), and the
    /// element values exist before the bump; both objects are in the nursery,
    /// whose cards are always dirty.
    ///
    /// `[]` and literals too large for the nursery take the runtime calls:
    /// the runtime backs an empty array with a shared empty storage, which
    /// costs nothing until the first push.
    fn lower_array_literal(
        &mut self,
        elem_tmpl: &TyTemplate,
        elems: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let elem_ty_val = self.eval_ty_template_val(elem_tmpl, "array literal")?;
        let mut eval_elems = Vec::with_capacity(elems.len());
        for op in elems {
            eval_elems.push(self.lower_operand(op, unwind)?);
        }

        let storage_size = ARRAY_STORAGE_DATA_OFFSET + eval_elems.len() * VALUE_SIZE;
        let alloc_size = storage_size + ARRAY_SIZE;
        if eval_elems.is_empty()
            || alloc_size > LARGE_OBJECT_THRESHOLD
            || self.profile == RuntimeProfile::Checked
        {
            let cap = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(eval_elems.len()).unwrap());
            let arr = self.call_rt_out(
                self.symbols.runtime.alloc_array.call_target(),
                &[RtArg::Mutator, RtArg::Raw(cap), RtArg::Payload(elem_ty_val)],
            );
            for elem in eval_elems {
                let _ = self.call_rt_scalar(
                    self.symbols.runtime.array_push.call_target(),
                    &[RtArg::Mutator, RtArg::Val(arr), RtArg::Val(elem)],
                );
            }
            return Ok(arr);
        }

        // A frame's type argument may be absent (null); the runtime then
        // records the element type as `unknown`.
        let unknown_ty = matches!(elem_tmpl, TyTemplate::TypeArgRef(_))
            .then(|| self.load_type_ptr(&TypeKey::Unknown));
        let storage = self.emit_nursery_alloc(alloc_size);
        let len = i64::try_from(eval_elems.len()).unwrap();
        let arr_ptr = self.no_safepoint(|ns| {
            let mem = MemFlagsData::trusted();
            let storage_word0 = ns
                .ins()
                .iconst(types::I64, i64::from(ObjectLayout::ArrayStorage as u8));
            ns.ins().store(mem, storage_word0, storage.0, 0);
            let len_val = ns.ins().iconst(types::I64, len);
            ns.ins().store(
                mem,
                len_val,
                storage.0,
                i32::try_from(ARRAY_STORAGE_CAPACITY_OFFSET).unwrap(),
            );
            for (i, &elem) in eval_elems.iter().enumerate() {
                let off = i32::try_from(ARRAY_STORAGE_DATA_OFFSET + i * VALUE_SIZE).unwrap();
                ns.store_fresh_nursery_slot(storage, off, elem);
            }

            let arr = FreshNurseryPtr(
                ns.ins()
                    .iadd_imm_s(storage.0, i64::try_from(storage_size).unwrap()),
            );
            let (_, ty_payload) = ns.unpack_val(elem_ty_val);
            let ty_ptr = match unknown_ty {
                Some(unknown) => ns.ins().select(ty_payload, ty_payload, unknown),
                None => ty_payload,
            };
            let arr_word0 = ns
                .ins()
                .iconst(types::I64, i64::from(ObjectLayout::Array as u8));
            ns.ins().store(mem, arr_word0, arr.0, 0);
            ns.ins()
                .store(mem, ty_ptr, arr.0, i32::try_from(ARRAY_TY_OFFSET).unwrap());
            ns.ins().store(
                mem,
                len_val,
                arr.0,
                i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
            );
            ns.ins().store(
                mem,
                storage.0,
                arr.0,
                i32::try_from(ARRAY_PTR_OFFSET).unwrap(),
            );
            arr.0
        });
        Ok(self.ptr_val(TAG_OBJ_ARRAY.raw(), arr_ptr))
    }

    fn lower_aggregate(
        &mut self,
        kind: &AggregateKind,
        fields: &[Operand],
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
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
                    FreshNursery { val: GcVal, ptr: FreshNurseryPtr },
                    RuntimeAllocated { val: GcVal },
                }

                let alloc = if *finalizable
                    || has_cleanup
                    || alloc_size > LARGE_OBJECT_THRESHOLD
                    || self.profile == RuntimeProfile::Checked
                {
                    let val = self.call_rt_out(
                        self.symbols.runtime.alloc_instance.call_target(),
                        &[RtArg::Mutator, RtArg::Raw(class_ptr)],
                    );
                    InstAlloc::RuntimeAllocated { val }
                } else {
                    let FreshNurseryPtr(raw_ptr) = self.emit_nursery_alloc(alloc_size);
                    let mem = MemFlagsData::trusted();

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
                self.no_safepoint(|ns| {
                    let rt_ptr = nursery_ptr.is_none().then(|| ns.unpack_val(inst_val).1);
                    let slots = (0..generic_count)
                        .map(|gi| eval_type_args.get(gi).copied().unwrap_or(null))
                        .chain(
                            (0..field_count).map(|fi| eval_fields.get(fi).copied().unwrap_or(null)),
                        );
                    for (slot_idx, slot_val) in slots.enumerate() {
                        let off =
                            i32::try_from(INSTANCE_SLOTS_OFFSET + slot_idx * VALUE_SIZE).unwrap();
                        if let Some(ptr) = nursery_ptr {
                            ns.store_fresh_nursery_slot(ptr, off, slot_val);
                        } else {
                            ns.store_value_atomic(rt_ptr.unwrap(), off, slot_val);
                        }
                    }
                });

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
                Ok(self.call_rt_out(
                    self.symbols.runtime.alloc_tuple.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::ValSlice(&eval_elems),
                        RtArg::ValSlice(&eval_tys),
                        RtArg::Raw(len_val),
                    ],
                ))
            }
            AggregateKind::Array => {
                let elem_tmpl = self.dest_list_elem_template(dest_place, false);
                self.lower_array_literal(&elem_tmpl, fields, unwind)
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
                        let rem = self.call_rt_scalar(
                            self.symbols.runtime.fmod.call_target(),
                            &[RtArg::Raw(l), RtArg::Raw(r)],
                        );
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
                match op {
                    BinOp::Add => Ok(LoweredVal::Boxed(self.call_rt_out(
                        self.symbols.runtime.string_concat.call_target(),
                        &[RtArg::Mutator, RtArg::Val(lv), RtArg::Val(rv)],
                    ))),
                    BinOp::Eq => {
                        let eq = self.call_rt_scalar(
                            self.symbols.runtime.string_eq.call_target(),
                            &[RtArg::Val(lv), RtArg::Val(rv)],
                        );
                        Ok(LoweredVal::Bool(eq))
                    }
                    BinOp::Ne => {
                        let eq = self.call_rt_scalar(
                            self.symbols.runtime.string_eq.call_target(),
                            &[RtArg::Val(lv), RtArg::Val(rv)],
                        );
                        let ne = self.builder.ins().icmp_imm_s(IntCC::Equal, eq, 0);
                        Ok(LoweredVal::Bool(ne))
                    }
                    BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord = self.call_rt_scalar(
                            self.symbols.runtime.string_cmp.call_target(),
                            &[RtArg::Val(lv), RtArg::Val(rv)],
                        );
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
                        let op_tag = match op {
                            BinOp::Add => BigintOp::Add,
                            BinOp::Sub => BigintOp::Sub,
                            BinOp::Mul => BigintOp::Mul,
                            BinOp::Div => BigintOp::Div,
                            BinOp::Mod => BigintOp::Mod,
                            BinOp::BitAnd => BigintOp::BitAnd,
                            BinOp::BitOr => BigintOp::BitOr,
                            BinOp::BitXor => BigintOp::BitXor,
                            BinOp::Shl => BigintOp::Shl,
                            BinOp::Shr => BigintOp::Shr,
                            _ => unreachable!(),
                        };
                        let op_i32 = self
                            .builder
                            .ins()
                            .iconst(types::I32, i64::from(op_tag as u8));
                        let res = self.call_rt_out(
                            self.symbols.runtime.bigint_binop.call_target(),
                            &[
                                RtArg::Mutator,
                                RtArg::Raw(op_i32),
                                RtArg::Val(lv),
                                RtArg::Val(rv),
                            ],
                        );
                        if matches!(op, BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr) {
                            self.emit_exception_check(unwind);
                        }
                        Ok(LoweredVal::Boxed(res))
                    }
                    BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                        let ord = self.call_rt_scalar(
                            self.symbols.runtime.bigint_cmp.call_target(),
                            &[RtArg::Val(lv), RtArg::Val(rv)],
                        );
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

    fn lower_is_truthy_i8(&mut self, val: GcVal, operand: &Operand) -> ir::Value {
        // Static type fast paths for known scalars (1 instruction, zero branching).
        match operand {
            Operand::Constant(Constant::Bool(_) | Constant::Int(_)) => {
                let p = self.unpack_known_scalar(val);
                return self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
            }
            Operand::Constant(Constant::Float(_)) => {
                let p = self.unpack_known_scalar(val);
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
                    let p = self.unpack_known_scalar(val);
                    return self.builder.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
                }
                Some(RuntimeTy::Float) => {
                    let p = self.unpack_known_scalar(val);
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
        let (obj_bb, merge_bb) = self.no_safepoint(|ns| {
            let (h, p) = ns.unpack_val(val);
            let tid = ns.ins().band_imm_u(h, i64::try_from(TYPE_ID_MASK).unwrap());

            let falsy_bb = ns.create_block();
            let chk_scalar_bb = ns.create_block();
            let scalar_bb = ns.create_block();
            let chk_float_bb = ns.create_block();
            let float_bb = ns.create_block();
            let obj_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I8);

            let is_null =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(TruncatedTypeTag::NULL.raw()));
            let is_omitted = ns.ins().icmp_imm_s(
                IntCC::Equal,
                tid,
                i64::from(TruncatedTypeTag::OMITTED.raw()),
            );
            let is_falsy_imm = ns.ins().bor(is_null, is_omitted);
            ns.ins()
                .brif(is_falsy_imm, falsy_bb, &[], chk_scalar_bb, &[]);

            ns.switch_to_block(falsy_bb);
            let false_b = ns.ins().iconst(types::I8, 0);
            ns.ins().jump(merge_bb, &[false_b.into()]);

            ns.switch_to_block(chk_scalar_bb);
            let is_bool =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(TruncatedTypeTag::BOOL.raw()));
            let is_int =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(TruncatedTypeTag::INT.raw()));
            let is_scalar = ns.ins().bor(is_bool, is_int);
            ns.ins().brif(is_scalar, scalar_bb, &[], chk_float_bb, &[]);

            ns.switch_to_block(scalar_bb);
            let pay_nz = ns.ins().icmp_imm_s(IntCC::NotEqual, p, 0);
            ns.ins().jump(merge_bb, &[pay_nz.into()]);

            ns.switch_to_block(chk_float_bb);
            let is_float =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, tid, i64::from(TruncatedTypeTag::FLOAT.raw()));
            ns.ins().brif(is_float, float_bb, &[], obj_bb, &[]);

            ns.switch_to_block(float_bb);
            let f = ns.ins().bitcast(types::F64, MemFlagsData::new(), p);
            let fzero = ns.ins().f64const(0.0);
            let f_nz = ns.ins().fcmp(FloatCC::NotEqual, f, fzero);
            ns.ins().jump(merge_bb, &[f_nz.into()]);

            (obj_bb, merge_bb)
        });

        self.builder.switch_to_block(obj_bb);
        let obj_t = self.call_rt_scalar(
            self.symbols.runtime.is_truthy.call_target(),
            &[RtArg::Val(val)],
        );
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
                Ok(LoweredVal::Boxed(self.call_rt_out(
                    self.symbols.runtime.bigint_neg.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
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

    fn emit_trap(
        &mut self,
        trap: RtTrap,
        arg0: ir::Value,
        arg1: ir::Value,
        unwind: Option<ValidUnwindTarget>,
    ) {
        let code = self.builder.ins().iconst(types::I8, i64::from(trap as u8));
        self.call_rt_void(
            self.symbols.runtime.trap.call_target(),
            &[
                RtArg::Mutator,
                RtArg::Raw(code),
                RtArg::Raw(arg0),
                RtArg::Raw(arg1),
            ],
        );
        self.emit_unwind_transfer(unwind);
    }

    /// Computes the `baml_type::typetag::*` `i64` tag of any runtime `Value`.
    fn emit_type_tag_i64(&mut self, val: GcVal) -> ir::Value {
        const _: () = assert!(INSTANCE_TYPE_TAG_OFFSET == RUST_INSTANCE_TYPE_TAG_OFFSET);

        self.no_safepoint(|ns| {
            let (hdr, ptr) = ns.unpack_val(val);
            let tid = ns
                .ins()
                .band_imm_u(hdr, i64::try_from(TYPE_ID_MASK).unwrap());

            let is_obj = ns.ins().icmp_imm_s(
                IntCC::UnsignedGreaterThan,
                tid,
                i64::from(TruncatedTypeTag::OMITTED.raw()),
            );

            let obj_bb = ns.create_block();
            let imm_bb = ns.create_block();
            let inst_bb = ns.create_block();
            let other_obj_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I64);

            ns.ins().brif(is_obj, obj_bb, &[], imm_bb, &[]);

            // Immediate scalar (`<= TAG_OMITTED`): map `TruncatedTypeTag` -> `typetag::*`.
            ns.switch_to_block(imm_bb);
            let mut imm_res = ns.ins().iconst(types::I64, typetag::UNKNOWN);
            let imm_pairs: &[(u32, i64)] = &[
                (TruncatedTypeTag::NULL.raw(), typetag::NULL),
                (TruncatedTypeTag::BOOL.raw(), typetag::BOOL),
                (TruncatedTypeTag::INT.raw(), typetag::INT),
                (TruncatedTypeTag::FLOAT.raw(), typetag::FLOAT),
            ];
            for &(rt_tag, mir_tag) in imm_pairs {
                let m = ns.ins().icmp_imm_s(IntCC::Equal, tid, i64::from(rt_tag));
                let c = ns.ins().iconst(types::I64, mir_tag);
                imm_res = ns.ins().select(m, c, imm_res);
            }
            ns.ins().jump(merge_bb, &[imm_res.into()]);

            // Heap object: inspect `ObjectHeader::layout` at `[ptr + 0]`.
            ns.switch_to_block(obj_bb);
            let mem = MemFlagsData::trusted();
            let layout = ns.ins().load(
                types::I8,
                mem,
                ptr,
                i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
            );
            let is_inst = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::Instance as u8),
            );
            let is_rust_inst = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::RustInstance as u8),
            );
            let is_inst_like = ns.ins().bor(is_inst, is_rust_inst);
            ns.ins().brif(is_inst_like, inst_bb, &[], other_obj_bb, &[]);

            // Instance / RustInstance: read `type_tag` directly at offset +8 (zero class deref).
            ns.switch_to_block(inst_bb);
            let raw_tag = ns.ins().load(
                types::I64,
                mem,
                ptr,
                i32::try_from(INSTANCE_TYPE_TAG_OFFSET).unwrap(),
            );
            let is_anon = ns.ins().icmp_imm_s(IntCC::Equal, raw_tag, 0);
            let unknown_tag = ns.ins().iconst(types::I64, typetag::UNKNOWN);
            let cls_tag = ns.ins().select(is_anon, unknown_tag, raw_tag);
            ns.ins().jump(merge_bb, &[cls_tag.into()]);

            // Other heap objects: map `ObjectLayout` -> `baml_type::typetag::*`.
            ns.switch_to_block(other_obj_bb);
            let mut res = ns.ins().iconst(types::I64, typetag::UNKNOWN);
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
                let m = ns
                    .ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(obj_layout as u8));
                let c = ns.ins().iconst(types::I64, mir_tag);
                res = ns.ins().select(m, c, res);
            }
            ns.ins().jump(merge_bb, &[res.into()]);

            ns.switch_to_block(merge_bb);
            ns.block_params(merge_bb)[0]
        })
    }

    fn emit_is_panic_bool(&mut self, val: GcVal) -> ir::Value {
        self.no_safepoint(|ns| {
            let (hdr, _) = ns.unpack_val(val);
            #[allow(clippy::cast_possible_wrap)]
            let masked = ns.ins().band_imm_u(hdr, PANIC_BIT as i64);
            ns.ins().icmp_imm_s(IntCC::NotEqual, masked, 0)
        })
    }

    /// Materializes a [`TyTemplate`] into a runtime `Value` (`tag::TYPE`).
    ///
    /// Resolves direct `TyTemplate::TypeArgRef(slot)` from the current frame's
    /// `type_arg_vars[slot]` and static ground templates from `__baml_types_table`.
    fn eval_ty_template_val(
        &mut self,
        tmpl: &TyTemplate,
        construct: &str,
    ) -> Result<GcVal, UnsupportedMir> {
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
            return Ok(self.use_gc_var(var));
        }
        let key = template_to_type_key(self.program, tmpl);
        if crate::reach::template_is_parametric(tmpl) {
            let ty_idx = self.reach.type_index(&key);
            let frame_tas: Vec<GcVal> = (0..self.type_arg_vars.len())
                .map(|i| self.use_gc_var(self.type_arg_vars[i]))
                .collect();
            let idx_v = self
                .builder
                .ins()
                .iconst(types::I64, i64::try_from(ty_idx).expect("ty_idx fits i64"));
            return Ok(self.call_rt_out(
                self.symbols.runtime.eval_type_template.call_target(),
                &[
                    RtArg::Mutator,
                    RtArg::Raw(idx_v),
                    RtArg::ValSliceWithLen(&frame_tas),
                ],
            ));
        }
        let ptr = self.load_type_ptr(&key);
        Ok(self.ptr_val(TAG_OBJ_TYPE.raw(), ptr))
    }

    fn emit_type_test_bool(
        &mut self,
        val: GcVal,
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
                    return Ok(self.no_safepoint(|ns| {
                        let (vh, _) = ns.unpack_val(val);
                        let tid = ns
                            .ins()
                            .band_imm_u(vh, i64::try_from(TYPE_ID_MASK).unwrap());
                        ns.ins().icmp_imm_s(IntCC::Equal, tid, i64::from(expected))
                    }));
                }
                _ => {}
            }
        }
        let ty_arg = match test {
            TypeTest::Class { class, args } => {
                if args.is_empty() {
                    RtArg::Raw(self.load_type_ptr(&TypeKey::Class(*class, Vec::new())))
                } else {
                    let tmpl = TyTemplate::Class(*class, args.clone().into_boxed_slice());
                    let ty_val = self.eval_ty_template_val(&tmpl, "TypeTest::Class")?;
                    RtArg::Payload(ty_val)
                }
            }
            TypeTest::Enum(id) => {
                let key = TypeKey::Enum(*id);
                RtArg::Raw(self.load_type_ptr(&key))
            }
            TypeTest::Template(tmpl) => {
                let ty_val = self.eval_ty_template_val(tmpl, "TypeTest::Template")?;
                RtArg::Payload(ty_val)
            }
        };
        Ok(self.call_rt_scalar(
            self.symbols.runtime.is_type.call_target(),
            &[RtArg::Mutator, RtArg::Val(val), ty_arg],
        ))
    }

    fn emit_len_i64(&mut self, val: GcVal) -> ir::Value {
        let (str_bb, merge_bb) = self.no_safepoint(|ns| {
            let (_hdr, ptr) = ns.unpack_val(val);
            let mem = MemFlagsData::trusted();
            let layout = ns.ins().load(
                types::I8,
                mem,
                ptr,
                i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
            );

            let arr_bb = ns.create_block();
            let map_check_bb = ns.create_block();
            let map_bb = ns.create_block();
            let tup_check_bb = ns.create_block();
            let tup_bb = ns.create_block();
            let bytes_check_bb = ns.create_block();
            let bytes_bb = ns.create_block();
            let str_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.append_block_param(merge_bb, types::I64);

            let is_arr =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Array as u8));
            ns.ins().brif(is_arr, arr_bb, &[], map_check_bb, &[]);

            ns.switch_to_block(arr_bb);
            let l = ns.ins().load(
                types::I64,
                mem,
                ptr,
                i32::try_from(ARRAY_LEN_OFFSET).unwrap(),
            );
            ns.ins().jump(merge_bb, &[l.into()]);

            ns.switch_to_block(map_check_bb);
            let is_map =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Map as u8));
            ns.ins().brif(is_map, map_bb, &[], tup_check_bb, &[]);

            ns.switch_to_block(map_bb);
            let l32 = ns
                .ins()
                .load(types::I32, mem, ptr, i32::try_from(MAP_LEN_OFFSET).unwrap());
            let l = ns.ins().uextend(types::I64, l32);
            ns.ins().jump(merge_bb, &[l.into()]);

            ns.switch_to_block(tup_check_bb);
            let is_tup =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Tuple as u8));
            ns.ins().brif(is_tup, tup_bb, &[], bytes_check_bb, &[]);

            ns.switch_to_block(tup_bb);
            let l32 = ns.ins().load(
                types::I32,
                mem,
                ptr,
                i32::try_from(TUPLE_LEN_OFFSET).unwrap(),
            );
            let l = ns.ins().uextend(types::I64, l32);
            ns.ins().jump(merge_bb, &[l.into()]);

            ns.switch_to_block(bytes_check_bb);
            let is_bytes =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Bytes as u8));
            ns.ins().brif(is_bytes, bytes_bb, &[], str_bb, &[]);

            ns.switch_to_block(bytes_bb);
            let l = ns.ins().load(
                types::I64,
                mem,
                ptr,
                i32::try_from(BYTES_LEN_OFFSET).unwrap(),
            );
            ns.ins().jump(merge_bb, &[l.into()]);

            (str_bb, merge_bb)
        });

        self.builder.switch_to_block(str_bb);
        let slen = self.call_rt_scalar(
            self.symbols.runtime.string_len.call_target(),
            &[RtArg::Val(val)],
        );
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
                        self.no_safepoint(|ns| {
                            let (rh, rp) = ns.unpack_val(ret_val);
                            ns.ins().return_(&[rh, rp]);
                        });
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
                self.call_rt_void(
                    self.symbols.runtime.throw.call_target(),
                    &[RtArg::Mutator, RtArg::Val(val)],
                );
                self.emit_unwind_transfer(block_unwind);
            }
            Terminator::Rethrow { value, context } => {
                let val = self.lower_operand(value, block_unwind)?;
                let ctx = self.lower_operand(context, block_unwind)?;
                self.call_rt_void(
                    self.symbols.runtime.rethrow.call_target(),
                    &[RtArg::Mutator, RtArg::Val(val), RtArg::Val(ctx)],
                );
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
                let eff_unwind = self.validate_unwind(*unwind)?.or(block_unwind);
                let effective_len = args.len().saturating_sub(usize::from(*has_trace));
                let value_arg_ops = &args[..effective_len];
                let callee_val = self.lower_operand(callee, eff_unwind)?;
                let res = if layout.0.iter().any(Option::is_some) {
                    self.lower_indirect_call_with_layout(
                        callee_val,
                        value_arg_ops,
                        layout,
                        eff_unwind,
                    )?
                } else {
                    self.lower_indirect_call(callee_val, &[], value_arg_ops, eff_unwind)?
                };
                self.write_place(destination, LoweredVal::Boxed(res), eff_unwind)?;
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
                    let merge_res = self.append_gc_block_param(merge_bb);
                    let fallback_bb = self.builder.create_block();

                    let inst_cls = self.no_safepoint(|ns| {
                        let check_cls_bb = ns.create_block();
                        let (rh0, rp0) = ns.unpack_val(recv);
                        let is_inst =
                            ns.emit_is_object_with_layout(rh0, rp0, ObjectLayout::Instance);
                        ns.ins().brif(is_inst, check_cls_bb, &[], fallback_bb, &[]);

                        ns.switch_to_block(check_cls_bb);
                        ns.ins().load(
                            types::I64,
                            MemFlagsData::trusted(),
                            rp0,
                            i32::try_from(INSTANCE_CLASS_OFFSET).unwrap(),
                        )
                    });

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
                            self.builder.ins().jump(merge_bb, &[hit_val.as_block_arg()]);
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
                    self.builder.ins().jump(merge_bb, &[fb_res.as_block_arg()]);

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
                self.write_place(destination, LoweredVal::Boxed(res), eff_unwind)?;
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
                let packed_val = self
                    .builder
                    .ins()
                    .iconst(types::I64, packed_slots.cast_signed());
                let fut_val = self.call_rt_out(
                    self.symbols.runtime.spawn_plan_direct.call_target(),
                    &[RtArg::Mutator, RtArg::Val(plan_val), RtArg::Raw(packed_val)],
                );
                self.emit_exception_check(eff_unwind);
                self.write_place(future, LoweredVal::Boxed(fut_val), eff_unwind)?;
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

                // Inline fast path: acquire-load `future.state` and compare directly
                // against `FUTURE_READY` (1). Pending futures (0 or aligned waiter
                // pointers), `FUTURE_ERROR` (2), and `FUTURE_CANCELLED` (3) all take
                // the cold `baml_rt_await_slow` path (which sets `FUTURE_FLAG_OBSERVED`).
                let (slow_bb, merge_bb, merge_res) = self.no_safepoint(|ns| {
                    let (_, fp) = ns.unpack_val(fut_val);
                    let state_addr = ns
                        .ins()
                        .iadd_imm_s(fp, i64::try_from(FUTURE_STATE_OFFSET).unwrap());
                    let raw_state =
                        ns.ins()
                            .atomic_load(types::I64, MemFlagsData::trusted(), state_addr);
                    let is_ready = ns.ins().icmp_imm_s(
                        IntCC::Equal,
                        raw_state,
                        i64::try_from(FUTURE_READY).unwrap(),
                    );

                    let fast_bb = ns.create_block();
                    let slow_bb = ns.create_block();
                    let merge_bb = ns.create_block();
                    ns.set_cold_block(slow_bb);
                    let merge_res =
                        GcVal::from_existing(ns.append_block_param(merge_bb, types::I128));

                    ns.ins().brif(is_ready, fast_bb, &[], slow_bb, &[]);

                    // Fast path: load `future.value` via relaxed 128-bit atomic load.
                    ns.switch_to_block(fast_bb);
                    let fast_val =
                        ns.load_value_atomic(fp, i32::try_from(FUTURE_VALUE_OFFSET).unwrap());
                    ns.ins().jump(merge_bb, &[fast_val.as_block_arg()]);

                    (slow_bb, merge_bb, merge_res)
                });
                self.builder
                    .declare_value_needs_stack_map(merge_res.as_tracked_i128());

                // Cold slow path: call naked `baml_rt_await_slow(fh, fp, shielded_flag)`.
                self.builder.switch_to_block(slow_bb);
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let slow_val = self.call_rt_pair(
                    self.symbols.runtime.await_slow.call_target(),
                    &[RtArg::Val(fut_val), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(eff_unwind);
                self.builder
                    .ins()
                    .jump(merge_bb, &[slow_val.as_block_arg()]);

                self.builder.switch_to_block(merge_bb);
                self.write_place(destination, LoweredVal::Boxed(merge_res), eff_unwind)?;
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
                self.write_place(destination, LoweredVal::Boxed(result), eff_unwind)?;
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
        let fut_val = self.call_rt_out(
            self.symbols.runtime.spawn_closure.call_target(),
            &[RtArg::Mutator, RtArg::Val(body_val), RtArg::Val(ty_val)],
        );
        self.emit_exception_check(eff_unwind);
        self.write_place(future, LoweredVal::Boxed(fut_val), eff_unwind)?;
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

    fn unknown_type_val(&mut self) -> GcVal {
        let up = self.load_type_ptr(&TypeKey::Unknown);
        self.ptr_val(TAG_OBJ_TYPE.raw(), up)
    }

    /// Enforces that every incoming type parameter required by the callee is
    /// explicitly supplied at the call boundary (`NB-25` / `NB-100`).
    /// Trailing `BindType` local type slots (`>= required_incoming`) are padded
    /// with `TypeKey::Unknown` by the caller and overwritten inside the callee;
    /// extra trailing MIR type arguments beyond `type_arity` are ignored.
    fn checked_call_type_args<'b>(
        &self,
        construct: &str,
        callee_name: &str,
        required_incoming: usize,
        provided: &'b [GcVal],
    ) -> Result<&'b [GcVal], UnsupportedMir> {
        if provided.len() < required_incoming {
            return Err(self.unsupported(
                construct,
                format!(
                    "call to `{callee_name}` passed {} type argument(s), expected at least {required_incoming}",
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
        type_arg_vals: &[GcVal],
        value_arg_ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<LoweredVal>, UnsupportedMir> {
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
                // Evaluate ALL value operands FIRST while `type_arg_vals` and earlier
                // boxed arguments remain `GcVal`s tracked in Cranelift GC stack maps.
                let mut evaluated_args: Vec<LoweredVal> = Vec::with_capacity(callee_spec.arity);
                let mut omitted_cached: Option<GcVal> = None;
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

                let mut rt_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + callee_spec.type_arity
                        + callee_spec.arity,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    rt_args.push(RtArg::Raw(zero));
                }
                if callee_spec.type_arity > 0 {
                    let targs = self.checked_call_type_args(
                        "DirectCallTypeArgs",
                        &callee_spec.display_name,
                        callee_spec.required_incoming_type_args,
                        type_arg_vals,
                    )?;
                    let mut unknown_ty: Option<GcVal> = None;
                    for ti in 0..callee_spec.type_arity {
                        let tv = targs.get(ti).copied().unwrap_or_else(|| {
                            *unknown_ty.get_or_insert_with(|| self.unknown_type_val())
                        });
                        rt_args.push(RtArg::Val(tv));
                    }
                }
                for ev in evaluated_args {
                    match ev {
                        LoweredVal::Boxed(av) => rt_args.push(RtArg::Val(av)),
                        LoweredVal::Int(v) | LoweredVal::Float(v) | LoweredVal::Bool(v) => {
                            rt_args.push(RtArg::Raw(v));
                        }
                    }
                }
                let cl_id = self.symbols.internal_func_id(cfid);
                let is_tail = tail_ctx.is_some_and(|(dest, target)| {
                    self.is_eligible_tail_call(callee_spec, dest, target, unwind)
                });
                let call = self.call_baml(cl_id, &rt_args, is_tail);
                if is_tail {
                    return Ok(None);
                }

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
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
        tail_ctx: Option<(&Place, BlockId)>,
    ) -> Result<Option<GcVal>, UnsupportedMir> {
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
                let mut rt_args = Vec::with_capacity(
                    usize::from(callee_spec.is_closure)
                        + callee_spec.type_arity
                        + callee_spec.arity,
                );
                if callee_spec.is_closure {
                    let zero = self.builder.ins().iconst(types::I64, 0);
                    rt_args.push(RtArg::Raw(zero));
                }
                if callee_spec.type_arity > 0 {
                    let targs = self.checked_call_type_args(
                        "DirectCallTypeArgs",
                        &callee_spec.display_name,
                        callee_spec.required_incoming_type_args,
                        type_arg_vals,
                    )?;
                    let mut unknown_ty: Option<GcVal> = None;
                    for ti in 0..callee_spec.type_arity {
                        let tv = targs.get(ti).copied().unwrap_or_else(|| {
                            *unknown_ty.get_or_insert_with(|| self.unknown_type_val())
                        });
                        rt_args.push(RtArg::Val(tv));
                    }
                }
                let omitted = self.omitted_val();
                for i in 0..callee_spec.arity {
                    match callee_spec.param_abis[i] {
                        CallValAbi::Boxed => {
                            let av = eval_args.get(i).copied().unwrap_or(omitted);
                            rt_args.push(RtArg::Val(av));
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
                            let ap = self.unpack_known_scalar(av);
                            match abi {
                                CallValAbi::Int => rt_args.push(RtArg::Raw(ap)),
                                CallValAbi::Float => {
                                    let f = self.builder.ins().bitcast(
                                        types::F64,
                                        MemFlagsData::new(),
                                        ap,
                                    );
                                    rt_args.push(RtArg::Raw(f));
                                }
                                CallValAbi::Bool => {
                                    let b = self.builder.ins().ireduce(types::I8, ap);
                                    rt_args.push(RtArg::Raw(b));
                                }
                                CallValAbi::Boxed => unreachable!(),
                            }
                        }
                    }
                }
                let cl_id = self.symbols.internal_func_id(cfid);
                let is_tail = tail_ctx.is_some_and(|(dest, target)| {
                    self.is_eligible_tail_call(callee_spec, dest, target, unwind)
                });
                let call = self.call_baml(cl_id, &rt_args, is_tail);
                if is_tail {
                    return Ok(None);
                }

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
        crate::reach::is_reflect_call_any_func(self.program, *pkg_idx, lf)
    }

    /// Lowers `reflect.call_any<R, E>(f, args)` via our scheduler-safe 3-step sequence
    /// (ZERO Rust frames on `BexTaskStack` while `f` executes, so `spawn`/`await`/`sleep`/GC
    /// and `E` exception unwinding all work natively!):
    /// 1. `baml_rt_call_any_prepare(m, f, args, &prepared) -> trampoline_ptr`
    /// 2. Direct Cranelift `call_indirect(trampoline_sig, trampoline_ptr, &[m, argv_ptr, argc, &out_ret, ta_ptr, nta])`
    /// 3. `baml_rt_call_any_check_ret(m, out_ret, expected_R)`
    fn lower_reflect_call_any(
        &mut self,
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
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

        let ret_val = self.prepare_and_call_trampoline(
            self.symbols.runtime.call_any_prepare.call_target(),
            &[RtArg::Mutator, RtArg::Val(f_val), RtArg::Val(args_val)],
            unwind,
        );

        self.call_rt_void(
            self.symbols.runtime.call_any_check_ret.call_target(),
            &[RtArg::Mutator, RtArg::Val(ret_val), RtArg::Val(expected_r)],
        );
        self.emit_exception_check(unwind);

        Ok(ret_val)
    }

    /// Runs `prepare` (`baml_rt_call_any_prepare` or `baml_rt_call_value_prepare`) and calls
    /// the trampoline it returns. The prepared argument slices are owned by the worker and
    /// not GC-traced, so nothing that can allocate or suspend may go between the two calls.
    fn prepare_and_call_trampoline(
        &mut self,
        prepare: CraneliftFuncId,
        prepare_args: &[RtArg<'_>],
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        let fref = self.func_ref(prepare);
        let (trampoline_ptr, slot) = gc_guard::emit_call_prepare(self.builder, fref, prepare_args);
        self.emit_exception_check(unwind);
        let slot_addr = self.builder.ins().stack_addr(types::I64, slot, 0);
        let [argv_ptr, argc, ta_ptr, nta] = [
            PREPARED_CALL_ARGS_ARGS_OFFSET,
            PREPARED_CALL_ARGS_ARG_COUNT_OFFSET,
            PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET,
            PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET,
        ]
        .map(|off| {
            self.builder.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                slot_addr,
                i32::try_from(off).unwrap(),
            )
        });
        let ret_val =
            self.call_indirect_trampoline_raw(trampoline_ptr, argv_ptr, argc, ta_ptr, nta);
        self.emit_exception_check(unwind);
        ret_val
    }

    /// Reads the `(type_args, type_arg_count)` bound into `callee_val` right before calling it.
    fn bound_type_args(
        &mut self,
        callee_val: GcVal,
        len_addr: ir::Value,
    ) -> (ir::Value, ir::Value) {
        let ptr = self.call_rt_scalar(
            self.symbols.runtime.callable_type_args.call_target(),
            &[RtArg::Mutator, RtArg::Val(callee_val), RtArg::Raw(len_addr)],
        );
        let len = self
            .builder
            .ins()
            .load(types::I64, MemFlagsData::trusted(), len_addr, 0);
        (ptr, len)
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
        recv: GcVal,
        eval_args: &[GcVal],
        eval_type_args: &[GcVal],
        eval_iface_args: &[GcVal],
        iface_id: TypeDefId,
        method_idx: u32,
        unwind: Option<ValidUnwindTarget>,
    ) -> GcVal {
        // Size `type_buf_slot` tightly from the interface's actual max
        // `frame_type_args` across its default method (if any) and all
        // reachable implementors — 0 stack bytes for non-generic interfaces
        // with no default method (`NB-42`).
        let mut max_frame_type_args = 0usize;
        if let LocalTypeDecl::Interface(idecl) = &self.program.type_def(iface_id).1.decl
            && let Some(m) = idecl.methods.get(method_idx as usize)
        {
            let has_default = m.default.is_some() || idecl.structural_default.is_some();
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

        let iface_ptr = self.load_interface_ptr(iface_id);
        let midx_val = self.builder.ins().iconst(types::I32, i64::from(method_idx));

        let total_type_buf_slots = max_frame_type_args + eval_type_args.len();
        let mut type_buf_slot = None;
        let (type_buf_base, cap_val, n_frame_addr) = if total_type_buf_slots == 0 {
            let zero = self.builder.ins().iconst(types::I64, 0);
            (zero, zero, zero)
        } else if max_frame_type_args == 0 {
            let slot = *type_buf_slot.insert(self.alloc_out_value_array_slot(eval_type_args.len()));
            let base = self.builder.ins().stack_addr(types::I64, slot, 0);
            let zero = self.builder.ins().iconst(types::I64, 0);
            (base, zero, zero)
        } else {
            let slot = *type_buf_slot.insert(self.alloc_out_value_array_slot(total_type_buf_slots));
            let base = self.builder.ins().stack_addr(types::I64, slot, 0);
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

        let fn_ptr = self.call_rt_scalar(
            self.symbols.runtime.virtual_resolve.call_target(),
            &[
                RtArg::Mutator,
                RtArg::Val(recv),
                RtArg::Raw(iface_ptr),
                RtArg::ValSliceWithLen(eval_iface_args),
                RtArg::Raw(midx_val),
                RtArg::Raw(type_buf_base),
                RtArg::Raw(cap_val),
                RtArg::Raw(n_frame_addr),
            ],
        );
        // `baml_rt_virtual_resolve` writes the first `n_frame` type arguments and
        // reads none, and the stores below write the rest, so nothing the buffer
        // held before this call is ever read.
        #[cfg(any(debug_assertions, test))]
        if let Some(slot) = type_buf_slot {
            let call = self.builder.func.dfg.value_def(fn_ptr).unwrap_inst();
            self.call_output_slots.insert((call, slot));
        }
        self.emit_exception_check(unwind);

        let total_ntypeargs = if max_frame_type_args == 0 {
            self.no_safepoint(|ns| {
                for (i, &tv) in eval_type_args.iter().enumerate() {
                    ns.store_value_at(type_buf_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                }
            });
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
                self.no_safepoint(|ns| {
                    let frame_bytes = ns
                        .ins()
                        .imul_imm_s(n_frame, i64::try_from(VALUE_SIZE).unwrap());
                    let method_base = ns.ins().iadd(type_buf_base, frame_bytes);
                    for (i, &tv) in eval_type_args.iter().enumerate() {
                        ns.store_value_at(method_base, i32::try_from(i * VALUE_SIZE).unwrap(), tv);
                    }
                    ns.ins()
                        .iadd_imm_s(n_frame, i64::try_from(eval_type_args.len()).unwrap())
                })
            }
        };

        // Pass `eval_args` in their original positional order matching the
        // callee's declared signature (`NB-47`: `Self` need not be parameter 0).
        let res = self.call_indirect_trampoline(fn_ptr, eval_args, type_buf_base, total_ntypeargs);
        self.emit_exception_check(unwind);
        res
    }

    /// Lowers an indirect `Terminator::CallValue` carrying named/optional slots in
    /// `layout` via `baml_rt_call_value_prepare` + scheduler-safe `call_indirect`.
    fn lower_indirect_call_with_layout(
        &mut self,
        callee_val: GcVal,
        value_arg_ops: &[Operand],
        layout: &baml_type::CallLayout,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }

        let encoded = crate::reach::encode_call_layout(layout);
        let blob_idx = self.reach.raw_bytes_index(&encoded);
        let layout_ptr = self.data_addr(self.symbols.raw_bytes_data[blob_idx]);
        let layout_len = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(encoded.len()).unwrap());

        Ok(self.prepare_and_call_trampoline(
            self.symbols.runtime.call_value_prepare.call_target(),
            &[
                RtArg::Mutator,
                RtArg::Val(callee_val),
                RtArg::ValSliceWithLen(&eval_args),
                RtArg::Raw(layout_ptr),
                RtArg::Raw(layout_len),
            ],
            unwind,
        ))
    }

    fn lower_indirect_call(
        &mut self,
        callee_val: GcVal,
        type_arg_vals: &[GcVal],
        value_arg_ops: &[Operand],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let mut eval_args = Vec::with_capacity(value_arg_ops.len());
        for op in value_arg_ops {
            eval_args.push(self.lower_operand(op, unwind)?);
        }

        let nta_slot = self.builder.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            8,
            3,
        ));
        let nta_addr = self.builder.ins().stack_addr(types::I64, nta_slot, 0);

        let done_bb = self.builder.create_block();
        let done_res = self.append_gc_block_param(done_bb);

        let (clo_bb, bm_bb, raw_bb) = self.no_safepoint(|ns| {
            let (_, cp) = ns.unpack_val(callee_val);
            let layout = ns.ins().load(
                types::I8,
                MemFlagsData::trusted(),
                cp,
                i32::try_from(OBJECT_HEADER_LAYOUT_OFFSET).unwrap(),
            );
            let clo_bb = ns.create_block();
            let bm_check_bb = ns.create_block();
            let bm_bb = ns.create_block();
            let raw_bb = ns.create_block();

            let is_clo =
                ns.ins()
                    .icmp_imm_s(IntCC::Equal, layout, i64::from(ObjectLayout::Closure as u8));
            ns.ins().brif(is_clo, clo_bb, &[], bm_check_bb, &[]);

            ns.switch_to_block(bm_check_bb);
            let is_bm = ns.ins().icmp_imm_s(
                IntCC::Equal,
                layout,
                i64::from(ObjectLayout::BoundMethod as u8),
            );
            ns.ins().brif(is_bm, bm_bb, &[], raw_bb, &[]);

            (clo_bb, bm_bb, raw_bb)
        });

        // CLOSURE: `args = [callee_val, eval_args...]`
        self.builder.switch_to_block(clo_bb);
        let clo_fn = self.no_safepoint(|ns| {
            let (_, cp) = ns.unpack_val(callee_val);
            ns.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                cp,
                i32::try_from(CLOSURE_ENTRY_OFFSET).unwrap(),
            )
        });
        let mut clo_args = Vec::with_capacity(eval_args.len() + 1);
        clo_args.push(callee_val);
        clo_args.extend_from_slice(&eval_args);
        let clo_res =
            self.call_indirect_trampoline_with_targs(clo_fn, &clo_args, None, type_arg_vals);
        self.builder.ins().jump(done_bb, &[clo_res.as_block_arg()]);

        // BOUND_METHOD: `args = [bm.receiver, eval_args...]` + arbitrary-length bound `type_args`
        self.builder.switch_to_block(bm_bb);
        let (recv, bm_fn) = self.no_safepoint(|ns| {
            let (_, cp) = ns.unpack_val(callee_val);
            let recv =
                ns.load_value_atomic(cp, i32::try_from(BOUND_METHOD_RECEIVER_OFFSET).unwrap());
            let bm_fn = ns.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                cp,
                i32::try_from(BOUND_METHOD_ENTRY_OFFSET).unwrap(),
            );
            (recv, bm_fn)
        });
        let (bm_ta_ptr, bm_nta) = self.bound_type_args(callee_val, nta_addr);
        let mut bm_args = Vec::with_capacity(eval_args.len() + 1);
        bm_args.push(recv);
        bm_args.extend_from_slice(&eval_args);
        let bm_res = self.call_indirect_trampoline_with_targs(
            bm_fn,
            &bm_args,
            Some((bm_ta_ptr, bm_nta)),
            type_arg_vals,
        );
        self.builder.ins().jump(done_bb, &[bm_res.as_block_arg()]);

        // RAW_FUNCTION / REALIZED_FUNCTION: `args = [eval_args...]` + arbitrary-length bound `type_args`
        self.builder.switch_to_block(raw_bb);
        let raw_fn = self.no_safepoint(|ns| {
            let (_, cp) = ns.unpack_val(callee_val);
            ns.ins().load(
                types::I64,
                MemFlagsData::trusted(),
                cp,
                i32::try_from(RAW_FUNCTION_ENTRY_OFFSET).unwrap(),
            )
        });
        let (raw_ta_ptr, raw_nta) = self.bound_type_args(callee_val, nta_addr);
        let raw_res = self.call_indirect_trampoline_with_targs(
            raw_fn,
            &eval_args,
            Some((raw_ta_ptr, raw_nta)),
            type_arg_vals,
        );
        self.builder.ins().jump(done_bb, &[raw_res.as_block_arg()]);

        self.builder.switch_to_block(done_bb);
        self.emit_exception_check(unwind);
        Ok(done_res)
    }

    /// Helper for extracting positional arguments inside heap-op lowering.
    fn heap_arg(&self, op_name: &str, args: &[GcVal], idx: usize) -> Result<GcVal, UnsupportedMir> {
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
    ) -> GcVal {
        let idx = self.reach.raw_bytes_index(op_name.as_bytes());
        let data_ptr = self.data_addr(self.symbols.raw_bytes_data[idx]);
        let len_v = self
            .builder
            .ins()
            .iconst(types::I64, i64::try_from(op_name.len()).unwrap());
        let val = self.call_rt_out(
            self.symbols
                .runtime
                .unimplemented_native_stdlib
                .call_target(),
            &[RtArg::Mutator, RtArg::Raw(data_ptr), RtArg::Raw(len_v)],
        );
        self.emit_exception_check(unwind);
        val
    }

    /// Lowers a non-suspending [`InlineHeapOp`] from `Rvalue::Heap`.
    ///
    /// `Pure`, `InPlaceMut`, and `InPlaceMutAlloc` are infallible; `AllocHeapOp::DeepCopy`
    /// checks for a pending exception after calling `baml_rt_deep_copy` in case post-copy
    /// map rehashing panics.
    fn lower_inline_heap_op(
        &mut self,
        op: InlineHeapOp,
        args: &[GcVal],
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        match op {
            InlineHeapOp::Pure(sub) => self.lower_pure_heap_op(sub, args),
            InlineHeapOp::InPlaceMut(sub) => self.lower_in_place_mut_heap_op(sub, args),
            InlineHeapOp::Alloc(sub) => self.lower_alloc_heap_op(sub, args, dest_place, unwind),
            InlineHeapOp::InPlaceMutAlloc(sub) => self.lower_in_place_mut_alloc_heap_op(sub, args),
        }
    }

    /// Lowers a read-only, zero-allocation, infallible [`PureHeapOp`].
    ///
    /// Takes no `unwind` target and emits zero exception checks.
    fn lower_pure_heap_op(
        &mut self,
        sub: PureHeapOp,
        args: &[GcVal],
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            PureHeapOp::StringLen => {
                let s = self.heap_arg(name, args, 0)?;
                let len = self.call_rt_scalar(rt.string_len.call_target(), &[RtArg::Val(s)]);
                Ok(self.int_val(len))
            }
            PureHeapOp::StringByteLen => {
                let s = self.heap_arg(name, args, 0)?;
                let len = self.call_rt_scalar(rt.string_byte_len.call_target(), &[RtArg::Val(s)]);
                Ok(self.int_val(len))
            }
            PureHeapOp::FutureState => {
                let f = self.heap_arg(name, args, 0)?;
                let enum_ptr =
                    self.load_optional_enum_ptr(self.reach.concurrency_types.future_state_enum);
                Ok(self.call_rt_out(
                    rt.future_state.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(enum_ptr), RtArg::Val(f)],
                ))
            }
            PureHeapOp::FutureId => {
                let f = self.heap_arg(name, args, 0)?;
                let id = self.call_rt_scalar(rt.future_id.call_target(), &[RtArg::Val(f)]);
                Ok(self.int_val(id))
            }
            PureHeapOp::CancelTokenIsCancelled => {
                let t = self.heap_arg(name, args, 0)?;
                let b = self
                    .call_rt_scalar(rt.cancel_token_is_cancelled.call_target(), &[RtArg::Val(t)]);
                Ok(self.bool_val(b))
            }
            PureHeapOp::SemaphoreCapacity => {
                let s = self.heap_arg(name, args, 0)?;
                let v = self.call_rt_scalar(rt.semaphore_capacity.call_target(), &[RtArg::Val(s)]);
                Ok(self.int_val(v))
            }
            PureHeapOp::SemaphoreActiveCount => {
                let s = self.heap_arg(name, args, 0)?;
                let v =
                    self.call_rt_scalar(rt.semaphore_active_count.call_target(), &[RtArg::Val(s)]);
                Ok(self.int_val(v))
            }
            PureHeapOp::SemaphoreQueuedCount => {
                let s = self.heap_arg(name, args, 0)?;
                let v =
                    self.call_rt_scalar(rt.semaphore_queued_count.call_target(), &[RtArg::Val(s)]);
                Ok(self.int_val(v))
            }
            PureHeapOp::SyncAdmitted => {
                let h = self.heap_arg(name, args, 0)?;
                let b = self.call_rt_scalar(rt.semaphore_admitted.call_target(), &[RtArg::Val(h)]);
                Ok(self.bool_val(b))
            }
            PureHeapOp::ArrayIsPrimitive => {
                let a = self.heap_arg(name, args, 0)?;
                let b = self.call_rt_scalar(rt.array_is_primitive.call_target(), &[RtArg::Val(a)]);
                Ok(self.bool_val(b))
            }
            PureHeapOp::ArrayAt => {
                let a = self.heap_arg(name, args, 0)?;
                let idx = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                Ok(self.emit_array_at_fast(a, idx))
            }
        }
    }

    /// Lowers a GC-allocating [`AllocHeapOp`].
    fn lower_alloc_heap_op(
        &mut self,
        sub: AllocHeapOp,
        args: &[GcVal],
        dest_place: Option<&Place>,
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            AllocHeapOp::StringChars => {
                let s = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.string_chars.call_target(),
                    &[RtArg::Mutator, RtArg::Val(s)],
                ))
            }
            AllocHeapOp::StringSlice => {
                let s = self.heap_arg(name, args, 0)?;
                let start = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                let end = self.unpack_known_scalar(self.heap_arg(name, args, 2)?);
                Ok(self.call_rt_out(
                    rt.string_slice.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(s),
                        RtArg::Raw(start),
                        RtArg::Raw(end),
                    ],
                ))
            }
            AllocHeapOp::StringToUtf8 => {
                let s = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.string_to_utf8.call_target(),
                    &[RtArg::Mutator, RtArg::Val(s)],
                ))
            }
            AllocHeapOp::ArrayConcat => {
                let a = self.heap_arg(name, args, 0)?;
                let b = self.heap_arg(name, args, 1)?;
                Ok(self.call_rt_out(
                    rt.array_concat.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a), RtArg::Val(b)],
                ))
            }
            AllocHeapOp::ArrayReverse => {
                let a = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.array_reverse.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a)],
                ))
            }
            AllocHeapOp::ArraySlice => {
                let a = self.heap_arg(name, args, 0)?;
                let start = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                let end = self.unpack_known_scalar(self.heap_arg(name, args, 2)?);
                Ok(self.call_rt_out(
                    rt.array_slice.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(a),
                        RtArg::Raw(start),
                        RtArg::Raw(end),
                    ],
                ))
            }
            AllocHeapOp::BytesConcat => {
                let a = self.heap_arg(name, args, 0)?;
                let b = self.heap_arg(name, args, 1)?;
                Ok(self.call_rt_out(
                    rt.bytes_concat.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a), RtArg::Val(b)],
                ))
            }
            AllocHeapOp::BytesSlice => {
                let b = self.heap_arg(name, args, 0)?;
                let start = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                let end = self.unpack_known_scalar(self.heap_arg(name, args, 2)?);
                Ok(self.call_rt_out(
                    rt.bytes_slice.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(b),
                        RtArg::Raw(start),
                        RtArg::Raw(end),
                    ],
                ))
            }
            AllocHeapOp::BytesToString => {
                let v = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.bytes_to_string_lossy.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
                ))
            }
            AllocHeapOp::CancelTokenNew => {
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                Ok(self.call_rt_out(
                    rt.cancel_token_new.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(cls_ptr)],
                ))
            }
            AllocHeapOp::CancelTokenAny => {
                let t = self.heap_arg(name, args, 0)?;
                let cls_ptr =
                    self.optional_class_ptr(self.reach.concurrency_types.cancel_token_class);
                Ok(self.call_rt_out(
                    rt.cancel_token_any.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(cls_ptr), RtArg::Val(t)],
                ))
            }
            AllocHeapOp::SyncHeld => {
                let k = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(rt.sync_held.call_target(), &[RtArg::Mutator, RtArg::Val(k)]))
            }
            AllocHeapOp::ArrayFilled => {
                let len = self.unpack_known_scalar(self.heap_arg(name, args, 0)?);
                let v = self.heap_arg(name, args, 1)?;
                let elem_tmpl = self.dest_list_elem_template(dest_place, true);
                let elem_ty_val =
                    self.eval_ty_template_val(&elem_tmpl, "AllocHeapOp::ArrayFilled")?;
                Ok(self.call_rt_out(
                    self.symbols.runtime.array_filled.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(len),
                        RtArg::Val(v),
                        RtArg::Payload(elem_ty_val),
                    ],
                ))
            }
            AllocHeapOp::MapEntries => {
                let m = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.map_entries.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m)],
                ))
            }
            AllocHeapOp::MapEntryAt => {
                let m = self.heap_arg(name, args, 0)?;
                let idx = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                Ok(self.call_rt_out(
                    rt.map_entry_at.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Raw(idx)],
                ))
            }
            AllocHeapOp::DeepCopy => {
                let v = self.heap_arg(name, args, 0)?;
                let res =
                    self.call_rt_out(rt.deep_copy.call_target(), &[RtArg::Mutator, RtArg::Val(v)]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
        }
    }

    /// Lowers a zero-allocation, infallible in-place mutation [`InPlaceMutHeapOp`].
    ///
    /// Takes no `unwind` target and emits zero exception checks.
    fn lower_in_place_mut_heap_op(
        &mut self,
        sub: InPlaceMutHeapOp,
        args: &[GcVal],
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            InPlaceMutHeapOp::ArrayPop => {
                let a = self.heap_arg(name, args, 0)?;
                Ok(self.emit_array_pop(a))
            }
            InPlaceMutHeapOp::ArrayClear => {
                let a = self.heap_arg(name, args, 0)?;
                self.call_rt_void(
                    rt.array_clear.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a)],
                );
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::ArrayRemoveAt => {
                let a = self.heap_arg(name, args, 0)?;
                let idx = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                Ok(self.call_rt_out(
                    rt.array_remove_at.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a), RtArg::Raw(idx)],
                ))
            }
            InPlaceMutHeapOp::MapClear => {
                let m = self.heap_arg(name, args, 0)?;
                self.call_rt_void(rt.map_clear.call_target(), &[RtArg::Mutator, RtArg::Val(m)]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::BytesSort => {
                let b = self.heap_arg(name, args, 0)?;
                self.call_rt_void(
                    rt.bytes_sort.call_target(),
                    &[RtArg::Mutator, RtArg::Val(b)],
                );
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::FutureCancel => {
                let f = self.heap_arg(name, args, 0)?;
                let res = self.call_rt_scalar(
                    rt.future_cancel.call_target(),
                    &[RtArg::Mutator, RtArg::Val(f)],
                );
                Ok(self.bool_val(res))
            }
            InPlaceMutHeapOp::CancelTokenCancel => {
                let t = self.heap_arg(name, args, 0)?;
                let count = self.call_rt_scalar(
                    rt.cancel_token_cancel.call_target(),
                    &[RtArg::Mutator, RtArg::Val(t)],
                );
                Ok(self.int_val(count))
            }
            InPlaceMutHeapOp::PermitRelease => {
                let p = self.heap_arg(name, args, 0)?;
                self.call_rt_void(
                    rt.permit_release.call_target(),
                    &[RtArg::Mutator, RtArg::Val(p)],
                );
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::SyncExit => {
                let k = self.heap_arg(name, args, 0)?;
                self.call_rt_void(rt.sync_exit.call_target(), &[RtArg::Mutator, RtArg::Val(k)]);
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::PreserveErrorContext => {
                let s = self.heap_arg(name, args, 0)?;
                let d = self.heap_arg(name, args, 1)?;
                self.call_rt_void(
                    rt.preserve_error_context.call_target(),
                    &[RtArg::Mutator, RtArg::Val(s), RtArg::Val(d)],
                );
                Ok(self.null_val())
            }
            InPlaceMutHeapOp::CleanupBegin => {
                let o = self.heap_arg(name, args, 0)?;
                let b = self.call_rt_scalar(rt.cleanup_begin.call_target(), &[RtArg::Val(o)]);
                Ok(self.bool_val(b))
            }
        }
    }

    /// `arr.pop()`: the last element, or null when the array is empty.
    ///
    /// The fast path is the runtime's (`array_pop`) and is safe for the
    /// reasons [`Self::emit_array_push`] gives: take the lock without
    /// waiting, read the last element, publish the shorter length with the
    /// same storage in one 128-bit store, release the lock. The popped slot
    /// keeps its value: a reader holding the older snapshot may still read
    /// it, and the collector clears slots past the length. It dirties the
    /// array's cards as the runtime's publication does: the collector clears
    /// the slots past the length only in arrays on dirty cards, so an old
    /// array would otherwise keep the popped value reachable until a major
    /// collection. A held lock or an object that is not an array takes the
    /// runtime call.
    fn emit_array_pop(&mut self, arr_val: GcVal) -> GcVal {
        const LOCKED: u8 = ObjectHeaderFlags::LOCKED.bits();

        let (slow_bb, merge_bb, merge_val) = self.no_safepoint(|ns| {
            let mem = MemFlagsData::trusted();
            let (ah, ap) = ns.unpack_val(arr_val);
            let is_array = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array);

            let lock_bb = ns.create_block();
            let locked_bb = ns.create_block();
            let take_bb = ns.create_block();
            let empty_bb = ns.create_block();
            let slow_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.set_cold_block(slow_bb);
            let merge_val = GcVal::from_existing(ns.append_block_param(merge_bb, types::I128));
            ns.ins().brif(is_array, lock_bb, &[], slow_bb, &[]);

            ns.switch_to_block(lock_bb);
            let flags_addr = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(OBJECT_HEADER_FLAGS_OFFSET).unwrap());
            emit_try_lock(ns, flags_addr, slow_bb, locked_bb);

            ns.switch_to_block(locked_bb);
            let len_addr = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(ARRAY_LEN_OFFSET).unwrap());
            let len_storage = ns
                .ins()
                .atomic_load(types::I128, mem.with_relaxed(true), len_addr);
            let (len, storage) = ns.ins().isplit(len_storage);
            ns.ins().brif(len, take_bb, &[], empty_bb, &[]);

            ns.switch_to_block(take_bb);
            let new_len = ns.ins().iadd_imm_s(len, -1);
            let byte_off = ns.ins().ishl_imm_u(new_len, 4);
            let data = ns
                .ins()
                .iadd_imm_s(storage, i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap());
            let slot = ns.ins().iadd(data, byte_off);
            let popped = ns.load_value_atomic(slot, 0);
            let published = ns.ins().iconcat(new_len, storage);
            ns.ins()
                .atomic_store(mem.with_relaxed(true), published, len_addr);
            ns.emit_card_mark(ap);
            let last_byte = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(ARRAY_SIZE - 1).unwrap());
            ns.emit_card_mark(last_byte);
            let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
            ns.ins().atomic_rmw(
                types::I8,
                mem.with_release(true),
                AtomicRmwOp::And,
                flags_addr,
                unlock_mask,
            );
            ns.ins().jump(merge_bb, &[popped.as_block_arg()]);

            ns.switch_to_block(empty_bb);
            let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
            ns.ins().atomic_rmw(
                types::I8,
                mem.with_release(true),
                AtomicRmwOp::And,
                flags_addr,
                unlock_mask,
            );
            let zero = ns.ins().iconst(types::I64, 0);
            let null = ns.pack_val(zero, zero);
            ns.ins().jump(merge_bb, &[null.as_block_arg()]);

            (slow_bb, merge_bb, merge_val)
        });
        self.builder
            .declare_value_needs_stack_map(merge_val.as_tracked_i128());

        self.builder.switch_to_block(slow_bb);
        let slow_val = self.call_rt_out(
            self.symbols.runtime.array_pop.call_target(),
            &[RtArg::Mutator, RtArg::Val(arr_val)],
        );
        self.builder
            .ins()
            .jump(merge_bb, &[slow_val.as_block_arg()]);

        self.builder.switch_to_block(merge_bb);
        merge_val
    }

    /// `arr.push(val)`, returning the new length.
    ///
    /// The fast path is the runtime's (`array_push`) when the storage has
    /// room: take the array's lock, store the element, publish the new
    /// length and storage in one 128-bit store, release the lock. It differs
    /// in two ways. It does not wait for a lock another thread holds; it
    /// calls the runtime, which waits while polling for safepoints. And it has
    /// no full fence after taking the lock: that fence orders the lock bit
    /// before the writes for readers that test the bit (the map readers in
    /// `ops.rs`), and nothing reads an array's lock bit. Array readers take
    /// the 128-bit length and storage snapshot, which the publication store
    /// orders after the element store. Taking the lock is an acquire
    /// compare-and-swap (`emit_try_lock`) and releasing it a release
    /// read-modify-write, as the runtime's `unlock` is (`ldclrlb` with
    /// `FEAT_LSE`; a sequentially consistent loop elsewhere). No collection can run between
    /// the first load and the release (`no_safepoint`), so the lock is never
    /// held where the collector looks for it.
    ///
    /// Element writes take no lock (`emit_array_set_fast`), so one can race
    /// with this push. Such a writer stores below the length it snapshotted.
    /// If it saw the old length, its slot is below the one this push fills,
    /// in the same storage: a push with room never replaces the storage. If
    /// it saw the new length, it read the publication, which is ordered after
    /// this push's element store, so its store lands after that one and wins,
    /// as if it ran after the push. Every store is one 16-byte store into
    /// live storage, so nothing is torn.
    ///
    /// The element store marks its card. The publication does not mark the
    /// array's cards, unlike the runtime's: a card must be dirty when an
    /// object on it points into the nursery, and the publication stores the
    /// storage pointer the array already holds, so it adds no such pointer.
    /// An unboxed `int`, `float` or `bool` is stored without the publication
    /// barrier and the card mark: it points to nothing, so there is no earlier
    /// write to publish before it and no pointer for a card to record.
    fn emit_array_push(&mut self, arr_val: GcVal, val: LoweredVal) -> GcVal {
        const _: () = assert!(VALUE_SIZE == 16);
        const LOCKED: u8 = ObjectHeaderFlags::LOCKED.bits();

        let may_be_object = matches!(val, LoweredVal::Boxed(_));
        let val = self.box_lowered_val(val);

        let (slow_bb, merge_bb, merge_len) = self.no_safepoint(|ns| {
            let mem = MemFlagsData::trusted();
            let (ah, ap) = ns.unpack_val(arr_val);
            let is_array = ns.emit_is_object_with_layout(ah, ap, ObjectLayout::Array);

            let lock_bb = ns.create_block();
            let locked_bb = ns.create_block();
            let store_bb = ns.create_block();
            let full_bb = ns.create_block();
            let slow_bb = ns.create_block();
            let merge_bb = ns.create_block();
            ns.set_cold_block(full_bb);
            ns.set_cold_block(slow_bb);
            let merge_len = ns.append_block_param(merge_bb, types::I64);
            ns.ins().brif(is_array, lock_bb, &[], slow_bb, &[]);

            ns.switch_to_block(lock_bb);
            let flags_addr = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(OBJECT_HEADER_FLAGS_OFFSET).unwrap());
            emit_try_lock(ns, flags_addr, slow_bb, locked_bb);

            ns.switch_to_block(locked_bb);
            let len_addr = ns
                .ins()
                .iadd_imm_s(ap, i64::try_from(ARRAY_LEN_OFFSET).unwrap());
            let len_storage = ns
                .ins()
                .atomic_load(types::I128, mem.with_relaxed(true), len_addr);
            let (len, storage) = ns.ins().isplit(len_storage);
            let cap = ns.ins().load(
                types::I64,
                mem,
                storage,
                i32::try_from(ARRAY_STORAGE_CAPACITY_OFFSET).unwrap(),
            );
            let fits = ns.ins().icmp(IntCC::UnsignedLessThan, len, cap);
            ns.ins().brif(fits, store_bb, &[], full_bb, &[]);

            ns.switch_to_block(store_bb);
            let byte_off = ns.ins().ishl_imm_u(len, 4);
            let data = ns
                .ins()
                .iadd_imm_s(storage, i64::try_from(ARRAY_STORAGE_DATA_OFFSET).unwrap());
            let slot = ns.ins().iadd(data, byte_off);
            // A hint only: ask for the slot's line for writing before the
            // store. A push loop stores into consecutive 16-byte slots with a
            // lock release and acquire between the stores, and when the slots
            // are not in L1 the core then waits out each line miss in turn;
            // the prefetch starts the miss ahead of the store.
            ns.ins().prefetch_store(slot);
            if may_be_object {
                ns.store_value_atomic(slot, 0, val);
            } else {
                ns.store_scalar_atomic(slot, val);
            }
            let new_len = ns.ins().iadd_imm_s(len, 1);
            let published = ns.ins().iconcat(new_len, storage);
            ns.ins()
                .atomic_store(mem.with_relaxed(true), published, len_addr);
            let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
            ns.ins().atomic_rmw(
                types::I8,
                mem.with_release(true),
                AtomicRmwOp::And,
                flags_addr,
                unlock_mask,
            );
            ns.ins().jump(merge_bb, &[new_len.into()]);

            // Growth allocates, which the runtime does with the lock released.
            ns.switch_to_block(full_bb);
            let unlock_mask = ns.ins().iconst(types::I8, i64::from(!LOCKED));
            ns.ins().atomic_rmw(
                types::I8,
                mem.with_release(true),
                AtomicRmwOp::And,
                flags_addr,
                unlock_mask,
            );
            ns.ins().jump(slow_bb, &[]);

            (slow_bb, merge_bb, merge_len)
        });

        self.builder.switch_to_block(slow_bb);
        let slow_len = self.call_rt_scalar(
            self.symbols.runtime.array_push.call_target(),
            &[RtArg::Mutator, RtArg::Val(arr_val), RtArg::Val(val)],
        );
        self.builder.ins().jump(merge_bb, &[slow_len.into()]);

        self.builder.switch_to_block(merge_bb);
        self.int_val(merge_len)
    }

    /// Lowers an infallible GC-allocating in-place mutation [`InPlaceMutAllocHeapOp`].
    fn lower_in_place_mut_alloc_heap_op(
        &mut self,
        sub: InPlaceMutAllocHeapOp,
        args: &[GcVal],
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            InPlaceMutAllocHeapOp::ArrayPush => {
                let arr = self.heap_arg(name, args, 0)?;
                let val = self.heap_arg(name, args, 1)?;
                Ok(self.emit_array_push(arr, LoweredVal::Boxed(val)))
            }
            InPlaceMutAllocHeapOp::SyncEnter => {
                let k = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.sync_enter.call_target(),
                    &[RtArg::Mutator, RtArg::Val(k)],
                ))
            }
            InPlaceMutAllocHeapOp::SemaphoreAdmit => {
                let s = self.heap_arg(name, args, 0)?;
                let permit_cls = self.optional_class_ptr(self.reach.concurrency_types.permit_class);
                Ok(self.call_rt_out(
                    rt.semaphore_admit.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(permit_cls), RtArg::Val(s)],
                ))
            }
        }
    }

    /// Lowers a fallible or suspending [`CallHeapOp`] from `Terminator::HeapCall`.
    fn lower_call_heap_op(
        &mut self,
        op: CallHeapOp,
        type_args: &[GcVal],
        args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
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
        type_args: &[GcVal],
        args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            FallibleHeapOp::StringFromUtf8 => {
                let b = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.string_from_utf8.call_target(),
                    &[RtArg::Mutator, RtArg::Val(b)],
                ))
            }
            FallibleHeapOp::ArrayJoin => {
                let a = self.heap_arg(name, args, 0)?;
                let s = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.array_join.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a), RtArg::Val(s)],
                    unwind,
                ))
            }
            FallibleHeapOp::MapHas => {
                let m = self.heap_arg(name, args, 0)?;
                let k = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_has.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Val(k)],
                    unwind,
                ))
            }
            FallibleHeapOp::MapGet => {
                let m = self.heap_arg(name, args, 0)?;
                let k = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_get_or_null.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Val(k)],
                    unwind,
                ))
            }
            FallibleHeapOp::MapIndex => {
                let m = self.heap_arg(name, args, 0)?;
                let k = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_get.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Val(k)],
                    unwind,
                ))
            }
            FallibleHeapOp::MapSet => {
                // Single-lookup `map_set_start` returns previous value (`NB-34`).
                let map = self.heap_arg(name, args, 0)?;
                let key = self.heap_arg(name, args, 1)?;
                let val = self.heap_arg(name, args, 2)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_set.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(map),
                        RtArg::Val(key),
                        RtArg::Val(val),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::MapDelete => {
                let m = self.heap_arg(name, args, 0)?;
                let k = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_remove.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Val(k)],
                    unwind,
                ))
            }
            FallibleHeapOp::BytesZeroes => {
                let size = self.unpack_known_scalar(self.heap_arg(name, args, 0)?);
                Ok(self.call_rt_out(
                    rt.bytes_zeroes.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(size)],
                ))
            }
            FallibleHeapOp::JsonDecode => {
                let s = self.heap_arg(name, args, 0)?;
                let aliased = if let Some(&a) = args.get(1) {
                    self.unpack_known_scalar(a)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let ty_arg = if let Some(&ta) = type_args.first() {
                    RtArg::Payload(ta)
                } else {
                    RtArg::Raw(self.load_type_ptr(&TypeKey::Unknown))
                };
                Ok(self.emit_resumable_op_loop(
                    rt.json_parse.call_target(),
                    &[RtArg::Mutator, RtArg::Val(s), RtArg::Raw(aliased), ty_arg],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonStringify => {
                let v = self.heap_arg(name, args, 0)?;
                let aliased = if let Some(&a) = args.get(1) {
                    self.unpack_known_scalar(a)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let indent = if let Some(&ind) = args.get(2) {
                    ind
                } else {
                    let z = self.builder.ins().iconst(types::I64, 0);
                    self.int_val(z)
                };
                let omit_nulls = if let Some(&o) = args.get(3) {
                    self.unpack_known_scalar(o)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                Ok(self.emit_resumable_op_loop(
                    rt.json_stringify.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(v),
                        RtArg::Raw(aliased),
                        RtArg::Val(indent),
                        RtArg::Raw(omit_nulls),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonFrom => {
                let v = self.heap_arg(name, args, 0)?;
                let aliased = if let Some(&a) = args.get(1) {
                    self.unpack_known_scalar(a)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let omit_nulls = if let Some(&o) = args.get(2) {
                    self.unpack_known_scalar(o)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let skip_top = self.builder.ins().iconst(types::I64, 0);
                Ok(self.emit_resumable_op_loop(
                    rt.json_from.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(v),
                        RtArg::Raw(aliased),
                        RtArg::Raw(omit_nulls),
                        RtArg::Raw(skip_top),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::ToJsonDefault => {
                let v = self.heap_arg(name, args, 0)?;
                let zero = self.builder.ins().iconst(types::I64, 0);
                let one = self.builder.ins().iconst(types::I64, 1);
                Ok(self.emit_resumable_op_loop(
                    rt.json_from.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(v),
                        RtArg::Raw(zero),
                        RtArg::Raw(zero),
                        RtArg::Raw(one),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::JsonTo => {
                let j = self.heap_arg(name, args, 0)?;
                let aliased = if let Some(&a) = args.get(1) {
                    self.unpack_known_scalar(a)
                } else {
                    self.builder.ins().iconst(types::I64, 0)
                };
                let ty_arg = if let Some(&ta) = type_args.first() {
                    RtArg::Payload(ta)
                } else {
                    RtArg::Raw(self.load_type_ptr(&TypeKey::Unknown))
                };
                let skip_top = self.builder.ins().iconst(types::I64, 0);
                Ok(self.emit_resumable_op_loop(
                    rt.json_to.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(j),
                        RtArg::Raw(aliased),
                        ty_arg,
                        RtArg::Raw(skip_top),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::FromJsonStructuralDefault => {
                let j = self.heap_arg(name, args, 0)?;
                let zero = self.builder.ins().iconst(types::I64, 0);
                let one = self.builder.ins().iconst(types::I64, 1);
                let ty_arg = if let Some(&ta) = type_args.first() {
                    RtArg::Payload(ta)
                } else {
                    RtArg::Raw(self.load_type_ptr(&TypeKey::Unknown))
                };
                Ok(self.emit_resumable_op_loop(
                    rt.json_to.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(j),
                        RtArg::Raw(zero),
                        ty_arg,
                        RtArg::Raw(one),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::SemaphoreNew => {
                let cap = self.unpack_known_scalar(self.heap_arg(name, args, 0)?);
                let sem_cls = self.optional_class_ptr(self.reach.concurrency_types.semaphore_class);
                Ok(self.call_rt_out(
                    rt.semaphore_new.call_target(),
                    &[RtArg::Mutator, RtArg::Raw(sem_cls), RtArg::Raw(cap)],
                ))
            }
            FallibleHeapOp::ToStringDefault => {
                let v = self.heap_arg(name, args, 0)?;
                Ok(self.emit_resumable_op_loop(
                    rt.value_to_string_default.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
                    unwind,
                ))
            }
            FallibleHeapOp::StackTraceToString => {
                let v = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.stack_trace_to_string.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
                ))
            }
            FallibleHeapOp::ErrorContextToString => {
                let v = self.heap_arg(name, args, 0)?;
                Ok(self.emit_resumable_op_loop(
                    rt.error_context_to_string.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
                    unwind,
                ))
            }
            FallibleHeapOp::ToStringPrimitive => {
                let v = self.heap_arg(name, args, 0)?;
                Ok(self.emit_resumable_op_loop(
                    rt.value_to_string.call_target(),
                    &[RtArg::Mutator, RtArg::Val(v)],
                    unwind,
                ))
            }
            FallibleHeapOp::EqualsStructuralDefault | FallibleHeapOp::EqualsEquals => {
                let l = self.heap_arg(name, args, 0)?;
                let r = self.heap_arg(name, args, 1)?;
                Ok(self.emit_resumable_op_loop(
                    rt.value_eq.call_target(),
                    &[RtArg::Mutator, RtArg::Val(l), RtArg::Val(r)],
                    unwind,
                ))
            }
            FallibleHeapOp::ArrayInsert => {
                let a = self.heap_arg(name, args, 0)?;
                let item = self.heap_arg(name, args, 1)?;
                let idx = self.unpack_known_scalar(self.heap_arg(name, args, 2)?);
                let new_len = self.call_rt_scalar(
                    rt.array_insert.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(a),
                        RtArg::Val(item),
                        RtArg::Raw(idx),
                    ],
                );
                Ok(self.int_val(new_len))
            }
            FallibleHeapOp::ArraySplice => {
                let a = self.heap_arg(name, args, 0)?;
                let start = self.unpack_known_scalar(self.heap_arg(name, args, 1)?);
                let count = self.unpack_known_scalar(self.heap_arg(name, args, 2)?);
                let repl = self.heap_arg(name, args, 3)?;
                self.call_rt_void(
                    rt.array_splice.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Val(a),
                        RtArg::Raw(start),
                        RtArg::Raw(count),
                        RtArg::Val(repl),
                    ],
                );
                Ok(self.null_val())
            }
            FallibleHeapOp::MapGetOrInsert => {
                let m = self.heap_arg(name, args, 0)?;
                let k = self.heap_arg(name, args, 1)?;
                let d = self.heap_arg(name, args, 2)?;
                Ok(self.emit_resumable_op_loop(
                    rt.map_get_or_insert.call_target(),
                    &[RtArg::Mutator, RtArg::Val(m), RtArg::Val(k), RtArg::Val(d)],
                    unwind,
                ))
            }
            FallibleHeapOp::ArrayPrimitiveSort => {
                let a = self.heap_arg(name, args, 0)?;
                Ok(self.call_rt_out(
                    rt.array_primitive_sort.call_target(),
                    &[RtArg::Mutator, RtArg::Val(a)],
                ))
            }
            FallibleHeapOp::CompareStructuralDefault => {
                let l = self.heap_arg(name, args, 0)?;
                let r = self.heap_arg(name, args, 1)?;
                let ordering_enum = self.load_optional_enum_ptr(self.reach.ops_types.ordering_enum);
                let compare_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.compare_iface);
                Ok(self.emit_resumable_op_loop(
                    rt.compare_structural_default.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(ordering_enum),
                        RtArg::Raw(compare_iface),
                        RtArg::Val(l),
                        RtArg::Val(r),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::HashStructuralDefault => {
                let v = self.heap_arg(name, args, 0)?;
                let s = self.heap_arg(name, args, 1)?;
                let hasher_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.hasher_iface);
                let equals_iface =
                    self.load_optional_interface_ptr(self.reach.ops_types.equals_iface);
                Ok(self.emit_resumable_op_loop(
                    rt.hash_structural_default.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(hasher_iface),
                        RtArg::Raw(equals_iface),
                        RtArg::Val(v),
                        RtArg::Val(s),
                    ],
                    unwind,
                ))
            }
            FallibleHeapOp::DispatchBinaryOp => {
                let op_tag = self.unpack_known_scalar(self.heap_arg(name, args, 0)?);
                let l = self.heap_arg(name, args, 1)?;
                let r = self.heap_arg(name, args, 2)?;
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
                Ok(self.emit_resumable_op_loop(
                    rt.dispatch_binary_op.call_target(),
                    &[
                        RtArg::Mutator,
                        RtArg::Raw(op_ifaces_ptr),
                        RtArg::Raw(op_tag),
                        RtArg::Val(l),
                        RtArg::Val(r),
                    ],
                    unwind,
                ))
            }
        }
    }

    /// Lowers a suspending [`SuspendHeapOp`] that may yield the current task.
    fn lower_suspend_heap_op(
        &mut self,
        sub: SuspendHeapOp,
        args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
        let name = sub.name();
        let rt = &self.symbols.runtime;
        match sub {
            SuspendHeapOp::TaskReport => {
                self.call_rt_void(rt.task_report.call_target(), &[RtArg::Mutator]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            SuspendHeapOp::TaskStack => {
                self.call_rt_void(rt.task_stack.call_target(), &[RtArg::Mutator]);
                self.emit_exception_check(unwind);
                Ok(self.null_val())
            }
            SuspendHeapOp::AwaitAny => {
                let a = self.heap_arg(name, args, 0)?;
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let idx_val = self.call_rt_pair(
                    rt.await_any.call_target(),
                    &[RtArg::Val(a), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(unwind);
                Ok(idx_val)
            }
            SuspendHeapOp::SyncWait => {
                let t = self.heap_arg(name, args, 0)?;
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let res = self.call_rt_pair(
                    rt.sync_atomic_wait.call_target(),
                    &[RtArg::Val(t), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SyncWaitPermit => {
                let h = self.heap_arg(name, args, 0)?;
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let res = self.call_rt_pair(
                    rt.semaphore_wait_permit.call_target(),
                    &[RtArg::Val(h), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SysSleep => {
                let d = self.heap_arg(name, args, 0)?;
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                let res = self.call_rt_pair(
                    rt.sleep.call_target(),
                    &[RtArg::Val(d), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(unwind);
                Ok(res)
            }
            SuspendHeapOp::SysCollectGarbage => {
                let shielded_imm = self
                    .builder
                    .ins()
                    .iconst(types::I64, i64::from(self.current_block_shielded));
                self.call_rt_void(
                    rt.collect_garbage.call_target(),
                    &[RtArg::Raw(shielded_imm)],
                );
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
        type_arg_vals: &[GcVal],
        eval_args: &[GcVal],
        unwind: Option<ValidUnwindTarget>,
    ) -> Result<GcVal, UnsupportedMir> {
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
                let mut rt_args = Vec::with_capacity(params.len());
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
                    let pay = self.unpack_known_scalar(av);
                    match kind {
                        Bep092ScalarKind::Int => rt_args.push(RtArg::Raw(pay)),
                        Bep092ScalarKind::Float => {
                            let f =
                                self.builder
                                    .ins()
                                    .bitcast(types::F64, MemFlagsData::new(), pay);
                            rt_args.push(RtArg::Raw(f));
                        }
                        Bep092ScalarKind::Bool => {
                            let b = self.builder.ins().ireduce(types::I8, pay);
                            rt_args.push(RtArg::Raw(b));
                        }
                        Bep092ScalarKind::Null => unreachable!("Null excluded from bare params"),
                    }
                }
                let res = match ret {
                    Bep092ScalarKind::Int => {
                        let p = self.call_rt_scalar(call_target, &rt_args);
                        self.int_val(p)
                    }
                    Bep092ScalarKind::Float => {
                        let f = self.call_rt_scalar(call_target, &rt_args);
                        self.float_val(f)
                    }
                    Bep092ScalarKind::Bool => {
                        let b = self.call_rt_scalar(call_target, &rt_args);
                        self.bool_val(b)
                    }
                    Bep092ScalarKind::Null => {
                        self.call_rt_void(call_target, &rt_args);
                        self.null_val()
                    }
                };
                Ok(res)
            }
            Bep092CallAbi::MarshaledSync { type_arity } => {
                let argv = self.collect_bep092_argv(
                    &spec.symbol_name,
                    eval_args,
                    type_arg_vals,
                    type_arity,
                )?;
                let res = self.call_rt_out(call_target, &[RtArg::Mutator, RtArg::ValSlice(&argv)]);
                self.emit_exception_check(unwind);
                Ok(res)
            }
            Bep092CallAbi::Async { type_arity } => {
                let argv = self.collect_bep092_argv(
                    &spec.symbol_name,
                    eval_args,
                    type_arg_vals,
                    type_arity,
                )?;
                let op_ptr =
                    self.call_rt_scalar(call_target, &[RtArg::Mutator, RtArg::ValSlice(&argv)]);
                self.emit_exception_check(unwind);

                // Optimistic immediate-completion fast path: if the start shim completed
                // synchronously (e.g., ready non-blocking `TcpStream._write_some` or
                // keep-alive `TcpStream._read`), it writes the result to
                // `worker.ext.async_fast_result` and returns null `op_ptr`, bypassing
                // `baml_rt_async_await` and `SwitchFrame` entirely!
                let fast_blk = self.builder.create_block();
                let slow_blk = self.builder.create_block();
                let done_blk = self.builder.create_block();
                let done_res = self.append_gc_block_param(done_blk);

                self.builder
                    .ins()
                    .brif(op_ptr, slow_blk, &[], fast_blk, &[]);

                self.builder.switch_to_block(fast_blk);
                self.builder.seal_block(fast_blk);
                let null_val = self.null_val();
                let fast_off = i32::try_from(OS_WORKER_ASYNC_FAST_RESULT_OFFSET).unwrap();
                let fast_val = self.no_safepoint(|ns| {
                    let w = ns.mutator();
                    let fv = ns.load_value_at(w, fast_off);
                    ns.store_value_at(w, fast_off, null_val);
                    fv
                });
                self.builder
                    .ins()
                    .jump(done_blk, &[fast_val.as_block_arg()]);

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
                let res_val = self.call_rt_pair(
                    native_rt.async_await.call_target(),
                    &[RtArg::Raw(op_ptr), RtArg::Raw(shielded_imm)],
                );
                self.emit_exception_check(unwind);
                self.builder.ins().jump(done_blk, &[res_val.as_block_arg()]);

                self.builder.switch_to_block(done_blk);
                self.builder.seal_block(done_blk);
                Ok(done_res)
            }
        }
    }

    /// Collects `[eval_args..., type_arg_vals[..type_arity]...]` as `GcVal`s so
    /// [`RtArg::ValSlice`] spills them immediately before the BEP-092 call.
    fn collect_bep092_argv(
        &mut self,
        symbol_name: &str,
        eval_args: &[GcVal],
        type_arg_vals: &[GcVal],
        type_arity: usize,
    ) -> Result<Vec<GcVal>, UnsupportedMir> {
        let checked_targs = if type_arity > 0 {
            &self.checked_call_type_args(
                "Bep092TypeArgs",
                symbol_name,
                type_arity,
                type_arg_vals,
            )?[..type_arity]
        } else {
            &[]
        };
        let mut argv = Vec::with_capacity(eval_args.len() + checked_targs.len());
        argv.extend_from_slice(eval_args);
        argv.extend_from_slice(checked_targs);
        Ok(argv)
    }
}

struct PlainSpawnMatch {
    body_operand: Operand,
    future_ty_template: Option<TyTemplate>,
    skip_stmts: Vec<usize>,
}
