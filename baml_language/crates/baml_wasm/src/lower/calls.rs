//! Terminators and calls: direct, tail, indirect, virtual, `reflect.call_any`,
//! BEP-092, and unimplemented builtins.

use baml_bcu::{
    FuncId as MirFuncId, LocalTypeDecl, TypeDefId,
    mir::{
        BlockId as MirBlockId, CallHeapOp, Constant, FallibleHeapOp, MirFunctionKind,
        Operand as MOp, Place, RuntimeTy, SwitchKey, Terminator as MirTerminator, TyTemplate,
    },
};
use baml_native_plan::{
    patterns::{
        StdlibInlineMethod, TailCallFrame, classify_stdlib_inline_method, is_prim_map_access,
        is_tail_position_call,
    },
    reach::{
        Bep092RustFnSpec, BuiltinCallee, CallValAbi, CompiledFuncSpec, RustCallAbi, ScalarAbi,
        template_to_type_key,
    },
    runtime_imports::RtImport,
};
use baml_type::typetag;
use bex2_abi::{
    ARRAY_LEN_OFFSET, BOUND_METHOD_ENTRY_OFFSET, BOUND_METHOD_RECEIVER_OFFSET,
    CLOSURE_ENTRY_OFFSET, INSTANCE_CLASS_OFFSET, MAP_LEN_OFFSET, OBJECT_HEADER_LAYOUT_OFFSET,
    OS_WORKER_ASYNC_FAST_RESULT_OFFSET, PREPARED_CALL_ARGS_ARG_COUNT_OFFSET,
    PREPARED_CALL_ARGS_ARGS_OFFSET, PREPARED_CALL_ARGS_SIZE,
    PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET, PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET,
    RAW_FUNCTION_ENTRY_OFFSET, RtTrap, VALUE_SIZE,
};
use bex2_heap_types::{ObjectLayout, TruncatedTypeTag};
use wasm_encoder::{Instruction as I, ValType};

use super::{
    func::{FnCx, R, Unwind, Val, mem},
    rt::{A, ResultSpec},
    u32_of,
    values::len32,
};
use crate::ir::{Callee, Effects, LocalId, Operand, Terminator, ValueLocal};

impl<'a> FnCx<'_, 'a> {
    /// Runs `f` with the current unwind target replaced by `u`.
    fn with_unwind<T>(&mut self, u: Option<Unwind>, f: impl FnOnce(&mut Self) -> R<T>) -> R<T> {
        let saved = self.unwind;
        self.unwind = u;
        let r = f(self);
        self.unwind = saved;
        r
    }

    fn eff_unwind(&self, raw: Option<MirBlockId>) -> R<Option<Unwind>> {
        Ok(self.validate_unwind(raw)?.or(self.unwind))
    }

    #[allow(clippy::too_many_lines)]
    pub(crate) fn lower_terminator(&mut self, bb: usize, t: &MirTerminator) -> R<()> {
        match t {
            MirTerminator::Goto { target } => self.jump_mir(bb, target.0),
            MirTerminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                let c = self.eval_bool(condition)?;
                let tb = self.edge_target(bb, then_block.0);
                let eb = self.edge_target(bb, else_block.0);
                self.br(c, tb, eb);
            }
            MirTerminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                let src = self.lower_operand(source)?;
                let m = self.type_test(src, test)?;
                let bind = self.block();
                let eb = self.edge_target(bb, else_block.0);
                self.br(m, bind, eb);
                self.switch_to(bind);
                self.write_local(*destination, Val::Boxed(src));
                self.jump_mir(bb, then_block.0);
            }
            MirTerminator::Switch {
                discriminant,
                arms,
                otherwise,
                ..
            } => self.lower_switch(bb, discriminant, arms, otherwise.0)?,
            MirTerminator::Return => self.emit_return(),
            MirTerminator::Unreachable => {
                let _ = self.rt_nocheck(
                    RtImport::Trap,
                    &[
                        A::W,
                        A::I32(Operand::I32(i32::from(RtTrap::Unreachable as u8))),
                        A::I64(Operand::I64(0)),
                        A::I64(Operand::I64(0)),
                    ],
                );
                self.unwind_transfer();
            }
            MirTerminator::Throw { value } => {
                let v = self.lower_operand(value)?;
                let _ = self.rt_nocheck(RtImport::Throw, &[A::W, A::V(v)]);
                self.unwind_transfer();
            }
            MirTerminator::Rethrow { value, context } => {
                let v = self.lower_operand(value)?;
                let c = self.lower_operand(context)?;
                let _ = self.rt_nocheck(RtImport::Rethrow, &[A::W, A::V(v), A::V(c)]);
                self.unwind_transfer();
            }
            MirTerminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                let eu = self.eff_unwind(*unwind)?;
                self.with_unwind(eu, |s| {
                    let eff_len = args.len().saturating_sub(usize::from(*has_trace));
                    let split = (*ntypeargs).min(eff_len);
                    let ta_ops = &args[..split];
                    let va_ops = &args[split..eff_len];
                    let tail = eu.is_none().then_some((destination, *target));
                    let res = match callee {
                        MOp::Constant(Constant::GenericFunction { func, type_args }) => {
                            let mut tv = Vec::new();
                            if ta_ops.is_empty() && !type_args.is_empty() {
                                for ta in type_args {
                                    let key = template_to_type_key(ta.as_ty_template());
                                    tv.push(s.type_val(&key));
                                }
                            } else {
                                for o in ta_ops {
                                    tv.push(s.lower_operand(o)?);
                                }
                            }
                            s.lower_direct_call(*func, &tv, va_ops, tail)?
                        }
                        MOp::Constant(
                            Constant::Function(fid) | Constant::GlobalInitializer(fid),
                        ) => {
                            let mut tv = Vec::new();
                            for o in ta_ops {
                                tv.push(s.lower_operand(o)?);
                            }
                            s.lower_direct_call(*fid, &tv, va_ops, tail)?
                        }
                        other => {
                            let mut tv = Vec::new();
                            for o in ta_ops {
                                tv.push(s.lower_operand(o)?);
                            }
                            let cv = s.lower_operand(other)?;
                            Some(Val::Boxed(s.lower_indirect_call(cv, &tv, va_ops)?))
                        }
                    };
                    if let Some(v) = res {
                        s.write_place_val(destination, v)?;
                        s.jump_mir(bb, target.0);
                    }
                    Ok(())
                })?;
            }
            MirTerminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => {
                let eu = self.eff_unwind(*unwind)?;
                self.with_unwind(eu, |s| {
                    let eff_len = args.len().saturating_sub(usize::from(*has_trace));
                    let cv = s.lower_operand(callee)?;
                    let r = if layout.0.iter().any(Option::is_some) {
                        s.lower_indirect_call_with_layout(cv, &args[..eff_len], layout)?
                    } else {
                        s.lower_indirect_call(cv, &[], &args[..eff_len])?
                    };
                    s.write_place(destination, r)?;
                    s.jump_mir(bb, target.0);
                    Ok(())
                })?;
            }
            MirTerminator::VirtualCall {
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
            } => {
                let eu = self.eff_unwind(*unwind)?;
                self.with_unwind(eu, |s| {
                    let eff_len = args.len().saturating_sub(usize::from(*has_trace));
                    let split = (*ntypeargs).min(eff_len);
                    let mut tas = Vec::new();
                    for o in &args[..split] {
                        tas.push(s.lower_operand(o)?);
                    }
                    let mut ias = Vec::new();
                    for t in &iface.generics {
                        ias.push(s.eval_ty_template_val(t, "Terminator::VirtualCall")?);
                    }
                    let mut vals = Vec::new();
                    for o in &args[split..eff_len] {
                        vals.push(s.lower_operand(o)?);
                    }
                    let midx = s.resolve_interface_method_index(iface.name, method)?;
                    let Some(&recv) = vals.get(*self_arg) else {
                        return Err(s.unsupported(
                            "Terminator::VirtualCall",
                            format!("self_arg {self_arg} out of bounds for {} args", vals.len()),
                        ));
                    };
                    if layout.0.iter().any(Option::is_some) {
                        let v = s.virtual_call_with_layout(
                            *self_arg, &vals, &tas, &ias, iface.name, midx, layout,
                        )?;
                        s.write_place(destination, v)?;
                        s.jump_mir(bb, target.0);
                        return Ok(());
                    }
                    let cases = if *self_arg == 0 && tas.is_empty() {
                        s.nominal_cases(iface.name, &iface.generics, method)
                    } else {
                        Vec::new()
                    };
                    let res = s.new_val();
                    let merge = s.block();
                    let fallback = s.block();
                    if !cases.is_empty() {
                        let is_inst = s.push_is_layout(recv, ObjectLayout::Instance);
                        let chk = s.block();
                        s.br(is_inst, chk, fallback);
                        s.switch_to(chk);
                        s.push_ptr(recv);
                        s.i(I::I32Load(mem(u32_of(INSTANCE_CLASS_OFFSET), 2)));
                        let cls = s.pop_derived();
                        for (cid, tfid) in cases {
                            let cp = s.class_ptr(cid)?;
                            s.get(cls);
                            s.get(cp);
                            s.i(I::I32Eq);
                            let hit = s.block();
                            let next = s.block();
                            s.br_stack(hit, next);
                            s.switch_to(hit);
                            if let Some(v) = s.lower_direct_call_values(tfid, &[], &vals, None)? {
                                s.assign_val(res, v);
                                s.goto(merge);
                            }
                            s.switch_to(next);
                        }
                    }
                    s.goto(fallback);
                    s.switch_to(fallback);
                    let v = s.virtual_resolve_and_invoke(
                        *self_arg, &vals, &tas, &ias, iface.name, midx,
                    )?;
                    s.assign_val(res, v);
                    s.goto(merge);
                    s.switch_to(merge);
                    s.write_place(destination, res)?;
                    s.jump_mir(bb, target.0);
                    Ok(())
                })?;
            }
            MirTerminator::Spawn {
                plan,
                future,
                resume,
            } => self.lower_spawn(bb, plan, future, *resume)?,
            MirTerminator::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                let eu = self.eff_unwind(*unwind)?;
                let shielded = self.body.blocks[bb].shielded;
                self.with_unwind(eu, |s| {
                    s.lower_await(bb, future, destination, *target, shielded)
                })?;
            }
            MirTerminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                let eu = self.eff_unwind(*unwind)?;
                self.with_unwind(eu, |s| {
                    // Non-resumable fast paths for primitive-keyed map HeapCalls.
                    if args.len() >= 2
                        && is_prim_map_access(
                            s.static_operand_ty(&args[0]),
                            s.static_operand_ty(&args[1]),
                        )
                    {
                        match op {
                            CallHeapOp::Fallible(FallibleHeapOp::MapHas) => {
                                let mv = s.lower_operand(&args[0])?;
                                let kv = s.lower_operand(&args[1])?;
                                let r = s
                                    .rt_nocheck(RtImport::MapHasPrim, &[A::W, A::V(mv), A::V(kv)])
                                    [0];
                                s.get(r);
                                s.i64c(0);
                                s.i(I::I64Ne);
                                let b = s.pop_i32();
                                s.write_place_val(destination, Val::Bool(b))?;
                                return Ok(());
                            }
                            CallHeapOp::Fallible(FallibleHeapOp::MapIndex) => {
                                let mv = s.lower_operand(&args[0])?;
                                let kv = s.lower_operand(&args[1])?;
                                let r = s.rt_out_check(
                                    RtImport::MapGetPrim,
                                    &[A::W, A::V(mv), A::V(kv)],
                                )?;
                                s.write_place(destination, r)?;
                                return Ok(());
                            }
                            CallHeapOp::Fallible(FallibleHeapOp::MapSet) if args.len() >= 3 => {
                                let mv = s.lower_operand(&args[0])?;
                                let kv = s.lower_operand(&args[1])?;
                                let vv = s.lower_operand(&args[2])?;
                                let r = s.rt_out_check(
                                    RtImport::MapSetPrim,
                                    &[A::W, A::V(mv), A::V(kv), A::V(vv)],
                                )?;
                                s.write_place(destination, r)?;
                                return Ok(());
                            }
                            _ => {}
                        }
                    }
                    let mut tas = Vec::new();
                    for o in type_args {
                        tas.push(s.lower_operand(o)?);
                    }
                    let mut vals = Vec::new();
                    for o in args {
                        vals.push(s.lower_operand(o)?);
                    }
                    let r = s.lower_call_heap_op(*op, &tas, &vals, Some(destination))?;
                    s.write_place(destination, r)?;
                    Ok(())
                })?;
                self.jump_mir(bb, target.0);
            }
        }
        Ok(())
    }

    fn lower_switch(
        &mut self,
        bb: usize,
        disc: &MOp,
        arms: &[(SwitchKey, MirBlockId)],
        otherwise: usize,
    ) -> R<()> {
        let d = self.eval_i64(disc)?;
        if self.m.is_scion() && arms.iter().any(|(k, _)| matches!(k, SwitchKey::Class(_))) {
            // In scion mode, nominal class TypeTags are patched at graft time;
            // emit a dynamic comparison chain loading each class tag from the arena.
            for (k, t) in arms {
                match k {
                    SwitchKey::Int(n) => {
                        self.get(d);
                        self.i64c(*n);
                    }
                    SwitchKey::Class(tid) => {
                        let tag = self.scion_type_tag_i64(*tid);
                        self.get(d);
                        self.get(tag);
                    }
                }
                self.i(I::I64Eq);
                let hit = self.edge_target(bb, t.0);
                let next = self.block();
                self.br_stack(hit, next);
                self.switch_to(next);
            }
            self.jump_mir(bb, otherwise);
            return Ok(());
        }
        let keys: Vec<(i64, usize)> = arms
            .iter()
            .map(|(k, t)| {
                let key = match k {
                    SwitchKey::Int(n) => *n,
                    SwitchKey::Class(tid) => {
                        typetag::CLASS_BASE + i64::from(self.m.reloc.type_def(*tid).raw())
                    }
                };
                (key, t.0)
            })
            .collect();
        let dense = keys.len() >= 3 && {
            let min = keys.iter().map(|k| k.0).min().unwrap_or(0);
            let max = keys.iter().map(|k| k.0).max().unwrap_or(0);
            max.checked_sub(min)
                .and_then(|r| usize::try_from(r).ok())
                .is_some_and(|r| r < 2 * keys.len() + 4 && r < 4096)
        };
        if dense {
            let min = keys.iter().map(|k| k.0).min().unwrap_or(0);
            let max = keys.iter().map(|k| k.0).max().unwrap_or(0);
            let range = usize::try_from(max - min).unwrap_or(0) + 1;
            let other = self.edge_target(bb, otherwise);
            let mut targets = vec![None; range];
            for &(k, t) in &keys {
                let slot = usize::try_from(k - min).unwrap_or(0);
                if targets[slot].is_none() {
                    targets[slot] = Some(t);
                }
            }
            let targets: Vec<_> = targets
                .into_iter()
                .map(|t| t.map_or(other, |t| self.edge_target(bb, t)))
                .collect();
            // index = (d - min) <u range ? (d - min) : range
            let off = self.new_i64();
            self.get(d);
            self.i64c(min);
            self.i(I::I64Sub);
            self.set(off);
            self.get(off);
            self.i(I::I32WrapI64);
            self.i32c(len32(range));
            self.get(off);
            self.i64c(i64::try_from(range).unwrap_or(i64::MAX));
            self.i(I::I64LtU);
            self.i(I::Select);
            let index = self.pop_i32();
            self.term(Terminator::Switch {
                index,
                targets,
                default: other,
            });
            return Ok(());
        }
        for (k, t) in keys {
            self.get(d);
            self.i64c(k);
            self.i(I::I64Eq);
            let hit = self.edge_target(bb, t);
            let next = self.block();
            self.br_stack(hit, next);
            self.switch_to(next);
        }
        self.jump_mir(bb, otherwise);
        Ok(())
    }

    /// Classes for the virtual-call class-pointer fast path.
    fn nominal_cases(
        &self,
        iface: TypeDefId,
        generics: &[TyTemplate],
        method: &str,
    ) -> Vec<(TypeDefId, MirFuncId)> {
        // In scion mode, foreign/dynamic impl rules resolve through `VirtualResolve`.
        if self.m.is_scion() {
            return Vec::new();
        }
        let program = self.m.program;
        let Some(rule_indices) = self.m.reach.interface_rules.get(&iface) else {
            return Vec::new();
        };
        let default_fid = match &program.type_def(iface).1.decl {
            LocalTypeDecl::Interface(idecl) => idecl
                .methods
                .iter()
                .find(|m| m.name.as_str() == method)
                .and_then(|m| idecl.method_default(m)),
            _ => None,
        };
        let mut out: Vec<(TypeDefId, MirFuncId)> = Vec::new();
        for &ri in rule_indices {
            let rule = &program.impl_rules[ri].1;
            if rule.generic_arity != 0 || rule.interface_args.as_slice() != generics {
                continue;
            }
            let TyTemplate::Class(cid, _) = &rule.for_ty_pattern else {
                continue;
            };
            if !self.m.statics.class_idx.contains_key(cid) {
                continue;
            }
            let nongeneric = matches!(
                &program.type_def(*cid).1.decl,
                LocalTypeDecl::Class(cls) if cls.generic_param_count == 0
            );
            let unique = rule_indices
                .iter()
                .filter(|&&r| {
                    let r = &program.impl_rules[r].1;
                    matches!(&r.for_ty_pattern, TyTemplate::Class(c, _) if c == cid)
                        && (r.generic_arity != 0 || r.interface_args.as_slice() == generics)
                })
                .count()
                == 1;
            if !nongeneric || !unique {
                continue;
            }
            let target = rule
                .methods
                .iter()
                .find(|(n, _)| n.as_str() == method)
                .map(|&(_, f)| f)
                .or(default_fid);
            if let Some(tf) = target
                && !out.iter().any(|(c, _)| c == cid)
            {
                let (_, lf) = program.func(tf);
                let zero_arity = match &lf.body.kind {
                    MirFunctionKind::Bytecode(_) => self
                        .m
                        .reach
                        .compiled_func_id(tf)
                        .is_some_and(|c| self.m.reach.funcs[c.as_usize()].type_arity == 0),
                    MirFunctionKind::Builtin { .. } => lf
                        .body
                        .signature
                        .as_ref()
                        .is_none_or(|s| s.type_param_names.is_empty()),
                };
                if zero_arity {
                    out.push((*cid, tf));
                }
            }
        }
        out
    }

    // ---- trampolines ----

    /// Calls a trampoline (table index `fn_idx`) with an argument vector and
    /// returns its result.
    fn call_trampoline_raw(
        &mut self,
        fn_idx: LocalId,
        argv: Operand,
        argc: Operand,
        ta: Operand,
        nta: Operand,
    ) -> R<ValueLocal> {
        let out = self.scratch(16);
        self.zero_frame(out, 16);
        let ty = self.m.tramp_ty;
        self.emit_call(
            Callee::Indirect {
                ty,
                index: Box::new(Operand::Local(fn_idx)),
            },
            vec![
                Operand::Worker,
                argv,
                argc,
                Operand::FrameAddr(out),
                ta,
                nta,
            ],
            ResultSpec::Void,
            Effects::ALL,
            Some(out),
        )?;
        Ok(self.load_frame_val(out))
    }

    fn call_trampoline(
        &mut self,
        fn_idx: LocalId,
        args: &[ValueLocal],
        ta: Operand,
        nta: Operand,
    ) -> R<ValueLocal> {
        let argv = self.val_slice(args);
        self.call_trampoline_raw(fn_idx, argv, Operand::I32(len32(args.len())), ta, nta)
    }

    /// A trampoline call whose type arguments are the callable's bound ones
    /// (`bound`, when nonzero) or else `fallback`.
    fn call_trampoline_targs(
        &mut self,
        fn_idx: LocalId,
        args: &[ValueLocal],
        bound: Option<(Operand, LocalId)>,
        fallback: &[ValueLocal],
    ) -> R<ValueLocal> {
        let (ta, nta) = if fallback.is_empty() {
            match bound {
                Some((p, n)) => (p, Operand::Local(n)),
                None => (Operand::I32(0), Operand::I32(0)),
            }
        } else {
            let fb = self.val_slice(fallback);
            match bound {
                Some((p, n)) => {
                    self.push_operand(p);
                    self.push_operand(fb);
                    self.get(n);
                    self.i(I::Select);
                    let ptr = self.pop_i32();
                    self.get(n);
                    self.i32c(len32(fallback.len()));
                    self.get(n);
                    self.i(I::Select);
                    let len = self.pop_i32();
                    (Operand::Local(ptr), Operand::Local(len))
                }
                None => (fb, Operand::I32(len32(fallback.len()))),
            }
        };
        self.call_trampoline(fn_idx, args, ta, nta)
    }

    /// Calls a callable value: a closure, bound method, or raw function.
    pub(crate) fn lower_indirect_call(
        &mut self,
        callee: ValueLocal,
        type_args: &[ValueLocal],
        arg_ops: &[MOp],
    ) -> R<ValueLocal> {
        let mut args = Vec::new();
        for o in arg_ops {
            args.push(self.lower_operand(o)?);
        }
        let res = self.new_val();
        let layout = self.new_i32();
        self.push_ptr(callee);
        self.i(I::I32Load8U(mem(u32_of(OBJECT_HEADER_LAYOUT_OFFSET), 0)));
        self.set(layout);
        let clo = self.block();
        let bm_chk = self.block();
        let bm = self.block();
        let raw = self.block();
        let done = self.block();
        self.get(layout);
        self.i32c(i32::from(ObjectLayout::Closure as u8));
        self.i(I::I32Eq);
        self.br_stack(clo, bm_chk);
        self.switch_to(bm_chk);
        self.get(layout);
        self.i32c(i32::from(ObjectLayout::BoundMethod as u8));
        self.i(I::I32Eq);
        self.br_stack(bm, raw);

        self.switch_to(clo);
        self.push_ptr(callee);
        self.i(I::I32Load(mem(u32_of(CLOSURE_ENTRY_OFFSET), 2)));
        let f = self.pop_i32();
        let mut ca = vec![callee];
        ca.extend_from_slice(&args);
        let r = self.call_trampoline_targs(f, &ca, None, type_args)?;
        self.assign_val(res, r);
        self.goto(done);

        self.switch_to(bm);
        let cp = self.derived_ptr(callee);
        let recv = self.load_val(cp, u32_of(BOUND_METHOD_RECEIVER_OFFSET));
        self.push_ptr(callee);
        self.i(I::I32Load(mem(u32_of(BOUND_METHOD_ENTRY_OFFSET), 2)));
        let f = self.pop_i32();
        let bound = self.callable_type_args(callee);
        let mut ba = vec![recv];
        ba.extend_from_slice(&args);
        let r = self.call_trampoline_targs(f, &ba, Some(bound), type_args)?;
        self.assign_val(res, r);
        self.goto(done);

        self.switch_to(raw);
        self.push_ptr(callee);
        self.i(I::I32Load(mem(u32_of(RAW_FUNCTION_ENTRY_OFFSET), 2)));
        let f = self.pop_i32();
        let bound = self.callable_type_args(callee);
        let r = self.call_trampoline_targs(f, &args, Some(bound), type_args)?;
        self.assign_val(res, r);
        self.goto(done);

        self.switch_to(done);
        Ok(res)
    }

    /// The callable's bound type arguments: their address (in the worker's
    /// `call_args` buffer, valid until the next prepared call) and count.
    fn callable_type_args(&mut self, callee: ValueLocal) -> (Operand, LocalId) {
        let len = self.scratch(8);
        let ptr = self.rt_inline(
            RtImport::CallableTypeArgs,
            &[A::W, A::V(callee), A::P(Operand::FrameAddr(len))],
        )[0];
        self.frame_addr(len);
        self.i(I::I32Load(mem(0, 2)));
        let n = self.pop_i32();
        (Operand::Local(ptr), n)
    }

    /// Runs a prepare call (`CallAnyPrepare` or `CallValuePrepare`, whose
    /// last argument is the `PreparedCallArgs` out slot appended here) and
    /// calls the trampoline it returns with the argument and type-argument
    /// slices it wrote.
    fn prepare_and_call_trampoline(&mut self, imp: RtImport, args: &[A]) -> R<ValueLocal> {
        let slot = self.scratch(u32_of(PREPARED_CALL_ARGS_SIZE));
        self.zero_frame(slot, u32_of(PREPARED_CALL_ARGS_SIZE));
        let mut all = args.to_vec();
        all.push(A::P(Operand::FrameAddr(slot)));
        let tramp = self.rt_check(imp, &all)?[0];
        // Pointers and counts are 8-byte fields whose low half is the value.
        let field = |s: &mut Self, off: usize| {
            s.frame_addr(slot);
            s.i(I::I32Load(mem(u32_of(off), 2)));
            Operand::Local(s.pop_i32())
        };
        let argv = field(self, PREPARED_CALL_ARGS_ARGS_OFFSET);
        let argc = field(self, PREPARED_CALL_ARGS_ARG_COUNT_OFFSET);
        let ta = field(self, PREPARED_CALL_ARGS_TYPE_ARGS_OFFSET);
        let nta = field(self, PREPARED_CALL_ARGS_TYPE_ARG_COUNT_OFFSET);
        self.call_trampoline_raw(tramp, argv, argc, ta, nta)
    }

    /// Calls a callable value whose arguments are remapped by `layout`
    /// (named and optional parameters).
    pub(crate) fn lower_indirect_call_with_layout(
        &mut self,
        callee: ValueLocal,
        arg_ops: &[MOp],
        layout: &baml_type::CallLayout,
    ) -> R<ValueLocal> {
        let mut args = Vec::new();
        for o in arg_ops {
            args.push(self.lower_operand(o)?);
        }
        let encoded = baml_native_plan::reach::encode_call_layout(layout);
        let addr = self.raw_bytes_operand(&encoded)?;
        let argv = self.val_slice(&args);
        self.prepare_and_call_trampoline(
            RtImport::CallValuePrepare,
            &[
                A::W,
                A::V(callee),
                A::P(argv),
                A::P(Operand::I32(len32(args.len()))),
                A::P(addr),
                A::P(Operand::I32(len32(encoded.len()))),
            ],
        )
    }

    /// `virtual_call_prepare` (named/optional `CallLayout`) and a trampoline call.
    #[allow(clippy::too_many_arguments)]
    fn virtual_call_with_layout(
        &mut self,
        self_arg: usize,
        args: &[ValueLocal],
        type_args: &[ValueLocal],
        iface_args: &[ValueLocal],
        iface: TypeDefId,
        midx: u32,
        layout: &baml_type::CallLayout,
    ) -> R<ValueLocal> {
        let encoded = baml_native_plan::reach::encode_call_layout(layout);
        let layout = (self.raw_bytes_operand(&encoded)?, encoded.len());
        self.virtual_call_prepare(self_arg, args, type_args, iface_args, iface, midx, layout)
    }

    /// `virtual_call_prepare` and a trampoline call. `layout` is the address and
    /// length of the encoded `CallLayout`; a null address means that every
    /// argument is positional.
    #[allow(clippy::too_many_arguments)]
    fn virtual_call_prepare(
        &mut self,
        self_arg: usize,
        args: &[ValueLocal],
        type_args: &[ValueLocal],
        iface_args: &[ValueLocal],
        iface: TypeDefId,
        midx: u32,
        (layout_addr, layout_len): (Operand, usize),
    ) -> R<ValueLocal> {
        let ip = self.interface_ptr_operand(iface)?;
        let ia = self.val_slice(iface_args);
        let ta = self.val_slice(type_args);
        let argv = self.val_slice(args);
        self.prepare_and_call_trampoline(
            RtImport::VirtualCallPrepare,
            &[
                A::W,
                A::P(ip),
                A::P(ia),
                A::P(Operand::I32(len32(iface_args.len()))),
                A::I32(Operand::I32(midx.cast_signed())),
                A::P(Operand::I32(len32(self_arg))),
                A::P(ta),
                A::P(Operand::I32(len32(type_args.len()))),
                A::P(argv),
                A::P(Operand::I32(len32(args.len()))),
                A::P(layout_addr),
                A::P(Operand::I32(len32(layout_len))),
            ],
        )
    }

    /// `virtual_resolve` and a trampoline call.
    fn virtual_resolve_and_invoke(
        &mut self,
        self_arg: usize,
        args: &[ValueLocal],
        type_args: &[ValueLocal],
        iface_args: &[ValueLocal],
        iface: TypeDefId,
        midx: u32,
    ) -> R<ValueLocal> {
        let program = self.m.program;
        let mut max_frame = 0usize;
        if let LocalTypeDecl::Interface(idecl) = &program.type_def(iface).1.decl
            && let Some(m) = idecl.methods.get(midx as usize)
            && (m.default.is_some() || idecl.has_fallback_default())
        {
            max_frame = max_frame.max(1 + iface_args.len());
        }
        if let Some(rules) = self.m.reach.interface_rules.get(&iface) {
            for &ri in rules {
                max_frame = max_frame.max(program.impl_rules[ri].1.generic_arity);
            }
        }
        // In open-world / scion builds, a later-grafted package may register a
        // generic `implements` rule for `iface` not statically visible here;
        // reserve baseline capacity for its bound frame type arguments. A call
        // that needs more goes through `VirtualCallPrepare`.
        let open_world = self.m.is_scion() || self.m.reach.has_runtime_compile();
        if open_world {
            max_frame = max_frame.max(16);
        }
        let ip = self.interface_ptr_operand(iface)?;
        let total = max_frame + type_args.len();
        let (buf, cap, nf_addr) = if total == 0 {
            (Operand::I32(0), 0, Operand::I32(0))
        } else if max_frame == 0 {
            let b = self.scratch(u32_of(type_args.len() * VALUE_SIZE));
            (Operand::FrameAddr(b), 0, Operand::I32(0))
        } else {
            let b = self.scratch(u32_of(total * VALUE_SIZE));
            let nf = self.scratch(8);
            self.zero_frame(nf, 8);
            (Operand::FrameAddr(b), max_frame, Operand::FrameAddr(nf))
        };
        let ia = self.val_slice(iface_args);
        let f = self.rt_check(
            RtImport::VirtualResolve,
            &[
                A::W,
                A::V(args[self_arg]),
                A::P(ip),
                A::P(ia),
                A::P(Operand::I32(len32(iface_args.len()))),
                A::I32(Operand::I32(midx.cast_signed())),
                A::P(buf),
                A::P(Operand::I32(len32(cap))),
                A::P(nf_addr),
            ],
        )?[0];
        let Operand::FrameAddr(buf_off) = buf else {
            return self.call_trampoline(f, args, Operand::I32(0), Operand::I32(0));
        };
        let wide_call = if open_world {
            let Operand::FrameAddr(nf) = nf_addr else {
                unreachable!("frame type args have a count slot")
            };
            let res = self.new_val();
            let done = self.block();
            let wide = self.block();
            let fits = self.block();
            self.frame_addr(nf);
            self.i(I::I32Load(mem(0, 2)));
            self.i32c(len32(cap));
            self.i(I::I32GtU);
            self.br_stack(wide, fits);
            self.switch_to(wide);
            let v = self.virtual_call_prepare(
                self_arg,
                args,
                type_args,
                iface_args,
                iface,
                midx,
                (Operand::I32(0), 0),
            )?;
            self.assign_val(res, v);
            self.goto(done);
            self.switch_to(fits);
            Some((res, done))
        } else {
            None
        };
        let nta = if max_frame == 0 {
            for (i, &t) in type_args.iter().enumerate() {
                self.store_frame_val(buf_off + u32_of(i * VALUE_SIZE), t);
            }
            Operand::I32(len32(type_args.len()))
        } else {
            let Operand::FrameAddr(nf) = nf_addr else {
                unreachable!("frame type args have a count slot")
            };
            self.frame_addr(nf);
            self.i(I::I32Load(mem(0, 2)));
            let n = self.pop_i32();
            if type_args.is_empty() {
                Operand::Local(n)
            } else {
                self.frame_addr(buf_off);
                self.get(n);
                self.i32c(len32(VALUE_SIZE));
                self.i(I::I32Mul);
                self.i(I::I32Add);
                let base = self.pop_derived();
                for (i, &t) in type_args.iter().enumerate() {
                    self.store_val_plain(base, u32_of(i * VALUE_SIZE), t);
                }
                self.get(n);
                self.i32c(len32(type_args.len()));
                self.i(I::I32Add);
                Operand::Local(self.pop_i32())
            }
        };
        let v = self.call_trampoline(f, args, buf, nta)?;
        let Some((res, done)) = wide_call else {
            return Ok(v);
        };
        self.assign_val(res, v);
        self.goto(done);
        self.switch_to(done);
        Ok(res)
    }

    // ---- direct calls ----

    fn tail_ok(&self, callee: &CompiledFuncSpec, dest: &Place, target: MirBlockId) -> bool {
        let frame = TailCallFrame {
            has_unwind_handler: self.unwind.is_some(),
            tracks_shield_state: self.shielded.is_some(),
            saves_handling_context: self.saved_handling.is_some(),
        };
        is_tail_position_call(self.body, self.spec, callee, dest, target, frame)
    }

    /// Type arguments padded to the callee's arity with `unknown`.
    fn padded_type_args(
        &mut self,
        callee: &CompiledFuncSpec,
        provided: &[ValueLocal],
    ) -> R<Vec<ValueLocal>> {
        if callee.type_arity == 0 {
            return Ok(Vec::new());
        }
        if provided.len() < callee.required_incoming_type_args {
            return Err(self.unsupported(
                "DirectCallTypeArgs",
                format!(
                    "call to `{}` passed {} type argument(s), expected at least {}",
                    callee.display_name,
                    provided.len(),
                    callee.required_incoming_type_args
                ),
            ));
        }
        let mut out = Vec::new();
        let mut unknown = None;
        for i in 0..callee.type_arity {
            let v = match provided.get(i) {
                Some(&v) => v,
                None => *unknown.get_or_insert_with(|| self.unknown_type_val()),
            };
            out.push(v);
        }
        Ok(out)
    }

    /// Emits a direct call to a compiled function with the given wasm
    /// argument operands (after `fp`). Returns `None` for a tail call.
    fn emit_baml_call(
        &mut self,
        callee: &'a CompiledFuncSpec,
        args: Vec<Operand>,
        tail: Option<(&Place, MirBlockId)>,
    ) -> R<Option<Val>> {
        let f = self.m.internal[callee.id.as_usize()];
        if tail.is_some_and(|(d, t)| self.tail_ok(callee, d, t))
            && tail_call_stack_growth_ok(self.spec, callee)
        {
            // Tail recursion has no loop back edge to poll on; poll before
            // the tail call so it cannot starve other tasks.
            let scc = self.m.recursive_scc[self.spec.id.as_usize()];
            if self.m.options.preemption_polls
                && scc != u32::MAX
                && scc == self.m.recursive_scc[callee.id.as_usize()]
            {
                self.emit_fuel_poll();
            }
            let mut ops = vec![Operand::IncomingFp];
            ops.extend(args);
            self.term(Terminator::TailCall {
                callee: Callee::Direct(f),
                args: ops,
            });
            return Ok(None);
        }
        let mut ops = vec![Operand::FrameAddr(0)];
        ops.extend(args);
        let result_spec = match callee.ret_abi {
            CallValAbi::Boxed => ResultSpec::Value,
            CallValAbi::Int => ResultSpec::Scalar(ValType::I64),
            CallValAbi::Float => ResultSpec::Scalar(ValType::F64),
            CallValAbi::Bool => ResultSpec::Scalar(ValType::I32),
        };
        let effects = Effects {
            may_collect: true,
            // Any Wasm frame has a stack-limit check that can raise
            // `StackOverflow`, even in a call-free leaf with scratch space.
            may_throw: true,
            may_suspend: self.m.may_suspend[callee.id.as_usize()],
        };
        let r = self.emit_call(Callee::Direct(f), ops, result_spec, effects, None)?;
        Ok(Some(match callee.ret_abi {
            CallValAbi::Boxed => Val::Boxed(ValueLocal {
                header: r[0],
                payload: r[1],
            }),
            CallValAbi::Int => Val::Int(r[0]),
            CallValAbi::Float => Val::Float(r[0]),
            CallValAbi::Bool => Val::Bool(r[0]),
        }))
    }

    fn push_val_args(ops: &mut Vec<Operand>, v: ValueLocal) {
        ops.push(Operand::Local(v.header));
        ops.push(Operand::Local(v.payload));
    }

    fn lower_direct_call(
        &mut self,
        fid: MirFuncId,
        type_args: &[ValueLocal],
        arg_ops: &[MOp],
        tail: Option<(&Place, MirBlockId)>,
    ) -> R<Option<Val>> {
        let (_, lf) = self.m.program.func(fid);
        if let MirFunctionKind::Builtin { .. } = &lf.body.kind {
            let mut vals = Vec::new();
            for o in arg_ops {
                vals.push(self.lower_operand(o)?);
            }
            return Ok(self
                .lower_direct_call_values(fid, type_args, &vals, tail)?
                .map(Val::Boxed));
        }
        // Inline trivial single-op `baml.*` stdlib wrappers directly at the call site.
        if let Some(method) = classify_stdlib_inline_method(self.m.program, fid) {
            match (method, arg_ops) {
                (StdlibInlineMethod::ArrayLength, [a]) => {
                    let v = self.lower_operand(a)?;
                    if matches!(self.static_operand_ty(a), Some(RuntimeTy::List(_))) {
                        self.push_ptr(v);
                        self.i(I::I64Load(mem(u32_of(ARRAY_LEN_OFFSET), 3)));
                        return Ok(Some(Val::Int(self.pop_i64())));
                    }
                    return Ok(Some(Val::Int(self.len_i64(v))));
                }
                (StdlibInlineMethod::MapLength, [m]) => {
                    let v = self.lower_operand(m)?;
                    if matches!(self.static_operand_ty(m), Some(RuntimeTy::Map { .. })) {
                        self.push_ptr(v);
                        self.i(I::I64Load32U(mem(u32_of(MAP_LEN_OFFSET), 2)));
                        return Ok(Some(Val::Int(self.pop_i64())));
                    }
                    return Ok(Some(Val::Int(self.len_i64(v))));
                }
                (StdlibInlineMethod::Uint8ArrayLength, [b]) => {
                    let v = self.lower_operand(b)?;
                    return Ok(Some(Val::Int(self.len_i64(v))));
                }
                (StdlibInlineMethod::StringLength, [s]) => {
                    let v = self.lower_operand(s)?;
                    let r = self.rt_nocheck(RtImport::StringLen, &[A::V(v)])[0];
                    return Ok(Some(Val::Int(r)));
                }
                (StdlibInlineMethod::ArrayPush, [a, item]) => {
                    let arr = self.lower_operand(a)?;
                    let it = self.lower_operand(item)?;
                    let known_list = matches!(self.static_operand_ty(a), Some(RuntimeTy::List(_)));
                    let needs_barrier = !matches!(
                        self.static_operand_ty(item),
                        Some(RuntimeTy::Int | RuntimeTy::Bool | RuntimeTy::Float | RuntimeTy::Null)
                    );
                    return Ok(Some(Val::Boxed(self.array_push_fast(
                        arr,
                        it,
                        false,
                        known_list,
                        needs_barrier,
                    )?)));
                }
                (StdlibInlineMethod::ArrayAt, [a, idx]) => {
                    let arr = self.lower_operand(a)?;
                    let i = self.eval_i64(idx)?;
                    return Ok(Some(Val::Boxed(self.array_at_fast(arr, i))));
                }
                (StdlibInlineMethod::MapHas, [m, k])
                    if is_prim_map_access(self.static_operand_ty(m), self.static_operand_ty(k)) =>
                {
                    let mv = self.lower_operand(m)?;
                    let kv = self.lower_operand(k)?;
                    let r = self.rt_nocheck(RtImport::MapHasPrim, &[A::W, A::V(mv), A::V(kv)])[0];
                    self.get(r);
                    self.i64c(0);
                    self.i(I::I64Ne);
                    return Ok(Some(Val::Bool(self.pop_i32())));
                }
                (StdlibInlineMethod::MapIndex, [m, k])
                    if is_prim_map_access(self.static_operand_ty(m), self.static_operand_ty(k)) =>
                {
                    let mv = self.lower_operand(m)?;
                    let kv = self.lower_operand(k)?;
                    return Ok(Some(Val::Boxed(self.rt_out_check(
                        RtImport::MapGetPrim,
                        &[A::W, A::V(mv), A::V(kv)],
                    )?)));
                }
                (StdlibInlineMethod::MapSet, [m, k, v])
                    if is_prim_map_access(self.static_operand_ty(m), self.static_operand_ty(k)) =>
                {
                    let mv = self.lower_operand(m)?;
                    let kv = self.lower_operand(k)?;
                    let vv = self.lower_operand(v)?;
                    return Ok(Some(Val::Boxed(self.rt_out_check(
                        RtImport::MapSetPrim,
                        &[A::W, A::V(mv), A::V(kv), A::V(vv)],
                    )?)));
                }
                _ => {}
            }
        }
        let callee = self.compiled_callee(fid)?;
        let mut evaluated = Vec::new();
        let mut omitted = None;
        for i in 0..callee.arity() {
            let abi = callee.param_abis[i];
            let Some(op) = arg_ops.get(i) else {
                if abi != CallValAbi::Boxed {
                    return Err(self.unsupported(
                        "Terminator::Call",
                        format!(
                            "omitted argument {i} for unboxed parameter of `{}`",
                            callee.display_name
                        ),
                    ));
                }
                let o = *omitted.get_or_insert_with(|| {
                    self.const_val(i64::from(TruncatedTypeTag::OMITTED.raw()), 0)
                });
                evaluated.push(Val::Boxed(o));
                continue;
            };
            evaluated.push(match abi {
                CallValAbi::Boxed => Val::Boxed(self.lower_operand(op)?),
                CallValAbi::Int => Val::Int(self.eval_i64(op)?),
                CallValAbi::Float => Val::Float(self.eval_f64(op)?),
                CallValAbi::Bool => Val::Bool(self.eval_bool(op)?),
            });
        }
        let mut ops = Vec::new();
        if callee.is_closure() {
            ops.push(Operand::I32(0));
        }
        for t in self.padded_type_args(callee, type_args)? {
            Self::push_val_args(&mut ops, t);
        }
        for v in evaluated {
            match v {
                Val::Boxed(b) => Self::push_val_args(&mut ops, b),
                Val::Int(l) | Val::Float(l) | Val::Bool(l) => ops.push(Operand::Local(l)),
            }
        }
        self.emit_baml_call(callee, ops, tail)
    }

    fn compiled_callee(&self, fid: MirFuncId) -> R<&'a CompiledFuncSpec> {
        let reach = self.m.reach;
        let cfid = reach.compiled_func_id(fid).ok_or_else(|| {
            self.unsupported(
                "Terminator::Call",
                format!("callee FuncId({}) missing from reachable set", fid.raw()),
            )
        })?;
        Ok(&reach.funcs[cfid.as_usize()])
    }

    /// A direct call with already-boxed arguments.
    pub(crate) fn lower_direct_call_values(
        &mut self,
        fid: MirFuncId,
        type_args: &[ValueLocal],
        vals: &[ValueLocal],
        tail: Option<(&Place, MirBlockId)>,
    ) -> R<Option<ValueLocal>> {
        let program = self.m.program;
        let (_, lf) = program.func(fid);
        if self.m.is_foreign_func(fid)
            && !matches!(
                self.m.reach.builtins.get(&fid),
                Some(
                    BuiltinCallee::NativeIntrinsic
                        | BuiltinCallee::ReflectRenderCause
                        | BuiltinCallee::LogEmit
                )
            )
        {
            let fn_idx = self.foreign_func_entry_idx(fid);
            let (ta_ptr, ta_len) = if type_args.is_empty() {
                (Operand::I32(0), Operand::I32(0))
            } else {
                (
                    self.val_slice(type_args),
                    Operand::I32(len32(type_args.len())),
                )
            };
            return Ok(Some(self.call_trampoline(fn_idx, vals, ta_ptr, ta_len)?));
        }
        match &lf.body.kind {
            MirFunctionKind::Bytecode(_) => {
                let callee = self.compiled_callee(fid)?;
                let mut ops = Vec::new();
                if callee.is_closure() {
                    ops.push(Operand::I32(0));
                }
                for t in self.padded_type_args(callee, type_args)? {
                    Self::push_val_args(&mut ops, t);
                }
                let omitted = self.const_val(i64::from(TruncatedTypeTag::OMITTED.raw()), 0);
                for i in 0..callee.arity() {
                    let abi = callee.param_abis[i];
                    let Some(&v) = vals.get(i) else {
                        if abi != CallValAbi::Boxed {
                            return Err(self.unsupported(
                                "Terminator::Call",
                                format!(
                                    "omitted argument {i} for unboxed parameter of `{}`",
                                    callee.display_name
                                ),
                            ));
                        }
                        Self::push_val_args(&mut ops, omitted);
                        continue;
                    };
                    match abi {
                        CallValAbi::Boxed => Self::push_val_args(&mut ops, v),
                        CallValAbi::Int => ops.push(Operand::Local(v.payload)),
                        CallValAbi::Float => {
                            self.get(v.payload);
                            self.i(I::F64ReinterpretI64);
                            ops.push(Operand::Local(self.pop_f64()));
                        }
                        CallValAbi::Bool => {
                            self.get(v.payload);
                            self.i(I::I32WrapI64);
                            ops.push(Operand::Local(self.pop_i32()));
                        }
                    }
                }
                Ok(self
                    .emit_baml_call(callee, ops, tail)?
                    .map(|v| self.boxed(v)))
            }
            MirFunctionKind::Builtin { .. } => {
                let Some(callee) = self.m.reach.builtins.get(&fid) else {
                    return Err(self.unsupported(
                        "BuiltinCall",
                        format!(
                            "builtin FuncId({}) (`{:?}`) missing from reach.builtins",
                            fid.raw(),
                            lf.key
                        ),
                    ));
                };
                match callee {
                    BuiltinCallee::NativeIntrinsic => {
                        self.lower_reflect_call_any(type_args, vals).map(Some)
                    }
                    BuiltinCallee::ReflectRenderCause => {
                        let Some(&val) = vals.first() else {
                            return Err(self
                                .unsupported("reflect._render_cause", "missing `value` argument"));
                        };
                        self.resumable_op(RtImport::ValueToString, &[A::W, A::V(val)])
                            .map(Some)
                    }
                    BuiltinCallee::LogEmit => {
                        let ptr = if vals.is_empty() {
                            Operand::I32(0)
                        } else {
                            self.val_slice(vals)
                        };
                        self.resumable_op(
                            RtImport::LogEmit,
                            &[A::W, A::P(ptr), A::P(Operand::I32(len32(vals.len())))],
                        )
                        .map(Some)
                    }
                    BuiltinCallee::Rust(spec) => {
                        self.lower_bep092_call(spec, type_args, vals).map(Some)
                    }
                    BuiltinCallee::UnmappedRust => Err(self.unsupported(
                        "Bep092RustCall",
                        format!(
                            "BEP-092 rust function FuncId({}) has unsupported key `{:?}`",
                            fid.raw(),
                            lf.key
                        ),
                    )),
                    BuiltinCallee::Unimplemented(sym)
                        if self.m.reach.raw_bytes.get(sym.as_bytes()).is_none() =>
                    {
                        Err(self.unsupported(
                            "BuiltinCall",
                            format!(
                                "unregistered builtin panic symbol for FuncId({}) (`{:?}`)",
                                fid.raw(),
                                lf.key
                            ),
                        ))
                    }
                    BuiltinCallee::Unimplemented(sym) => {
                        self.unimplemented_native_stdlib(sym).map(Some)
                    }
                }
            }
        }
    }

    /// `baml_rt_unimplemented_native_stdlib(name)`: raises an exception.
    pub(crate) fn unimplemented_native_stdlib(&mut self, name: &str) -> R<ValueLocal> {
        let a = self.raw_bytes_operand(name.as_bytes())?;
        self.rt_out_check(
            RtImport::UnimplementedNativeStdlib,
            &[A::W, A::P(a), A::P(Operand::I32(len32(name.len())))],
        )
    }

    fn lower_reflect_call_any(
        &mut self,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
    ) -> R<ValueLocal> {
        let (Some(&f), Some(&map)) = (args.first(), args.get(1)) else {
            return Err(self.unsupported("reflect.call_any", "missing callee or args argument"));
        };
        let expected = match type_args.first() {
            Some(&t) => t,
            None => self.unknown_type_val(),
        };
        let ret = self
            .prepare_and_call_trampoline(RtImport::CallAnyPrepare, &[A::W, A::V(f), A::V(map)])?;
        self.rt_check(
            RtImport::CallAnyCheckRet,
            &[A::W, A::V(ret), A::V(expected)],
        )?;
        Ok(ret)
    }

    fn lower_bep092_call(
        &mut self,
        spec: &'a Bep092RustFnSpec,
        type_args: &[ValueLocal],
        args: &[ValueLocal],
    ) -> R<ValueLocal> {
        let Some(&import) = self.m.named_imports.get(&spec.symbol_name) else {
            return Err(self.unsupported("Bep092RustCall", "BEP-092 import not declared"));
        };
        let argv_of =
            |s: &mut Self, type_arity: usize, return_type: Option<&TyTemplate>| -> R<Operand> {
                if type_args.len() < type_arity {
                    return Err(s.unsupported(
                    "Bep092TypeArgs",
                    format!(
                        "call to `{}` passed {} type argument(s), expected at least {type_arity}",
                        spec.symbol_name,
                        type_args.len()
                    ),
                ));
                }
                let mut argv = args.to_vec();
                argv.extend_from_slice(&type_args[..type_arity]);
                if let Some(ty) = return_type {
                    argv.push(s.eval_callee_ty_template(ty, &type_args[..type_arity])?);
                }
                Ok(s.val_slice(&argv))
            };
        match &spec.abi {
            RustCallAbi::BareScalar {
                params,
                ret,
                catch_unwind,
            } => {
                let mut ops = Vec::with_capacity(usize::from(*catch_unwind) + params.len());
                if *catch_unwind {
                    ops.push(Operand::Worker);
                }
                for (i, k) in params.iter().enumerate() {
                    let Some(&a) = args.get(i) else {
                        return Err(self.unsupported(
                            "Bep092RustCall",
                            format!(
                                "missing argument {i} for bare-scalar rust fn `{}`",
                                spec.symbol_name
                            ),
                        ));
                    };
                    self.get(a.payload);
                    match k {
                        ScalarAbi::Int => ops.push(Operand::Local(self.pop_i64())),
                        ScalarAbi::Float => {
                            self.i(I::F64ReinterpretI64);
                            ops.push(Operand::Local(self.pop_f64()));
                        }
                        ScalarAbi::Bool => {
                            self.i(I::I32WrapI64);
                            ops.push(Operand::Local(self.pop_i32()));
                        }
                    }
                }
                let result_spec = match ret {
                    Some(ScalarAbi::Int) => ResultSpec::Scalar(ValType::I64),
                    Some(ScalarAbi::Float) => ResultSpec::Scalar(ValType::F64),
                    Some(ScalarAbi::Bool) => ResultSpec::Scalar(ValType::I32),
                    None => ResultSpec::Void,
                };
                let effects = if *catch_unwind {
                    Effects {
                        may_collect: true,
                        may_throw: true,
                        may_suspend: false,
                    }
                } else {
                    Effects::default()
                };
                let r = self.emit_call(Callee::Direct(import), ops, result_spec, effects, None)?;
                Ok(match ret {
                    Some(ScalarAbi::Int) => self.boxed(Val::Int(r[0])),
                    Some(ScalarAbi::Float) => self.boxed(Val::Float(r[0])),
                    Some(ScalarAbi::Bool) => self.boxed(Val::Bool(r[0])),
                    None => self.null_val(),
                })
            }
            RustCallAbi::MarshaledSync {
                type_arity,
                return_type,
            } => {
                let argv = argv_of(self, *type_arity, return_type.as_ref())?;
                let out = self.scratch(16);
                self.zero_frame(out, 16);
                self.emit_call(
                    Callee::Direct(import),
                    vec![Operand::Worker, argv, Operand::FrameAddr(out)],
                    ResultSpec::Void,
                    Effects {
                        may_collect: true,
                        may_throw: true,
                        may_suspend: false,
                    },
                    None,
                )?;
                Ok(self.load_frame_val(out))
            }
            RustCallAbi::Async {
                type_arity,
                return_type,
            } => {
                let argv = argv_of(self, *type_arity, return_type.as_ref())?;
                let op = self.emit_call(
                    Callee::Direct(import),
                    vec![Operand::Worker, argv],
                    ResultSpec::Scalar(ValType::I32),
                    Effects {
                        may_collect: true,
                        may_throw: true,
                        may_suspend: false,
                    },
                    None,
                )?[0];
                let res = self.new_val();
                let fast = self.block();
                let slow = self.block();
                let done = self.block();
                self.br(op, slow, fast);
                self.switch_to(fast);
                let v = self.load_worker_val(OS_WORKER_ASYNC_FAST_RESULT_OFFSET);
                self.assign_val(res, v);
                let n = self.null_val();
                self.store_worker_val(OS_WORKER_ASYNC_FAST_RESULT_OFFSET, n);
                self.goto(done);
                self.switch_to(slow);
                let shielded = i32::from(self.cur_shielded);
                let r = self.rt_check(
                    RtImport::AsyncAwait,
                    &[A::P(Operand::Local(op)), A::P(Operand::I32(shielded))],
                )?;
                self.get(r[0]);
                self.set(res.header);
                self.get(r[1]);
                self.set(res.payload);
                self.goto(done);
                self.switch_to(done);
                Ok(res)
            }
        }
    }
}

/// Whether a `return_call` from `caller` to `callee` stays clear of a V8
/// bug: on arm64, V8's baseline compiler (Liftoff) aborts the process
/// (`Check failed: is_int9(x)` in `PrepareTailCall`) when a tail call needs
/// about 33 or more stack-passed parameter slots more than the caller
/// received. Such calls are emitted as ordinary calls.
///
/// The estimate is conservative in both directions: the callee's stack slots
/// assume few argument registers, the caller's assume many.
fn tail_call_stack_growth_ok(caller: &CompiledFuncSpec, callee: &CompiledFuncSpec) -> bool {
    fn counts(spec: &CompiledFuncSpec) -> (usize, usize) {
        let mut types = vec![ValType::I32];
        for k in super::func::internal_signature(spec).0 {
            k.push_wasm_types(&mut types);
        }
        let fp = types
            .iter()
            .filter(|t| matches!(t, ValType::F32 | ValType::F64))
            .count();
        (types.len() - fp, fp)
    }
    let (caller_gp, caller_fp) = counts(caller);
    let (callee_gp, callee_fp) = counts(callee);
    let callee_stack = callee_gp.saturating_sub(4) + callee_fp.saturating_sub(4);
    let caller_stack = caller_gp.saturating_sub(8) + caller_fp.saturating_sub(8);
    callee_stack <= caller_stack + 24
}
