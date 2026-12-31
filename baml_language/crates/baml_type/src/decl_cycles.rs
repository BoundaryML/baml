//! Declaration cycles: the type aliases that name no type
//! ([`find_invalid_alias_cycles`]), over the cycles of any graph ([`cycles`]).

use std::{
    collections::{HashMap, HashSet},
    hash::Hash,
};

use baml_base::graph::cyclic_components;

use crate::{DeclName, Ty};

/// Every alias on a cycle where some alias stands for no finite type.
pub fn find_invalid_alias_cycles(aliases: &HashMap<DeclName, Ty>) -> HashSet<DeclName> {
    let graph = build_alias_graph(aliases);
    let sccs = cycles(&graph);
    let productive = productive_aliases(aliases);

    let mut invalid = HashSet::new();
    for scc in &sccs {
        if !scc.iter().all(|name| productive.contains(name)) {
            for name in scc {
                invalid.insert(name.clone());
            }
        }
    }

    invalid
}

fn build_alias_graph(aliases: &HashMap<DeclName, Ty>) -> HashMap<DeclName, HashSet<DeclName>> {
    aliases
        .iter()
        .map(|(alias_name, ty)| {
            let mut deps = HashSet::new();
            collect_alias_deps(ty, aliases, &mut deps);
            (alias_name.clone(), deps)
        })
        .collect()
}

fn productive_aliases(aliases: &HashMap<DeclName, Ty>) -> HashSet<DeclName> {
    fn productive(ty: &Ty, aliases: &HashMap<DeclName, Ty>, known: &HashSet<DeclName>) -> bool {
        match ty {
            Ty::TypeAlias(qn) => !aliases.contains_key(qn) || known.contains(qn),
            Ty::Union(members) => members.iter().any(|m| productive(m, aliases, known)),
            Ty::Tuple(elements) => elements.iter().all(|e| productive(e, aliases, known)),
            Ty::Never => false,
            _ => true,
        }
    }

    let mut known = HashSet::new();
    loop {
        let found: Vec<DeclName> = aliases
            .iter()
            .filter(|(name, ty)| !known.contains(*name) && productive(ty, aliases, &known))
            .map(|(name, _)| name.clone())
            .collect();
        if found.is_empty() {
            return known;
        }
        known.extend(found);
    }
}

/// Adds each of `aliases` that `ty` names anywhere to `deps`.
fn collect_alias_deps(ty: &Ty, aliases: &HashMap<DeclName, Ty>, deps: &mut HashSet<DeclName>) {
    if let Ty::TypeAlias(name) = ty
        && aliases.contains_key(name)
    {
        deps.insert(name.clone());
    }
    ty.visit_children(&mut |child| collect_alias_deps(child, aliases, deps));
}

/// The cycles of `graph`: every group of nodes that all reach one another,
/// and every node with an edge to itself. Nodes on no cycle are not returned.
/// Each group is sorted, and the groups are in order of their first node. Every
/// edge must lead to a node of the graph.
pub fn cycles<N: Clone + Eq + Hash + Ord>(graph: &HashMap<N, HashSet<N>>) -> Vec<Vec<N>> {
    let mut nodes: Vec<&N> = graph.keys().collect();
    nodes.sort();
    let position: HashMap<&N, usize> = nodes.iter().enumerate().map(|(at, &n)| (n, at)).collect();
    let edges: Vec<Vec<usize>> = nodes
        .iter()
        .map(|&node| graph[node].iter().map(|target| position[target]).collect())
        .collect();
    let mut components = cyclic_components(&edges);
    components.sort();
    components
        .into_iter()
        .map(|component| component.into_iter().map(|at| nodes[at].clone()).collect())
        .collect()
}

#[cfg(test)]
mod tests {
    use baml_base::Name;

    use super::*;

    fn qn(name: &str) -> DeclName {
        crate::test_roots::new(Name::new("test"), vec![], Name::new(name))
    }

    fn type_alias(name: &str) -> Ty {
        Ty::TypeAlias(qn(name))
    }

    #[test]
    fn direct_self_reference_is_recursive() {
        let mut aliases = HashMap::new();
        aliases.insert(
            qn("List"),
            Ty::Union(Box::new([Ty::Null, type_alias("List")])),
        );

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("List"))
        );
    }

    #[test]
    fn non_recursive_alias_is_not_marked() {
        let mut aliases = HashMap::new();
        aliases.insert(qn("MyInt"), Ty::Int);

        assert!(
            !crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("MyInt"))
        );
    }

    #[test]
    fn recursion_through_class_type_arg_is_detected() {
        let mut aliases = HashMap::new();
        aliases.insert(qn("A"), Ty::Class(qn("Box"), Box::new([type_alias("A")])));

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("A")),
            "expected `type A = Box<A>` to be detected as recursive"
        );
    }

    #[test]
    fn recursion_through_interface_type_arg_is_detected() {
        let mut aliases = HashMap::new();
        aliases.insert(
            qn("A"),
            Ty::Interface(qn("BoxLike"), Box::new([type_alias("A")]), Box::new([])),
        );

        assert!(
            crate::ResolvedAliases::from_aliases(aliases.clone())
                .recursive
                .contains(&qn("A")),
            "expected `type A = BoxLike<A>` to be detected as recursive"
        );
    }

    fn tuple(elements: Vec<Ty>) -> Ty {
        Ty::Tuple(elements.into_boxed_slice())
    }

    fn optional(ty: Ty) -> Ty {
        Ty::Union(Box::new([ty, Ty::Null]))
    }

    fn invalid(decls: &[(&str, Ty)]) -> Vec<String> {
        let aliases: HashMap<DeclName, Ty> = decls
            .iter()
            .map(|(name, ty)| (qn(name), ty.clone()))
            .collect();
        let mut names: Vec<String> = find_invalid_alias_cycles(&aliases)
            .iter()
            .map(|name| name.name().to_string())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn tuple_recursion_terminated_by_null_is_valid() {
        assert!(
            invalid(&[("Chain", tuple(vec![Ty::Int, optional(type_alias("Chain"))]))]).is_empty()
        );
        assert!(
            invalid(&[("Chain", optional(tuple(vec![Ty::Int, type_alias("Chain")])))]).is_empty()
        );
        assert!(
            invalid(&[(
                "T",
                tuple(vec![Ty::Int, Ty::List(Box::new(type_alias("T")))])
            )])
            .is_empty()
        );
    }

    #[test]
    fn tuple_recursion_without_a_finite_value_is_invalid() {
        assert_eq!(
            invalid(&[("T", tuple(vec![Ty::Int, type_alias("T")]))]),
            ["T"]
        );
        assert_eq!(
            invalid(&[("Bad", tuple(vec![type_alias("Bad"), optional(Ty::Int)]))]),
            ["Bad"]
        );
        assert_eq!(
            invalid(&[(
                "T",
                tuple(vec![type_alias("T"), Ty::List(Box::new(type_alias("T")))])
            )]),
            ["T"]
        );
    }

    #[test]
    fn mutual_tuple_recursion_through_null_is_valid() {
        assert!(
            invalid(&[
                ("A", tuple(vec![Ty::Int, type_alias("B")])),
                ("B", optional(type_alias("A"))),
            ])
            .is_empty()
        );
        assert_eq!(
            invalid(&[
                ("A", tuple(vec![Ty::Int, type_alias("B")])),
                ("B", tuple(vec![type_alias("A"), Ty::String])),
            ]),
            ["A", "B"]
        );
    }

    #[test]
    fn vacuous_self_member_beside_a_finite_one_is_valid() {
        assert!(invalid(&[("A", optional(type_alias("A")))]).is_empty());
        assert_eq!(invalid(&[("A", type_alias("A"))]), ["A"]);
    }
}
