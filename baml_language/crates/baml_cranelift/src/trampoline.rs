//! CLIF generators for anchor stubs, uniform C-ABI trampolines, class hook
//! adapters (`FromJson`, `ToJson`, `Eq`, `ToString`, `Drop`), and
//! `baml_program_init`.
//!
//! Every C->BAML entry stub pushes a stack-allocated [`AnchorSegment`] onto
//! `mutator.header.anchor_head` with `stop_fp = get_frame_pointer()`, and
//! restores `anchor_head = prev` before returning. Every runtime call stub
//! (`build_anchor_stub`) updates the top `AnchorSegment`'s `(sp, pc, fp)`
//! around the C runtime call so GC stack walking cleanly traverses every
//! active BAML segment across re-entrant BAML -> Rust -> BAML callbacks
//! without ever reading Rust frames.

use bex2_abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET,
    CLOSURE_CAPTURES_OFFSET, INSTANCE_SLOTS_OFFSET, INSTANCE_TYPE_ARGS_OFFSET,
    OS_WORKER_ANCHOR_HEAD_OFFSET, OS_WORKER_HAS_EXCEPTION_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET,
    PANIC_BIT, RUST_INSTANCE_SLOTS_OFFSET, RUST_INSTANCE_TYPE_ARGS_OFFSET, TAG_OBJ_TYPE,
    VALUE_HEADER_OFFSET, VALUE_PAYLOAD_OFFSET, VALUE_SIZE, WORD_SIZE,
};
use bex2_heap_types::{TAG_TRUNC_CLASS, TruncatedTypeTag};
use cranelift_codegen::{
    ir::{self, InstBuilder, MemFlagsData, condcodes::IntCC, types},
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::{DataId, FuncId as CraneliftFuncId};

use crate::{
    UnsupportedMir,
    lower::{explicit_slot, imm, off},
    reach::{CallValAbi, CompiledFuncSpec, ReachableSet, ScalarAbi, TypeKey, scalar_tag},
    rodata::RuntimeTable,
    symbols::{
        CallValAbiClifExt, CompiledSymbols, RuntimeCallSpec, ScalarAbiClifExt, c_main_sig,
        drop_hook_sig, program_init_sig, trampoline_sig,
    },
};

/// Loads an 8-byte thin pointer from a runtime `.bss` pointer table at slot `idx`.
fn load_table_ptr(
    builder: &mut FunctionBuilder<'_>,
    table_gv: ir::GlobalValue,
    idx: usize,
) -> ir::Value {
    let base = builder.ins().symbol_value(types::I64, table_gv);
    let off = i32::try_from(idx * WORD_SIZE).expect("table offset fits i32");
    builder
        .ins()
        .load(types::I64, MemFlagsData::trusted(), base, off)
}

/// Pushes a `(hdr: I64, pay: I64)` runtime `Value` onto `call_args` adapted to `abi`.
fn push_adapted_value_parts(
    builder: &mut FunctionBuilder<'_>,
    abi: CallValAbi,
    hdr: ir::Value,
    pay: ir::Value,
    call_args: &mut Vec<ir::Value>,
) {
    match abi.scalar() {
        None => call_args.extend([hdr, pay]),
        Some(s) => call_args.push(s.unbox_payload(builder, pay)),
    }
}

/// A missing/omitted argument placeholder adapted to `abi`.
fn adapted_omitted(
    builder: &mut FunctionBuilder<'_>,
    abi: CallValAbi,
    omitted_hdr: ir::Value,
    zero: ir::Value,
) -> Vec<ir::Value> {
    match abi.scalar() {
        None => vec![omitted_hdr, zero],
        Some(ScalarAbi::Int) => vec![zero],
        Some(s) => vec![s.zero(builder)],
    }
}

/// Reboxes the return value(s) of a `CallConv::Tail` internal BAML call into
/// `(ret_hdr: I64, ret_pay: I64)`.
fn rebox_call_return(
    builder: &mut FunctionBuilder<'_>,
    ret_abi: CallValAbi,
    call: ir::Inst,
) -> (ir::Value, ir::Value) {
    let r0 = builder.inst_results(call)[0];
    match ret_abi.scalar() {
        None => (r0, builder.inst_results(call)[1]),
        Some(s) => {
            let pay = s.box_payload(builder, r0);
            let hdr = builder
                .ins()
                .iconst(types::I64, i64::from(scalar_tag(s).raw()));
            (hdr, pay)
        }
    }
}

/// Stores `(ret_hdr, ret_pay)` into `*out_ptr` when `out_ptr != null` and
/// returns from the C-ABI stub.
///
/// For unboxed scalar returns (`ret_abi != CallValAbi::Boxed`), checks
/// `mutator.header.has_exception` first so exceptions still write `Value::NULL`
/// `(0, 0)` into `*out_ptr` (cold path) rather than a synthetic `0`/`0.0`/`false`.
fn store_out_and_return(
    builder: &mut FunctionBuilder<'_>,
    mutator: ir::Value,
    ret_abi: CallValAbi,
    ret_hdr: ir::Value,
    ret_pay: ir::Value,
    out_ptr: ir::Value,
) {
    let mem = MemFlagsData::trusted();
    let hdr_off = off(VALUE_HEADER_OFFSET);
    let pay_off = off(VALUE_PAYLOAD_OFFSET);

    let is_non_null = builder.ins().icmp_imm_s(IntCC::NotEqual, out_ptr, 0);
    let store_bb = builder.create_block();
    let done_bb = builder.create_block();
    builder.ins().brif(is_non_null, store_bb, &[], done_bb, &[]);

    builder.switch_to_block(store_bb);
    builder.seal_block(store_bb);

    if ret_abi == CallValAbi::Boxed {
        builder.ins().store(mem, ret_hdr, out_ptr, hdr_off);
        builder.ins().store(mem, ret_pay, out_ptr, pay_off);
        builder.ins().jump(done_bb, &[]);
    } else {
        let exc_off = off(OS_WORKER_HAS_EXCEPTION_OFFSET);
        let has_exc = builder.ins().load(types::I64, mem, mutator, exc_off);
        let is_exc = builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);
        let exc_out_bb = builder.create_block();
        let ok_out_bb = builder.create_block();
        builder.set_cold_block(exc_out_bb);
        builder.ins().brif(is_exc, exc_out_bb, &[], ok_out_bb, &[]);

        builder.switch_to_block(exc_out_bb);
        builder.seal_block(exc_out_bb);
        let zero = builder.ins().iconst(types::I64, 0);
        builder.ins().store(mem, zero, out_ptr, hdr_off);
        builder.ins().store(mem, zero, out_ptr, pay_off);
        builder.ins().jump(done_bb, &[]);

        builder.switch_to_block(ok_out_bb);
        builder.seal_block(ok_out_bb);
        builder.ins().store(mem, ret_hdr, out_ptr, hdr_off);
        builder.ins().store(mem, ret_pay, out_ptr, pay_off);
        builder.ins().jump(done_bb, &[]);
    }

    builder.switch_to_block(done_bb);
    builder.seal_block(done_bb);
    builder.ins().return_(&[]);
}

/// The `(sp, pc, fp)` field offsets of an `AnchorSegment`, in store order.
const ANCHOR_FRAME_OFFSETS: [usize; 3] = [
    ANCHOR_SEGMENT_SP_OFFSET,
    ANCHOR_SEGMENT_PC_OFFSET,
    ANCHOR_SEGMENT_FP_OFFSET,
];

/// The compiled caller's `(sp, pc, fp)` read off the frame pointer `my_fp`:
/// `[my_fp + 0]` is the saved caller fp, `[my_fp + 8]` the return address, and
/// `my_fp + 16` the caller's sp at the call site.
fn caller_frame(builder: &mut FunctionBuilder<'_>, my_fp: ir::Value) -> [ir::Value; 3] {
    let mem = MemFlagsData::trusted();
    let fp = builder.ins().load(types::I64, mem, my_fp, 0);
    let pc = builder.ins().load(types::I64, mem, my_fp, off(WORD_SIZE));
    let sp = builder.ins().iadd_imm_s(my_fp, imm(2 * WORD_SIZE));
    [sp, pc, fp]
}

/// Loads the `(sp, pc, fp)` of the `AnchorSegment` at `seg`.
fn load_anchor_frame(builder: &mut FunctionBuilder<'_>, seg: ir::Value) -> [ir::Value; 3] {
    let mem = MemFlagsData::trusted();
    ANCHOR_FRAME_OFFSETS.map(|o| builder.ins().load(types::I64, mem, seg, off(o)))
}

/// Stores `(sp, pc, fp)` into the `AnchorSegment` at `seg`.
fn store_anchor_frame(builder: &mut FunctionBuilder<'_>, seg: ir::Value, frame: [ir::Value; 3]) {
    let mem = MemFlagsData::trusted();
    for (v, o) in frame.into_iter().zip(ANCHOR_FRAME_OFFSETS) {
        builder.ins().store(mem, v, seg, off(o));
    }
}

/// The state a C->BAML entry stub saves on entry and restores before returning.
struct EntryFrame {
    mutator: ir::Value,
    saved_pinned: ir::Value,
    prev_head: ir::Value,
    wrote_prev: ir::Value,
}

impl EntryFrame {
    /// Saves the caller's pinned register, pushes a stack-allocated
    /// `AnchorSegment` onto `mutator.header.anchor_head` bounding GC stack
    /// walking at this stub's own frame pointer, and pins `mutator`.
    ///
    /// When entered directly from compiled BAML via `lower_indirect_call`
    /// (`prev_head != 0 && prev_head.anchor_fp == 0`), also records the compiled
    /// caller's `(sp, pc, fp)` into `prev_head` so outer BAML frames stay GC-walked
    /// across closures (`futures.map((f) -> await f)`).
    fn enter(builder: &mut FunctionBuilder<'_>, mutator: ir::Value) -> Self {
        let saved_pinned = builder.ins().get_pinned_reg(types::I64);

        let mem = MemFlagsData::trusted();
        let slot = explicit_slot(builder, ANCHOR_SEGMENT_SIZE, 3);
        let seg_ptr = builder.ins().stack_addr(types::I64, slot, 0);
        let head_off = off(OS_WORKER_ANCHOR_HEAD_OFFSET);
        let prev_head = builder.ins().load(types::I64, mem, mutator, head_off);
        let my_fp = builder.ins().get_frame_pointer(types::I64);
        let zero = builder.ins().iconst(types::I64, 0);
        let zero_i8 = builder.ins().iconst(types::I8, 0);
        let one_i8 = builder.ins().iconst(types::I8, 1);

        let has_prev = builder.ins().icmp_imm_s(IntCC::NotEqual, prev_head, 0);
        let check_prev_fp_bb = builder.create_block();
        let fill_prev_bb = builder.create_block();
        let after_prev_bb = builder.create_block();
        builder.append_block_param(after_prev_bb, types::I8);
        builder.ins().brif(
            has_prev,
            check_prev_fp_bb,
            &[],
            after_prev_bb,
            &[zero_i8.into()],
        );

        builder.switch_to_block(check_prev_fp_bb);
        builder.seal_block(check_prev_fp_bb);
        let prev_fp = builder
            .ins()
            .load(types::I64, mem, prev_head, off(ANCHOR_SEGMENT_FP_OFFSET));
        let prev_empty = builder.ins().icmp_imm_s(IntCC::Equal, prev_fp, 0);
        builder.ins().brif(
            prev_empty,
            fill_prev_bb,
            &[],
            after_prev_bb,
            &[zero_i8.into()],
        );

        builder.switch_to_block(fill_prev_bb);
        builder.seal_block(fill_prev_bb);
        let caller = caller_frame(builder, my_fp);
        store_anchor_frame(builder, prev_head, caller);
        builder.ins().jump(after_prev_bb, &[one_i8.into()]);

        builder.switch_to_block(after_prev_bb);
        builder.seal_block(after_prev_bb);
        let wrote_prev = builder.block_params(after_prev_bb)[0];

        builder
            .ins()
            .store(mem, prev_head, seg_ptr, off(ANCHOR_SEGMENT_PREV_OFFSET));
        builder
            .ins()
            .store(mem, my_fp, seg_ptr, off(ANCHOR_SEGMENT_STOP_FP_OFFSET));
        store_anchor_frame(builder, seg_ptr, [zero; 3]);
        builder.ins().store(mem, seg_ptr, mutator, head_off);

        builder.ins().set_pinned_reg(mutator);
        Self {
            mutator,
            saved_pinned,
            prev_head,
            wrote_prev,
        }
    }

    /// Reloads the pinned `OSWorker` register after the BAML call (so a task
    /// that migrated across workers pops the anchor and checks exceptions on
    /// the current one), restores `anchor_head` there, clears `prev_head`'s
    /// anchor fields if [`EntryFrame::enter`] populated them, and restores the
    /// caller's pinned register when the caller was external. Returns the
    /// current worker.
    ///
    /// Invoked from compiled BAML (`lower_indirect_call`) or
    /// `baml_rt_task_boot_trampoline`, `saved_pinned == mutator`, so the
    /// post-call pinned register is kept.
    fn exit(self, builder: &mut FunctionBuilder<'_>) -> ir::Value {
        let worker = builder.ins().get_pinned_reg(types::I64);

        let mem = MemFlagsData::trusted();
        let head_off = off(OS_WORKER_ANCHOR_HEAD_OFFSET);
        builder.ins().store(mem, self.prev_head, worker, head_off);

        let did_write = builder
            .ins()
            .icmp_imm_s(IntCC::NotEqual, self.wrote_prev, 0);
        let clear_bb = builder.create_block();
        let done_bb = builder.create_block();
        builder.ins().brif(did_write, clear_bb, &[], done_bb, &[]);

        builder.switch_to_block(clear_bb);
        builder.seal_block(clear_bb);
        let zero = builder.ins().iconst(types::I64, 0);
        store_anchor_frame(builder, self.prev_head, [zero; 3]);
        builder.ins().jump(done_bb, &[]);

        builder.switch_to_block(done_bb);
        builder.seal_block(done_bb);

        let is_external = builder
            .ins()
            .icmp(IntCC::NotEqual, self.saved_pinned, self.mutator);
        let restore_bb = builder.create_block();
        let keep_bb = builder.create_block();
        builder
            .ins()
            .brif(is_external, restore_bb, &[], keep_bb, &[]);

        builder.switch_to_block(restore_bb);
        builder.seal_block(restore_bb);
        builder.ins().set_pinned_reg(self.saved_pinned);
        builder.ins().jump(keep_bb, &[]);

        builder.switch_to_block(keep_bb);
        builder.seal_block(keep_bb);
        worker
    }
}

/// Creates the function `cl_id` with `sig`, runs `imports` on it, then builds
/// its body from the entry block's parameters.
fn define_stub<I>(
    cl_id: CraneliftFuncId,
    sig: ir::Signature,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
    imports: impl FnOnce(&mut ir::Function) -> I,
    body: impl FnOnce(&mut FunctionBuilder<'_>, &[ir::Value], I),
) -> ir::Function {
    let mut func =
        ir::Function::with_name_signature(ir::UserFuncName::user(0, cl_id.as_u32()), sig);
    let imported = imports(&mut func);
    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);
        let params = builder.block_params(entry).to_vec();
        body(&mut builder, &params, imported);
        builder.finalize(frontend_config);
    }
    func
}

/// Where a stub reads `TypeKey::Unknown`'s `TypeObject` pointer from.
#[derive(Clone, Copy)]
enum UnknownTySource {
    TableSlot(ir::GlobalValue, usize),
    DirectAddr(ir::GlobalValue),
}

/// Imports `TypeKey::Unknown` into `func` when `needed`.
fn import_unknown_ty(
    func: &mut ir::Function,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    needed: bool,
) -> Option<UnknownTySource> {
    needed.then(|| {
        if let Some(scion) = &symbols.scion {
            return UnknownTySource::DirectAddr(
                symbols
                    .decls
                    .import_data_in_func(scion.unknown_type_data, func),
            );
        }
        let did = symbols
            .table(RuntimeTable::Types)
            .expect("types table declared when Unknown type is reachable");
        UnknownTySource::TableSlot(
            symbols.decls.import_data_in_func(did, func),
            reach.static_types.index(&TypeKey::Unknown),
        )
    })
}

/// Imports `spec`'s compiled body and, when it takes type arguments, the
/// `Unknown` type source.
fn import_callee(
    func: &mut ir::Function,
    spec: &CompiledFuncSpec,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
) -> (ir::FuncRef, Option<UnknownTySource>) {
    let callee_ref = symbols
        .decls
        .import_func_in_func(symbols.internal_func_id(spec.id), func);
    (
        callee_ref,
        import_unknown_ty(func, reach, symbols, spec.type_arity > 0),
    )
}

/// The `(TAG_OBJ_TYPE header, TypeObject pointer)` of `TypeKey::Unknown`.
fn load_unknown_ty(
    builder: &mut FunctionBuilder<'_>,
    src: UnknownTySource,
) -> (ir::Value, ir::Value) {
    let hdr = builder
        .ins()
        .iconst(types::I64, i64::from(TAG_OBJ_TYPE.raw()));
    let ptr = match src {
        UnknownTySource::TableSlot(types_gv, unknown_idx) => {
            load_table_ptr(builder, types_gv, unknown_idx)
        }
        UnknownTySource::DirectAddr(gv) => builder.ins().symbol_value(types::I64, gv),
    };
    (hdr, ptr)
}

/// Loads the `(header, payload)` of the `Value` at `base + byte_off`.
fn load_value(
    builder: &mut FunctionBuilder<'_>,
    base: ir::Value,
    byte_off: usize,
) -> (ir::Value, ir::Value) {
    let mem = MemFlagsData::trusted();
    let hdr = builder
        .ins()
        .load(types::I64, mem, base, off(byte_off + VALUE_HEADER_OFFSET));
    let pay = builder
        .ins()
        .load(types::I64, mem, base, off(byte_off + VALUE_PAYLOAD_OFFSET));
    (hdr, pay)
}

fn omitted_hdr(builder: &mut FunctionBuilder<'_>) -> ir::Value {
    builder
        .ins()
        .iconst(types::I64, i64::from(TruncatedTypeTag::OMITTED.raw()))
}

/// Builds a tiny Cranelift anchor wrapper for a `baml_rt_*` runtime function.
///
/// The wrapper loads the current `AnchorSegment` from `mutator.header.anchor_head`,
/// saves its prior `(sp, pc, fp)`, captures the caller's compiled frame `(sp, pc, fp)`
/// off its own frame pointer (`get_frame_pointer()`), writes them into the segment,
/// calls the real `baml_rt_*` C function, restores the prior `(sp, pc, fp)`, and returns.
pub(crate) fn build_anchor_stub(
    stub: CraneliftFuncId,
    spec: &RuntimeCallSpec,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    define_stub(
        stub,
        spec.sig.clone(),
        fb_ctx,
        frontend_config,
        |func| symbols.decls.import_func_in_func(spec.rt_func_id, func),
        |builder, params, rt_ref| {
            let mutator = params[0];

            let mem = MemFlagsData::trusted();
            let head_off = off(OS_WORKER_ANCHOR_HEAD_OFFSET);
            let seg = builder.ins().load(types::I64, mem, mutator, head_off);
            let has_seg = builder.ins().icmp_imm_s(IntCC::NotEqual, seg, 0);

            let anchored_bb = builder.create_block();
            let unanchored_bb = builder.create_block();
            builder.set_cold_block(unanchored_bb);
            builder
                .ins()
                .brif(has_seg, anchored_bb, &[], unanchored_bb, &[]);

            // Fast/normal path: update the active AnchorSegment's (sp, pc, fp).
            builder.switch_to_block(anchored_bb);
            builder.seal_block(anchored_bb);

            let my_fp = builder.ins().get_frame_pointer(types::I64);
            let caller = caller_frame(builder, my_fp);
            let prev = load_anchor_frame(builder, seg);
            store_anchor_frame(builder, seg, caller);

            // Track active Rust-frame depth across anchored C-ABI runtime calls (`NB-93`/`NB-94`)
            // so `return_to_scheduler` immediately hard-traps if any runtime helper ever parks.
            let rust_depth_off = off(OS_WORKER_RUST_DEPTH_OFFSET);
            let prev_depth = builder.ins().load(types::I32, mem, mutator, rust_depth_off);
            let next_depth = builder.ins().iadd_imm_s(prev_depth, 1);
            builder
                .ins()
                .store(mem, next_depth, mutator, rust_depth_off);

            let call = builder.ins().call(rt_ref, params);
            let results: Vec<ir::Value> = builder.inst_results(call).to_vec();

            builder
                .ins()
                .store(mem, prev_depth, mutator, rust_depth_off);
            store_anchor_frame(builder, seg, prev);
            builder.ins().return_(&results);

            // Trap when called outside any C->BAML AnchorSegment (`NB-17`):
            // calling a GC-capable runtime function unanchored would miss all
            // stack roots in this frame.
            builder.switch_to_block(unanchored_bb);
            builder.seal_block(unanchored_bb);
            builder.ins().trap(ir::TrapCode::unwrap_user(1));
        },
    )
}

/// What a uniform `TrampolineFn` entry stub wraps.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrampolineKind {
    /// A compiled function or closure. For closures `args[0]` is the
    /// `ClosureObject` `Value` (whose payload is passed as `closure_ptr`) and
    /// missing type arguments come from its captured `TypeObject`s; otherwise
    /// they default to `Unknown`.
    Function,
    /// A class hook (`FromJson`, `ToJson`, `Eq`, `Hash`, `ToString`) whose
    /// callee must take at least `min_arity` parameters. Missing type arguments
    /// come from the `self_kind` receiver's inline prefix, else `Unknown`.
    ClassHook {
        self_kind: HookSelfKind,
        min_arity: usize,
    },
}

/// Builds a uniform C-ABI `TrampolineFn` entry stub `cl_id` for `spec`:
/// `extern "C" fn(mutator: *mut c_void, args: *const Value, arg_count: usize, out: *mut Value, type_args: *const Value, type_arg_count: usize)`.
///
/// `args[base..arg_count]` are the value parameters (`base` is 1 for a
/// [`TrampolineKind::Function`] closure, else 0), with missing trailing
/// parameters filled as `Value::OMITTED`. `type_args[0..type_arg_count]` are
/// the resolved frame + method type arguments; the missing ones are filled
/// per [`TrampolineKind`].
pub(crate) fn build_trampoline(
    cl_id: CraneliftFuncId,
    spec: &CompiledFuncSpec,
    kind: TrampolineKind,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    if let TrampolineKind::ClassHook { min_arity, .. } = kind
        && spec.arity() < min_arity
    {
        return Err(UnsupportedMir {
            function: spec.display_name.clone(),
            construct: "ClassHookTrampoline".to_string(),
            detail: format!(
                "class hook requires arity >= {min_arity}, got {}",
                spec.arity()
            ),
        });
    }

    Ok(define_stub(
        cl_id,
        trampoline_sig(symbols.c_conv),
        fb_ctx,
        frontend_config,
        |func| import_callee(func, spec, reach, symbols),
        |builder, params, (callee_ref, unknown_ty_src)| {
            let mutator = params[0];
            let args_ptr = params[1];
            let arg_count = params[2];
            let out_ptr = params[3];
            let explicit_ta = (params[4], params[5]);

            let frame = EntryFrame::enter(builder, mutator);

            let mem = MemFlagsData::trusted();
            let zero = builder.ins().iconst(types::I64, 0);
            let omitted_hdr = omitted_hdr(builder);
            let mut call_args = Vec::with_capacity(
                usize::from(spec.is_closure()) + (spec.type_arity + spec.arity()) * 2,
            );

            let arg_base_idx = match kind {
                TrampolineKind::Function => {
                    let clo_ptr = spec.is_closure().then(|| {
                        let clo_ptr = builder.ins().load(
                            types::I64,
                            mem,
                            args_ptr,
                            off(VALUE_PAYLOAD_OFFSET),
                        );
                        call_args.push(clo_ptr);
                        clo_ptr
                    });
                    push_function_type_args(
                        builder,
                        clo_ptr,
                        explicit_ta,
                        spec.type_arity,
                        unknown_ty_src,
                        &mut call_args,
                    );
                    usize::from(clo_ptr.is_some())
                }
                TrampolineKind::ClassHook { self_kind, .. } => {
                    if spec.is_closure() {
                        call_args.push(zero);
                    }
                    let self_ptr =
                        (spec.type_arity > 0 && self_kind != HookSelfKind::None).then(|| {
                            builder
                                .ins()
                                .load(types::I64, mem, args_ptr, off(VALUE_PAYLOAD_OFFSET))
                        });
                    push_hook_type_args(
                        builder,
                        self_kind,
                        self_ptr,
                        Some(explicit_ta),
                        spec.type_arity,
                        unknown_ty_src,
                        &mut call_args,
                    );
                    0
                }
            };

            push_trampoline_value_args(
                builder,
                spec,
                args_ptr,
                arg_count,
                arg_base_idx,
                omitted_hdr,
                zero,
                &mut call_args,
            );

            let call = builder.ins().call(callee_ref, &call_args);
            let (ret_hdr, ret_pay) = rebox_call_return(builder, spec.ret_abi, call);
            let worker_after = frame.exit(builder);
            store_out_and_return(
                builder,
                worker_after,
                spec.ret_abi,
                ret_hdr,
                ret_pay,
                out_ptr,
            );
        },
    ))
}

/// Pushes `type_arity` type-argument `(hdr, pay)` pairs of a
/// [`TrampolineKind::Function`] onto `call_args`: `explicit_ta[i]` when
/// `i < ntypeargs`, else the closure's captured `TypeObject` `i` when
/// `clo_ptr` is given, else `Unknown`.
fn push_function_type_args(
    builder: &mut FunctionBuilder<'_>,
    clo_ptr: Option<ir::Value>,
    (type_args_ptr, type_arg_count): (ir::Value, ir::Value),
    type_arity: usize,
    unknown_ty_src: Option<UnknownTySource>,
    call_args: &mut Vec<ir::Value>,
) {
    let Some(unknown_ty_src) = unknown_ty_src else {
        return;
    };
    let mem = MemFlagsData::trusted();
    let (unknown_hdr, unknown_ptr) = load_unknown_ty(builder, unknown_ty_src);

    for t_idx in 0..type_arity {
        let load_bb = builder.create_block();
        let fallback_bb = builder.create_block();
        let merge_bb = builder.create_block();
        builder.append_block_param(merge_bb, types::I64);
        builder.append_block_param(merge_bb, types::I64);

        let has_arg =
            builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedGreaterThan, type_arg_count, imm(t_idx));
        builder.ins().brif(has_arg, load_bb, &[], fallback_bb, &[]);

        builder.switch_to_block(load_bb);
        builder.seal_block(load_bb);
        let (th, tp) = load_value(builder, type_args_ptr, t_idx * VALUE_SIZE);
        builder.ins().jump(merge_bb, &[th.into(), tp.into()]);

        builder.switch_to_block(fallback_bb);
        builder.seal_block(fallback_bb);
        let fallback_ptr = match clo_ptr {
            Some(clo_ptr) => {
                let cap_off = off(CLOSURE_CAPTURES_OFFSET + t_idx * WORD_SIZE);
                builder.ins().load(types::I64, mem, clo_ptr, cap_off)
            }
            None => unknown_ptr,
        };
        builder
            .ins()
            .jump(merge_bb, &[unknown_hdr.into(), fallback_ptr.into()]);

        builder.switch_to_block(merge_bb);
        builder.seal_block(merge_bb);
        call_args.extend_from_slice(builder.block_params(merge_bb));
    }
}

/// Loads `spec.arity` value arguments from `args_ptr[arg_base_idx..argc]` according to
/// `spec.param_abis`, padding out-of-bounds defaulted parameters with `Value::OMITTED` / `0`.
#[allow(clippy::too_many_arguments)]
fn push_trampoline_value_args(
    builder: &mut FunctionBuilder<'_>,
    spec: &CompiledFuncSpec,
    args_ptr: ir::Value,
    argc: ir::Value,
    arg_base_idx: usize,
    omitted_hdr: ir::Value,
    zero: ir::Value,
    call_args: &mut Vec<ir::Value>,
) {
    let mem = MemFlagsData::trusted();
    for (p_idx, &abi) in spec.param_abis.iter().enumerate() {
        let slot_idx = arg_base_idx + p_idx;
        let idx_val = builder.ins().iconst(types::I64, imm(slot_idx));
        let in_bounds = builder.ins().icmp(IntCC::UnsignedLessThan, idx_val, argc);

        let load_bb = builder.create_block();
        let omitted_bb = builder.create_block();
        let merge_bb = builder.create_block();
        builder.set_cold_block(omitted_bb);

        let byte_off = off(slot_idx * VALUE_SIZE);
        let pay_off = byte_off + off(VALUE_PAYLOAD_OFFSET);

        for &t in abi.clif_types() {
            builder.append_block_param(merge_bb, t);
        }
        builder.ins().brif(in_bounds, load_bb, &[], omitted_bb, &[]);

        builder.switch_to_block(load_bb);
        builder.seal_block(load_bb);
        let loaded = match abi.scalar() {
            None => {
                let (hdr, pay) = load_value(builder, args_ptr, slot_idx * VALUE_SIZE);
                vec![hdr, pay]
            }
            Some(ScalarAbi::Float) => vec![builder.ins().load(types::F64, mem, args_ptr, pay_off)],
            Some(s) => {
                let pay = builder.ins().load(types::I64, mem, args_ptr, pay_off);
                vec![s.unbox_payload(builder, pay)]
            }
        };
        jump_with(builder, merge_bb, &loaded);

        builder.switch_to_block(omitted_bb);
        builder.seal_block(omitted_bb);
        let omitted = adapted_omitted(builder, abi, omitted_hdr, zero);
        jump_with(builder, merge_bb, &omitted);

        builder.switch_to_block(merge_bb);
        builder.seal_block(merge_bb);
        call_args.extend_from_slice(builder.block_params(merge_bb));
    }
}

fn jump_with(builder: &mut FunctionBuilder<'_>, block: ir::Block, vals: &[ir::Value]) {
    let args: Vec<ir::BlockArg> = vals.iter().map(|&v| v.into()).collect();
    builder.ins().jump(block, &args);
}

/// How a class-hook adapter obtains the receiver's runtime type arguments.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HookSelfKind {
    /// Hook does not take `self` as arg 0 (e.g. `FromJson`) or target type has
    /// no instance type-argument prefix (e.g. an enum).
    None,
    /// `self` is a BAML `InstanceObject` whose `type_args` (`u16` at
    /// `INSTANCE_TYPE_ARGS_OFFSET`) precede `slots: [SharedValue]` at
    /// `INSTANCE_SLOTS_OFFSET` (16 bytes per `Value`).
    BamlInstance,
    /// `self` is a `RustInstanceObject` whose `type_args` (`u16` at
    /// `RUST_INSTANCE_TYPE_ARGS_OFFSET`) precede `slots: [ThinPtr<TypeObject>]`
    /// at `RUST_INSTANCE_SLOTS_OFFSET` (8 bytes per pointer).
    RustInstance,
}

/// Pushes `type_arity` type-argument `(hdr, pay)` pairs onto `call_args`,
/// preferring explicit `(type_args_ptr, ntypeargs)` when supplied, then reading
/// directly from `self_ptr`'s inline prefix slots when the hook takes an
/// instance receiver (`NB-25`), and falling back to `TypeKey::Unknown`.
fn push_hook_type_args(
    builder: &mut FunctionBuilder<'_>,
    self_kind: HookSelfKind,
    self_ptr: Option<ir::Value>,
    explicit_ta: Option<(ir::Value, ir::Value)>,
    type_arity: usize,
    unknown_ty_src: Option<UnknownTySource>,
    call_args: &mut Vec<ir::Value>,
) {
    let Some(unknown_ty_src) = unknown_ty_src else {
        return;
    };
    let (ty_hdr, unknown_ptr) = load_unknown_ty(builder, unknown_ty_src);
    let mem = MemFlagsData::trusted();

    let self_src = match (self_kind, self_ptr) {
        (HookSelfKind::BamlInstance, Some(ptr)) => {
            let count16 = builder
                .ins()
                .load(types::I16, mem, ptr, off(INSTANCE_TYPE_ARGS_OFFSET));
            Some((ptr, builder.ins().uextend(types::I64, count16), true))
        }
        (HookSelfKind::RustInstance, Some(ptr)) => {
            let count16 =
                builder
                    .ins()
                    .load(types::I16, mem, ptr, off(RUST_INSTANCE_TYPE_ARGS_OFFSET));
            Some((ptr, builder.ins().uextend(types::I64, count16), false))
        }
        _ => None,
    };

    for i in 0..type_arity {
        let merge_bb = builder.create_block();
        builder.append_block_param(merge_bb, types::I64);
        builder.append_block_param(merge_bb, types::I64);

        if let Some((ta_ptr, nta)) = explicit_ta {
            let has_explicit = builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedGreaterThan, nta, imm(i));
            let explicit_bb = builder.create_block();
            let rest_bb = builder.create_block();
            builder
                .ins()
                .brif(has_explicit, explicit_bb, &[], rest_bb, &[]);

            builder.switch_to_block(explicit_bb);
            builder.seal_block(explicit_bb);
            let (th, tp) = load_value(builder, ta_ptr, i * VALUE_SIZE);
            builder.ins().jump(merge_bb, &[th.into(), tp.into()]);

            builder.switch_to_block(rest_bb);
            builder.seal_block(rest_bb);
        }

        if let Some((ptr, count, is_boxed_slot)) = self_src {
            let in_bounds = builder
                .ins()
                .icmp_imm_s(IntCC::UnsignedGreaterThan, count, imm(i));
            let load_bb = builder.create_block();
            let fallback_bb = builder.create_block();
            builder
                .ins()
                .brif(in_bounds, load_bb, &[], fallback_bb, &[]);

            builder.switch_to_block(load_bb);
            builder.seal_block(load_bb);
            let (slot_hdr, slot_pay) = if is_boxed_slot {
                load_value(builder, ptr, INSTANCE_SLOTS_OFFSET + i * VALUE_SIZE)
            } else {
                let slot_off = off(RUST_INSTANCE_SLOTS_OFFSET + i * WORD_SIZE);
                (ty_hdr, builder.ins().load(types::I64, mem, ptr, slot_off))
            };
            let has_pay = builder.ins().icmp_imm_s(IntCC::NotEqual, slot_pay, 0);
            let eff_hdr = builder.ins().select(has_pay, slot_hdr, ty_hdr);
            let eff_pay = builder.ins().select(has_pay, slot_pay, unknown_ptr);
            builder
                .ins()
                .jump(merge_bb, &[eff_hdr.into(), eff_pay.into()]);

            builder.switch_to_block(fallback_bb);
            builder.seal_block(fallback_bb);
            builder
                .ins()
                .jump(merge_bb, &[ty_hdr.into(), unknown_ptr.into()]);
        } else {
            builder
                .ins()
                .jump(merge_bb, &[ty_hdr.into(), unknown_ptr.into()]);
        }

        builder.switch_to_block(merge_bb);
        builder.seal_block(merge_bb);
        call_args.extend_from_slice(builder.block_params(merge_bb));
    }
}

/// Builds a C-ABI `DropHookFn` adapter:
/// `extern "C" fn(mutator: *mut c_void, obj: *mut u8)`.
///
/// Validates `callee_spec.arity >= 1` and pads any extra defaulted parameters
/// with `Value::OMITTED`.
/// How [`build_drop_hook_adapter`] computes the receiver instance's `Value` header.
#[derive(Debug, Clone, Copy)]
pub(crate) enum DropHookHeader {
    Static(u64),
    ScionSlot { tag_slot: DataId, is_panic: bool },
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_drop_hook_adapter(
    adapter_cl_id: CraneliftFuncId,
    callee_spec: &CompiledFuncSpec,
    self_kind: HookSelfKind,
    header: DropHookHeader,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    if callee_spec.arity() < 1 {
        return Err(UnsupportedMir {
            function: callee_spec.display_name.clone(),
            construct: "ClassHookAdapter(Drop)".to_string(),
            detail: format!(
                "drop class hook requires arity >= 1, got {}",
                callee_spec.arity()
            ),
        });
    }

    Ok(define_stub(
        adapter_cl_id,
        drop_hook_sig(symbols.c_conv),
        fb_ctx,
        frontend_config,
        |func| {
            let (callee_ref, unknown_ty_src) = import_callee(func, callee_spec, reach, symbols);
            let tag_gv = match header {
                DropHookHeader::Static(_) => None,
                DropHookHeader::ScionSlot { tag_slot, .. } => {
                    Some(symbols.decls.import_data_in_func(tag_slot, func))
                }
            };
            (callee_ref, unknown_ty_src, tag_gv)
        },
        |builder, params, (callee_ref, unknown_ty_src, tag_gv)| {
            let mutator = params[0];
            let obj_ptr = params[1];

            let frame = EntryFrame::enter(builder, mutator);

            let zero = builder.ins().iconst(types::I64, 0);
            // Exact nominal class `Value` header including `IS_PANIC` (`NB-43`).
            let inst_hdr = match header {
                DropHookHeader::Static(bits) => {
                    builder.ins().iconst(types::I64, bits.cast_signed())
                }
                DropHookHeader::ScionSlot { is_panic, .. } => {
                    let gv = tag_gv.expect("tag_gv imported for ScionSlot");
                    let addr = builder.ins().symbol_value(types::I64, gv);
                    let raw_tag = builder
                        .ins()
                        .load(types::I64, MemFlagsData::trusted(), addr, 0);
                    let fits = builder.ins().icmp_imm_s(
                        IntCC::UnsignedLessThanOrEqual,
                        raw_tag,
                        i64::from(u32::MAX),
                    );
                    let trunc_fallback = builder
                        .ins()
                        .iconst(types::I64, TAG_TRUNC_CLASS.raw().cast_signed());
                    let trunc = builder.ins().select(fits, raw_tag, trunc_fallback);
                    if is_panic {
                        builder.ins().bor_imm_s(trunc, PANIC_BIT.cast_signed())
                    } else {
                        trunc
                    }
                }
            };
            let omitted_hdr = omitted_hdr(builder);
            let mut call_args = Vec::with_capacity(
                usize::from(callee_spec.is_closure())
                    + (callee_spec.type_arity + callee_spec.arity()) * 2,
            );
            if callee_spec.is_closure() {
                call_args.push(zero);
            }
            push_hook_type_args(
                builder,
                self_kind,
                Some(obj_ptr),
                None,
                callee_spec.type_arity,
                unknown_ty_src,
                &mut call_args,
            );
            push_adapted_value_parts(
                builder,
                callee_spec.param_abis[0],
                inst_hdr,
                obj_ptr,
                &mut call_args,
            );
            for &abi in &callee_spec.param_abis[1..] {
                call_args.extend(adapted_omitted(builder, abi, omitted_hdr, zero));
            }

            let _ = builder.ins().call(callee_ref, &call_args);

            frame.exit(builder);
            builder.ins().return_(&[]);
        },
    ))
}

/// Builds the exported `baml_program_init(mutator: *mut c_void)` function:
/// 1. Calls `baml_rt_init_static_metadata` to materialize static descriptors
///    into `.bss` runtime pointer tables, patch `ExportTable` type slots,
///    populate all well-known builtin class/enum descriptors on `Runtime`, and
///    pre-allocate the zero-alloc `(StackOverflow, Context)` pair.
/// 2. Runs every reachable package `$init` in `program.init_order`, returning
///    early if `mutator.header.has_exception != 0`.
pub(crate) fn build_program_init(
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    let plan = symbols.static_meta_plan();
    define_stub(
        symbols.program_init_fn.expect("program_init_fn"),
        program_init_sig(symbols.c_conv),
        fb_ctx,
        frontend_config,
        |func| {
            let init_meta_ref = symbols
                .decls
                .import_func_in_func(symbols.runtime.init_static_metadata.call_target(), func);
            let register_fn_syms_ref = symbols.fn_symtab_data.map(|did| {
                let fref = symbols
                    .decls
                    .import_func_in_func(symbols.runtime.register_fn_symbols.call_target(), func);
                let gv = symbols.decls.import_data_in_func(did, func);
                (fref, gv)
            });
            let register_debug_ref = symbols.fn_debug_data.map(|did| {
                let fref = symbols
                    .decls
                    .import_func_in_func(symbols.runtime.register_debug_info.call_target(), func);
                let gv = symbols.decls.import_data_in_func(did, func);
                (fref, gv)
            });
            let compiler_init_ref = symbols
                .native_compiler_init_fn
                .map(|fid| symbols.decls.import_func_in_func(fid, func));
            let static_meta_gv = symbols
                .decls
                .import_data_in_func(symbols.static_meta_data.expect("static_meta_data"), func);
            let static_fn_ptrs_gv = symbols
                .static_fn_ptrs_data
                .map(|did| symbols.decls.import_data_in_func(did, func));
            let static_tables_gv = symbols.decls.import_data_in_func(
                symbols.static_tables_data.expect("static_tables_data"),
                func,
            );
            let init_targets: Vec<(ir::FuncRef, usize)> = reach
                .init_funcs
                .iter()
                .filter_map(|&fid| reach.compiled_func_id(fid))
                .map(|compiled_func_id| {
                    let spec = &reach.funcs[compiled_func_id.0 as usize];
                    let cl_id = symbols.internal_func_id(compiled_func_id);
                    let fref = symbols.decls.import_func_in_func(cl_id, func);
                    (fref, spec.type_arity)
                })
                .collect();
            let unknown_ty_src = import_unknown_ty(
                func,
                reach,
                symbols,
                init_targets.iter().any(|&(_, ta)| ta > 0),
            );
            (
                init_meta_ref,
                register_fn_syms_ref,
                register_debug_ref,
                compiler_init_ref,
                static_meta_gv,
                static_fn_ptrs_gv,
                static_tables_gv,
                init_targets,
                unknown_ty_src,
            )
        },
        |builder,
         params,
         (
            init_meta_ref,
            register_fn_syms_ref,
            register_debug_ref,
            compiler_init_ref,
            static_meta_gv,
            static_fn_ptrs_gv,
            static_tables_gv,
            init_targets,
            unknown_ty_src,
        )| {
            let mutator = params[0];

            // 1. Materialize Borsh StaticProgramMetadata -> writable `.bss` tables + ExportTable patches
            //    + all well-known classes + pre-allocated StackOverflow pair.
            let meta_ptr = builder.ins().symbol_value(types::I64, static_meta_gv);
            let meta_len = builder.ins().iconst(
                types::I64,
                i64::try_from(plan.meta_bytes.len()).expect("meta_len fits i64"),
            );
            let fn_ptrs_ptr = match static_fn_ptrs_gv {
                Some(gv) => builder.ins().symbol_value(types::I64, gv),
                None => builder.ins().iconst(types::I64, 0),
            };
            let fn_ptr_count = builder.ins().iconst(
                types::I64,
                i64::try_from(plan.fn_ptrs.len()).expect("fn_ptr_count fits i64"),
            );
            let tables_ptr = builder.ins().symbol_value(types::I64, static_tables_gv);
            let _ = builder.ins().call(
                init_meta_ref,
                &[
                    mutator,
                    meta_ptr,
                    meta_len,
                    fn_ptrs_ptr,
                    fn_ptr_count,
                    tables_ptr,
                ],
            );

            if let Some((reg_ref, symtab_gv)) = register_fn_syms_ref {
                let symtab_ptr = builder.ins().symbol_value(types::I64, symtab_gv);
                let symtab_count = builder.ins().iconst(
                    types::I64,
                    i64::try_from(reach.funcs.len()).expect("fn symtab count fits i64"),
                );
                let _ = builder.ins().call(reg_ref, &[symtab_ptr, symtab_count]);
                if let Some((reg_dbg_ref, dbg_gv)) = register_debug_ref {
                    let dbg_blob = builder.ins().symbol_value(types::I64, dbg_gv);
                    let dbg_len =
                        builder
                            .ins()
                            .load(types::I64, MemFlagsData::trusted(), dbg_blob, 0);
                    let dbg_payload = builder.ins().iadd_imm_s(dbg_blob, 8);
                    let _ = builder.ins().call(
                        reg_dbg_ref,
                        &[symtab_ptr, symtab_count, dbg_payload, dbg_len],
                    );
                }
            }

            // 1b. If this binary reaches `reflect.Package.compile`, register
            //     the linked `libbaml_native_compiler.a` hooks.
            if let Some(compiler_init) = compiler_init_ref {
                let _ = builder.ins().call(compiler_init, &[]);
            }

            let frame = EntryFrame::enter(builder, mutator);

            let unknown_ty = unknown_ty_src.map(|src| load_unknown_ty(builder, src));
            let mem = MemFlagsData::trusted();
            let exc_off = off(OS_WORKER_HAS_EXCEPTION_OFFSET);

            let exit_bb = builder.create_block();
            let exc_exit_bb = (!init_targets.is_empty()).then(|| {
                let bb = builder.create_block();
                builder.set_cold_block(bb);
                bb
            });

            for (fref, type_arity) in init_targets {
                let mut call_args = Vec::with_capacity(type_arity * 2);
                if let Some((ty_hdr, ty_ptr)) = unknown_ty {
                    for _ in 0..type_arity {
                        call_args.push(ty_hdr);
                        call_args.push(ty_ptr);
                    }
                }
                let _ = builder.ins().call(fref, &call_args);
                let cur_worker = builder.ins().get_pinned_reg(types::I64);
                let has_exc = builder.ins().load(types::I64, mem, cur_worker, exc_off);
                let exc_set = builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);
                let next_bb = builder.create_block();
                builder.ins().brif(
                    exc_set,
                    exc_exit_bb.expect("exc_exit_bb allocated when init_targets is non-empty"),
                    &[],
                    next_bb,
                    &[],
                );
                builder.switch_to_block(next_bb);
                builder.seal_block(next_bb);
            }

            builder.ins().jump(exit_bb, &[]);

            if let Some(exc_bb) = exc_exit_bb {
                builder.switch_to_block(exc_bb);
                builder.seal_block(exc_bb);
                builder.ins().jump(exit_bb, &[]);
            }

            builder.switch_to_block(exit_bb);
            builder.seal_block(exit_bb);
            frame.exit(builder);
            builder.ins().return_(&[]);
        },
    )
}

/// Builds a dynamic scion's `$init` entry point (`ProgramInitFn(mutator: *mut c_void)`),
/// running only the scion's own reachable `$init` functions (metadata was already grafted
/// directly into the `PackageArena`).
pub(crate) fn build_scion_package_init(
    init_fn_id: CraneliftFuncId,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    define_stub(
        init_fn_id,
        program_init_sig(symbols.c_conv),
        fb_ctx,
        frontend_config,
        |func| {
            let init_targets: Vec<(ir::FuncRef, usize)> = reach
                .init_funcs
                .iter()
                .filter_map(|&fid| reach.compiled_func_id(fid))
                .map(|compiled_func_id| {
                    let spec = &reach.funcs[compiled_func_id.0 as usize];
                    let cl_id = symbols.internal_func_id(compiled_func_id);
                    let fref = symbols.decls.import_func_in_func(cl_id, func);
                    (fref, spec.type_arity)
                })
                .collect();
            let unknown_ty_src = import_unknown_ty(
                func,
                reach,
                symbols,
                init_targets.iter().any(|&(_, ta)| ta > 0),
            );
            (init_targets, unknown_ty_src)
        },
        |builder, params, (init_targets, unknown_ty_src)| {
            let mutator = params[0];
            let frame = EntryFrame::enter(builder, mutator);
            let unknown_ty = unknown_ty_src.map(|src| load_unknown_ty(builder, src));
            let mem = MemFlagsData::trusted();
            let exc_off = off(OS_WORKER_HAS_EXCEPTION_OFFSET);

            let exit_bb = builder.create_block();
            let exc_exit_bb = (!init_targets.is_empty()).then(|| {
                let bb = builder.create_block();
                builder.set_cold_block(bb);
                bb
            });

            for (fref, type_arity) in init_targets {
                let mut call_args = Vec::with_capacity(type_arity * 2);
                if let Some((ty_hdr, ty_ptr)) = unknown_ty {
                    for _ in 0..type_arity {
                        call_args.push(ty_hdr);
                        call_args.push(ty_ptr);
                    }
                }
                let _ = builder.ins().call(fref, &call_args);
                let cur_worker = builder.ins().get_pinned_reg(types::I64);
                let has_exc = builder.ins().load(types::I64, mem, cur_worker, exc_off);
                let exc_set = builder.ins().icmp_imm_s(IntCC::NotEqual, has_exc, 0);
                let next_bb = builder.create_block();
                builder.ins().brif(
                    exc_set,
                    exc_exit_bb.expect("exc_exit_bb allocated when init_targets is non-empty"),
                    &[],
                    next_bb,
                    &[],
                );
                builder.switch_to_block(next_bb);
                builder.seal_block(next_bb);
            }

            builder.ins().jump(exit_bb, &[]);

            if let Some(exc_bb) = exc_exit_bb {
                builder.switch_to_block(exc_bb);
                builder.seal_block(exc_bb);
                builder.ins().jump(exit_bb, &[]);
            }

            builder.switch_to_block(exit_bb);
            builder.seal_block(exit_bb);
            frame.exit(builder);
            builder.ins().return_(&[]);
        },
    )
}

/// Builds the exported C `main(argc: c_int, argv: *const *const c_char) -> c_int`
/// entrypoint `c_main_fn` for packed BAML executables, forwarding directly to
/// `rt_main_fn` (`baml_rt_main`).
pub(crate) fn build_c_main(
    c_main_fn: CraneliftFuncId,
    rt_main_fn: CraneliftFuncId,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    define_stub(
        c_main_fn,
        c_main_sig(symbols.c_conv),
        fb_ctx,
        frontend_config,
        |func| {
            let rt_main_ref = symbols.decls.import_func_in_func(rt_main_fn, func);
            let program_init_ref = symbols
                .decls
                .import_func_in_func(symbols.program_init_fn.expect("program_init_fn"), func);
            let data = [
                symbols.export_table_data.expect("export_table_data"),
                symbols.pack_dispatch_data.expect("pack_dispatch_data"),
                symbols.stack_maps_data.expect("stack_maps_data"),
                symbols.unwind_table_data.expect("unwind_table_data"),
                symbols.global_count_data.expect("global_count_data"),
            ]
            .map(|did| symbols.decls.import_data_in_func(did, func));
            (rt_main_ref, program_init_ref, data)
        },
        |builder, params, (rt_main_ref, program_init_ref, data_gvs)| {
            let [
                export_table_gv,
                pack_dispatch_gv,
                stack_maps_gv,
                unwind_table_gv,
                global_count_gv,
            ] = data_gvs;
            let argc = params[0];
            let argv = params[1];

            let export_table = builder.ins().symbol_value(types::I64, export_table_gv);
            let pack_dispatch = builder.ins().symbol_value(types::I64, pack_dispatch_gv);
            let stack_maps = builder.ins().symbol_value(types::I64, stack_maps_gv);
            let unwind_table = builder.ins().symbol_value(types::I64, unwind_table_gv);
            let init_fn = builder.ins().func_addr(types::I64, program_init_ref);
            let global_count_ptr = builder.ins().symbol_value(types::I64, global_count_gv);
            let global_count =
                builder
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), global_count_ptr, 0);

            let call = builder.ins().call(
                rt_main_ref,
                &[
                    argc,
                    argv,
                    export_table,
                    pack_dispatch,
                    stack_maps,
                    unwind_table,
                    init_fn,
                    global_count,
                ],
            );
            let exit_code = builder.inst_results(call)[0];
            builder.ins().return_(&[exit_code]);
        },
    )
}
