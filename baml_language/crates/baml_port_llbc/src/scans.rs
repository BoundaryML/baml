//! Remembers what a function's body says about the boundary, from one set of
//! bound types to the next.

use crate::cx::Cx;
use crate::inst::TypeInst;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    AstVisitable, FunDecl, FunDeclId, TraitImplId, TranslatedCrate, Ty, TyKind, TypeDeclId,
};
use fixedbitset::FixedBitSet;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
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
    /// What each function gives whatever types are bound.
    fixed: BTreeMap<FunDeclId, Rc<Fixed<S>>>,
    /// The types each function can see.
    visible: BTreeMap<FunDeclId, Rc<FixedBitSet>>,
    numbers: BTreeMap<TypeInst, usize>,
    scans: BTreeMap<FunDeclId, BTreeMap<Seen, Rc<S>>>,
}

struct Fixed<S> {
    /// The types the function names, and whether one of them is a handle
    /// whatever is bound.
    types: Vec<TypeDeclId>,
    handle: bool,
    scan: Rc<S>,
}

impl<S> Default for State<S> {
    fn default() -> Self {
        State {
            named: None,
            fixed: BTreeMap::new(),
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
    bound_ids: HashSet<TypeDeclId>,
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
        let bound: Vec<_> = bound.map(number).collect();
        Types {
            bound_ids: bound.iter().map(|(t, _)| *t).collect(),
            bound,
            plain: plain.map(|t| t.index()).collect(),
        }
    }

    /// What a scan of `d` gives: `fixed`, when none of the types `d` names is
    /// a handle, and else what `scan` makes of that. Neither runs again for
    /// the same function and types.
    pub(crate) fn of(
        &self,
        cx: &Cx,
        d: &FunDecl,
        types: &Types,
        fixed: impl FnOnce() -> S,
        scan: impl FnOnce(&S) -> S,
    ) -> Rc<S> {
        let fixed = self.fixed(cx, d, fixed);
        if !fixed.handle && !fixed.types.iter().any(|t| types.bound_ids.contains(t)) {
            return Rc::clone(&fixed.scan);
        }
        let visible = self.visible(cx.k, d.def_id, &fixed.types);
        let bound = types.bound.iter().filter(|(t, _)| visible[t.index()]);
        let mut plain = (*visible).clone();
        plain.intersect_with(&types.plain);
        let seen = (bound.map(|(_, n)| *n).collect(), plain);
        let found = |s: &State<S>| s.scans.get(&d.def_id)?.get(&seen).cloned();
        if let Some(found) = found(&self.state.borrow()) {
            return found;
        }
        let new = Rc::new(scan(&fixed.scan));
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
            state.forget(f);
        }
    }

    /// Forgets the functions that can see one of `of`, and gives them.
    pub(crate) fn forget_types(
        &mut self,
        k: &TranslatedCrate,
        of: &[TypeDeclId],
    ) -> Vec<FunDeclId> {
        let state = self.state.get_mut();
        let named = state.named(k);
        let mut named_by: HashMap<TypeDeclId, Vec<TypeDeclId>> = HashMap::new();
        for (by, types) in &*named {
            for t in types {
                named_by.entry(*t).or_default().push(*by);
            }
        }
        let mut lead_to: HashSet<TypeDeclId> = HashSet::new();
        let mut work = of.to_vec();
        while let Some(t) = work.pop() {
            if lead_to.insert(t) {
                work.extend(named_by.get(&t).into_iter().flatten());
            }
        }
        let seeing = state.fixed.iter().filter(|(_, fixed)| {
            let mut types = fixed.types.iter();
            types.any(|t| lead_to.contains(t))
        });
        let seeing: Vec<FunDeclId> = seeing.map(|(f, _)| *f).collect();
        for f in &seeing {
            state.forget(*f);
        }
        seeing
    }

    fn fixed(&self, cx: &Cx, d: &FunDecl, scan: impl FnOnce() -> S) -> Rc<Fixed<S>> {
        if let Some(found) = self.state.borrow().fixed.get(&d.def_id) {
            return Rc::clone(found);
        }
        let mut types = types_in(cx.k, d);
        types.sort_unstable();
        types.dedup();
        let new = Rc::new(Fixed {
            handle: types.iter().any(|t| crate::os::handle(cx, *t).is_some()),
            types,
            scan: Rc::new(scan()),
        });
        let fixed = &mut self.state.borrow_mut().fixed;
        fixed.insert(d.def_id, Rc::clone(&new));
        new
    }

    /// The types that `f`, which names `types`, can see.
    fn visible(&self, k: &TranslatedCrate, f: FunDeclId, types: &[TypeDeclId]) -> Rc<FixedBitSet> {
        let state = &mut *self.state.borrow_mut();
        if let Some(found) = state.visible.get(&f) {
            return Rc::clone(found);
        }
        let named = state.named(k);
        let mut visible = FixedBitSet::with_capacity(k.type_decls.slot_count());
        let mut work = types.to_vec();
        while let Some(t) = work.pop() {
            if !visible.put(t.index()) {
                work.extend(named.get(&t).into_iter().flatten());
            }
        }
        let visible = Rc::new(visible);
        state.visible.insert(f, Rc::clone(&visible));
        visible
    }
}

impl<S> State<S> {
    fn named(&mut self, k: &TranslatedCrate) -> Rc<BTreeMap<TypeDeclId, Vec<TypeDeclId>>> {
        Rc::clone(self.named.get_or_insert_with(|| Rc::new(named(k))))
    }

    fn forget(&mut self, f: FunDeclId) {
        self.fixed.remove(&f);
        self.visible.remove(&f);
        self.scans.remove(&f);
    }
}

/// The types `x` names, and those the impls it names do.
fn types_in(k: &TranslatedCrate, x: &impl AstVisitable) -> Vec<TypeDeclId> {
    let mut out = vec![];
    x.visit_once(|t: &TypeDeclId| out.push(*t));
    x.visit_once(|i: &TraitImplId| {
        if let Some(imp) = k.trait_impls.get(*i) {
            imp.types
                .iter()
                .for_each(|of| of.visit_once(|t: &TypeDeclId| out.push(*t)));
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
