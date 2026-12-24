//! Runtime import signatures and call helpers.
//!
//! Fixes v1's boxed-result GC bug: [`FnCx::emit_call`] takes explicit
//! [`ResultSpec`] (`Void`, `Value`, `RawRef`, `Scalar(ValType)`) so every boxed
//! `Value` return allocates a `ValueHeader`/`ValuePayload` pair and every heap
//! pointer return allocates a `RawRef` local — never `LocalClass::Scalar`!

use baml_native_plan::runtime_imports::{AbiType, RtImport};
use bex2_abi::{
    ARRAY_PTR_OFFSET, ARRAY_STORAGE_DATA_OFFSET, HOOK_STEP_ARGC_OFFSET, HOOK_STEP_ARGS_OFFSET,
    HOOK_STEP_DONE, HOOK_STEP_FN_PTR_OFFSET, HOOK_STEP_OUT_SIZE, HOOK_STEP_ROOTS_OFFSET,
    HOOK_STEP_STATE_OR_RESULT_OFFSET, HOOK_STEP_TAIL_CALL, HOOK_STEP_TYPE_ARG_COUNT_OFFSET,
    HOOK_STEP_TYPE_ARGS_ARR_OFFSET,
};
use wasm_encoder::{Instruction as I, ValType};

use super::{
    ImportedFunction, ModCx,
    func::{FnCx, R, mem},
    u32_of,
};
use crate::ir::{
    Callee, Effects, FuncId, Inst, LocalClass, LocalId, Operand, ResumeDelivery, SafepointCall,
    Terminator, ValueLocal,
};

/// A runtime call argument.
#[derive(Clone, Debug)]
pub(crate) enum A {
    /// The worker pointer.
    W,
    /// A value, passed as header and payload.
    V(ValueLocal),
    /// An `i64`.
    I64(Operand),
    /// An `i32` (including `u8` codes and bools).
    I32(Operand),
    /// An `f64`.
    F64(Operand),
    /// A pointer or `usize` (`i32`).
    P(Operand),
}

/// Explicit GC-class specification for a call's return value(s).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResultSpec {
    Void,
    /// A 16-byte boxed `Value` returned as `(i64 header, i64 payload)`.
    Value,
    /// A raw heap object pointer (`i32`) that must be traced by GC (`LocalClass::RawRef`).
    #[allow(dead_code)]
    RawRef,
    /// A non-reference scalar (`i32`, `i64`, `f32`, `f64`).
    Scalar(ValType),
}

impl ResultSpec {
    pub(crate) fn alloc_locals(self, f: &mut crate::ir::Function) -> Vec<LocalId> {
        match self {
            Self::Void => vec![],
            Self::Value => {
                let v = f.new_value_local();
                vec![v.header, v.payload]
            }
            Self::RawRef => vec![f.new_local(ValType::I32, LocalClass::RawRef)],
            Self::Scalar(t) => vec![f.new_local(t, LocalClass::Scalar)],
        }
    }

    pub(crate) fn resume_delivery(self, results: &[LocalId]) -> ResumeDelivery {
        match (self, results) {
            (Self::Void, []) => ResumeDelivery::None,
            (Self::Value, [h, p]) => ResumeDelivery::Value {
                header: *h,
                payload: *p,
            },
            (Self::RawRef | Self::Scalar(ValType::I32), [l]) => ResumeDelivery::I32(*l),
            (Self::Scalar(ValType::I64), [l]) => ResumeDelivery::I64(*l),
            (Self::Scalar(ValType::F64), [l]) => ResumeDelivery::F64(*l),
            _ => unreachable!("mismatched ResultSpec {self:?} and results {results:?}"),
        }
    }
}

fn wasm_types(t: AbiType, out: &mut Vec<ValType>) {
    match t {
        AbiType::Ptr | AbiType::Usize | AbiType::I32 | AbiType::I8 => out.push(ValType::I32),
        AbiType::I64 => out.push(ValType::I64),
        AbiType::F64 => out.push(ValType::F64),
        AbiType::Value => {
            out.push(ValType::I64);
            out.push(ValType::I64);
        }
    }
}

/// The wasm32 signature of a runtime import.
pub fn import_signature(imp: RtImport) -> (Vec<ValType>, Vec<ValType>) {
    let e = imp.entry();
    let mut params = Vec::new();
    let mut results = Vec::new();
    if e.results == [AbiType::Value] {
        params.push(ValType::I32);
    } else {
        for &r in e.results {
            wasm_types(r, &mut results);
        }
    }
    for &p in e.params {
        wasm_types(p, &mut params);
    }
    (params, results)
}

impl ModCx<'_> {
    /// The function id of a runtime import, declaring it on first use.
    pub(crate) fn rt_import(&mut self, imp: RtImport) -> FuncId {
        if let Some(&f) = self.rt_imports.get(&imp) {
            return f;
        }
        let (params, results) = import_signature(imp);
        let f = self.import_named(imp.symbol(), &params, &results);
        self.rt_imports.insert(imp, f);
        f
    }

    /// Imports `env.<name>` with the given signature, once.
    pub(crate) fn import_named(
        &mut self,
        name: &str,
        params: &[ValType],
        results: &[ValType],
    ) -> FuncId {
        let f = self.mb.import_function("env", name, params, results);
        if self.named_imports.insert(name.to_string(), f).is_none() {
            self.imports.push(ImportedFunction {
                name: name.to_string(),
                params: params.to_vec(),
                results: results.to_vec(),
            });
        }
        f
    }
}

impl FnCx<'_, '_> {
    pub(crate) fn rt_import(&mut self, imp: RtImport) -> FuncId {
        self.m.rt_import(imp)
    }

    pub(crate) fn push_operand(&mut self, o: Operand) {
        match o {
            Operand::Local(l) => self.get(l),
            Operand::I32(v) => self.i32c(v),
            Operand::I64(v) => self.i64c(v),
            Operand::F64(v) => self.i(I::F64Const(v.into())),
            Operand::FrameAddr(off) => self.frame_addr(off),
            Operand::Worker => self.worker(),
            Operand::DataAddr { segment, offset } => self.inst(Inst::DataAddr { segment, offset }),
            Operand::ArenaRoAddr { id, addend } => self.inst(Inst::ArenaRoAddr { id, addend }),
            Operand::ArenaDataAddr { id, addend } => self.inst(Inst::ArenaDataAddr { id, addend }),
            Operand::FuncTableIndex(fid) => self.inst(Inst::FuncTableIndex(fid)),
            Operand::IncomingFp => unreachable!("IncomingFp is only a tail-call argument"),
        }
    }

    fn arg_operands(args: &[A], out: &mut Vec<Operand>) {
        for a in args {
            match a {
                A::W => out.push(Operand::Worker),
                A::V(v) => {
                    out.push(Operand::Local(v.header));
                    out.push(Operand::Local(v.payload));
                }
                A::I64(o) | A::I32(o) | A::F64(o) | A::P(o) => out.push(*o),
            }
        }
    }

    /// Emits a call to `callee` with `ops` and explicit GC-typed `result_spec`.
    pub(crate) fn emit_call(
        &mut self,
        callee: Callee,
        ops: Vec<Operand>,
        result_spec: ResultSpec,
        effects: Effects,
        resume_frame: Option<u32>,
    ) -> R<Vec<LocalId>> {
        let results = result_spec.alloc_locals(&mut self.f);
        if effects == Effects::default() {
            for o in ops {
                self.push_operand(o);
            }
            match callee {
                Callee::Direct(f) => self.inst(Inst::Call(f)),
                Callee::Indirect { ty, index } => {
                    self.push_operand(*index);
                    self.inst(Inst::CallIndirect(ty));
                }
            }
            for &r in results.iter().rev() {
                self.set(r);
            }
            return Ok(results);
        }
        if effects.may_suspend && !self.suspends {
            return Err(self.unsupported(
                "MaySuspendAnalysis",
                "internal: suspendable site in a function the analysis marked non-suspending",
            ));
        }
        let resume = if !effects.may_suspend {
            ResumeDelivery::None
        } else if let Some(off) = resume_frame {
            ResumeDelivery::ToFrame(off)
        } else {
            result_spec.resume_delivery(&results)
        };
        let next = self.block();
        let on_exception = effects.may_throw.then(|| self.exc_block(self.unwind));
        if self.cur_debug_chain != u32::MAX {
            self.f.set_block_debug_chain(self.cur, self.cur_debug_chain);
        }
        self.term(Terminator::Safepoint(Box::new(SafepointCall {
            callee,
            args: ops,
            results: results.clone(),
            effects,
            resume,
            next,
            on_exception,
        })));
        self.switch_to(next);
        Ok(results)
    }

    fn rt_effects(imp: RtImport, check: bool) -> Effects {
        let e = imp.effects();
        Effects {
            may_collect: e.may_collect() || e.calls_baml(),
            may_throw: check && e.may_throw(),
            may_suspend: e.may_suspend(),
        }
    }

    /// Calls a runtime import. Value results go through frame scratch (`sret`).
    pub(crate) fn rt_call(&mut self, imp: RtImport, args: &[A], check: bool) -> R<Vec<LocalId>> {
        let f = self.rt_import(imp);
        let (_, results) = import_signature(imp);
        let sret = imp.entry().results == [AbiType::Value];
        let mut ops = Vec::new();
        let off = if sret {
            let off = self.scratch(16);
            self.zero_frame(off, 16);
            ops.push(Operand::FrameAddr(off));
            Some(off)
        } else {
            None
        };
        Self::arg_operands(args, &mut ops);
        let effects = Self::rt_effects(imp, check);
        let result_spec = match results.as_slice() {
            [] => ResultSpec::Void,
            [t] => ResultSpec::Scalar(*t),
            [ValType::I64, ValType::I64] => ResultSpec::Value,
            _ => unreachable!("unexpected runtime import results: {results:?}"),
        };
        let r = self.emit_call(Callee::Direct(f), ops, result_spec, effects, off)?;
        if let Some(off) = off {
            let v = self.load_frame_val(off);
            return Ok(vec![v.header, v.payload]);
        }
        Ok(r)
    }

    /// A call to an import with no effects.
    pub(crate) fn rt_inline(&mut self, imp: RtImport, args: &[A]) -> Vec<LocalId> {
        debug_assert_eq!(
            imp.effects(),
            baml_native_plan::runtime_imports::Effects::NONE
        );
        self.rt_call(imp, args, false)
            .expect("effect-free runtime calls cannot fail to lower")
    }

    /// A runtime call without an exception check.
    pub(crate) fn rt_nocheck(&mut self, imp: RtImport, args: &[A]) -> Vec<LocalId> {
        self.rt_call(imp, args, false)
            .expect("non-suspending runtime calls cannot fail to lower")
    }

    /// A runtime call with the exception check its table entry requires.
    pub(crate) fn rt_check(&mut self, imp: RtImport, args: &[A]) -> R<Vec<LocalId>> {
        self.rt_call(imp, args, true)
    }

    /// Calls an import that writes a `Value` through a trailing out pointer (no check).
    pub(crate) fn rt_out(&mut self, imp: RtImport, args: &[A]) -> R<ValueLocal> {
        self.rt_out_impl(imp, args, false)
    }

    /// Like [`Self::rt_out`], with the exception check.
    pub(crate) fn rt_out_check(&mut self, imp: RtImport, args: &[A]) -> R<ValueLocal> {
        self.rt_out_impl(imp, args, true)
    }

    fn rt_out_impl(&mut self, imp: RtImport, args: &[A], check: bool) -> R<ValueLocal> {
        let off = self.scratch(16);
        self.zero_frame(off, 16);
        let mut all = args.to_vec();
        all.push(A::P(Operand::FrameAddr(off)));
        self.rt_call(imp, &all, check)?;
        Ok(self.load_frame_val(off))
    }

    /// Spills values to frame scratch and returns the slice operand (0 when empty).
    pub(crate) fn val_slice(&mut self, vals: &[ValueLocal]) -> Operand {
        if vals.is_empty() {
            return Operand::I32(0);
        }
        let off = self.scratch(u32_of(vals.len() * 16));
        for (i, v) in vals.iter().enumerate() {
            self.store_frame_val(off + u32_of(i * 16), *v);
        }
        Operand::FrameAddr(off)
    }

    /// Runs a resumable runtime operation (`*_start` plus the hook-call loop).
    pub(crate) fn resumable_op(&mut self, start: RtImport, args: &[A]) -> R<ValueLocal> {
        let step = self.scratch(u32_of(HOOK_STEP_OUT_SIZE));
        let hook_out = self.scratch(16);
        let mut all = args.to_vec();
        all.push(A::P(Operand::FrameAddr(step)));
        let s0 = self.rt_call(start, &all, false)?[0];
        let status = self.new_i32();
        self.get(s0);
        self.set(status);
        let result = self.new_val();

        let check = self.block();
        let done = self.block();
        let call = self.block();
        let exit = self.block();
        self.goto(check);

        self.switch_to(check);
        self.get(status);
        self.i32c(i32::from(HOOK_STEP_DONE));
        self.i(I::I32Eq);
        self.br_stack(done, call);

        self.switch_to(done);
        let r = self.load_frame_val(step + u32_of(HOOK_STEP_STATE_OR_RESULT_OFFSET));
        self.assign_val(result, r);
        self.goto(exit);

        self.switch_to(call);
        let state = self.load_frame_val(step + u32_of(HOOK_STEP_STATE_OR_RESULT_OFFSET));
        let roots = self.load_frame_val(step + u32_of(HOOK_STEP_ROOTS_OFFSET));
        self.frame_addr(step);
        self.i(I::I32Load(mem(u32_of(HOOK_STEP_FN_PTR_OFFSET), 2)));
        let fn_idx = self.pop_i32();
        self.frame_addr(step);
        self.i(I::I32Load(mem(u32_of(HOOK_STEP_ARGC_OFFSET), 2)));
        let argc = self.pop_i32();
        self.frame_addr(step);
        self.i(I::I32Load(mem(u32_of(HOOK_STEP_TYPE_ARG_COUNT_OFFSET), 2)));
        let nta = self.pop_i32();
        let ta_arr = self.load_frame_val(step + u32_of(HOOK_STEP_TYPE_ARGS_ARR_OFFSET));
        let ta_ptr = self.new_derived();
        self.i32c(0);
        self.set(ta_ptr);
        let ta_load = self.block();
        let ta_merge = self.block();
        self.br(nta, ta_load, ta_merge);
        self.switch_to(ta_load);
        self.push_ptr(ta_arr);
        self.i(I::I32Load(mem(u32_of(ARRAY_PTR_OFFSET), 2)));
        self.i32c(super::i32_of(ARRAY_STORAGE_DATA_OFFSET));
        self.i(I::I32Add);
        self.set(ta_ptr);
        self.goto(ta_merge);
        self.switch_to(ta_merge);
        self.zero_frame(hook_out, 16);
        let ty = self.m.tramp_ty;
        self.emit_call(
            Callee::Indirect {
                ty,
                index: Box::new(Operand::Local(fn_idx)),
            },
            vec![
                Operand::Worker,
                Operand::FrameAddr(step + u32_of(HOOK_STEP_ARGS_OFFSET)),
                Operand::Local(argc),
                Operand::FrameAddr(hook_out),
                Operand::Local(ta_ptr),
                Operand::Local(nta),
            ],
            ResultSpec::Void,
            Effects {
                may_collect: true,
                may_throw: false,
                may_suspend: true,
            },
            Some(hook_out),
        )?;
        let hook_ret = self.load_frame_val(hook_out);
        self.get(status);
        self.i32c(i32::from(HOOK_STEP_TAIL_CALL));
        self.i(I::I32Eq);
        let tail = self.block();
        let resume = self.block();
        self.br_stack(tail, resume);
        self.switch_to(tail);
        self.assign_val(result, hook_ret);
        self.goto(exit);
        self.switch_to(resume);
        let s = self.rt_call(
            RtImport::DriverResume,
            &[
                A::W,
                A::V(state),
                A::V(roots),
                A::V(hook_ret),
                A::P(Operand::FrameAddr(step)),
            ],
            false,
        )?[0];
        self.get(s);
        self.set(status);
        self.goto(check);

        self.switch_to(exit);
        self.exception_check();
        Ok(result)
    }
}
