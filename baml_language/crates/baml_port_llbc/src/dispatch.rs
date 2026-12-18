//! Which trait methods a generic function can reach through the bounds on
//! its type parameters. A caller that hands it an impl depends on those
//! methods of the impl, not on the rest.

use crate::cx::Cx;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    FnPtr, FnPtrKind, FunDecl, FunDeclId, GenericArgs, TraitDeclId, TraitMethodId, TraitRef,
    TraitRefKind,
};
use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// A method of a trait, or any of them.
type Method = (TraitDeclId, Option<TraitMethodId>);

/// What the body of one function calls.
#[derive(PartialEq)]
pub(crate) struct Calls {
    /// The functions it names.
    named: Vec<FunDeclId>,
    /// The methods it calls through a bound.
    bound: BTreeSet<Method>,
}

impl Calls {
    pub(crate) fn of(cx: &Cx, d: &FunDecl) -> Self {
        let mut named = vec![];
        d.body.visit_once(|g: &FunDeclId| named.push(*g));
        let mut bound = BTreeSet::new();
        d.body.visit_once(|p: &FnPtr| match &*p.kind {
            FnPtrKind::Trait(tref, m) if is_bound(tref) => {
                bound.insert((trait_of(tref), Some(*m)));
            }
            FnPtrKind::Trait(..) => {}
            // What a function without a body does with a bound is unknown.
            FnPtrKind::Fun(id) if !has_body(cx, *id) => {
                p.generics.visit_once(|g: &GenericArgs| {
                    let trefs = g.trait_refs.iter().map(|t| &t.0.skip_binder);
                    let bounds = trefs.filter(|t| is_bound(t));
                    bound.extend(bounds.map(|t| (trait_of(t), None)));
                });
            }
            FnPtrKind::Fun(_) => {}
        });
        Calls { named, bound }
    }
}

/// The methods each function, or what it calls, calls through a bound, by
/// the function's index. Functions that call each other share a set, and so
/// does a function that only adds to what one callee reaches.
#[derive(Default)]
pub(crate) struct Dispatch(Vec<Option<Rc<BTreeSet<Method>>>>);

impl Dispatch {
    /// Whether `f`, or what it calls, can call the method `m` of an impl of
    /// `t` it is given.
    pub(crate) fn can_call(&self, cx: &Cx, f: FunDeclId, t: TraitDeclId, m: TraitMethodId) -> bool {
        if !has_body(cx, f) {
            return true;
        }
        let reached = self.0.get(f.index()).and_then(Option::as_ref);
        reached.is_some_and(|r| r.contains(&(t, None)) || r.contains(&(t, Some(m))))
    }

    /// What each function reaches, given the `calls` of each: the functions
    /// it names, and what it calls through a bound, which can run the bodies
    /// of every impl of the method.
    pub(crate) fn new(cx: &Cx, calls: &HashMap<FunDeclId, Calls>) -> Self {
        let mut bodies: HashMap<(TraitDeclId, TraitMethodId), Vec<FunDeclId>> = HashMap::new();
        for imp in &cx.k.trait_impls {
            for (m, f) in imp.methods.iter_enumerated() {
                let key = (imp.impl_trait.id, m);
                bodies.entry(key).or_default().push(f.skip_binder.id);
            }
        }
        // A node for each index a function can have, so a node's index is
        // its function's.
        let slots = cx.k.fun_decls.slot_count();
        let mut graph: DiGraph<(), (), u32> = DiGraph::with_capacity(slots, 0);
        for _ in 0..slots {
            graph.add_node(());
        }
        let node = |f: FunDeclId| (f.index() < slots).then(|| NodeIndex::new(f.index()));
        for d in cx.k.fun_decls.iter() {
            let (f, Some(calls)) = (NodeIndex::new(d.def_id.index()), calls.get(&d.def_id)) else {
                continue;
            };
            for g in calls.named.iter().filter_map(|g| node(*g)) {
                graph.add_edge(f, g, ());
            }
            for &(t, m) in &calls.bound {
                if let Some(m) = m {
                    let bodies = bodies.get(&(t, m)).into_iter().flatten();
                    for g in bodies.filter_map(|g| node(*g)) {
                        graph.add_edge(f, g, ());
                    }
                }
            }
        }
        // Tarjan's algorithm gives each group of functions that call each other
        // after every group it calls.
        let groups = tarjan_scc(&graph);
        let mut group_of: Vec<usize> = vec![0; slots];
        let mut sets: Vec<Rc<BTreeSet<Method>>> = Vec::with_capacity(groups.len());
        for (i, group) in groups.iter().enumerate() {
            for f in group {
                group_of[f.index()] = i;
            }
            let callees: BTreeSet<usize> = group
                .iter()
                .flat_map(|&f| graph.neighbors(f))
                .map(|g| group_of[g.index()])
                .filter(|&j| j != i)
                .collect();
            let own = group
                .iter()
                .filter_map(|f| calls.get(&FunDeclId::new(f.index())));
            let mut set: BTreeSet<Method> = own.flat_map(|c| c.bound.iter().copied()).collect();
            for &j in &callees {
                set.extend(sets[j].iter().copied());
            }
            let same = callees.iter().find(|&&j| sets[j].len() == set.len());
            sets.push(match same {
                Some(&j) => sets[j].clone(),
                None => Rc::new(set),
            });
        }
        let mut reached = vec![None; slots];
        for d in cx.k.fun_decls.iter() {
            let f = d.def_id.index();
            reached[f] = Some(sets[group_of[f]].clone());
        }
        Dispatch(reached)
    }
}

fn has_body(cx: &Cx, f: FunDeclId) -> bool {
    cx.k.fun_decls
        .get(f)
        .is_some_and(|d| matches!(d.body, charon_lib::ast::Body::Structured(_)))
}

fn is_bound(t: &TraitRef) -> bool {
    !matches!(t.kind, TraitRefKind::TraitImpl(_))
}

fn trait_of(t: &TraitRef) -> TraitDeclId {
    t.trait_decl_ref.id
}
