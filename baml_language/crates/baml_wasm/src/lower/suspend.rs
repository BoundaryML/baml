//! Await, spawn, and exact upfront per-function may-suspend analysis.
//!
//! Heap ops and map indexing that can call a user hook are found by
//! [`HookScan`], from the exact `RtImport` effects.

use baml_bcu::mir::{
    BlockId as MirBlockId, Constant, MirFunctionKind, Operand as MOp, Place,
    Terminator as MirTerminator, TyTemplate,
};
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::{
    hook_scan::HookScan,
    patterns::{pack_plan_slots, plan_layout},
    reach::ReachableSet,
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
    /// Functions that can be active more than once in a task: those on a cycle of
    /// direct calls, and those that call a function the analysis cannot name. Every
    /// unbounded call chain goes through them, so they are the ones that suspend
    /// when the engine's stack budget is used up.
    pub(crate) may_recurse: Vec<bool>,
    pub(crate) recursive_scc: Vec<u32>,
}

pub(crate) fn analyze_may_suspend(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    polls: bool,
) -> SuspendAnalysis {
    let n = reach.funcs.len();
    let mut may = vec![false; n];
    let mut recurse = vec![false; n];
    let mut callers: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut callees: Vec<Vec<usize>> = vec![Vec::new(); n];

    for (i, spec) in reach.funcs.iter().enumerate() {
        let body = spec.mir_body(program);
        let hooks = HookScan::of(body);
        let mut local = hooks.may_suspend();
        let mut unknown_callee = hooks.calls_baml;
        if polls
            && !analyze_safepoint_points(body)
                .backedge_poll_edges
                .is_empty()
        {
            local = true;
        }
        for bb in &body.blocks {
            match &bb.terminator {
                Some(MirTerminator::Await { .. }) => local = true,
                Some(MirTerminator::CallValue { .. } | MirTerminator::VirtualCall { .. }) => {
                    local = true;
                    unknown_callee = true;
                }
                Some(MirTerminator::Call { callee, .. }) => match callee {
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
                            }
                        }
                        MirFunctionKind::Builtin { .. } => {
                            local = true;
                            unknown_callee = true;
                        }
                    },
                    _ => {
                        local = true;
                        unknown_callee = true;
                    }
                },
                _ => {}
            }
        }
        may[i] = local;
        recurse[i] = unknown_callee;
    }

    let recursive_scc = recursive_components(&callees);
    for i in 0..n {
        recurse[i] |= recursive_scc[i] != u32::MAX;
        may[i] |= recurse[i];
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
        may_recurse: recurse,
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
        let (_, generics, fields) = plan_layout(self.m.program, self.m.reach).ok_or_else(|| {
            self.unsupported(
                "Terminator::Spawn",
                "`baml.spawn.Plan` class definition or required fields not found in linked program",
            )
        })?;
        Ok(pack_plan_slots(generics, fields))
    }
}
