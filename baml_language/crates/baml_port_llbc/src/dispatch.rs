//! Which trait methods a generic function can reach through the bounds on
//! its type parameters. A caller that hands it an impl depends on those
//! methods of the impl, not on the rest.

use crate::cx::Cx;
use charon_lib::ast::{
    AstVisitable, FnPtr, FnPtrKind, FunDeclId, GenericArgs, TraitDeclId, TraitMethodId, TraitRef,
    TraitRefKind,
};
use std::collections::{BTreeMap, BTreeSet};

/// A method of a trait, or any of them.
type Method = (TraitDeclId, Option<TraitMethodId>);

#[derive(Default)]
struct Mentions {
    fns: BTreeSet<FunDeclId>,
    /// Methods called through a bound.
    methods: BTreeSet<Method>,
}

pub(crate) struct Dispatch<'c, 'a> {
    cx: &'c Cx<'a>,
    mentions: BTreeMap<FunDeclId, Mentions>,
    /// What can run when a method is called through a bound.
    bodies: BTreeMap<(TraitDeclId, TraitMethodId), BTreeSet<FunDeclId>>,
    reached: BTreeMap<FunDeclId, BTreeSet<Method>>,
}

impl<'c, 'a> Dispatch<'c, 'a> {
    pub(crate) fn new(cx: &'c Cx<'a>) -> Self {
        let mut bodies: BTreeMap<_, BTreeSet<FunDeclId>> = BTreeMap::new();
        for imp in &cx.k.trait_impls {
            for (m, f) in imp.methods.iter_enumerated() {
                let key = (imp.impl_trait.id, m);
                bodies.entry(key).or_default().insert(f.skip_binder.id);
            }
        }
        Dispatch {
            cx,
            mentions: BTreeMap::new(),
            bodies,
            reached: BTreeMap::new(),
        }
    }

    fn mentions(&mut self, f: FunDeclId) -> &Mentions {
        let cx = self.cx;
        self.mentions.entry(f).or_insert_with(|| {
            let mut out = Mentions::default();
            let Some(d) = cx.k.fun_decls.get(f) else {
                return out;
            };
            d.body.dyn_visit(|g: &FunDeclId| {
                out.fns.insert(*g);
            });
            d.body.dyn_visit(|p: &FnPtr| match &*p.kind {
                FnPtrKind::Trait(tref, m) if is_bound(tref) => {
                    out.methods.insert((trait_of(tref), Some(*m)));
                }
                FnPtrKind::Trait(..) => {}
                // What a function without a body does with a bound is unknown.
                FnPtrKind::Fun(id) if !has_body(cx, *id) => {
                    p.generics.dyn_visit(|g: &GenericArgs| {
                        let trefs = g.trait_refs.iter().map(|t| &t.0.skip_binder);
                        let bounds = trefs.filter(|t| is_bound(t));
                        out.methods.extend(bounds.map(|t| (trait_of(t), None)));
                    });
                }
                FnPtrKind::Fun(_) => {}
            });
            out
        })
    }

    /// Whether `f`, or what it calls, can call the method `m` of an impl of
    /// `t` it is given.
    pub(crate) fn can_call(&mut self, f: FunDeclId, t: TraitDeclId, m: TraitMethodId) -> bool {
        if !self.reached.contains_key(&f) {
            let reached = self.reach(f);
            self.reached.insert(f, reached);
        }
        let reached = &self.reached[&f];
        !has_body(self.cx, f) || reached.contains(&(t, None)) || reached.contains(&(t, Some(m)))
    }

    fn reach(&mut self, f: FunDeclId) -> BTreeSet<Method> {
        let mut methods = BTreeSet::new();
        let mut seen = BTreeSet::from([f]);
        let mut work = vec![f];
        while let Some(f) = work.pop() {
            let mentions = self.mentions(f);
            let mut next: Vec<FunDeclId> = mentions.fns.iter().copied().collect();
            let new: Vec<Method> = mentions.methods.difference(&methods).copied().collect();
            for (t, m) in new {
                methods.insert((t, m));
                if let Some(m) = m {
                    next.extend(self.bodies.get(&(t, m)).into_iter().flatten());
                }
            }
            work.extend(next.into_iter().filter(|f| seen.insert(*f)));
        }
        methods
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
