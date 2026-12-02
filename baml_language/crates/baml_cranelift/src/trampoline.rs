//! CLIF generators for anchor stubs, uniform C-ABI trampolines, class hook
//! adapters (`FromJson`, `ToJson`, `Eq`, `ToString`, `Cleanup`), and
//! `baml_program_init`.
//!
//! Every C->BAML entry stub pushes a stack-allocated [`AnchorSegment`] onto
//! `mutator.header.anchor_head` with `stop_fp = get_frame_pointer()`, and
//! restores `anchor_head = prev` before returning. Every runtime call stub
//! (`build_anchor_stub`) updates the top `AnchorSegment`'s `(sp, pc, fp)`
//! around the C runtime call so GC stack walking cleanly traverses every
//! active BAML segment across re-entrant BAML -> Rust -> BAML callbacks
//! without ever reading Rust frames.

use baml_runtime_abi::{
    layout::{
        ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
        ANCHOR_SEGMENT_SIZE, ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET,
        MUTATOR_ANCHOR_HEAD_OFFSET, MUTATOR_HAS_EXCEPTION_OFFSET, VALUE_HEADER_OFFSET,
        VALUE_PAYLOAD_OFFSET,
    },
    value::{VALUE_SIZE, WORD_SIZE, tag},
};
use cranelift_codegen::{
    ir::{self, InstBuilder, MemFlagsData, StackSlotData, StackSlotKind, condcodes::IntCC, types},
    isa::TargetFrontendConfig,
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};
use cranelift_module::FuncId as ClFuncId;

use crate::{
    UnsupportedMir,
    reach::{CallValAbi, CompiledFuncSpec, ReachableSet, TypeKey},
    symbols::{
        CompiledSymbols, RuntimeCallSpec, cleanup_hook_sig, eq_hook_sig, program_init_sig,
        trampoline_sig, unary_hook_sig,
    },
};

/// Pushes a `(hdr: I64, pay: I64)` runtime `Value` onto `call_args` adapted to `abi`.
fn push_adapted_value_parts(
    builder: &mut FunctionBuilder<'_>,
    abi: CallValAbi,
    hdr: ir::Value,
    pay: ir::Value,
    call_args: &mut Vec<ir::Value>,
) {
    match abi {
        CallValAbi::Boxed => {
            call_args.push(hdr);
            call_args.push(pay);
        }
        CallValAbi::Int => {
            call_args.push(pay);
        }
        CallValAbi::Float => {
            let f = builder.ins().bitcast(types::F64, MemFlagsData::new(), pay);
            call_args.push(f);
        }
        CallValAbi::Bool => {
            let b = builder.ins().ireduce(types::I8, pay);
            call_args.push(b);
        }
    }
}

/// Pushes a missing/omitted argument placeholder onto `call_args` adapted to `abi`.
fn push_adapted_omitted(
    builder: &mut FunctionBuilder<'_>,
    abi: CallValAbi,
    omitted_hdr: ir::Value,
    zero: ir::Value,
    call_args: &mut Vec<ir::Value>,
) {
    match abi {
        CallValAbi::Boxed => {
            call_args.push(omitted_hdr);
            call_args.push(zero);
        }
        CallValAbi::Int => {
            call_args.push(zero);
        }
        CallValAbi::Float => {
            let zf = builder.ins().f64const(0.0);
            call_args.push(zf);
        }
        CallValAbi::Bool => {
            let zb = builder.ins().iconst(types::I8, 0);
            call_args.push(zb);
        }
    }
}

/// Reboxes the return value(s) of a `CallConv::Tail` internal BAML call into
/// `(ret_hdr: I64, ret_pay: I64)`.
fn rebox_call_return(
    builder: &mut FunctionBuilder<'_>,
    ret_abi: CallValAbi,
    call: ir::Inst,
) -> (ir::Value, ir::Value) {
    let results = builder.inst_results(call);
    match ret_abi {
        CallValAbi::Boxed => (results[0], results[1]),
        CallValAbi::Int => {
            let pay = results[0];
            let hdr = builder.ins().iconst(types::I64, i64::from(tag::INT));
            (hdr, pay)
        }
        CallValAbi::Float => {
            let f = results[0];
            let pay = builder.ins().bitcast(types::I64, MemFlagsData::new(), f);
            let hdr = builder.ins().iconst(types::I64, i64::from(tag::FLOAT));
            (hdr, pay)
        }
        CallValAbi::Bool => {
            let b = results[0];
            let pay = builder.ins().uextend(types::I64, b);
            let hdr = builder.ins().iconst(types::I64, i64::from(tag::BOOL));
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
    let hdr_off = i32::try_from(VALUE_HEADER_OFFSET).unwrap();
    let pay_off = i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap();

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
        let exc_off = i32::try_from(MUTATOR_HAS_EXCEPTION_OFFSET).unwrap();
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

/// Pushes a stack-allocated `AnchorSegment` onto `mutator.header.anchor_head`,
/// bounding GC stack walking at this C->BAML entry stub's own frame pointer.
/// Returns the previous `anchor_head` pointer for restoration via [`pop_anchor_segment`].
fn push_anchor_segment(builder: &mut FunctionBuilder<'_>, mutator: ir::Value) -> ir::Value {
    let mem = MemFlagsData::trusted();
    let slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        u32::try_from(ANCHOR_SEGMENT_SIZE).unwrap(),
        3, // 8-byte alignment
    ));
    let seg_ptr = builder.ins().stack_addr(types::I64, slot, 0);
    let head_off = i32::try_from(MUTATOR_ANCHOR_HEAD_OFFSET).unwrap();
    let prev_head = builder.ins().load(types::I64, mem, mutator, head_off);
    let my_fp = builder.ins().get_frame_pointer(types::I64);
    let zero = builder.ins().iconst(types::I64, 0);

    builder.ins().store(
        mem,
        prev_head,
        seg_ptr,
        i32::try_from(ANCHOR_SEGMENT_PREV_OFFSET).unwrap(),
    );
    builder.ins().store(
        mem,
        my_fp,
        seg_ptr,
        i32::try_from(ANCHOR_SEGMENT_STOP_FP_OFFSET).unwrap(),
    );
    builder.ins().store(
        mem,
        zero,
        seg_ptr,
        i32::try_from(ANCHOR_SEGMENT_SP_OFFSET).unwrap(),
    );
    builder.ins().store(
        mem,
        zero,
        seg_ptr,
        i32::try_from(ANCHOR_SEGMENT_PC_OFFSET).unwrap(),
    );
    builder.ins().store(
        mem,
        zero,
        seg_ptr,
        i32::try_from(ANCHOR_SEGMENT_FP_OFFSET).unwrap(),
    );
    builder.ins().store(mem, seg_ptr, mutator, head_off);
    prev_head
}

/// Restores `mutator.header.anchor_head` to `prev_head` before returning to C/Rust.
fn pop_anchor_segment(builder: &mut FunctionBuilder<'_>, mutator: ir::Value, prev_head: ir::Value) {
    let mem = MemFlagsData::trusted();
    let head_off = i32::try_from(MUTATOR_ANCHOR_HEAD_OFFSET).unwrap();
    builder.ins().store(mem, prev_head, mutator, head_off);
}

/// Builds a tiny Cranelift anchor wrapper for a `baml_rt_*` runtime function.
///
/// The wrapper loads the current `AnchorSegment` from `mutator.header.anchor_head`,
/// saves its prior `(sp, pc, fp)`, captures the caller's compiled frame `(sp, pc, fp)`
/// off its own frame pointer (`get_frame_pointer()`), writes them into the segment,
/// calls the real `baml_rt_*` C function, restores the prior `(sp, pc, fp)`, and returns.
pub(crate) fn build_anchor_stub(
    spec: &RuntimeCallSpec,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    let mut func = ir::Function::with_name_signature(
        ir::UserFuncName::user(
            0,
            spec.anchor_func_id
                .expect("anchor stub has ClFuncId")
                .as_u32(),
        ),
        spec.sig.clone(),
    );

    let rt_ref = symbols
        .decls
        .import_func_in_func(spec.rt_func_id, &mut func);

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let params: Vec<ir::Value> = builder.block_params(entry).to_vec();
        let mutator = params[0];

        let mem = MemFlagsData::trusted();
        let head_off = i32::try_from(MUTATOR_ANCHOR_HEAD_OFFSET).unwrap();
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

        // Compute caller's frame (fp, pc, sp) from our own frame pointer:
        //   [my_fp + 0]  = saved caller fp
        //   [my_fp + 8]  = saved caller return address (pc)
        //   my_fp + 16   = caller's sp at the call site
        let my_fp = builder.ins().get_frame_pointer(types::I64);
        let caller_fp = builder.ins().load(types::I64, mem, my_fp, 0);
        let caller_pc =
            builder
                .ins()
                .load(types::I64, mem, my_fp, i32::try_from(WORD_SIZE).unwrap());
        let caller_sp = builder
            .ins()
            .iadd_imm_s(my_fp, i64::try_from(2 * WORD_SIZE).unwrap());

        let off_sp = i32::try_from(ANCHOR_SEGMENT_SP_OFFSET).unwrap();
        let off_pc = i32::try_from(ANCHOR_SEGMENT_PC_OFFSET).unwrap();
        let off_fp = i32::try_from(ANCHOR_SEGMENT_FP_OFFSET).unwrap();

        let prev_sp = builder.ins().load(types::I64, mem, seg, off_sp);
        let prev_pc = builder.ins().load(types::I64, mem, seg, off_pc);
        let prev_fp = builder.ins().load(types::I64, mem, seg, off_fp);

        builder.ins().store(mem, caller_sp, seg, off_sp);
        builder.ins().store(mem, caller_pc, seg, off_pc);
        builder.ins().store(mem, caller_fp, seg, off_fp);

        let call = builder.ins().call(rt_ref, &params);
        let results: Vec<ir::Value> = builder.inst_results(call).to_vec();

        builder.ins().store(mem, prev_sp, seg, off_sp);
        builder.ins().store(mem, prev_pc, seg, off_pc);
        builder.ins().store(mem, prev_fp, seg, off_fp);
        builder.ins().return_(&results);

        // Defensive fallback when called outside any C->BAML AnchorSegment.
        builder.switch_to_block(unanchored_bb);
        builder.seal_block(unanchored_bb);
        let call2 = builder.ins().call(rt_ref, &params);
        let results2: Vec<ir::Value> = builder.inst_results(call2).to_vec();
        builder.ins().return_(&results2);

        builder.finalize(frontend_config);
    }

    func
}

/// Builds a uniform C-ABI `TrampolineFn` wrapper for a compiled BAML function
/// or closure:
/// `extern "C" fn(mutator: *mut c_void, args: *const Value, argc: usize, out: *mut Value)`.
///
/// For non-closures (`is_closure == false`), `args[0..argc]` are the function's
/// value parameters (with missing trailing parameters filled as `Value::OMITTED`).
/// For closures (`is_closure == true`), `args[0]` is the `ClosureObject` `Value`
/// (whose payload is passed as `closure_ptr`), and `args[1..argc]` are the
/// lambda's value parameters.
pub(crate) fn build_trampoline(
    spec: &CompiledFuncSpec,
    tramp_cl_id: ClFuncId,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    let sig = trampoline_sig(symbols.c_conv);
    let mut func =
        ir::Function::with_name_signature(ir::UserFuncName::user(0, tramp_cl_id.as_u32()), sig);

    let callee_cl_id = symbols.internal_func_id(spec.id);
    let callee_ref = symbols.decls.import_func_in_func(callee_cl_id, &mut func);
    let unknown_ty_gv = (spec.type_arity > 0).then(|| {
        let did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
        symbols.decls.import_data_in_func(did, &mut func)
    });

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let params = builder.block_params(entry);
        let mutator = params[0];
        let args_ptr = params[1];
        let argc = params[2];
        let out_ptr = params[3];

        let saved_pinned = builder.ins().get_pinned_reg(types::I64);
        let prev_anchor = push_anchor_segment(&mut builder, mutator);
        builder.ins().set_pinned_reg(mutator);

        let mem = MemFlagsData::trusted();
        let zero = builder.ins().iconst(types::I64, 0);
        let omitted_hdr = builder.ins().iconst(types::I64, i64::from(tag::OMITTED));

        let mut call_args =
            Vec::with_capacity(usize::from(spec.is_closure) + (spec.type_arity + spec.arity) * 2);

        let arg_base_idx = if spec.is_closure {
            // `args[0]` holds the ClosureObject Value; pass its payload pointer as `closure_ptr`.
            let clo_ptr = builder.ins().load(
                types::I64,
                mem,
                args_ptr,
                i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap(),
            );
            call_args.push(clo_ptr);
            1usize
        } else {
            0usize
        };

        if let Some(gv) = unknown_ty_gv {
            let ty_hdr = builder.ins().iconst(types::I64, i64::from(tag::TYPE));
            let ty_ptr = builder.ins().symbol_value(types::I64, gv);
            for _ in 0..spec.type_arity {
                call_args.push(ty_hdr);
                call_args.push(ty_ptr);
            }
        }

        for p_idx in 0..spec.arity {
            let abi = spec.param_abis[p_idx];
            let slot_idx = arg_base_idx + p_idx;
            let idx_val = builder
                .ins()
                .iconst(types::I64, i64::try_from(slot_idx).unwrap());
            let in_bounds = builder.ins().icmp(IntCC::UnsignedLessThan, idx_val, argc);

            let load_bb = builder.create_block();
            let omitted_bb = builder.create_block();
            let merge_bb = builder.create_block();
            builder.set_cold_block(omitted_bb);

            let byte_off = i32::try_from(slot_idx * VALUE_SIZE).unwrap();
            let pay_off = byte_off + i32::try_from(VALUE_PAYLOAD_OFFSET).unwrap();

            match abi {
                CallValAbi::Boxed => {
                    builder.append_block_param(merge_bb, types::I64);
                    builder.append_block_param(merge_bb, types::I64);
                    builder.ins().brif(in_bounds, load_bb, &[], omitted_bb, &[]);

                    builder.switch_to_block(load_bb);
                    builder.seal_block(load_bb);
                    let hdr = builder.ins().load(
                        types::I64,
                        mem,
                        args_ptr,
                        byte_off + i32::try_from(VALUE_HEADER_OFFSET).unwrap(),
                    );
                    let pay = builder.ins().load(types::I64, mem, args_ptr, pay_off);
                    builder.ins().jump(merge_bb, &[hdr.into(), pay.into()]);

                    builder.switch_to_block(omitted_bb);
                    builder.seal_block(omitted_bb);
                    builder
                        .ins()
                        .jump(merge_bb, &[omitted_hdr.into(), zero.into()]);

                    builder.switch_to_block(merge_bb);
                    builder.seal_block(merge_bb);
                    let a_hdr = builder.block_params(merge_bb)[0];
                    let a_pay = builder.block_params(merge_bb)[1];
                    call_args.push(a_hdr);
                    call_args.push(a_pay);
                }
                CallValAbi::Int => {
                    builder.append_block_param(merge_bb, types::I64);
                    builder.ins().brif(in_bounds, load_bb, &[], omitted_bb, &[]);

                    builder.switch_to_block(load_bb);
                    builder.seal_block(load_bb);
                    let pay = builder.ins().load(types::I64, mem, args_ptr, pay_off);
                    builder.ins().jump(merge_bb, &[pay.into()]);

                    builder.switch_to_block(omitted_bb);
                    builder.seal_block(omitted_bb);
                    builder.ins().jump(merge_bb, &[zero.into()]);

                    builder.switch_to_block(merge_bb);
                    builder.seal_block(merge_bb);
                    call_args.push(builder.block_params(merge_bb)[0]);
                }
                CallValAbi::Float => {
                    builder.append_block_param(merge_bb, types::F64);
                    builder.ins().brif(in_bounds, load_bb, &[], omitted_bb, &[]);

                    builder.switch_to_block(load_bb);
                    builder.seal_block(load_bb);
                    let f = builder.ins().load(types::F64, mem, args_ptr, pay_off);
                    builder.ins().jump(merge_bb, &[f.into()]);

                    builder.switch_to_block(omitted_bb);
                    builder.seal_block(omitted_bb);
                    let zf = builder.ins().f64const(0.0);
                    builder.ins().jump(merge_bb, &[zf.into()]);

                    builder.switch_to_block(merge_bb);
                    builder.seal_block(merge_bb);
                    call_args.push(builder.block_params(merge_bb)[0]);
                }
                CallValAbi::Bool => {
                    builder.append_block_param(merge_bb, types::I8);
                    builder.ins().brif(in_bounds, load_bb, &[], omitted_bb, &[]);

                    builder.switch_to_block(load_bb);
                    builder.seal_block(load_bb);
                    let pay = builder.ins().load(types::I64, mem, args_ptr, pay_off);
                    let b = builder.ins().ireduce(types::I8, pay);
                    builder.ins().jump(merge_bb, &[b.into()]);

                    builder.switch_to_block(omitted_bb);
                    builder.seal_block(omitted_bb);
                    let zb = builder.ins().iconst(types::I8, 0);
                    builder.ins().jump(merge_bb, &[zb.into()]);

                    builder.switch_to_block(merge_bb);
                    builder.seal_block(merge_bb);
                    call_args.push(builder.block_params(merge_bb)[0]);
                }
            }
        }

        let call = builder.ins().call(callee_ref, &call_args);
        let (ret_hdr, ret_pay) = rebox_call_return(&mut builder, spec.ret_abi, call);

        pop_anchor_segment(&mut builder, mutator, prev_anchor);
        builder.ins().set_pinned_reg(saved_pinned);

        store_out_and_return(
            &mut builder,
            mutator,
            spec.ret_abi,
            ret_hdr,
            ret_pay,
            out_ptr,
        );
        builder.finalize(frontend_config);
    }

    func
}

/// Builds a unary C-ABI class hook adapter (`FromJsonFn`, `ToJsonFn`, or `ToStringFn`):
/// `extern "C" fn(mutator, arg_hdr, arg_pay, out)`.
///
/// Validates `callee_spec.arity >= 1` and pads any extra defaulted parameters
/// with `Value::OMITTED`.
pub(crate) fn build_unary_hook_adapter(
    adapter_cl_id: ClFuncId,
    callee_spec: &CompiledFuncSpec,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    if callee_spec.arity < 1 {
        return Err(UnsupportedMir {
            function: callee_spec.display_name.clone(),
            construct: "ClassHookAdapter(Unary)".to_string(),
            detail: format!(
                "unary class hook requires arity >= 1, got {}",
                callee_spec.arity
            ),
        });
    }

    let target_cl_id = symbols.internal_func_id(callee_spec.id);
    let mut func = ir::Function::with_name_signature(
        ir::UserFuncName::user(0, adapter_cl_id.as_u32()),
        unary_hook_sig(symbols.c_conv),
    );
    let callee_ref = symbols.decls.import_func_in_func(target_cl_id, &mut func);
    let unknown_ty_gv = (callee_spec.type_arity > 0).then(|| {
        let did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
        symbols.decls.import_data_in_func(did, &mut func)
    });

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let params = builder.block_params(entry);
        let mutator = params[0];
        let arg_hdr = params[1];
        let arg_pay = params[2];
        let out_ptr = params[3];

        let saved_pinned = builder.ins().get_pinned_reg(types::I64);
        let prev_anchor = push_anchor_segment(&mut builder, mutator);
        builder.ins().set_pinned_reg(mutator);

        let zero = builder.ins().iconst(types::I64, 0);
        let omitted_hdr = builder.ins().iconst(types::I64, i64::from(tag::OMITTED));
        let mut call_args = Vec::with_capacity(
            usize::from(callee_spec.is_closure) + (callee_spec.type_arity + callee_spec.arity) * 2,
        );
        if callee_spec.is_closure {
            call_args.push(zero);
        }
        if let Some(gv) = unknown_ty_gv {
            let ty_hdr = builder.ins().iconst(types::I64, i64::from(tag::TYPE));
            let ty_ptr = builder.ins().symbol_value(types::I64, gv);
            for _ in 0..callee_spec.type_arity {
                call_args.push(ty_hdr);
                call_args.push(ty_ptr);
            }
        }
        push_adapted_value_parts(
            &mut builder,
            callee_spec.param_abis[0],
            arg_hdr,
            arg_pay,
            &mut call_args,
        );
        for p_idx in 1..callee_spec.arity {
            push_adapted_omitted(
                &mut builder,
                callee_spec.param_abis[p_idx],
                omitted_hdr,
                zero,
                &mut call_args,
            );
        }

        let call = builder.ins().call(callee_ref, &call_args);
        let (ret_hdr, ret_pay) = rebox_call_return(&mut builder, callee_spec.ret_abi, call);

        pop_anchor_segment(&mut builder, mutator, prev_anchor);
        builder.ins().set_pinned_reg(saved_pinned);

        store_out_and_return(
            &mut builder,
            mutator,
            callee_spec.ret_abi,
            ret_hdr,
            ret_pay,
            out_ptr,
        );
        builder.finalize(frontend_config);
    }

    Ok(func)
}

/// Builds a binary C-ABI `EqFn` class hook adapter:
/// `extern "C" fn(mutator, lhs_hdr, lhs_pay, rhs_hdr, rhs_pay, out)`.
///
/// Validates `callee_spec.arity >= 2` and pads any extra defaulted parameters
/// with `Value::OMITTED`.
pub(crate) fn build_eq_hook_adapter(
    adapter_cl_id: ClFuncId,
    callee_spec: &CompiledFuncSpec,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    if callee_spec.arity < 2 {
        return Err(UnsupportedMir {
            function: callee_spec.display_name.clone(),
            construct: "ClassHookAdapter(Eq)".to_string(),
            detail: format!(
                "eq class hook requires arity >= 2, got {}",
                callee_spec.arity
            ),
        });
    }

    let target_cl_id = symbols.internal_func_id(callee_spec.id);
    let mut func = ir::Function::with_name_signature(
        ir::UserFuncName::user(0, adapter_cl_id.as_u32()),
        eq_hook_sig(symbols.c_conv),
    );
    let callee_ref = symbols.decls.import_func_in_func(target_cl_id, &mut func);
    let unknown_ty_gv = (callee_spec.type_arity > 0).then(|| {
        let did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
        symbols.decls.import_data_in_func(did, &mut func)
    });

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let params = builder.block_params(entry);
        let mutator = params[0];
        let lhs_hdr = params[1];
        let lhs_pay = params[2];
        let rhs_hdr = params[3];
        let rhs_pay = params[4];
        let out_ptr = params[5];

        let saved_pinned = builder.ins().get_pinned_reg(types::I64);
        let prev_anchor = push_anchor_segment(&mut builder, mutator);
        builder.ins().set_pinned_reg(mutator);

        let zero = builder.ins().iconst(types::I64, 0);
        let omitted_hdr = builder.ins().iconst(types::I64, i64::from(tag::OMITTED));
        let mut call_args = Vec::with_capacity(
            usize::from(callee_spec.is_closure) + (callee_spec.type_arity + callee_spec.arity) * 2,
        );
        if callee_spec.is_closure {
            call_args.push(zero);
        }
        if let Some(gv) = unknown_ty_gv {
            let ty_hdr = builder.ins().iconst(types::I64, i64::from(tag::TYPE));
            let ty_ptr = builder.ins().symbol_value(types::I64, gv);
            for _ in 0..callee_spec.type_arity {
                call_args.push(ty_hdr);
                call_args.push(ty_ptr);
            }
        }
        push_adapted_value_parts(
            &mut builder,
            callee_spec.param_abis[0],
            lhs_hdr,
            lhs_pay,
            &mut call_args,
        );
        push_adapted_value_parts(
            &mut builder,
            callee_spec.param_abis[1],
            rhs_hdr,
            rhs_pay,
            &mut call_args,
        );
        for p_idx in 2..callee_spec.arity {
            push_adapted_omitted(
                &mut builder,
                callee_spec.param_abis[p_idx],
                omitted_hdr,
                zero,
                &mut call_args,
            );
        }

        let call = builder.ins().call(callee_ref, &call_args);
        let (ret_hdr, ret_pay) = rebox_call_return(&mut builder, callee_spec.ret_abi, call);

        pop_anchor_segment(&mut builder, mutator, prev_anchor);
        builder.ins().set_pinned_reg(saved_pinned);

        store_out_and_return(
            &mut builder,
            mutator,
            callee_spec.ret_abi,
            ret_hdr,
            ret_pay,
            out_ptr,
        );
        builder.finalize(frontend_config);
    }

    Ok(func)
}

/// Builds a C-ABI `CleanupFn` adapter:
/// `extern "C" fn(mutator: *mut c_void, obj: *mut u8)`.
///
/// Validates `callee_spec.arity >= 1` and pads any extra defaulted parameters
/// with `Value::OMITTED`.
pub(crate) fn build_cleanup_hook_adapter(
    adapter_cl_id: ClFuncId,
    callee_spec: &CompiledFuncSpec,
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> Result<ir::Function, UnsupportedMir> {
    if callee_spec.arity < 1 {
        return Err(UnsupportedMir {
            function: callee_spec.display_name.clone(),
            construct: "ClassHookAdapter(Cleanup)".to_string(),
            detail: format!(
                "cleanup class hook requires arity >= 1, got {}",
                callee_spec.arity
            ),
        });
    }

    let target_cl_id = symbols.internal_func_id(callee_spec.id);
    let mut func = ir::Function::with_name_signature(
        ir::UserFuncName::user(0, adapter_cl_id.as_u32()),
        cleanup_hook_sig(symbols.c_conv),
    );
    let callee_ref = symbols.decls.import_func_in_func(target_cl_id, &mut func);
    let unknown_ty_gv = (callee_spec.type_arity > 0).then(|| {
        let did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
        symbols.decls.import_data_in_func(did, &mut func)
    });

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let params = builder.block_params(entry);
        let mutator = params[0];
        let obj_ptr = params[1];

        let saved_pinned = builder.ins().get_pinned_reg(types::I64);
        let prev_anchor = push_anchor_segment(&mut builder, mutator);
        builder.ins().set_pinned_reg(mutator);

        let zero = builder.ins().iconst(types::I64, 0);
        let inst_hdr = builder.ins().iconst(types::I64, i64::from(tag::INSTANCE));
        let omitted_hdr = builder.ins().iconst(types::I64, i64::from(tag::OMITTED));
        let mut call_args = Vec::with_capacity(
            usize::from(callee_spec.is_closure) + (callee_spec.type_arity + callee_spec.arity) * 2,
        );
        if callee_spec.is_closure {
            call_args.push(zero);
        }
        if let Some(gv) = unknown_ty_gv {
            let ty_hdr = builder.ins().iconst(types::I64, i64::from(tag::TYPE));
            let ty_ptr = builder.ins().symbol_value(types::I64, gv);
            for _ in 0..callee_spec.type_arity {
                call_args.push(ty_hdr);
                call_args.push(ty_ptr);
            }
        }
        push_adapted_value_parts(
            &mut builder,
            callee_spec.param_abis[0],
            inst_hdr,
            obj_ptr,
            &mut call_args,
        );
        for p_idx in 1..callee_spec.arity {
            push_adapted_omitted(
                &mut builder,
                callee_spec.param_abis[p_idx],
                omitted_hdr,
                zero,
                &mut call_args,
            );
        }

        let _ = builder.ins().call(callee_ref, &call_args);

        pop_anchor_segment(&mut builder, mutator, prev_anchor);
        builder.ins().set_pinned_reg(saved_pinned);
        builder.ins().return_(&[]);
        builder.finalize(frontend_config);
    }

    Ok(func)
}

/// Builds the exported `baml_program_init(mutator: *mut c_void)` function,
/// calling every reachable package `$init` in `program.init_order` and
/// returning early if `mutator.header.has_exception != 0`.
pub(crate) fn build_program_init(
    reach: &ReachableSet,
    symbols: &CompiledSymbols,
    fb_ctx: &mut FunctionBuilderContext,
    frontend_config: TargetFrontendConfig,
) -> ir::Function {
    let mut func = ir::Function::with_name_signature(
        ir::UserFuncName::user(0, symbols.program_init_fn.as_u32()),
        program_init_sig(symbols.c_conv),
    );

    let init_targets: Vec<(ir::FuncRef, usize)> = reach
        .init_funcs
        .iter()
        .filter_map(|&fid| reach.compiled_func_id(fid))
        .map(|cfid| {
            let spec = &reach.funcs[cfid.0 as usize];
            let cl_id = symbols.internal_func_id(cfid);
            let fref = symbols.decls.import_func_in_func(cl_id, &mut func);
            (fref, spec.type_arity)
        })
        .collect();
    let unknown_ty_gv = init_targets.iter().any(|&(_, ta)| ta > 0).then(|| {
        let did = symbols.type_data[reach.type_index(&TypeKey::Unknown)];
        symbols.decls.import_data_in_func(did, &mut func)
    });

    {
        let mut builder = FunctionBuilder::new(&mut func, fb_ctx);
        let entry = builder.create_block();
        builder.append_block_params_for_function_params(entry);
        builder.switch_to_block(entry);
        builder.seal_block(entry);

        let mutator = builder.block_params(entry)[0];
        let saved_pinned = builder.ins().get_pinned_reg(types::I64);
        let prev_anchor = push_anchor_segment(&mut builder, mutator);
        builder.ins().set_pinned_reg(mutator);

        let unknown_ty = unknown_ty_gv.map(|gv| {
            let hdr = builder.ins().iconst(types::I64, i64::from(tag::TYPE));
            let ptr = builder.ins().symbol_value(types::I64, gv);
            (hdr, ptr)
        });
        let mem = MemFlagsData::trusted();
        let exc_off = i32::try_from(MUTATOR_HAS_EXCEPTION_OFFSET).unwrap();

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
            let has_exc = builder.ins().load(types::I64, mem, mutator, exc_off);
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
        pop_anchor_segment(&mut builder, mutator, prev_anchor);
        builder.ins().set_pinned_reg(saved_pinned);
        builder.ins().return_(&[]);
        builder.finalize(frontend_config);
    }

    func
}
