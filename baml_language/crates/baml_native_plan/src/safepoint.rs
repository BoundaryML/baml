//! Safepoint instrumentation analysis for a single MIR function.

use baml_bcu::mir::{MirFunctionBody, Terminator};
use rustc_hash::FxHashSet;

/// Computed safepoint instrumentation plan for a single MIR function.
#[derive(Debug, Clone)]
pub struct SafepointPlan {
    /// Emit a prologue stack-limit/safepoint check (skipped only for tiny pure
    /// leaf functions whose reachable blocks contain no calls and no loops).
    pub needs_prologue_check: bool,
    /// All reachable cycle-closing loop backedges `(src_bb, target_bb)` requiring
    /// an unconditional preemption/safepoint poll.
    pub backedge_poll_edges: FxHashSet<(usize, usize)>,
}

/// Returns `true` if a MIR terminator performs a function/async/heap call.
pub fn terminator_is_call(term: &Terminator) -> bool {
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

/// Analyzes `body` from `body.entry` to decide whether a function-prologue
/// stack-limit/safepoint check is needed and collects every reachable loop
/// backedge requiring a preemption poll.
pub fn analyze_safepoint_points(body: &MirFunctionBody) -> SafepointPlan {
    let n = body.blocks.len();
    if n == 0 || body.entry.0 >= n {
        return SafepointPlan {
            needs_prologue_check: false,
            backedge_poll_edges: FxHashSet::default(),
        };
    }

    let mut succs: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (idx, bb) in body.blocks.iter().enumerate() {
        if let Some(term) = &bb.terminator {
            succs[idx].extend(term.successors().into_iter().map(|b| b.0));
        }
        if let Some(u) = bb.unwind
            && !succs[idx].contains(&u.0)
        {
            succs[idx].push(u.0);
        }
    }

    // DFS from entry: detect all cycle-closing backedges `(src, target)` and
    // track whether any reachable block performs a call.
    let mut color = vec![0u8; n]; // 0 = unvisited, 1 = active on stack, 2 = finished
    let mut backedge_poll_edges = FxHashSet::default();
    let mut any_call = false;
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let entry = body.entry.0;
    color[entry] = 1;
    if body.blocks[entry]
        .terminator
        .as_ref()
        .is_some_and(terminator_is_call)
    {
        any_call = true;
    }
    stack.push((entry, 0));

    while let Some((u, next_i)) = stack.pop() {
        if next_i < succs[u].len() {
            stack.push((u, next_i + 1));
            let v = succs[u][next_i];
            if v < n {
                match color[v] {
                    0 => {
                        color[v] = 1;
                        if body.blocks[v]
                            .terminator
                            .as_ref()
                            .is_some_and(terminator_is_call)
                        {
                            any_call = true;
                        }
                        stack.push((v, 0));
                    }
                    1 => {
                        backedge_poll_edges.insert((u, v));
                    }
                    _ => {}
                }
            }
        } else {
            color[u] = 2;
        }
    }

    let has_loop = !backedge_poll_edges.is_empty();
    SafepointPlan {
        needs_prologue_check: any_call || has_loop,
        backedge_poll_edges,
    }
}
