//! Heap operations (`Rvalue::Heap` and `Terminator::HeapCall`), as the
//! native backend lowers them: mostly runtime calls, `array_at` inline.

use baml_bcu::{
    TypeDefId,
    mir::{
        AllocHeapOp, CallHeapOp, FallibleHeapOp, InPlaceMutAllocHeapOp, InPlaceMutHeapOp,
        InlineHeapOp, Place, PureHeapOp, SuspendHeapOp, TyTemplate,
    },
};
use baml_native_plan::{
    reach::{TypeKey, dest_list_elem_template},
    runtime_imports::RtImport,
};
use wasm_encoder::Instruction as I;

use super::{
    func::{FnCx, R, Val, mem},
    rt::A,
};
use crate::ir::{LocalId, Operand, ValueLocal};

impl FnCx<'_, '_> {
    fn heap_arg(&self, op: &str, args: &[ValueLocal], i: usize) -> R<ValueLocal> {
        args.get(i).copied().ok_or_else(|| {
            self.unsupported(
                &format!("HeapOp({op})"),
                format!(
                    "expected at least {} argument(s), got {}",
                    i + 1,
                    args.len()
                ),
            )
        })
    }

    /// The payload of argument `i` as an `i64` operand.
    fn heap_pay(&self, op: &str, args: &[ValueLocal], i: usize) -> R<Operand> {
        Ok(Operand::Local(self.heap_arg(op, args, i)?.payload))
    }

    fn int_box(&mut self, l: LocalId) -> ValueLocal {
        self.boxed(Val::Int(l))
    }

    fn bool_box(&mut self, l: LocalId) -> ValueLocal {
        self.get(l);
        self.i32c(0);
        self.i(I::I32Ne);
        let b = self.pop_i32();
        self.boxed(Val::Bool(b))
    }

    fn optional_interface_ptr(&mut self, tid: Option<TypeDefId>) -> LocalId {
        match tid.and_then(|t| self.m.statics.interface_idx.get(&t).copied()) {
            Some(idx) if self.m.statics.interfaces != 0 => {
                let t = self.m.statics.interfaces;
                self.push_table_ptr(t, idx as usize);
            }
            _ => self.i32c(0),
        }
        self.pop_i32()
    }

    /// The type pointer of the first type argument, else `unknown`.
    fn type_arg_ptr(&mut self, type_args: &[ValueLocal]) -> Operand {
        match type_args.first() {
            Some(&t) => Operand::Local(self.derived_ptr(t)),
            None => Operand::Local(self.type_ptr(&TypeKey::Unknown)),
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn lower_inline_heap_op(
        &mut self,
        op: InlineHeapOp,
        args: &[ValueLocal],
        dest: Option<&Place>,
    ) -> R<ValueLocal> {
        match op {
            InlineHeapOp::Pure(sub) => {
                let n = sub.name();
                let a0 = self.heap_arg(n, args, 0)?;
                let scalar = |s: &mut Self, imp: RtImport| s.rt_inline(imp, &[A::V(a0)])[0];
                Ok(match sub {
                    PureHeapOp::StringLen => {
                        let l = scalar(self, RtImport::StringLen);
                        self.int_box(l)
                    }
                    PureHeapOp::StringByteLen => {
                        let l = scalar(self, RtImport::StringByteLen);
                        self.int_box(l)
                    }
                    PureHeapOp::FutureState => {
                        let e = self
                            .optional_enum_ptr(self.m.reach.concurrency_types.future_state_enum);
                        self.rt_out(
                            RtImport::FutureState,
                            &[A::W, A::P(Operand::Local(e)), A::V(a0)],
                        )?
                    }
                    PureHeapOp::FutureId => {
                        let l = scalar(self, RtImport::FutureId);
                        self.int_box(l)
                    }
                    PureHeapOp::CancelTokenIsCancelled => {
                        let b = scalar(self, RtImport::CancelTokenIsCancelled);
                        self.bool_box(b)
                    }
                    PureHeapOp::SemaphoreCapacity => {
                        let l = scalar(self, RtImport::SemaphoreCapacity);
                        self.int_box(l)
                    }
                    PureHeapOp::SemaphoreActiveCount => {
                        let l = scalar(self, RtImport::SemaphoreActiveCount);
                        self.int_box(l)
                    }
                    PureHeapOp::SemaphoreQueuedCount => {
                        let l = scalar(self, RtImport::SemaphoreQueuedCount);
                        self.int_box(l)
                    }
                    PureHeapOp::SyncAdmitted => {
                        let b = scalar(self, RtImport::SemaphoreAdmitted);
                        self.bool_box(b)
                    }
                    PureHeapOp::ArrayIsPrimitive => {
                        let l = scalar(self, RtImport::ArrayIsPrimitive);
                        self.get(l);
                        self.i64c(0);
                        self.i(I::I64Ne);
                        let b = self.pop_i32();
                        self.boxed(Val::Bool(b))
                    }
                    PureHeapOp::ArrayAt => {
                        let idx = self.heap_arg(n, args, 1)?.payload;
                        self.array_at_fast(a0, idx)
                    }
                })
            }
            InlineHeapOp::Alloc(sub) => {
                let n = sub.name();
                match sub {
                    AllocHeapOp::CancelTokenNew => {
                        let c = self
                            .optional_class_ptr(self.m.reach.concurrency_types.cancel_token_class);
                        return self
                            .rt_out(RtImport::CancelTokenNew, &[A::W, A::P(Operand::Local(c))]);
                    }
                    AllocHeapOp::ArrayFilled => {
                        let len = self.heap_pay(n, args, 0)?;
                        let v = self.heap_arg(n, args, 1)?;
                        let names = self
                            .spec
                            .mir_func(self.m.program)
                            .signature
                            .as_ref()
                            .map_or(&[][..], |s| s.type_param_names.as_slice());
                        let fallback = if self.type_args.is_empty() {
                            TyTemplate::Unknown
                        } else {
                            TyTemplate::TypeArgRef(0)
                        };
                        let tmpl = dest
                            .and_then(|p| dest_list_elem_template(self.body, p, names))
                            .unwrap_or(fallback);
                        let et = self.eval_ty_template_val(&tmpl, "AllocHeapOp::ArrayFilled")?;
                        let ep = self.derived_ptr(et);
                        return self.rt_out(
                            RtImport::ArrayFilled,
                            &[A::W, A::I64(len), A::V(v), A::P(Operand::Local(ep))],
                        );
                    }
                    _ => {}
                }
                let a0 = self.heap_arg(n, args, 0)?;
                match sub {
                    AllocHeapOp::StringChars => {
                        self.rt_out(RtImport::StringChars, &[A::W, A::V(a0)])
                    }
                    AllocHeapOp::StringToUtf8 => {
                        self.rt_out(RtImport::StringToUtf8, &[A::W, A::V(a0)])
                    }
                    AllocHeapOp::ArrayReverse => {
                        self.rt_out(RtImport::ArrayReverse, &[A::W, A::V(a0)])
                    }
                    AllocHeapOp::BytesToString => {
                        self.rt_out(RtImport::BytesToStringLossy, &[A::W, A::V(a0)])
                    }
                    AllocHeapOp::SyncHeld => self.rt_out(RtImport::SyncHeld, &[A::W, A::V(a0)]),
                    AllocHeapOp::MapEntries => self.rt_out(RtImport::MapEntries, &[A::W, A::V(a0)]),
                    // Rehashing the copied maps can panic.
                    AllocHeapOp::DeepCopy => {
                        self.rt_out_check(RtImport::DeepCopy, &[A::W, A::V(a0)])
                    }
                    AllocHeapOp::StringSlice
                    | AllocHeapOp::ArraySlice
                    | AllocHeapOp::BytesSlice => {
                        let s = self.heap_pay(n, args, 1)?;
                        let e = self.heap_pay(n, args, 2)?;
                        let imp = match sub {
                            AllocHeapOp::StringSlice => RtImport::StringSlice,
                            AllocHeapOp::ArraySlice => RtImport::ArraySlice,
                            _ => RtImport::BytesSlice,
                        };
                        self.rt_out(imp, &[A::W, A::V(a0), A::I64(s), A::I64(e)])
                    }
                    AllocHeapOp::ArrayConcat | AllocHeapOp::BytesConcat => {
                        let b = self.heap_arg(n, args, 1)?;
                        let imp = if sub == AllocHeapOp::ArrayConcat {
                            RtImport::ArrayConcat
                        } else {
                            RtImport::BytesConcat
                        };
                        self.rt_out(imp, &[A::W, A::V(a0), A::V(b)])
                    }
                    AllocHeapOp::CancelTokenAny => {
                        let c = self
                            .optional_class_ptr(self.m.reach.concurrency_types.cancel_token_class);
                        self.rt_out(
                            RtImport::CancelTokenAny,
                            &[A::W, A::P(Operand::Local(c)), A::V(a0)],
                        )
                    }
                    AllocHeapOp::MapEntryAt => {
                        let i = self.heap_pay(n, args, 1)?;
                        self.rt_out(RtImport::MapEntryAt, &[A::W, A::V(a0), A::I64(i)])
                    }
                    AllocHeapOp::CancelTokenNew | AllocHeapOp::ArrayFilled => {
                        unreachable!("handled above")
                    }
                }
            }
            InlineHeapOp::InPlaceMut(sub) => {
                let n = sub.name();
                let a0 = self.heap_arg(n, args, 0)?;
                let void = |s: &mut Self, imp: RtImport, extra: &[A]| {
                    let mut all = vec![A::W, A::V(a0)];
                    all.extend_from_slice(extra);
                    let _ = s.rt_nocheck(imp, &all);
                    s.null_val()
                };
                Ok(match sub {
                    InPlaceMutHeapOp::ArrayPop => {
                        self.rt_out(RtImport::ArrayPop, &[A::W, A::V(a0)])?
                    }
                    InPlaceMutHeapOp::ArrayClear => void(self, RtImport::ArrayClear, &[]),
                    InPlaceMutHeapOp::ArrayRemoveAt => {
                        let i = self.heap_pay(n, args, 1)?;
                        self.rt_out(RtImport::ArrayRemoveAt, &[A::W, A::V(a0), A::I64(i)])?
                    }
                    InPlaceMutHeapOp::MapClear => void(self, RtImport::MapClear, &[]),
                    InPlaceMutHeapOp::BytesSort => void(self, RtImport::BytesSort, &[]),
                    InPlaceMutHeapOp::FutureCancel => {
                        let r = self.rt_inline(RtImport::FutureCancel, &[A::W, A::V(a0)])[0];
                        self.bool_box(r)
                    }
                    InPlaceMutHeapOp::CancelTokenCancel => {
                        let r = self.rt_inline(RtImport::CancelTokenCancel, &[A::W, A::V(a0)])[0];
                        self.int_box(r)
                    }
                    InPlaceMutHeapOp::PermitRelease => void(self, RtImport::PermitRelease, &[]),
                    InPlaceMutHeapOp::SyncExit => void(self, RtImport::SyncExit, &[]),
                    InPlaceMutHeapOp::PreserveErrorContext => {
                        let d = self.heap_arg(n, args, 1)?;
                        void(self, RtImport::PreserveErrorContext, &[A::V(d)])
                    }
                    InPlaceMutHeapOp::CleanupBegin => {
                        let r = self.rt_inline(RtImport::CleanupBegin, &[A::V(a0)])[0];
                        self.get(r);
                        self.i64c(0);
                        self.i(I::I64Ne);
                        let b = self.pop_i32();
                        self.boxed(Val::Bool(b))
                    }
                })
            }
            InlineHeapOp::InPlaceMutAlloc(sub) => {
                let n = sub.name();
                let a0 = self.heap_arg(n, args, 0)?;
                match sub {
                    InPlaceMutAllocHeapOp::ArrayPush => {
                        let v = self.heap_arg(n, args, 1)?;
                        let r = self.rt_nocheck(RtImport::ArrayPush, &[A::W, A::V(a0), A::V(v)])[0];
                        Ok(self.int_box(r))
                    }
                    InPlaceMutAllocHeapOp::SyncEnter => {
                        self.rt_out(RtImport::SyncEnter, &[A::W, A::V(a0)])
                    }
                    InPlaceMutAllocHeapOp::SemaphoreAdmit => {
                        let c =
                            self.optional_class_ptr(self.m.reach.concurrency_types.permit_class);
                        self.rt_out(
                            RtImport::SemaphoreAdmit,
                            &[A::W, A::P(Operand::Local(c)), A::V(a0)],
                        )
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn lower_call_heap_op(
        &mut self,
        op: CallHeapOp,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
        shielded: bool,
    ) -> R<ValueLocal> {
        let sh = A::P(Operand::I32(i32::from(shielded)));
        match op {
            CallHeapOp::Suspend(sub) => {
                let n = sub.name();
                let pair = |s: &mut Self, imp: RtImport, v: ValueLocal| -> R<ValueLocal> {
                    let r = s.rt_check(imp, &[A::V(v), sh])?;
                    let out = s.new_val();
                    s.get(r[0]);
                    s.set(out.header);
                    s.get(r[1]);
                    s.set(out.payload);
                    Ok(out)
                };
                match sub {
                    SuspendHeapOp::TaskReport => {
                        self.rt_check(RtImport::TaskReport, &[A::W])?;
                        Ok(self.null_val())
                    }
                    SuspendHeapOp::TaskStack => {
                        self.rt_check(RtImport::TaskStack, &[A::W])?;
                        Ok(self.null_val())
                    }
                    SuspendHeapOp::AwaitAny => {
                        let a = self.heap_arg(n, args, 0)?;
                        pair(self, RtImport::AwaitAny, a)
                    }
                    SuspendHeapOp::SyncWait => {
                        let a = self.heap_arg(n, args, 0)?;
                        pair(self, RtImport::SyncAtomicWait, a)
                    }
                    SuspendHeapOp::SyncWaitPermit => {
                        let a = self.heap_arg(n, args, 0)?;
                        pair(self, RtImport::SemaphoreWaitPermit, a)
                    }
                    SuspendHeapOp::SysSleep => {
                        let a = self.heap_arg(n, args, 0)?;
                        pair(self, RtImport::Sleep, a)
                    }
                    SuspendHeapOp::SysCollectGarbage => {
                        self.rt_check(RtImport::CollectGarbage, &[sh])?;
                        Ok(self.null_val())
                    }
                    SuspendHeapOp::CallHostValue => self.unimplemented_native_stdlib(n),
                }
            }
            CallHeapOp::Fallible(sub) => self.lower_fallible_heap_op(sub, type_args, args),
        }
    }

    #[allow(clippy::too_many_lines)]
    fn lower_fallible_heap_op(
        &mut self,
        sub: FallibleHeapOp,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
    ) -> R<ValueLocal> {
        let n = sub.name();
        let opt_pay = |args: &[ValueLocal], i: usize| -> Operand {
            args.get(i)
                .map_or(Operand::I64(0), |v| Operand::Local(v.payload))
        };
        match sub {
            FallibleHeapOp::BytesZeroes => {
                let s = self.heap_pay(n, args, 0)?;
                return self.rt_out_check(RtImport::BytesZeroes, &[A::W, A::I64(s)]);
            }
            FallibleHeapOp::SemaphoreNew => {
                let cap = self.heap_pay(n, args, 0)?;
                let c = self.optional_class_ptr(self.m.reach.concurrency_types.semaphore_class);
                return self.rt_out_check(
                    RtImport::SemaphoreNew,
                    &[A::W, A::P(Operand::Local(c)), A::I64(cap)],
                );
            }
            FallibleHeapOp::DispatchBinaryOp => {
                let tag = self.heap_pay(n, args, 0)?;
                let l = self.heap_arg(n, args, 1)?;
                let r = self.heap_arg(n, args, 2)?;
                // An array of ten `i32` interface pointers (wasm32 pointer width).
                let tbl = self.scratch(40);
                for (i, tid) in self
                    .m
                    .reach
                    .ops_types
                    .binary_op_ifaces
                    .into_iter()
                    .enumerate()
                {
                    let p = self.optional_interface_ptr(tid);
                    self.frame_addr(tbl);
                    self.get(p);
                    self.i(I::I32Store(mem(u32::try_from(i * 4).unwrap_or(0), 2)));
                }
                return self.resumable_op(
                    RtImport::DispatchBinaryOp,
                    &[
                        A::W,
                        A::P(Operand::FrameAddr(tbl)),
                        A::I64(tag),
                        A::V(l),
                        A::V(r),
                    ],
                );
            }
            _ => {}
        }
        let a0 = self.heap_arg(n, args, 0)?;
        match sub {
            FallibleHeapOp::StringFromUtf8 => {
                self.rt_out_check(RtImport::StringFromUtf8, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::StackTraceToString => {
                self.rt_out_check(RtImport::StackTraceToString, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::ArrayPrimitiveSort => {
                self.rt_out_check(RtImport::ArrayPrimitiveSort, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::ToStringDefault => {
                self.resumable_op(RtImport::ValueToStringDefault, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::ErrorContextToString => {
                self.resumable_op(RtImport::ErrorContextToString, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::ToStringPrimitive => {
                self.resumable_op(RtImport::ValueToString, &[A::W, A::V(a0)])
            }
            FallibleHeapOp::ArrayJoin
            | FallibleHeapOp::MapHas
            | FallibleHeapOp::MapGet
            | FallibleHeapOp::MapIndex
            | FallibleHeapOp::MapDelete
            | FallibleHeapOp::EqualsStructuralDefault
            | FallibleHeapOp::EqualsEquals => {
                let a1 = self.heap_arg(n, args, 1)?;
                let imp = match sub {
                    FallibleHeapOp::ArrayJoin => RtImport::ArrayJoin,
                    FallibleHeapOp::MapHas => RtImport::MapHas,
                    FallibleHeapOp::MapGet => RtImport::MapGetOrNull,
                    FallibleHeapOp::MapIndex => RtImport::MapGet,
                    FallibleHeapOp::MapDelete => RtImport::MapRemove,
                    _ => RtImport::ValueEq,
                };
                self.resumable_op(imp, &[A::W, A::V(a0), A::V(a1)])
            }
            FallibleHeapOp::MapSet | FallibleHeapOp::MapGetOrInsert => {
                let a1 = self.heap_arg(n, args, 1)?;
                let a2 = self.heap_arg(n, args, 2)?;
                let imp = if sub == FallibleHeapOp::MapSet {
                    RtImport::MapSet
                } else {
                    RtImport::MapGetOrInsert
                };
                self.resumable_op(imp, &[A::W, A::V(a0), A::V(a1), A::V(a2)])
            }
            FallibleHeapOp::JsonDecode => {
                let ty = self.type_arg_ptr(type_args);
                self.resumable_op(
                    RtImport::JsonParse,
                    &[A::W, A::V(a0), A::I64(opt_pay(args, 1)), A::P(ty)],
                )
            }
            FallibleHeapOp::JsonStringify => {
                let indent = match args.get(2) {
                    Some(&v) => v,
                    None => {
                        self.const_val(i64::from(bex2_heap_types::TruncatedTypeTag::INT.raw()), 0)
                    }
                };
                self.resumable_op(
                    RtImport::JsonStringify,
                    &[
                        A::W,
                        A::V(a0),
                        A::I64(opt_pay(args, 1)),
                        A::V(indent),
                        A::I64(opt_pay(args, 3)),
                    ],
                )
            }
            FallibleHeapOp::JsonFrom => self.resumable_op(
                RtImport::JsonFrom,
                &[
                    A::W,
                    A::V(a0),
                    A::I64(opt_pay(args, 1)),
                    A::I64(opt_pay(args, 2)),
                    A::I64(Operand::I64(0)),
                ],
            ),
            FallibleHeapOp::ToJsonDefault => self.resumable_op(
                RtImport::JsonFrom,
                &[
                    A::W,
                    A::V(a0),
                    A::I64(Operand::I64(0)),
                    A::I64(Operand::I64(0)),
                    A::I64(Operand::I64(1)),
                ],
            ),
            FallibleHeapOp::JsonTo | FallibleHeapOp::FromJsonStructuralDefault => {
                let ty = self.type_arg_ptr(type_args);
                let (aliased, skip_top) = if sub == FallibleHeapOp::JsonTo {
                    (opt_pay(args, 1), 0)
                } else {
                    (Operand::I64(0), 1)
                };
                self.resumable_op(
                    RtImport::JsonTo,
                    &[
                        A::W,
                        A::V(a0),
                        A::I64(aliased),
                        A::P(ty),
                        A::I64(Operand::I64(skip_top)),
                    ],
                )
            }
            FallibleHeapOp::ArrayInsert => {
                let item = self.heap_arg(n, args, 1)?;
                let idx = self.heap_pay(n, args, 2)?;
                let r = self.rt_check(
                    RtImport::ArrayInsert,
                    &[A::W, A::V(a0), A::V(item), A::I64(idx)],
                )?[0];
                Ok(self.int_box(r))
            }
            FallibleHeapOp::ArraySplice => {
                let start = self.heap_pay(n, args, 1)?;
                let count = self.heap_pay(n, args, 2)?;
                let repl = self.heap_arg(n, args, 3)?;
                self.rt_check(
                    RtImport::ArraySplice,
                    &[A::W, A::V(a0), A::I64(start), A::I64(count), A::V(repl)],
                )?;
                Ok(self.null_val())
            }
            FallibleHeapOp::CompareStructuralDefault => {
                let r = self.heap_arg(n, args, 1)?;
                let e = self.optional_enum_ptr(self.m.reach.ops_types.ordering_enum);
                let c = self.optional_interface_ptr(self.m.reach.ops_types.compare_iface);
                self.resumable_op(
                    RtImport::CompareStructuralDefault,
                    &[
                        A::W,
                        A::P(Operand::Local(e)),
                        A::P(Operand::Local(c)),
                        A::V(a0),
                        A::V(r),
                    ],
                )
            }
            FallibleHeapOp::HashStructuralDefault => {
                let s = self.heap_arg(n, args, 1)?;
                let h = self.optional_interface_ptr(self.m.reach.ops_types.hasher_iface);
                let e = self.optional_interface_ptr(self.m.reach.ops_types.equals_iface);
                self.resumable_op(
                    RtImport::HashStructuralDefault,
                    &[
                        A::W,
                        A::P(Operand::Local(h)),
                        A::P(Operand::Local(e)),
                        A::V(a0),
                        A::V(s),
                    ],
                )
            }
            FallibleHeapOp::BytesZeroes
            | FallibleHeapOp::SemaphoreNew
            | FallibleHeapOp::DispatchBinaryOp => {
                unreachable!("handled above")
            }
        }
    }
}
