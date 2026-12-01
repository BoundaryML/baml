//! CFG reachability, cycle detection, and Cooper-Harvey-Kennedy dominators
//! over plain block successor lists.
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::reducible`.

/// The blocks reachable from `entry`, in reverse postorder.
pub(crate) fn reverse_postorder(entry: usize, succs: &[Vec<usize>]) -> Vec<usize> {
    let mut postorder = Vec::with_capacity(succs.len());
    let mut visited = vec![false; succs.len()];
    let mut stack = vec![(entry, 0usize)];
    visited[entry] = true;
    while let Some(&(node, next)) = stack.last() {
        let Some(&succ) = succs[node].get(next) else {
            postorder.push(node);
            stack.pop();
            continue;
        };
        stack.last_mut().expect("non-empty").1 += 1;
        if !visited[succ] {
            visited[succ] = true;
            stack.push((succ, 0));
        }
    }
    postorder.reverse();
    postorder
}

/// Whether the blocks in `rpo` contain a cycle.
pub(crate) fn has_cycle(succs: &[Vec<usize>], rpo: &[usize]) -> bool {
    let mut order = vec![usize::MAX; succs.len()];
    for (i, &node) in rpo.iter().enumerate() {
        order[node] = i;
    }
    rpo.iter()
        .any(|&from| succs[from].iter().any(|&to| order[to] <= order[from]))
}

/// Immediate dominators indexed by block (Cooper, Harvey & Kennedy, "A
/// Simple, Fast Dominance Algorithm"). The entry is its own dominator;
/// unreachable blocks keep `usize::MAX`.
pub(crate) fn immediate_dominators(
    entry: usize,
    succs: &[Vec<usize>],
    rpo: &[usize],
) -> Vec<usize> {
    let n = succs.len();
    let mut order = vec![usize::MAX; n];
    for (i, &node) in rpo.iter().enumerate() {
        order[node] = i;
    }
    let mut preds = vec![Vec::new(); n];
    for &u in rpo {
        for &v in &succs[u] {
            preds[v].push(u);
        }
    }

    let mut idom = vec![usize::MAX; n];
    idom[entry] = entry;
    let intersect = |idom: &[usize], mut a: usize, mut b: usize| {
        while a != b {
            while order[a] > order[b] {
                a = idom[a];
            }
            while order[b] > order[a] {
                b = idom[b];
            }
        }
        a
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &node in rpo.iter().skip(1) {
            let new_idom = preds[node]
                .iter()
                .copied()
                .filter(|&p| idom[p] != usize::MAX)
                .reduce(|a, b| intersect(&idom, a, b))
                .expect("a reachable block has a processed predecessor");
            if idom[node] != new_idom {
                idom[node] = new_idom;
                changed = true;
            }
        }
    }
    idom
}
