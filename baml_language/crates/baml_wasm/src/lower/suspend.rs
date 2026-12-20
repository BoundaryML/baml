//! Await, spawn, and exact upfront per-function may-suspend analysis.
//!
//! Scans `Place::Index` upfront (so map indexing that calls user `hash`/`eq`
//! hooks is detected on the first pass — eliminating v1's whole-module retry
//! loop!) and inspects exact `RtImport` effects for `Rvalue::Heap`,
//! `Terminator::HeapCall`, and `MirFunctionKind::Builtin`.

use baml_bcu::{
    LocalTypeDecl,
    mir::{
        BlockId as MirBlockId, Constant, IntrinsicOp, MirFunctionBody, MirFunctionKind,
        Operand as MOp, Place, Rvalue, StatementKind, Terminator as MirTerminator, TyTemplate,
    },
};
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::{
    heap_ops::{HeapLowering, Lowering},
    patterns::{TailCallFrame, is_tail_position_call},
    reach::{NamedType, ReachableSet},
    runtime_imports::RtImport,
    safepoint::analyze_safepoint_points,
};
use bex2_abi::{FUTURE_STATE_OFFSET, FUTURE_VALUE_OFFSET};
use bex2_heap_types::FUTURE_READY;
use wasm_encoder::Instruction as I;

use super::{
    func::{FnCx, R, Val, mem},
    rt::A,
    u32_of,
};
use crate::ir::Operand;

pub(crate) struct SuspendAnalysis {
    pub(crate) may_suspend: Vec<bool>,
    pub(crate) recursive_scc: Vec<u32>,
}

/// Checks whether a place (or nested base/index) indexes into a container that
/// may invoke a BAML hook (Map `hash`/`eq`, which runs via `resumable_op`).
fn place_may_suspend(place: &Place) -> bool {
    match place {
        Place::Index { base, kind, .. } => {
            matches!(kind, baml_bcu::mir::IndexKind::Map) || place_may_suspend(base)
        }
        Place::Field { base, .. } => place_may_suspend(base),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => false,
    }
}

fn op_may_suspend(op: &MOp) -> bool {
    match op {
        MOp::Copy(p) | MOp::Move(p) => place_may_suspend(p),
        MOp::Constant(_) => false,
    }
}

fn rvalue_may_suspend(rv: &Rvalue) -> bool {
    match rv {
        Rvalue::Map(_, _, entries) => {
            // Map construction runs `map_set_start` (resumable hook for key hash/eq)
            // whenever non-empty.
            !entries.is_empty()
                || entries
                    .iter()
                    .any(|(k, v)| op_may_suspend(k) || op_may_suspend(v))
        }
        Rvalue::Heap { op, args } => {
            let imp_suspends = match op.lowering() {
                Lowering::Rt { rt, .. } => rt.effects().may_suspend() || rt.effects().calls_baml(),
                Lowering::ArrayAtFast | Lowering::ChannelTryRecv | Lowering::Unimplemented(_) => {
                    false
                }
                Lowering::ChannelSend | Lowering::ChannelRecv | Lowering::ChannelRecvTimeout => {
                    true
                }
            };
            imp_suspends || args.iter().any(op_may_suspend)
        }
        Rvalue::Use(op)
        | Rvalue::Narrow(op)
        | Rvalue::Widen(op)
        | Rvalue::UnaryOp { operand: op, .. }
        | Rvalue::Convert { operand: op, .. }
        | Rvalue::IsTypeTag { operand: op, .. }
        | Rvalue::IsType { operand: op, .. }
        | Rvalue::MakeBoundMethod { receiver: op, .. }
        | Rvalue::VirtualFieldAccess { receiver: op, .. }
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. }
        | Rvalue::SatisfiesBound { ty: op, .. }
        | Rvalue::MakeVirtualBoundMethod { receiver: op, .. } => op_may_suspend(op),
        Rvalue::Take(p)
        | Rvalue::IsOmitted(p)
        | Rvalue::Discriminant(p)
        | Rvalue::TypeTag(p)
        | Rvalue::Len(p) => place_may_suspend(p),
        Rvalue::BinaryOp { left, right, .. } => op_may_suspend(left) || op_may_suspend(right),
        Rvalue::Array(_, ops)
        | Rvalue::ConcatStrings(ops)
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. } => ops.iter().any(op_may_suspend),
        Rvalue::TraceHookSettings { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::CurrentPackage => false,
    }
}

fn body_has_map_place_index(body: &MirFunctionBody) -> bool {
    for bb in &body.blocks {
        for st in &bb.statements {
            match &st.kind {
                StatementKind::Assign { destination, value } => {
                    if place_may_suspend(destination) || rvalue_may_suspend(value) {
                        return true;
                    }
                }
                StatementKind::StoreGlobal { value, .. } => {
                    if op_may_suspend(value) {
                        return true;
                    }
                }
                StatementKind::VirtualFieldStore {
                    receiver, value, ..
                } => {
                    if op_may_suspend(receiver) || op_may_suspend(value) {
                        return true;
                    }
                }
                StatementKind::Intrinsic { args, .. } => {
                    if args.iter().any(op_may_suspend) {
                        return true;
                    }
                }
                StatementKind::FreshCell { .. } | StatementKind::Drop(_) | StatementKind::Nop => {}
            }
        }
        if let Some(term) = &bb.terminator {
            match term {
                MirTerminator::Branch { condition, .. } => {
                    if op_may_suspend(condition) {
                        return true;
                    }
                }
                MirTerminator::Switch { discriminant, .. } => {
                    if op_may_suspend(discriminant) {
                        return true;
                    }
                }
                MirTerminator::Call {
                    callee,
                    args,
                    destination,
                    ..
                } => {
                    if op_may_suspend(callee)
                        || args.iter().any(op_may_suspend)
                        || place_may_suspend(destination)
                    {
                        return true;
                    }
                }
                MirTerminator::Throw { value } => {
                    if op_may_suspend(value) {
                        return true;
                    }
                }
                MirTerminator::Rethrow { value, context } => {
                    if op_may_suspend(value) || op_may_suspend(context) {
                        return true;
                    }
                }
                MirTerminator::NarrowBind {
                    source,
                    destination,
                    ..
                } => {
                    if op_may_suspend(source) || place_may_suspend(&Place::Local(*destination)) {
                        return true;
                    }
                }
                MirTerminator::HeapCall {
                    type_args,
                    args,
                    destination,
                    ..
                } => {
                    if type_args.iter().any(op_may_suspend)
                        || args.iter().any(op_may_suspend)
                        || place_may_suspend(destination)
                    {
                        return true;
                    }
                }
                MirTerminator::Spawn { plan, future, .. }
                    if op_may_suspend(plan) || place_may_suspend(future) =>
                {
                    return true;
                }
                _ => {}
            }
        }
    }
    false
}

/// Computes exact per-function `may_suspend` and recursive call-graph SCCs in a
/// single pass (zero whole-module retry loop).
pub(crate) fn analyze_may_suspend(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    polls: bool,
) -> SuspendAnalysis {
    let n = reach.funcs.len();
    let mut may = vec![false; n];
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut tail_candidates: Vec<(usize, usize)> = Vec::new();
    let any_frame = TailCallFrame {
        has_unwind_handler: false,
        tracks_shield_state: false,
        saves_handling_context: false,
    };

    for (i, spec) in reach.funcs.iter().enumerate() {
        let body = spec.mir_body(program);
        let mut local = body_has_map_place_index(body);
        if polls
            && !analyze_safepoint_points(body)
                .backedge_poll_edges
                .is_empty()
        {
            local = true;
        }
        for bb in &body.blocks {
            for st in &bb.statements {
                match &st.kind {
                    StatementKind::Assign { value, .. } => {
                        if rvalue_may_suspend(value) {
                            local = true;
                        }
                    }
                    StatementKind::Intrinsic {
                        op: IntrinsicOp::Log(_),
                        ..
                    } => local = true,
                    _ => {}
                }
            }
            match &bb.terminator {
                Some(
                    MirTerminator::Await { .. }
                    | MirTerminator::CallValue { .. }
                    | MirTerminator::VirtualCall { .. },
                ) => local = true,
                Some(MirTerminator::HeapCall { op, .. }) => {
                    let susp = match op.lowering() {
                        Lowering::Rt { rt, .. } => {
                            rt.effects().may_suspend() || rt.effects().calls_baml()
                        }
                        Lowering::ArrayAtFast
                        | Lowering::ChannelTryRecv
                        | Lowering::Unimplemented(_) => false,
                        Lowering::ChannelSend
                        | Lowering::ChannelRecv
                        | Lowering::ChannelRecvTimeout => true,
                    };
                    if susp {
                        local = true;
                    }
                }
                Some(MirTerminator::Call {
                    callee,
                    destination,
                    target,
                    ..
                }) => match callee {
                    MOp::Constant(
                        Constant::Function(fid)
                        | Constant::GlobalInitializer(fid)
                        | Constant::GenericFunction { func: fid, .. },
                    ) => match &program.func(*fid).1.body.kind {
                        MirFunctionKind::Bytecode(_) => {
                            if let Some(c) = reach.compiled_func_id(*fid) {
                                let c = c.as_usize();
                                callers[c].push(i);
                                callees[i].push(c);
                                if polls
                                    && is_tail_position_call(
                                        body,
                                        spec,
                                        &reach.funcs[c],
                                        destination,
                                        *target,
                                        any_frame,
                                    )
                                {
                                    tail_candidates.push((i, c));
                                }
                            }
                        }
                        MirFunctionKind::Builtin { .. } => local = true,
                    },
                    _ => local = true,
                },
                _ => {}
            }
        }
        may[i] = local;
    }

    let recursive_scc = recursive_components(&callees);
    for (i, c) in tail_candidates {
        if recursive_scc[i] != u32::MAX && recursive_scc[i] == recursive_scc[c] {
            may[i] = true;
        }
    }

    let mut work: Vec<usize> = (0..n).filter(|&i| may[i]).collect();
    while let Some(f) = work.pop() {
        for &c in &callers[f] {
            if !may[c] {
                may[c] = true;
                work.push(c);
            }
        }
    }
    SuspendAnalysis {
        may_suspend: may,
        recursive_scc,
    }
}

fn recursive_components(succ: &[Vec<usize>]) -> Vec<u32> {
    const UNVISITED: u32 = u32::MAX;
    let n = succ.len();
    let mut index = vec![UNVISITED; n];
    let mut low = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut out = vec![u32::MAX; n];
    let mut next_index = 0u32;
    let mut next_comp = 0u32;
    let mut call: Vec<(usize, usize)> = Vec::new();
    for root in 0..n {
        if index[root] != UNVISITED {
            continue;
        }
        call.push((root, 0));
        index[root] = next_index;
        low[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        while let Some(&mut (v, ref mut ei)) = call.last_mut() {
            if let Some(&w) = succ[v].get(*ei) {
                *ei += 1;
                if index[w] == UNVISITED {
                    index[w] = next_index;
                    low[w] = next_index;
                    next_index += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    call.push((w, 0));
                } else if on_stack[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            call.pop();
            if let Some(&(parent, _)) = call.last() {
                low[parent] = low[parent].min(low[v]);
            }
            if low[v] == index[v] {
                let mut members = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack[w] = false;
                    members.push(w);
                    if w == v {
                        break;
                    }
                }
                let recursive = members.len() > 1 || succ[v].contains(&v);
                if recursive {
                    for w in members {
                        out[w] = next_comp;
                    }
                    next_comp += 1;
                }
            }
        }
    }
    out
}

impl FnCx<'_, '_> {
    /// `await future`: inline read of a ready future, else `baml_rt_await_slow`.
    pub(crate) fn lower_await(
        &mut self,
        bb: usize,
        future: &Place,
        dest: &Place,
        target: MirBlockId,
        shielded: bool,
    ) -> R<()> {
        let fut = self.read_place(future)?;
        let res = self.new_val();
        let fast = self.block();
        let slow = self.block();
        let merge = self.block();
        self.push_ptr(fut);
        self.i(I::I64Load(mem(u32_of(FUTURE_STATE_OFFSET), 3)));
        self.i64c(FUTURE_READY.cast_signed());
        self.i(I::I64Eq);
        self.br_stack(fast, slow);
        self.switch_to(fast);
        let p = self.derived_ptr(fut);
        let v = self.load_val(p, u32_of(FUTURE_VALUE_OFFSET));
        self.assign_val(res, v);
        self.goto(merge);
        self.switch_to(slow);
        let r = self.rt_check(
            RtImport::AwaitSlow,
            &[A::V(fut), A::P(Operand::I32(i32::from(shielded)))],
        )?;
        self.get(r[0]);
        self.set(res.header);
        self.get(r[1]);
        self.set(res.payload);
        self.goto(merge);
        self.switch_to(merge);
        self.write_place(dest, res)?;
        self.jump_mir(bb, target.0);
        Ok(())
    }

    /// `spawn plan` through `baml_rt_spawn_plan_direct`.
    pub(crate) fn lower_spawn(
        &mut self,
        bb: usize,
        plan: &MOp,
        future: &Place,
        resume: MirBlockId,
    ) -> R<()> {
        let pv = self.lower_operand(plan)?;
        let packed = self.plan_packed_slots()?;
        let fut = self.rt_out_check(
            RtImport::SpawnPlanDirect,
            &[A::W, A::V(pv), A::I64(Operand::I64(packed.cast_signed()))],
        )?;
        self.write_place(future, fut)?;
        self.jump_mir(bb, resume.0);
        Ok(())
    }

    /// Modifier-free `spawn { body }` through `baml_rt_spawn_closure_typed`.
    pub(crate) fn lower_plain_spawn(
        &mut self,
        bb: usize,
        body: &MOp,
        ty: Option<&TyTemplate>,
        future: &Place,
        resume: MirBlockId,
    ) -> R<()> {
        let bv = self.lower_operand(body)?;
        let tv = match ty {
            Some(t) => self.eval_ty_template_val(t, "Terminator::Spawn")?,
            None => self.null_val(),
        };
        let fut = self.rt_out_check(RtImport::SpawnClosure, &[A::W, A::V(bv), A::V(tv)])?;
        self.write_place_val(future, Val::Boxed(fut))?;
        self.jump_mir(bb, resume.0);
        Ok(())
    }

    fn plan_packed_slots(&self) -> R<u64> {
        let Some(tid) = self.m.reach.lang.named(NamedType::Plan) else {
            return Err(self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` class definition not found in linked program",
            ));
        };
        let LocalTypeDecl::Class(cls) = &self.m.program.type_def(tid).1.decl else {
            return Err(self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` is not a class declaration",
            ));
        };
        let base = cls.generic_param_count as usize;
        let slot = |name: &str| -> R<u64> {
            cls.fields
                .iter()
                .position(|f| f.name.as_str() == name)
                .map(|i| (base + i) as u64)
                .ok_or_else(|| {
                    self.unsupported(
                        "Terminator::Spawn",
                        format!("field `{name}` missing on `baml.spawn.Plan`"),
                    )
                })
        };
        Ok((slot("body")? & 0xFFF)
            | ((slot("semaphores")? & 0xFFF) << 12)
            | ((slot("cancel_tokens")? & 0xFFF) << 24)
            | ((slot("root")? & 0xFFF) << 36)
            | ((slot("os_thread")? & 0xFFF) << 48))
    }
}
