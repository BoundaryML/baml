//! The two orders of a program's packages, as pure functions over a plain
//! graph: package `i` is index `i`, and `edges[i]` lists the packages it
//! reaches directly. Every consumer that orders packages calls these, so two
//! consumers never disagree about where a package sits or when it
//! initializes.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Where each package sits in a program: every package `prefix` holds
/// first, in index order; then `start` and every package it reaches,
/// breadth-first, each package's edges in the order given (a prefix package
/// is never walked); then every package the walk did not reach, in index
/// order. The answer lists every index once.
pub fn placement_order(
    edges: &[Vec<usize>],
    prefix: impl Fn(usize) -> bool,
    start: Option<usize>,
) -> Vec<usize> {
    let (mut order, mut rest): (Vec<usize>, Vec<usize>) =
        (0..edges.len()).partition(|&i| prefix(i));
    let mut placed = vec![false; edges.len()];
    for &i in &order {
        placed[i] = true;
    }
    let mut seen = vec![false; edges.len()];
    let mut queue: VecDeque<usize> = start.into_iter().collect();
    for &i in &queue {
        seen[i] = true;
    }
    while let Some(next) = queue.pop_front() {
        if placed[next] {
            continue;
        }
        placed[next] = true;
        for &target in &edges[next] {
            if !seen[target] {
                seen[target] = true;
                queue.push_back(target);
            }
        }
        order.push(next);
    }
    rest.retain(|&i| !placed[i]);
    order.extend(rest);
    order
}

/// Two members that reach each other, so neither can initialize after the
/// other: the lower index first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InitCycle {
    pub package: usize,
    pub other: usize,
}

/// The order the `members` initialize in. A member initializes after every
/// member it reaches over the edges, directly or through packages that are
/// not members; among the members free to initialize, the lowest index goes
/// first. That is placement order only when the indices are placement
/// positions, as the linker's are because the driver places packages before
/// linking; a caller that numbers packages otherwise gets ties broken by its
/// own numbering. Reach is
/// taken over every edge, so non-members may reach each other freely; two
/// members that reach each other are an [`InitCycle`], the lowest such
/// package reported with the lowest member it is tied to.
///
/// # Errors
///
/// [`InitCycle`] when two members reach each other.
pub fn init_order(edges: &[Vec<usize>], members: &[usize]) -> Result<Vec<usize>, InitCycle> {
    let reach = |from: usize| -> BTreeSet<usize> {
        let mut reached = BTreeSet::new();
        let mut stack = vec![from];
        while let Some(id) = stack.pop() {
            for &target in &edges[id] {
                if reached.insert(target) {
                    stack.push(target);
                }
            }
        }
        reached
    };
    // Each member's prerequisites: the other members it reaches.
    let prerequisites: BTreeMap<usize, Vec<usize>> = members
        .iter()
        .map(|&id| {
            let reached = reach(id);
            let before = members
                .iter()
                .copied()
                .filter(|&other| other != id && reached.contains(&other))
                .collect();
            (id, before)
        })
        .collect();
    for (&id, before) in &prerequisites {
        if let Some(&other) = before
            .iter()
            .find(|&&other| other > id && prerequisites[&other].contains(&id))
        {
            return Err(InitCycle { package: id, other });
        }
    }

    let mut dependents: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    let mut waiting: BTreeMap<usize, usize> = BTreeMap::new();
    for (&id, before) in &prerequisites {
        waiting.insert(id, before.len());
        for &prerequisite in before {
            dependents.entry(prerequisite).or_default().push(id);
        }
    }
    let mut ready: BTreeSet<usize> = waiting
        .iter()
        .filter(|(_, count)| **count == 0)
        .map(|(&id, _)| id)
        .collect();
    let mut order = Vec::with_capacity(members.len());
    while let Some(id) = ready.pop_first() {
        order.push(id);
        for &dependent in dependents.get(&id).into_iter().flatten() {
            let count = waiting
                .get_mut(&dependent)
                .unwrap_or_else(|| unreachable!("every dependent is a member"));
            *count -= 1;
            if *count == 0 {
                ready.insert(dependent);
            }
        }
    }
    debug_assert_eq!(
        order.len(),
        members.len(),
        "with no two members reaching each other, every member is placed"
    );
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A root that depends on A and B, where A depends on C, and all four
    /// initialize. Placement walks the root first, then its edges in the
    /// order given, so A and B, then C; initialization runs each package
    /// after everything it reaches, ties going to the package placed first:
    /// B, C, A, root. (A depth-first walk would give C, A, B, root.)
    #[test]
    fn four_packages_initialize_b_c_a_root() {
        // Table order deliberately differs from placement: C, B, A, root.
        let (c, b, a, root) = (0, 1, 2, 3);
        let mut table_edges = vec![Vec::new(); 4];
        table_edges[root] = vec![a, b];
        table_edges[a] = vec![c];
        let placement = placement_order(&table_edges, |_| false, Some(root));
        assert_eq!(placement, vec![root, a, b, c]);

        // Edges re-indexed by placement position.
        let position = |table: usize| placement.iter().position(|&p| p == table).unwrap();
        let edges: Vec<Vec<usize>> = placement
            .iter()
            .map(|&table| table_edges[table].iter().map(|&t| position(t)).collect())
            .collect();
        let members: Vec<usize> = (0..placement.len()).collect();
        let order: Vec<usize> = init_order(&edges, &members)
            .unwrap()
            .into_iter()
            .map(|p| placement[p])
            .collect();
        assert_eq!(order, vec![b, c, a, root]);
    }
}
