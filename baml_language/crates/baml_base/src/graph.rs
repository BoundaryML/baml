/// The strongly connected components of the graph whose node `n` has an edge to
/// each of `edges[n]`: Tarjan's algorithm, iterative. Each component's members
/// are sorted. A component comes after every component it has an edge to.
pub fn strongly_connected_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    const UNSEEN: usize = usize::MAX;
    /// The index of a node whose component is complete: above every other, so
    /// an edge to it lowers no `lowlink`.
    const COMPLETE: usize = usize::MAX - 1;

    let mut index_of = vec![UNSEEN; edges.len()];
    let mut lowlink = vec![0usize; edges.len()];
    let mut next_index = 0usize;
    let mut stack = Vec::new();
    let mut components = Vec::new();
    for start in 0..edges.len() {
        if index_of[start] != UNSEEN {
            continue;
        }
        let mut work = vec![(start, 0usize)];
        while let Some(&mut (node, ref mut edge)) = work.last_mut() {
            if index_of[node] == UNSEEN {
                index_of[node] = next_index;
                lowlink[node] = next_index;
                next_index += 1;
                stack.push(node);
            }
            if let Some(&target) = edges[node].get(*edge) {
                *edge += 1;
                if index_of[target] == UNSEEN {
                    work.push((target, 0));
                } else {
                    lowlink[node] = lowlink[node].min(index_of[target]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[node]);
            }
            if lowlink[node] == index_of[node] {
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    index_of[member] = COMPLETE;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                members.sort_unstable();
                components.push(members);
            }
        }
    }
    components
}

/// The components of [`strongly_connected_components`] that hold a cycle: more
/// than one node, or a node with an edge to itself.
pub fn cyclic_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let mut components = strongly_connected_components(edges);
    components
        .retain(|component| component.len() > 1 || edges[component[0]].contains(&component[0]));
    components
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn components_are_sorted_and_come_after_what_they_lead_to() {
        let edges = [vec![2], vec![0], vec![1, 3], vec![3], vec![0, 5], vec![]];
        assert_eq!(
            strongly_connected_components(&edges),
            [vec![3], vec![0, 1, 2], vec![5], vec![4]]
        );
        assert_eq!(cyclic_components(&edges), [vec![3], vec![0, 1, 2]]);
    }

    #[test]
    fn a_long_chain_does_not_overflow_the_stack() {
        let nodes = 1_000_000;
        let edges: Vec<Vec<usize>> = (0..nodes).map(|node| vec![(node + 1) % nodes]).collect();
        assert_eq!(cyclic_components(&edges).len(), 1);
    }
}
