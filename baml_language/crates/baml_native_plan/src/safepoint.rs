//! Safepoint placement for a MIR function body.
//!
//! [`analyze_safepoint_points`] decides whether a function needs a prologue
//! check (stack depth and preemption) and which control-flow edges close a
//! loop and therefore need a preemption poll. The analysis reads MIR only.
//! The interprocedural `can_throw` rule in [`crate::reach`] depends on it,
//! because a prologue check can raise `StackOverflow`.

use baml_bcu::mir::{MirFunctionBody, Terminator};
use rustc_hash::FxHashSet;

/// Computed safepoint instrumentation plan for a single MIR function.
pub struct SafepointPlan {
    /// The function needs a prologue check for stack depth and preemption.
    /// Only leaf functions with no calls and no loops skip it. The native
    /// backend compares the frame pointer against `worker.stack_limit`.
    pub needs_prologue_check: bool,
    /// Every loop back edge `(src_bb, target_bb)`. Each one needs an
    /// unconditional preemption poll; the native backend tests
    /// `worker.stack_limit < 0`.
    pub backedge_poll_edges: FxHashSet<(usize, usize)>,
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

/// Analyzes `body` to decide whether a prologue check is needed and collects
/// every loop back edge (found by depth-first search from the entry block,
/// following unwind edges too) for a preemption poll.
pub fn analyze_safepoint_points(body: &MirFunctionBody) -> SafepointPlan {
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
