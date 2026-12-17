//! Remembers what a function's body says about the boundary, from one set of
//! bound types to the next.

use crate::cx::Cx;
use crate::inst::TypeInst;
use charon_lib::ast::{
    AstVisitable, FunDecl, FunDeclId, TraitImplId, TranslatedCrate, Ty, TyKind, TypeDeclId,
};
use fixedbitset::FixedBitSet;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

/// Which of the types a function can see are bound, by number, and which are
/// plain. Nothing else that its scan depends on changes.
type Seen = (Vec<usize>, FixedBitSet);

/// What `S` a scan of each function gave for what it saw.
pub(crate) struct Scans<S> {
    state: RefCell<State<S>>,
}

struct State<S> {
    /// The types that the fields of each type name, and its impls' associated
    /// types.
    named: Option<Rc<BTreeMap<TypeDeclId, Vec<TypeDeclId>>>>,
    /// The types each function can see.
    visible: BTreeMap<FunDeclId, Rc<FixedBitSet>>,
    numbers: BTreeMap<TypeInst, usize>,
    scans: BTreeMap<FunDeclId, BTreeMap<Seen, Rc<S>>>,
}

impl<S> Default for State<S> {
    fn default() -> Self {
        State {
            named: None,
            visible: BTreeMap::new(),
            numbers: BTreeMap::new(),
            scans: BTreeMap::new(),
        }
    }
}

impl<S> Default for Scans<S> {
    fn default() -> Self {
        Scans {
            state: RefCell::default(),
        }
    }
}

/// The types that are bound or plain at one time.
pub(crate) struct Types {
    bound: Vec<(TypeDeclId, usize)>,
    plain: FixedBitSet,
}

impl<S> Scans<S> {
    pub(crate) fn types<'a>(
        &self,
        bound: impl Iterator<Item = &'a TypeInst>,
        plain: impl Iterator<Item = &'a TypeDeclId>,
    ) -> Types {
        let numbers = &mut self.state.borrow_mut().numbers;
        let number = |t: &TypeInst| {
            let next = numbers.len();
            (t.id, *numbers.entry(t.clone()).or_insert(next))
        };
        Types {
            bound: bound.map(number).collect(),
            plain: plain.map(|t| t.index()).collect(),
        }
    }

    /// What `scan` gives for `d`, which it only runs for a set of types it
    /// has not seen.
    pub(crate) fn of(
        &self,
        cx: &Cx,
        d: &FunDecl,
        types: &Types,
        scan: impl FnOnce() -> S,
    ) -> Rc<S> {
        let visible = self.visible(cx.k, d);
        let bound = types.bound.iter().filter(|(t, _)| visible[t.index()]);
        let mut plain = (*visible).clone();
        plain.intersect_with(&types.plain);
        let seen = (bound.map(|(_, n)| *n).collect(), plain);
        let found = |s: &State<S>| s.scans.get(&d.def_id)?.get(&seen).cloned();
        if let Some(found) = found(&self.state.borrow()) {
            return found;
        }
        let new = Rc::new(scan());
        let scans = &mut self.state.borrow_mut().scans;
        let of = scans.entry(d.def_id).or_default();
        of.insert(seen, Rc::clone(&new));
        new
    }

    /// Forgets functions whose bodies changed, and what the types name, as
    /// there are new functions and may be new types.
    pub(crate) fn forget(&mut self, changed: impl Iterator<Item = FunDeclId>) {
        let state = self.state.get_mut();
        state.named = None;
        for f in changed {
            state.visible.remove(&f);
            state.scans.remove(&f);
        }
    }

    fn visible(&self, k: &TranslatedCrate, d: &FunDecl) -> Rc<FixedBitSet> {
        let state = &mut *self.state.borrow_mut();
        if let Some(found) = state.visible.get(&d.def_id) {
            return Rc::clone(found);
        }
        let named = state.named.get_or_insert_with(|| Rc::new(named(k)));
        let mut visible = FixedBitSet::with_capacity(k.type_decls.slot_count());
        let mut work = types_in(k, d);
        while let Some(t) = work.pop() {
            if !visible.put(t.index()) {
                work.extend(named.get(&t).into_iter().flatten());
            }
        }
        let visible = Rc::new(visible);
        state.visible.insert(d.def_id, Rc::clone(&visible));
        visible
    }
}

/// The types `x` names, and those the impls it names do.
fn types_in(k: &TranslatedCrate, x: &impl AstVisitable) -> Vec<TypeDeclId> {
    let mut out = vec![];
    x.dyn_visit(|t: &TypeDeclId| out.push(*t));
    x.dyn_visit(|i: &TraitImplId| {
        if let Some(imp) = k.trait_impls.get(*i) {
            imp.types
                .iter()
                .for_each(|of| of.dyn_visit(|t: &TypeDeclId| out.push(*t)));
        }
    });
    out
}

fn named(k: &TranslatedCrate) -> BTreeMap<TypeDeclId, Vec<TypeDeclId>> {
    let mut out: BTreeMap<TypeDeclId, Vec<TypeDeclId>> = k
        .type_decls
        .iter()
        .map(|d| (d.def_id, types_in(k, d)))
        .collect();
    for imp in &k.trait_impls {
        let of = imp.impl_trait.generics.types.iter().next();
        if let Some(TyKind::Adt(r)) = of.map(Ty::kind) {
            let of = out.entry(r.id).or_default();
            for t in &imp.types {
                of.extend(types_in(k, t));
            }
        }
    }
    for types in out.values_mut() {
        types.sort_unstable();
        types.dedup();
    }
    out
}
