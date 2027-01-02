use baml_bcu::{
    TypeDefId, WellKnownType,
    mir::{CallHeapOp, InlineHeapOp, Operand as MOp, Place, RuntimeTy},
};
use baml_native_plan::{
    heap_ops::{HeapLowering, Lowering, Opnd},
    reach::{BINARY_OPS, NamedType, TypeKey, dest_list_elem_template, type_param_names},
    runtime_imports::{AbiType, RtImport, RtRet},
};
use bex2_heap_types::TruncatedTypeTag;
use wasm_encoder::Instruction as I;

use super::{
    func::{FnCx, R, Val, mem},
    rt::A,
    u32_of,
};
use crate::ir::{LocalId, Operand, ValueLocal};

impl FnCx<'_, '_> {
    fn optional_interface_ptr(&mut self, tid: Option<TypeDefId>) -> LocalId {
        if let Some(t) = tid
            && self.m.is_scion()
        {
            if let Ok(Operand::Local(l)) = self.interface_ptr_operand(t) {
                return l;
            }
            self.i32c(0);
            return self.pop_i32();
        }
        match tid.and_then(|t| self.m.statics.interface_idx.get(&t).copied()) {
            Some(idx) if self.m.statics.interfaces.is_some() => {
                let seg = self.m.statics.interfaces.expect("checked");
                self.push_table_ptr(seg, idx as usize);
            }
            _ => self.i32c(0),
        }
        self.pop_i32()
    }

    fn type_arg_ptr(&mut self, type_args: &[ValueLocal]) -> Operand {
        match type_args.first() {
            Some(&t) => Operand::Local(self.derived_ptr(t)),
            None => Operand::Local(self.type_ptr(&TypeKey::Unknown)),
        }
    }

    pub(crate) fn lower_inline_heap_op(
        &mut self,
        op: InlineHeapOp,
        arg_ops: &[MOp],
        args: &[ValueLocal],
        dest: Option<&Place>,
    ) -> R<ValueLocal> {
        let lowering = op.lowering();
        if let Lowering::Rt {
            rt: RtImport::ArrayPush,
            ..
        } = lowering
            && args.len() >= 2
        {
            let known_list = arg_ops
                .first()
                .is_some_and(|a| matches!(self.static_operand_ty(a), Some(RuntimeTy::List(_))));
            let needs_barrier = arg_ops.get(1).is_none_or(|v| {
                !matches!(
                    self.static_operand_ty(v),
                    Some(RuntimeTy::Int | RuntimeTy::Bool | RuntimeTy::Float | RuntimeTy::Null)
                )
            });
            return self.array_push_fast(args[0], args[1], false, known_list, needs_barrier);
        }
        self.lower_heap_op(lowering, &[], args, dest, false)
    }

    pub(crate) fn lower_call_heap_op(
        &mut self,
        op: CallHeapOp,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
        dest: Option<&Place>,
    ) -> R<ValueLocal> {
        self.lower_heap_op(op.lowering(), type_args, args, dest, true)
    }

    fn lower_heap_op(
        &mut self,
        lowering: Lowering,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
        dest: Option<&Place>,
        check_exc: bool,
    ) -> R<ValueLocal> {
        let (rt, opnds) = match lowering {
            Lowering::Rt {
                rt, args: opnds, ..
            } => (rt, opnds),
            Lowering::ArrayAtFast => {
                return Ok(self.array_at_fast(args[0], args[1].payload));
            }
            Lowering::ChannelTryRecv => {
                return self.lower_channel_try_recv(args[0], check_exc);
            }
            Lowering::ChannelSend => {
                return self.lower_channel_send(args[0], args[1], args[2], check_exc);
            }
            Lowering::ChannelRecv => {
                return self.lower_channel_recv(args[0], None, check_exc);
            }
            Lowering::ChannelRecvTimeout => {
                return self.lower_channel_recv(args[0], Some((args[1], args[2])), check_exc);
            }
            Lowering::MutexLock => {
                let sh = Operand::I32(i32::from(self.cur_shielded));
                return self
                    .rt_call(
                        RtImport::MutexLock,
                        &[A::W, A::V(args[0]), A::I32(sh)],
                        check_exc,
                    )
                    .map(|_| self.null_val());
            }
            Lowering::Unimplemented(name) => {
                return self.emit_unimplemented_builtin(name);
            }
        };

        if rt == RtImport::ArrayPush && args.len() >= 2 {
            return self.array_push_fast(args[0], args[1], check_exc, false, true);
        }

        let entry = rt.entry();
        let mut rt_args: Vec<A> = Vec::with_capacity(opnds.len());
        for (idx, &opnd) in opnds.iter().enumerate() {
            let expected_param = entry.params.get(idx).copied();
            let a = match opnd {
                Opnd::M => A::W,
                Opnd::V(i) => A::V(args[i]),
                Opnd::I(i) | Opnd::Payload(i) => match expected_param {
                    Some(AbiType::I32 | AbiType::I8 | AbiType::Usize | AbiType::Ptr) => {
                        self.get(args[i].payload);
                        self.i(I::I32WrapI64);
                        A::I32(Operand::Local(self.pop_i32()))
                    }
                    Some(AbiType::F64) => {
                        self.get(args[i].payload);
                        self.i(I::F64ReinterpretI64);
                        let f = self.new_f64();
                        self.set(f);
                        A::F64(Operand::Local(f))
                    }
                    _ => A::I64(Operand::Local(args[i].payload)),
                },
                Opnd::IOr0(i) => {
                    let v = args
                        .get(i)
                        .map_or(Operand::I64(0), |a| Operand::Local(a.payload));
                    match expected_param {
                        Some(AbiType::I32 | AbiType::I8 | AbiType::Usize | AbiType::Ptr) => {
                            if let Some(a) = args.get(i) {
                                self.get(a.payload);
                                self.i(I::I32WrapI64);
                                A::I32(Operand::Local(self.pop_i32()))
                            } else {
                                A::I32(Operand::I32(0))
                            }
                        }
                        _ => A::I64(v),
                    }
                }
                Opnd::VOr0(i) => match args.get(i) {
                    Some(&a) => A::V(a),
                    None => A::V(self.const_val(i64::from(TruncatedTypeTag::INT.raw()), 0)),
                },
                Opnd::K(k) => match expected_param {
                    Some(AbiType::I32 | AbiType::I8 | AbiType::Usize | AbiType::Ptr) => A::I32(
                        Operand::I32(i32::try_from(k).expect("heap-op constant fits in i32")),
                    ),
                    _ => A::I64(Operand::I64(k)),
                },
                Opnd::Shielded => A::I32(Operand::I32(i32::from(self.is_shielded()))),
                Opnd::TypeArg | Opnd::LateTypeArg => A::P(self.type_arg_ptr(type_args)),
                Opnd::Class(ty) => {
                    let p = self.optional_class_ptr(self.m.reach.lang.named(ty));
                    A::P(Operand::Local(p))
                }
                Opnd::Enum(ty) => {
                    let p = self.optional_enum_ptr(self.m.reach.lang.named(ty));
                    A::P(Operand::Local(p))
                }
                Opnd::OrderingEnum => {
                    let p = self.optional_enum_ptr(
                        self.m.reach.lang.well_known(WellKnownType::OrderingEnum),
                    );
                    A::P(Operand::Local(p))
                }
                Opnd::Iface(ty, _) => {
                    let p = self.optional_interface_ptr(self.m.reach.lang.named(ty));
                    A::P(Operand::Local(p))
                }
                Opnd::DefaultHasher => {
                    let p = self.optional_interface_ptr(self.m.reach.lang.named(NamedType::Hasher));
                    A::P(Operand::Local(p))
                }
                Opnd::BinaryOps => {
                    let off = self.scratch(u32_of(BINARY_OPS.len() * 8));
                    for (bi, &(nt, _)) in BINARY_OPS.iter().enumerate() {
                        let ptr = self.optional_interface_ptr(self.m.reach.lang.named(nt));
                        self.frame_addr(off + u32_of(bi * 8));
                        self.get(ptr);
                        self.i(I::I64ExtendI32U);
                        self.i(I::I64Store(mem(0, 3)));
                    }
                    A::P(Operand::FrameAddr(off))
                }
                Opnd::DestListElemTy => {
                    let names = type_param_names(self.spec.key.resolve(self.m.program));
                    let elem_ty = dest.and_then(|p| dest_list_elem_template(self.body, p, names));
                    let p = match elem_ty {
                        Some(ref t) => {
                            let v = self.eval_ty_template_val(t, "HeapOp::DestListElemTy")?;
                            self.derived_ptr(v)
                        }
                        None => self.type_ptr(&TypeKey::Unknown),
                    };
                    A::P(Operand::Local(p))
                }
            };
            rt_args.push(a);
        }

        match rt.ret() {
            RtRet::Resumable => self.resumable_op(rt, &rt_args),
            RtRet::Out => {
                if check_exc {
                    self.rt_out_check(rt, &rt_args)
                } else {
                    self.rt_out(rt, &rt_args)
                }
            }
            RtRet::Void => {
                self.rt_call(rt, &rt_args, check_exc)?;
                Ok(self.null_val())
            }
            RtRet::Int => {
                let r = self.rt_call(rt, &rt_args, check_exc)?[0];
                Ok(self.boxed(Val::Int(r)))
            }
            RtRet::Bool | RtRet::WordBool => {
                let r = self.rt_call(rt, &rt_args, check_exc)?[0];
                let b = if entry.results == [AbiType::I64] {
                    self.get(r);
                    self.i64c(0);
                    self.i(I::I64Ne);
                    self.pop_i32()
                } else {
                    self.get(r);
                    self.i32c(0);
                    self.i(I::I32Ne);
                    self.pop_i32()
                };
                Ok(self.boxed(Val::Bool(b)))
            }
            RtRet::Float => {
                let r = self.rt_call(rt, &rt_args, check_exc)?[0];
                Ok(self.boxed(Val::Float(r)))
            }
            RtRet::Pair => {
                let r = self.rt_call(rt, &rt_args, check_exc)?;
                Ok(ValueLocal {
                    header: r[0],
                    payload: r[1],
                })
            }
            RtRet::Prepared => {
                unreachable!("Prepared return convention is only for direct call prep helpers")
            }
        }
    }

    fn copy_val_to(&mut self, dst: ValueLocal, src: ValueLocal) {
        self.get(src.header);
        self.set(dst.header);
        self.get(src.payload);
        self.set(dst.payload);
    }

    fn emit_channel_throw_recv_err(
        &mut self,
        status: LocalId,
        err_ty: Option<NamedType>,
        duration: Option<ValueLocal>,
        check_exc: bool,
    ) -> R<()> {
        let closed_cls = self.optional_class_ptr(self.m.reach.lang.named(NamedType::ChannelClosed));
        let err_cls = match err_ty {
            Some(ty) => {
                let p = self.optional_class_ptr(self.m.reach.lang.named(ty));
                Operand::Local(p)
            }
            None => Operand::I32(0),
        };
        let dur_val = duration.unwrap_or_else(|| self.null_val());
        self.rt_call(
            RtImport::ChannelThrowRecvErr,
            &[
                A::W,
                A::I64(Operand::Local(status)),
                A::P(Operand::Local(closed_cls)),
                A::P(err_cls),
                A::V(dur_val),
            ],
            check_exc,
        )?;
        Ok(())
    }

    fn lower_channel_try_recv(&mut self, ch: ValueLocal, check_exc: bool) -> R<ValueLocal> {
        let out_off = self.scratch(16);
        self.zero_frame(out_off, 16);
        let status = self.rt_inline(
            RtImport::ChannelTryRecvFast,
            &[A::W, A::V(ch), A::P(Operand::FrameAddr(out_off))],
        )[0];
        let fast_val = self.load_frame_val(out_off);

        let ok_bb = self.block();
        let err_bb = self.block();
        let merge_bb = self.block();
        let merge_res = self.new_val();

        self.get(status);
        self.i(I::I64Eqz);
        self.br_stack(ok_bb, err_bb);

        self.switch_to(ok_bb);
        self.copy_val_to(merge_res, fast_val);
        self.goto(merge_bb);

        self.switch_to(err_bb);
        self.emit_channel_throw_recv_err(status, Some(NamedType::ChannelEmpty), None, check_exc)?;
        let null_res = self.null_val();
        self.copy_val_to(merge_res, null_res);
        self.goto(merge_bb);

        self.switch_to(merge_bb);
        Ok(merge_res)
    }

    fn lower_channel_send(
        &mut self,
        ch: ValueLocal,
        v: ValueLocal,
        timeout_ns: ValueLocal,
        check_exc: bool,
    ) -> R<ValueLocal> {
        let fast_status =
            self.rt_inline(RtImport::ChannelTrySendFast, &[A::W, A::V(ch), A::V(v)])[0];
        let fast_val = self.boxed(Val::Int(fast_status));

        let slow_bb = self.block();
        let park_bb = self.block();
        let fast_bb = self.block();
        let merge_bb = self.block();
        let merge_res = self.new_val();

        // status == 1 -> would block -> slow_bb
        self.get(fast_status);
        self.i64c(1);
        self.i(I::I64Eq);
        self.br_stack(slow_bb, fast_bb);

        self.switch_to(fast_bb);
        self.copy_val_to(merge_res, fast_val);
        self.goto(merge_bb);

        self.switch_to(slow_bb);
        let deadline = self.rt_inline(RtImport::ChannelDeadlineNs, &[A::V(timeout_ns)])[0];
        self.get(deadline);
        self.i(I::I64Eqz);
        self.br_stack(fast_bb, park_bb);

        self.switch_to(park_bb);
        self.get(ch.payload);
        self.i(I::I32WrapI64);
        let ch_pay = self.pop_i32();
        let flags = 1 | (i32::from(self.is_shielded()) << 1);
        let r = self.rt_call(
            RtImport::ChannelWait,
            &[
                A::V(v),
                A::P(Operand::Local(ch_pay)),
                A::P(Operand::I32(flags)),
                A::I64(Operand::Local(deadline)),
            ],
            check_exc,
        )?;
        self.copy_val_to(
            merge_res,
            ValueLocal {
                header: r[0],
                payload: r[1],
            },
        );
        self.goto(merge_bb);

        self.switch_to(merge_bb);
        Ok(merge_res)
    }

    fn lower_channel_recv(
        &mut self,
        ch: ValueLocal,
        timeout: Option<(ValueLocal, ValueLocal)>,
        check_exc: bool,
    ) -> R<ValueLocal> {
        let out_off = self.scratch(16);
        self.zero_frame(out_off, 16);
        let fast_status = self.rt_inline(
            RtImport::ChannelTryRecvFast,
            &[A::W, A::V(ch), A::P(Operand::FrameAddr(out_off))],
        )[0];
        let fast_val = self.load_frame_val(out_off);

        let ok_bb = self.block();
        let not_ok_bb = self.block();
        let slow_bb = self.block();
        let park_bb = self.block();
        let park_ok_bb = self.block();
        let err_bb = self.block();
        let merge_bb = self.block();
        let merge_res = self.new_val();
        let err_status = self.new_i64();

        self.get(fast_status);
        self.i(I::I64Eqz);
        self.br_stack(ok_bb, not_ok_bb);

        self.switch_to(ok_bb);
        self.copy_val_to(merge_res, fast_val);
        self.goto(merge_bb);

        self.switch_to(not_ok_bb);
        self.get(fast_status);
        self.set(err_status);
        self.get(fast_status);
        self.i64c(2);
        self.i(I::I64Eq);
        self.br_stack(err_bb, slow_bb);

        self.switch_to(slow_bb);
        let deadline_op = if let Some((timeout_ns, _)) = timeout {
            let dl = self.rt_inline(RtImport::ChannelDeadlineNs, &[A::V(timeout_ns)])[0];
            self.get(dl);
            self.i(I::I64Eqz);
            self.br_stack(err_bb, park_bb);
            Operand::Local(dl)
        } else {
            self.goto(park_bb);
            Operand::I64(-1)
        };

        self.switch_to(park_bb);
        let null_arg = self.null_val();
        self.get(ch.payload);
        self.i(I::I32WrapI64);
        let ch_pay = self.pop_i32();
        let flags = i32::from(self.is_shielded()) << 1;
        let r = self.rt_call(
            RtImport::ChannelWait,
            &[
                A::V(null_arg),
                A::P(Operand::Local(ch_pay)),
                A::P(Operand::I32(flags)),
                A::I64(deadline_op),
            ],
            check_exc,
        )?;
        let slow_res = ValueLocal {
            header: r[0],
            payload: r[1],
        };
        let wait_status = self.rt_inline(RtImport::ChannelLastStatus, &[A::W])[0];
        self.get(wait_status);
        self.set(err_status);
        self.get(wait_status);
        self.i(I::I64Eqz);
        self.br_stack(park_ok_bb, err_bb);

        self.switch_to(park_ok_bb);
        self.copy_val_to(merge_res, slow_res);
        self.goto(merge_bb);

        self.switch_to(err_bb);
        let (err_ty, dur) = match timeout {
            Some((_, d)) => (Some(NamedType::Timeout), Some(d)),
            None => (None, None),
        };
        self.emit_channel_throw_recv_err(err_status, err_ty, dur, check_exc)?;
        let null_res = self.null_val();
        self.copy_val_to(merge_res, null_res);
        self.goto(merge_bb);

        self.switch_to(merge_bb);
        Ok(merge_res)
    }

    pub(crate) fn emit_unimplemented_builtin(&mut self, symbol: &str) -> R<ValueLocal> {
        self.unimplemented_native_stdlib(symbol)
    }
}
