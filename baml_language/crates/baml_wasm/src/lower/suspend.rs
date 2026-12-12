//! Await, spawn, and the per-function may-suspend analysis.

use baml_bcu::{
    LocalTypeDecl,
    mir::{
        BlockId as MirBlockId, Constant, IntrinsicOp, MirFunctionKind, Operand as MOp, Place,
        Rvalue, StatementKind, Terminator as MirTerminator, TyTemplate,
    },
};
use baml_mir_linker::LinkedMirProgram;
use baml_native_plan::{
    patterns::{TailCallFrame, is_tail_position_call},
    reach::ReachableSet,
    runtime_imports::RtImport,
    safepoint::analyze_safepoint_points,
};
use bex2_abi::{FUTURE_STATE_OFFSET, FUTURE_VALUE_OFFSET};
use bex2_heap_types::FUTURE_READY;
use rustc_hash::FxHashSet;
use wasm_encoder::Instruction as I;

use super::{
    func::{FnCx, R, Val, mem},
    rt::A,
    u32_of,
};
use crate::ir::Operand;

/// The result of [`analyze_may_suspend`].
pub(crate) struct SuspendAnalysis {
    /// Whether each compiled function may suspend.
    pub(crate) may_suspend: Vec<bool>,
    /// For each compiled function, the id of its strongly connected component
    /// in the direct-call graph if that component is recursive (a cycle, or a
    /// function that calls itself), else `u32::MAX`.
    pub(crate) recursive_scc: Vec<u32>,
}

/// Whether each compiled function may suspend. A function may suspend when
/// it awaits, calls something that may suspend (an indirect, virtual, or
/// builtin call, or a direct call to a function that may suspend), runs a
/// resumable runtime operation that can call back into BAML (heap ops, map
/// construction, `log`), or polls for preemption. `forced` holds functions
/// the lowering found to suspend beyond these rules.
///
/// With polls on, a direct tail call to a function of the same recursive
/// component also polls (see `FnCx::emit_baml_call`): tail recursion runs
/// without a loop back edge and without growing the stack, so without that
/// poll it could run forever without yielding. Functions with such a call
/// are marked here, conservatively (the frame conditions of
/// `is_tail_position_call` are not known before lowering).
pub(crate) fn analyze_may_suspend(
    program: &LinkedMirProgram,
    reach: &ReachableSet,
    polls: bool,
    forced: &FxHashSet<usize>,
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
        let mut local = forced.contains(&i);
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
                        if matches!(value, Rvalue::Heap { .. } | Rvalue::Map(..)) {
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
                    | MirTerminator::HeapCall { .. }
                    | MirTerminator::CallValue { .. }
                    | MirTerminator::VirtualCall { .. },
                ) => local = true,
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

/// Strongly connected components of the graph `succ` (Tarjan's algorithm,
/// iterative). Returns each node's component id if the component is recursive
/// (more than one node, or a node with an edge to itself), else `u32::MAX`.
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
    /// `await future`: an inline read of a ready future, else
    /// `baml_rt_await_slow`.
    pub(crate) fn lower_await(
        &mut self,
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
        let t = self.blocks[target.0];
        self.goto(t);
        Ok(())
    }

    /// `spawn plan` through `baml_rt_spawn_plan_direct`.
    pub(crate) fn lower_spawn(&mut self, plan: &MOp, future: &Place, resume: MirBlockId) -> R<()> {
        let pv = self.lower_operand(plan)?;
        let packed = self.plan_packed_slots()?;
        let fut = self.rt_out_check(
            RtImport::SpawnPlanDirect,
            &[A::W, A::V(pv), A::I64(Operand::I64(packed.cast_signed()))],
        )?;
        self.write_place(future, fut)?;
        let t = self.blocks[resume.0];
        self.goto(t);
        Ok(())
    }

    /// A modifier-free `spawn { body }` through `baml_rt_spawn_closure_typed`.
    pub(crate) fn lower_plain_spawn(
        &mut self,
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
        let t = self.blocks[resume.0];
        self.goto(t);
        Ok(())
    }

    /// Slot indexes of `Plan.{body, semaphores, cancel_tokens, root}` packed
    /// into 16-bit lanes.
    fn plan_packed_slots(&self) -> R<u64> {
        let Some(tid) = self.m.reach.concurrency_types.plan_class else {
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
        Ok((slot("body")? & 0xFFFF)
            | ((slot("semaphores")? & 0xFFFF) << 16)
            | ((slot("cancel_tokens")? & 0xFFFF) << 32)
            | ((slot("root")? & 0xFFFF) << 48))
    }
}
