//! Which trait methods a generic function can reach through the bounds on
//! its type parameters. A caller that hands it an impl depends on those
//! methods of the impl, not on the rest.

use crate::cx::Cx;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    FnPtr, FnPtrKind, FunDeclId, GenericArgs, TraitDeclId, TraitMethodId, TraitRef, TraitRefKind,
};
use petgraph::algo::tarjan_scc;
use petgraph::graphmap::DiGraphMap;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// A method of a trait, or any of them.
type Method = (TraitDeclId, Option<TraitMethodId>);

pub(crate) struct Dispatch<'c, 'a> {
    cx: &'c Cx<'a>,
    /// The methods each function, or what it calls, calls through a bound.
    /// Functions that call each other share a set, and so does a function
    /// that only adds to what one callee reaches.
    reached: Option<HashMap<FunDeclId, Rc<BTreeSet<Method>>>>,
}

impl<'c, 'a> Dispatch<'c, 'a> {
    pub(crate) fn new(cx: &'c Cx<'a>) -> Self {
        Dispatch { cx, reached: None }
    }

    /// Whether `f`, or what it calls, can call the method `m` of an impl of
    /// `t` it is given.
    pub(crate) fn can_call(&mut self, f: FunDeclId, t: TraitDeclId, m: TraitMethodId) -> bool {
        let cx = self.cx;
        if !has_body(cx, f) {
            return true;
        }
        let reached = self.reached.get_or_insert_with(|| reach(cx));
        reached
            .get(&f)
            .is_some_and(|r| r.contains(&(t, None)) || r.contains(&(t, Some(m))))
    }
}

/// The calls of each function: the functions it names, and what it calls
/// through a bound, which can run the bodies of every impl of the method.
fn reach(cx: &Cx) -> HashMap<FunDeclId, Rc<BTreeSet<Method>>> {
    let mut bodies: HashMap<(TraitDeclId, TraitMethodId), Vec<FunDeclId>> = HashMap::new();
    for imp in &cx.k.trait_impls {
        for (m, f) in imp.methods.iter_enumerated() {
            let key = (imp.impl_trait.id, m);
            bodies.entry(key).or_default().push(f.skip_binder.id);
        }
    }
    let mut calls: DiGraphMap<FunDeclId, ()> = DiGraphMap::new();
    let mut own: HashMap<FunDeclId, BTreeSet<Method>> = HashMap::new();
    for d in cx.k.fun_decls.iter() {
        let f = d.def_id;
        calls.add_node(f);
        d.body.visit_once(|g: &FunDeclId| {
            calls.add_edge(f, *g, ());
        });
        let methods = own.entry(f).or_default();
        d.body.visit_once(|p: &FnPtr| match &*p.kind {
            FnPtrKind::Trait(tref, m) if is_bound(tref) => {
                methods.insert((trait_of(tref), Some(*m)));
            }
            FnPtrKind::Trait(..) => {}
            // What a function without a body does with a bound is unknown.
            FnPtrKind::Fun(id) if !has_body(cx, *id) => {
                p.generics.visit_once(|g: &GenericArgs| {
                    let trefs = g.trait_refs.iter().map(|t| &t.0.skip_binder);
                    let bounds = trefs.filter(|t| is_bound(t));
                    methods.extend(bounds.map(|t| (trait_of(t), None)));
                });
            }
            FnPtrKind::Fun(_) => {}
        });
        for &(t, m) in methods.iter() {
            if let Some(m) = m {
                for &g in bodies.get(&(t, m)).into_iter().flatten() {
                    calls.add_edge(f, g, ());
                }
            }
        }
    }
    // Tarjan's algorithm gives each group of functions that call each other
    // after every group it calls.
    let groups = tarjan_scc(&calls);
    let mut group_of: HashMap<FunDeclId, usize> = HashMap::new();
    let mut sets: Vec<Rc<BTreeSet<Method>>> = Vec::with_capacity(groups.len());
    for (i, group) in groups.iter().enumerate() {
        for &f in group {
            group_of.insert(f, i);
        }
        let callees: BTreeSet<usize> = group
            .iter()
            .flat_map(|&f| calls.neighbors(f))
            .map(|g| group_of[&g])
            .filter(|&j| j != i)
            .collect();
        let mut set: BTreeSet<Method> = group
            .iter()
            .flat_map(|f| own.get(f).into_iter().flatten().copied())
            .collect();
        for &j in &callees {
            set.extend(sets[j].iter().copied());
        }
        let same = callees.iter().find(|&&j| sets[j].len() == set.len());
        sets.push(match same {
            Some(&j) => sets[j].clone(),
            None => Rc::new(set),
        });
    }
    group_of
        .into_iter()
        .map(|(f, i)| (f, sets[i].clone()))
        .collect()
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
