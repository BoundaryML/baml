//! Remembers what a function's body says about the boundary, from one set of
//! bound types to the next.
//!
//! What is found about a function or a signature depends on which of the
//! types it names are handles and which are plain, and on the same of the
//! types their fields name: it asks about a type by name, or about a field
//! of one. A [`Types`] gives each type one number for all of that, its
//! [`Types::state`], so what was found is looked up by the numbers of the
//! types named and never by the sets themselves.

use crate::cx::Cx;
use crate::inst::TypeInst;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    AstVisitable, FunDecl, FunDeclId, TraitImplId, TranslatedCrate, Ty, TyKind, TypeDeclId,
};
use petgraph::algo::tarjan_scc;
use petgraph::graphmap::DiGraphMap;
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::Rc;

/// What tells one state of the types something can see from another.
pub(crate) type Key = u128;

/// A key of the `parts`: two hashes of them that start differently, so two
/// lists of parts share a key only if both hashes collide.
fn key_of(parts: impl Iterator<Item = u128>) -> Key {
    let mut hashers = [DefaultHasher::new(), DefaultHasher::new()];
    hashers[1].write_u8(1);
    for p in parts {
        for h in &mut hashers {
            p.hash(h);
        }
    }
    u128::from(hashers[0].finish()) << 64 | u128::from(hashers[1].finish())
}

/// What `S` a scan of each function gave for what it saw.
pub(crate) struct Scans<S> {
    state: RefCell<State<S>>,
}

struct State<S> {
    graph: Option<Rc<Graph>>,
    /// What each function gives whatever types are bound.
    fixed: FxHashMap<FunDeclId, Rc<Fixed<S>>>,
    numbers: BTreeMap<TypeInst, usize>,
    scans: FxHashMap<FunDeclId, FxHashMap<Key, Rc<S>>>,
}

/// The types that the fields of each type name, and its impls' associated
/// types.
struct Graph {
    named: BTreeMap<TypeDeclId, Vec<TypeDeclId>>,
    /// The types in groups that name each other, each group after every
    /// group it names.
    groups: Vec<Vec<TypeDeclId>>,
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
            graph: None,
            fixed: FxHashMap::default(),
            numbers: BTreeMap::new(),
            scans: FxHashMap::default(),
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
    bound_ids: FxHashSet<TypeDeclId>,
    /// For each type that is bound or plain, or names one that is, what
    /// tells which of those are.
    states: FxHashMap<TypeDeclId, Key>,
    /// The same, for the types that each can see: those it names, those
    /// they name, and so on.
    seen: FxHashMap<TypeDeclId, Key>,
}

impl Types {
    /// What tells which of `types` and of the types they name are bound, and
    /// which are plain.
    pub(crate) fn state(&self, types: impl Iterator<Item = TypeDeclId> + Clone) -> Key {
        let state = |t: TypeDeclId| self.states.get(&t).copied().unwrap_or(0);
        key_of(types.map(state))
    }

    /// What tells which of the types that `types` can see are bound, and
    /// which are plain.
    pub(crate) fn seen(&self, types: impl Iterator<Item = TypeDeclId> + Clone) -> Key {
        let seen = |t: TypeDeclId| self.seen.get(&t).copied().unwrap_or(0);
        key_of(types.map(seen))
    }
}

impl<S> Scans<S> {
    /// The types that are `bound` or `plain`, or held some `other` way.
    pub(crate) fn types<'a>(
        &self,
        k: &TranslatedCrate,
        bound: impl Iterator<Item = &'a TypeInst>,
        plain: impl Iterator<Item = &'a TypeDeclId>,
        other: impl Iterator<Item = TypeDeclId>,
    ) -> Types {
        let state = &mut *self.state.borrow_mut();
        let graph = state.graph(k);
        let numbers = &mut state.numbers;
        let mut own: FxHashMap<TypeDeclId, Vec<u128>> = FxHashMap::default();
        let mut bound_ids = FxHashSet::default();
        for t in bound {
            let next = numbers.len();
            let n = *numbers.entry(t.clone()).or_insert(next);
            own.entry(t.id).or_default().push(n as u128 + 1);
            bound_ids.insert(t.id);
        }
        for t in plain {
            own.entry(*t).or_default().push(0);
        }
        for t in other {
            own.entry(t).or_default().push(u128::MAX);
        }
        let own: FxHashMap<TypeDeclId, Key> = own
            .into_iter()
            .map(|(t, mut own)| {
                own.sort_unstable();
                own.push(t.index() as u128);
                (t, key_of(own.iter().copied()))
            })
            .collect();
        let mut states: FxHashMap<TypeDeclId, Key> = FxHashMap::default();
        let mut seen: FxHashMap<TypeDeclId, Key> = FxHashMap::default();
        let mut parts: Vec<u128> = vec![];
        for group in &graph.groups {
            for t in group {
                let named = graph.named.get(t).into_iter().flatten();
                parts.extend(own.get(t));
                parts.extend(named.filter_map(|n| own.get(n)));
                if !parts.is_empty() {
                    states.insert(*t, key_of(parts.iter().copied()));
                    parts.clear();
                }
            }
            for t in group {
                let named = graph.named.get(t).into_iter().flatten();
                parts.extend(own.get(t));
                parts.extend(named.filter_map(|n| seen.get(n)));
            }
            if !parts.is_empty() {
                let all = key_of(parts.iter().copied());
                seen.extend(group.iter().map(|t| (*t, all)));
                parts.clear();
            }
        }
        Types {
            bound_ids,
            states,
            seen,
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
        let seen = types.state(fixed.types.iter().copied());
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

    /// What tells which of the types `d` can see are bound and which are
    /// plain, once `d` has a scan.
    pub(crate) fn seen(&self, d: FunDeclId, types: &Types) -> Option<Key> {
        let state = self.state.borrow();
        let fixed = state.fixed.get(&d)?;
        Some(types.state(fixed.types.iter().copied()))
    }

    /// Forgets functions whose bodies changed, and what the types name, as
    /// there are new functions and may be new types.
    pub(crate) fn forget(&mut self, changed: impl Iterator<Item = FunDeclId>) {
        let state = self.state.get_mut();
        state.graph = None;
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
        let graph = state.graph(k);
        let mut named_by: FxHashMap<TypeDeclId, Vec<TypeDeclId>> = FxHashMap::default();
        for (by, types) in &graph.named {
            for t in types {
                named_by.entry(*t).or_default().push(*by);
            }
        }
        let mut lead_to: FxHashSet<TypeDeclId> = FxHashSet::default();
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
        let mut seeing: Vec<FunDeclId> = seeing.map(|(f, _)| *f).collect();
        seeing.sort_unstable();
        for f in &seeing {
            state.forget(*f);
        }
        state.graph = None;
        seeing
    }

    fn fixed(&self, cx: &Cx, d: &FunDecl, scan: impl FnOnce() -> S) -> Rc<Fixed<S>> {
        if let Some(found) = self.state.borrow().fixed.get(&d.def_id) {
            return Rc::clone(found);
        }
        let new = Rc::new(Fixed::new(named(cx, d), scan()));
        let fixed = &mut self.state.borrow_mut().fixed;
        fixed.insert(d.def_id, Rc::clone(&new));
        new
    }

    /// Finds on many threads what [`Self::of`] would for each of `ds` that
    /// it has nothing for yet, so that it then has it. `fresh` makes the
    /// context of a thread.
    pub(crate) fn warm<'k>(
        &self,
        cx: &Cx<'k>,
        fresh: &(dyn Fn() -> Cx<'k> + Sync),
        ds: &[&FunDecl],
        types: &Types,
        fixed: &(dyn Fn(&Cx<'k>, &FunDecl) -> S + Sync),
        scan: &(dyn Fn(&Cx<'k>, &FunDecl, &S) -> S + Sync),
    ) where
        S: Send + Sync,
    {
        let state = &mut *self.state.borrow_mut();
        let unread = |d: &&&FunDecl| !state.fixed.contains_key(&d.def_id);
        let unread: Vec<&FunDecl> = ds.iter().filter(unread).copied().collect();
        let read = crate::par::map(&unread, cx, fresh, &|cx, d| (named(cx, d), fixed(cx, d)));
        for (d, (named, scan)) in unread.iter().zip(read) {
            let fixed = Rc::new(Fixed::new(named, scan));
            state.fixed.insert(d.def_id, fixed);
        }
        let mut unscanned: Vec<(&FunDecl, Key, &S)> = vec![];
        for d in ds {
            let fixed = &state.fixed[&d.def_id];
            if !fixed.handle && !fixed.types.iter().any(|t| types.bound_ids.contains(t)) {
                continue;
            }
            let seen = types.state(fixed.types.iter().copied());
            let known = state.scans.get(&d.def_id);
            if !known.is_some_and(|of| of.contains_key(&seen)) {
                unscanned.push((d, seen, &fixed.scan));
            }
        }
        let scanned = crate::par::map(&unscanned, cx, fresh, &|cx, (d, _, fixed)| {
            scan(cx, d, fixed)
        });
        let keys: Vec<(FunDeclId, Key)> =
            unscanned.iter().map(|(d, k, _)| (d.def_id, *k)).collect();
        for ((f, seen), new) in keys.into_iter().zip(scanned) {
            state.scans.entry(f).or_default().insert(seen, Rc::new(new));
        }
    }
}

impl<S> Fixed<S> {
    fn new((types, handle): (Vec<TypeDeclId>, bool), scan: S) -> Self {
        Fixed {
            types,
            handle,
            scan: Rc::new(scan),
        }
    }
}

/// The types `d` names, and whether one of them is a handle whatever is
/// bound.
fn named(cx: &Cx, d: &FunDecl) -> (Vec<TypeDeclId>, bool) {
    let mut types = types_in(cx.k, d);
    types.sort_unstable();
    types.dedup();
    let handle = types.iter().any(|t| crate::os::handle(cx, *t).is_some());
    (types, handle)
}

impl<S> State<S> {
    fn graph(&mut self, k: &TranslatedCrate) -> Rc<Graph> {
        Rc::clone(self.graph.get_or_insert_with(|| Rc::new(Graph::of(k))))
    }

    fn forget(&mut self, f: FunDeclId) {
        self.fixed.remove(&f);
        self.scans.remove(&f);
    }
}

/// The types `x` names, and those the impls it names do.
pub(crate) fn types_in(k: &TranslatedCrate, x: &impl AstVisitable) -> Vec<TypeDeclId> {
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

impl Graph {
    fn of(k: &TranslatedCrate) -> Self {
        let mut named: BTreeMap<TypeDeclId, Vec<TypeDeclId>> = k
            .type_decls
            .iter()
            .map(|d| (d.def_id, types_in(k, d)))
            .collect();
        for imp in &k.trait_impls {
            let of = imp.impl_trait.generics.types.iter().next();
            if let Some(TyKind::Adt(r)) = of.map(Ty::kind) {
                let of = named.entry(r.id).or_default();
                for t in &imp.types {
                    of.extend(types_in(k, t));
                }
            }
        }
        let mut graph: DiGraphMap<TypeDeclId, ()> = DiGraphMap::new();
        for (t, types) in &mut named {
            types.sort_unstable();
            types.dedup();
            graph.add_node(*t);
            for n in types.iter() {
                graph.add_edge(*t, *n, ());
            }
        }
        // Tarjan's algorithm gives each group after every group it names.
        let groups = tarjan_scc(&graph);
        Graph { named, groups }
    }
}
