//! The functions each function mentions, remembered from one boundary to the
//! next: a body is read again only after it changes.

use crate::boundary::{Overrides, foreign_initializer, in_leaf, is_drop, is_generic};
use crate::cx::Cx;
use crate::dispatch::{Calls, Dispatch};
use crate::inst::{self, FnInst, Inst};
use crate::noted::Noted;
use crate::par;
use crate::specialize::Key;
use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::StatementKind;
use charon_lib::ast::{
    Body, BodyVisitable, FnPtr, FnPtrKind, FunDecl, FunDeclId, GenericArgs, GlobalDeclId, Operand,
    TraitDeclId, TraitImpl, TraitImplId, TraitMethodId, TraitRef, TraitRefKind, TranslatedCrate,
    Ty, TyKind, TypeDeclId, TypeDeclRef, TypeSource, UnsizingMetadata,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

/// A local function's mention of another: the use it makes, when it names
/// one with concrete type arguments.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Use {
    pub caller: FunDeclId,
    pub inst: Option<FnInst>,
    /// The callees the caller passes it to, as a method of an impl, when
    /// that is its only mention: a callee kept in Rust calls it there.
    pub passed_to: Option<BTreeSet<FunDeclId>>,
}

/// A type with a `clone` of the crate's own, which Rust code copies.
pub(crate) struct Copied {
    /// The type, and those of what it holds.
    pub holds: BTreeSet<TypeDeclId>,
    pub clone: FunDeclId,
    /// The functions that copy one.
    pub by: BTreeSet<FunDeclId>,
}

pub(crate) type Dropped = HashMap<Ty, BTreeSet<FunDeclId>>;

/// What the bodies of the crate's functions mention.
#[derive(Clone, Default)]
pub(crate) struct Mentioned {
    /// For each local function, the local functions that mention it: by
    /// calling it, through a closure or trait impl it builds, or through a
    /// global it reads. A call names the use it makes; any other mention of a
    /// generic function could be any use.
    pub uses: Rc<BTreeMap<FunDeclId, BTreeSet<Use>>>,
    /// The functions each one has a use of.
    pub callees: Rc<BTreeMap<FunDeclId, Vec<FunDeclId>>>,
    /// The types that code drops which run a `Drop::drop` of the crate, and
    /// the functions that drop each.
    pub dropped: Rc<Dropped>,
    pub copied: Rc<[Copied]>,
    /// The globals each function names, local or not.
    pub globals: Rc<BTreeMap<FunDeclId, BTreeSet<GlobalDeclId>>>,
    /// Drop glue and each `Drop::drop`.
    pub drops: Rc<BTreeSet<FunDeclId>>,
    /// The local functions of the crates and paths the user keeps in Rust.
    pub leaves: Rc<BTreeSet<FunDeclId>>,
    /// The types functions have raw pointers to.
    pub pointed_to: Rc<BTreeSet<TypeDeclId>>,
    /// The uses of generic types that local functions name.
    pub type_uses: Rc<[TypeDeclRef]>,
    /// How many times a body was read again: all of this is the same when
    /// that is.
    pub version: usize,
}

/// What [`Mentioned`] was when last asked for, and what it was made of.
#[derive(Default)]
pub(crate) struct Mentions {
    state: RefCell<State>,
}

#[derive(Default)]
struct State {
    /// What the body of each function calls, local or not.
    calls: HashMap<FunDeclId, Calls>,
    dispatch: Dispatch,
    /// The types each function has a raw pointer to, and how many have
    /// one to each.
    points_to: HashMap<FunDeclId, BTreeSet<TypeDeclId>>,
    pointing: BTreeMap<TypeDeclId, usize>,
    local: HashMap<FunDeclId, Local>,
    /// The functions whose bodies changed since they were read.
    changed: BTreeSet<FunDeclId>,
    /// The functions that looked for a copy of each generic function, for
    /// a use that had none.
    without_copy: HashMap<FunDeclId, Vec<FunDeclId>>,
    /// The copies there were.
    copies: BTreeSet<Key>,
    run_by_drop: HashMap<Ty, BTreeSet<FunDeclId>>,
    copied_by: BTreeMap<TypeDeclId, BTreeSet<FunDeclId>>,
    type_uses: TypeUses,
    all: Mentioned,
}

/// The uses of generic types that functions name, each kept once.
#[derive(Default)]
struct TypeUses {
    uses: Vec<TypeDeclRef>,
    index: HashMap<TypeDeclRef, usize>,
    /// How many functions name each.
    named_by: Vec<usize>,
}

impl TypeUses {
    /// Counts the uses `refs` that a function names, and says which they
    /// are.
    fn count(&mut self, refs: Vec<TypeDeclRef>) -> Vec<usize> {
        let mut named = BTreeSet::new();
        for r in refs {
            let known = self.index.get(&r).copied();
            named.insert(known.unwrap_or_else(|| {
                self.uses.push(r.clone());
                self.named_by.push(0);
                self.index.insert(r, self.uses.len() - 1);
                self.uses.len() - 1
            }));
        }
        for u in &named {
            self.named_by[*u] += 1;
        }
        named.into_iter().collect()
    }

    /// Takes back the count of the uses a function named.
    fn forget(&mut self, named: &[usize]) {
        for u in named {
            self.named_by[*u] -= 1;
        }
    }

    fn named(&self) -> Vec<TypeDeclRef> {
        let named = self.uses.iter().zip(&self.named_by);
        let named = named.filter(|(_, by)| **by > 0);
        named.map(|(u, _)| u.clone()).collect()
    }
}

/// What one local function mentions.
struct Local {
    found: Rc<Found>,
    /// Which of `found.passed` the callee can call.
    called: Vec<bool>,
    /// What it adds to [`Mentioned::uses`], by callee.
    uses: Vec<(FunDeclId, Vec<Use>)>,
    /// What finding `uses` noted.
    noted: Option<Box<Noted>>,
}

impl Local {
    /// Takes what `f`, which this is of, mentions out of what all do.
    fn forget(
        &self,
        f: FunDeclId,
        uses: &mut BTreeMap<FunDeclId, BTreeSet<Use>>,
        dropped: &mut Dropped,
        copied_by: &mut BTreeMap<TypeDeclId, BTreeSet<FunDeclId>>,
    ) {
        for (callee, us) in &self.uses {
            forget(uses, callee, us);
        }
        for t in &self.found.dropped {
            forget(dropped, t, [&f]);
        }
        for t in &self.found.copied {
            forget(copied_by, t, [&f]);
        }
    }
}

type Passed = (FunDeclId, FunDeclId, TraitDeclId, TraitMethodId);

/// What a function names, local or not.
struct Named {
    calls: Calls,
    /// Whether it is drop glue or a `Drop::drop`.
    drop: bool,
    /// Whether it is a local function the user keeps in Rust.
    leaf: bool,
    /// The types it has a raw pointer to.
    pointed: BTreeSet<TypeDeclId>,
    globals: BTreeSet<GlobalDeclId>,
}

impl Named {
    fn of(cx: &Cx, ov: &Overrides, d: &FunDecl) -> Self {
        let f = d.def_id;
        let mut pointed = BTreeSet::new();
        d.visit_once(|t: &Ty| {
            if let TyKind::RawPtr(inner, _) = t.kind()
                && let TyKind::Adt(r) = inner.kind()
            {
                pointed.insert(r.id);
            }
        });
        let mut globals = BTreeSet::new();
        d.body.visit_once(|g: &GlobalDeclId| {
            globals.insert(*g);
        });
        Named {
            calls: Calls::of(cx, d),
            drop: is_drop(cx, f),
            leaf: d.item_meta.is_local && in_leaf(cx, ov, f),
            pointed,
            globals,
        }
    }
}

/// What reading the body of a local function gives.
struct Read {
    found: Found,
    /// The generic functions it would call a copy of, if its use of them
    /// had one.
    without_copy: BTreeSet<FunDeclId>,
    /// The uses of generic types it names.
    type_uses: Vec<TypeDeclRef>,
}

impl Read {
    fn of(cx: &Cx, d: &FunDecl) -> Self {
        let mut without_copy = BTreeSet::new();
        let (mut found, noted) = Noted::of(cx, || Found::of(cx, d, &mut without_copy));
        found.noted = noted;
        let mut type_uses = vec![];
        d.visit_once(|r: &TypeDeclRef| {
            if !r.generics.types.is_empty() {
                type_uses.push(r.clone());
            }
        });
        Read {
            found,
            without_copy,
            type_uses,
        }
    }
}

/// What the body of a function says of what it mentions, which holds until
/// the body changes or a use it has gets a copy.
struct Found {
    calls: BTreeMap<FunDeclId, BTreeSet<Option<FnInst>>>,
    /// What it mentions without calling it.
    refs: BTreeSet<FunDeclId>,
    /// Each method of an impl that it passes to a callee, with the callee,
    /// the trait and which of its methods this is.
    passed: Vec<Passed>,
    dropped: HashSet<Ty>,
    copied: BTreeSet<TypeDeclId>,
    /// Which of [`TypeUses::uses`] it names.
    type_uses: Vec<usize>,
    /// What reading the body noted.
    noted: Option<Box<Noted>>,
}

impl Mentions {
    /// Has the functions `changed`, whose bodies did, read again.
    pub(crate) fn forget(&mut self, changed: impl Iterator<Item = FunDeclId>) {
        self.state.get_mut().changed.extend(changed);
    }

    /// Has the functions `seeing` read again, which can see types that are
    /// held another way now: what is local changed, and what a drop runs.
    pub(crate) fn forget_types(&mut self, seeing: impl Iterator<Item = FunDeclId>) {
        let state = self.state.get_mut();
        state.changed.extend(seeing);
        state.run_by_drop.clear();
    }

    /// What the functions mention; each thread that reads bodies has one
    /// of `contexts`, which are like `cx`.
    pub(crate) fn of<'k>(
        &self,
        cx: &Cx<'k>,
        ov: &Overrides,
        contexts: &par::Contexts<Cx<'k>>,
    ) -> Mentioned {
        let state = &mut *self.state.borrow_mut();
        state.update(cx, ov, contexts);
        state.all.clone()
    }
}

impl State {
    fn update<'k>(&mut self, cx: &Cx<'k>, ov: &Overrides, contexts: &par::Contexts<Cx<'k>>) {
        let k = cx.k;
        let mut stale = std::mem::take(&mut self.changed);
        for (key, _) in cx.copy_ids.iter().filter(|(k, _)| !self.copies.contains(k)) {
            stale.extend(self.without_copy.remove(&key.0).into_iter().flatten());
        }
        self.copies.extend(cx.copy_ids.keys().cloned());
        // Whether a body was read again, and the functions that call
        // something else than they did.
        let (mut reread, mut rewired) = (false, vec![]);
        let globals = Rc::make_mut(&mut self.all.globals);
        let drops = Rc::make_mut(&mut self.all.drops);
        let leaves = Rc::make_mut(&mut self.all.leaves);
        let unread =
            |d: &&FunDecl| !self.calls.contains_key(&d.def_id) || stale.contains(&d.def_id);
        let unread: Vec<&FunDecl> = k.fun_decls.iter().filter(unread).collect();
        let named = par::map(&unread, cx, contexts, &|cx, d| Named::of(cx, ov, d));
        for (d, named) in unread.into_iter().zip(named) {
            let f = d.def_id;
            let Named {
                calls,
                drop,
                leaf,
                pointed,
                globals: named,
            } = named;
            if self.calls.get(&f) != Some(&calls) {
                rewired.push(f);
            }
            self.calls.insert(f, calls);
            reread = true;
            if drop {
                drops.insert(f);
            }
            if leaf {
                leaves.insert(f);
            }
            for t in &pointed {
                *self.pointing.entry(*t).or_default() += 1;
            }
            for t in self.points_to.insert(f, pointed).into_iter().flatten() {
                let n = self.pointing.get_mut(&t).expect("it was counted");
                *n -= 1;
                if *n == 0 {
                    self.pointing.remove(&t);
                }
            }
            if named.is_empty() {
                globals.remove(&f);
            } else {
                globals.insert(f, named);
            }
        }
        if !rewired.is_empty() {
            self.dispatch.update(cx, &self.calls, &rewired);
        }
        let rewired = !rewired.is_empty();
        let uses = Rc::make_mut(&mut self.all.uses);
        let callees = Rc::make_mut(&mut self.all.callees);
        let dropped = Rc::make_mut(&mut self.all.dropped);
        let mut recopied = false;
        // A function that is local no more mentions nothing, and what
        // mentioned it no longer does.
        let mut unmentioned: BTreeSet<FunDeclId> = BTreeSet::new();
        for f in &stale {
            if k.fun_decls.get(*f).is_some_and(|d| d.item_meta.is_local) {
                continue;
            }
            if let Some(old) = self.local.remove(f) {
                old.forget(*f, uses, dropped, &mut self.copied_by);
                self.type_uses.forget(&old.found.type_uses);
                callees.remove(f);
                recopied = true;
            }
            if !foreign_initializer(cx, *f) {
                let by = uses.get(f).into_iter().flatten();
                unmentioned.extend(by.map(|u| u.caller));
            }
        }
        let unread = |d: &&FunDecl| {
            d.item_meta.is_local
                && (!self.local.contains_key(&d.def_id) || stale.contains(&d.def_id))
        };
        let unread: Vec<&FunDecl> = k.fun_decls.iter().filter(unread).collect();
        let read = par::map(&unread, cx, contexts, &|cx, d| Read::of(cx, d));
        let mut read: HashMap<FunDeclId, Read> =
            unread.iter().map(|d| d.def_id).zip(read).collect();
        // What dropping each type runs, for the types not asked about yet.
        let unasked = read.values().flat_map(|r| &r.found.dropped);
        let unasked: HashSet<&Ty> = unasked
            .filter(|t| !self.run_by_drop.contains_key(*t))
            .collect();
        let unasked: Vec<&Ty> = unasked.into_iter().collect();
        cx.read_for_drops();
        let run = par::map(&unasked, cx, contexts, &|cx, t| {
            cx.run_by_drop(t, &|_| false)
        });
        for (t, run) in unasked.into_iter().zip(run) {
            self.run_by_drop.insert(t.clone(), run);
        }
        for d in k.fun_decls.iter().filter(|d| d.item_meta.is_local) {
            let f = d.def_id;
            let read = read.remove(&f);
            let again = read.is_some() || unmentioned.contains(&f);
            if !again && !rewired {
                continue;
            }
            let old = self.local.remove(&f);
            let found = match (read, &old) {
                (None, Some(old)) => Rc::clone(&old.found),
                (None, None) => unreachable!("a function not read before is read"),
                (Some(read), _) => {
                    let mut found = read.found;
                    found.type_uses = self.type_uses.count(read.type_uses);
                    if let Some(old) = &old {
                        self.type_uses.forget(&old.found.type_uses);
                    }
                    for g in read.without_copy {
                        self.without_copy.entry(g).or_default().push(f);
                    }
                    Rc::new(found)
                }
            };
            let can_call = |(_, to, t, m): &Passed| self.dispatch.can_call(cx, *to, *t, *m);
            let called: Vec<bool> = found.passed.iter().map(can_call).collect();
            if let Some(old) = old {
                if !again && old.called == called {
                    self.local.insert(f, old);
                    continue;
                }
                old.forget(f, uses, dropped, &mut self.copied_by);
            }
            let run_by_drop = &mut self.run_by_drop;
            let (new, noted) = Noted::of(cx, || found.uses(cx, f, &called, run_by_drop));
            for (callee, us) in &new {
                uses.entry(*callee).or_default().extend(us.iter().cloned());
            }
            callees.remove(&f);
            if !new.is_empty() {
                callees.insert(f, new.iter().map(|(callee, _)| *callee).collect());
            }
            for t in found
                .dropped
                .iter()
                .filter(|t| !self.run_by_drop[*t].is_empty())
            {
                dropped.entry(t.clone()).or_default().insert(f);
            }
            for t in &found.copied {
                self.copied_by.entry(*t).or_default().insert(f);
            }
            recopied = true;
            let local = Local {
                found,
                called,
                uses: new,
                noted,
            };
            self.local.insert(f, local);
        }
        if recopied {
            self.all.copied = copied(cx, &self.copied_by).into();
        }
        if reread {
            self.all.pointed_to = Rc::new(self.pointing.keys().copied().collect());
            self.all.type_uses = self.type_uses.named().into();
            self.all.version += 1;
        }
        for local in self.local.values() {
            for noted in local.found.noted.iter().chain(&local.noted) {
                noted.again(cx);
            }
        }
    }
}

/// Takes `values` out of the set `map` has for `key`, and the set when that
/// leaves none.
fn forget<'v, K, V: Ord + 'v>(
    map: &mut impl Sets<K, V>,
    key: &K,
    values: impl IntoIterator<Item = &'v V>,
) {
    if let Some(set) = map.set(key) {
        for v in values {
            set.remove(v);
        }
        if set.is_empty() {
            map.drop_set(key);
        }
    }
}

/// A map of sets.
trait Sets<K, V> {
    fn set(&mut self, key: &K) -> Option<&mut BTreeSet<V>>;
    fn drop_set(&mut self, key: &K);
}

impl<K: Ord, V> Sets<K, V> for BTreeMap<K, BTreeSet<V>> {
    fn set(&mut self, key: &K) -> Option<&mut BTreeSet<V>> {
        self.get_mut(key)
    }

    fn drop_set(&mut self, key: &K) {
        self.remove(key);
    }
}

impl<K: Eq + std::hash::Hash, V> Sets<K, V> for HashMap<K, BTreeSet<V>> {
    fn set(&mut self, key: &K) -> Option<&mut BTreeSet<V>> {
        self.get_mut(key)
    }

    fn drop_set(&mut self, key: &K) {
        self.remove(key);
    }
}

impl Found {
    /// Reads the body of `d`; `without_copy` gets the generic functions it
    /// would call a copy of, if its use of them had one.
    fn of(cx: &Cx, d: &FunDecl, without_copy: &mut BTreeSet<FunDeclId>) -> Self {
        let k = cx.k;
        let global_fns = |g: GlobalDeclId| -> Vec<FunDeclId> {
            let mut out = vec![];
            if let Some(g) = k.global_decls.get(g) {
                g.visit_once(|f: &FunDeclId| out.push(*f));
            }
            out
        };
        let mut calls: BTreeMap<FunDeclId, BTreeSet<Option<FnInst>>> = BTreeMap::new();
        d.body.visit_once(|f: &FnPtr| {
            let implied = crate::specialize::called_for(cx, f);
            let implied: Vec<FnPtr> = implied
                .into_iter()
                .map(|m| cx.to_copy_or(m, without_copy))
                .collect();
            let conversions = [
                Some(f.clone()),
                cx.residual_conversion(f),
                cx.conversion_in_into(f),
                cx.collector(f),
            ];
            for f in conversions.into_iter().flatten().chain(implied) {
                if let Some((id, _)) = inst::callee(cx, &f) {
                    calls.entry(id).or_default().insert(inst::fn_call(cx, &f));
                }
            }
        });
        let mut refs = BTreeSet::new();
        d.body.visit_once(|f: &FunDeclId| {
            refs.insert(*f);
        });
        if let Body::Structured(body) = &d.body {
            refs.extend(crate::debug::fmts(cx, body));
        }
        d.visit_once(|t: &TypeDeclId| {
            if let Some(TypeSource::Closure { info }) = k.type_decls.get(*t).map(|t| &t.src) {
                refs.insert(info.closure_body.id);
            }
        });
        let mut copied = BTreeSet::new();
        d.body.dyn_visit_in_body(|o: &Operand| {
            if let Operand::Copy(p, ..) = o {
                p.ty.visit_once(|t: &TypeDeclId| {
                    copied.insert(*t);
                });
            }
        });
        // An impl passed to a generic function may have any of its methods
        // called. Arguments are told apart by address: the visitors hand out
        // the body's own nodes.
        let mut args_of: BTreeMap<usize, Option<FunDeclId>> = BTreeMap::new();
        d.body.visit_once(|f: &FnPtr| {
            let id = inst::callee(cx, f).map(|(id, _)| id);
            f.visit_once(|g: &GenericArgs| {
                args_of.insert(std::ptr::from_ref(g) as usize, id);
            });
        });
        let mut passed = BTreeSet::new();
        d.body.visit_once(|g: &GenericArgs| {
            // An impl that only a type names has nothing called.
            let Some(to) = args_of.get(&(std::ptr::from_ref(g) as usize)) else {
                return;
            };
            for tref in &g.trait_refs {
                let mut impls = BTreeSet::new();
                with_supertraits(k, &tref.0.skip_binder, &mut impls);
                for imp in impls.into_iter().map(|id| &k.trait_impls[id]) {
                    for (i, m) in imp.methods.iter_enumerated() {
                        let proof = &tref.0.skip_binder;
                        let m = copy_of(cx, proof, imp, m.skip_binder.id, without_copy);
                        match to {
                            Some(to) => {
                                passed.insert((m, *to, imp.impl_trait.id, i));
                            }
                            None => {
                                refs.insert(m);
                            }
                        }
                    }
                }
            }
        });
        d.body
            .visit_once(|g: &GlobalDeclId| refs.extend(global_fns(*g)));
        // Any method of an impl may be called on a trait object made with it.
        d.body.visit_once(|m: &UnsizingMetadata| {
            if let UnsizingMetadata::VTable(proof, _) = m {
                impl_methods(k, &proof.0.skip_binder, &mut refs);
            }
        });
        let mut dropped: HashSet<Ty> = HashSet::new();
        d.body.dyn_visit_in_body(|s: &StatementKind| match s {
            StatementKind::Drop { place, .. } => {
                dropped.insert(place.ty.clone());
            }
            StatementKind::Call { call, .. } => {
                if let charon_lib::ast::FnOperand::Regular(f) = &call.func
                    && cx.callee_key(f) == "core::mem::drop"
                {
                    dropped.extend(f.generics.types.iter().cloned());
                }
            }
            _ => {}
        });
        Found {
            calls,
            refs,
            passed: passed.into_iter().collect(),
            dropped,
            copied,
            type_uses: vec![],
            noted: None,
        }
    }

    /// The uses that `caller`, which this is of, makes of each function it
    /// mentions; `called` says which of `passed` the callee can call.
    fn uses(
        &self,
        cx: &Cx,
        caller: FunDeclId,
        called: &[bool],
        run_by_drop: &mut HashMap<Ty, BTreeSet<FunDeclId>>,
    ) -> Vec<(FunDeclId, Vec<Use>)> {
        let k = cx.k;
        let mut calls = self.calls.clone();
        let mut refs = self.refs.clone();
        let mut passed: BTreeMap<FunDeclId, BTreeSet<FunDeclId>> = BTreeMap::new();
        for ((m, to, ..), _) in self.passed.iter().zip(called).filter(|(_, c)| **c) {
            passed.entry(*m).or_default().insert(*to);
        }
        passed.retain(|m, _| !refs.contains(m) && !calls.contains_key(m));
        refs.extend(passed.keys());
        for r in refs {
            if !calls.contains_key(&r) {
                let whole = k.fun_decls.get(r).is_some() && !is_generic(cx, r);
                calls
                    .entry(r)
                    .or_default()
                    .insert(whole.then(|| Inst::whole(r)));
            }
        }
        let mut dropped: BTreeSet<FunDeclId> = BTreeSet::new();
        for t in &self.dropped {
            let run = || cx.run_by_drop(t, &|_| false);
            dropped.extend(run_by_drop.entry(t.clone()).or_insert_with(run).iter());
        }
        for r in &dropped {
            calls.entry(*r).or_default().insert(Some(Inst::whole(*r)));
        }
        // A call of one that returns its caller is a literal in BAML.
        calls.retain(|f, _| !crate::location::returns_caller(cx, *f));
        let mut out = vec![];
        for (r, insts) in calls {
            let local = k.fun_decls.get(r).is_some_and(|f| f.item_meta.is_local)
                || foreign_initializer(cx, r);
            if r != caller && local && (!is_drop(cx, r) || dropped.contains(&r)) {
                let uses = insts.into_iter().map(|inst| Use {
                    caller,
                    inst,
                    passed_to: passed.get(&r).cloned(),
                });
                out.push((r, uses.collect()));
            }
        }
        out
    }
}

/// The types code copies that have a `clone` of the crate's own.
fn copied(cx: &Cx, copied_by: &BTreeMap<TypeDeclId, BTreeSet<FunDeclId>>) -> Vec<Copied> {
    let copies = copied_by.iter().filter_map(|(&id, by)| {
        let clone = cx.clone_method(id)?;
        let mut holds = BTreeSet::from([id]);
        let mut work = vec![id];
        while let Some(t) = work.pop() {
            for t in cx.field_tys(t) {
                t.visit_once(|t: &TypeDeclId| {
                    if holds.insert(*t) {
                        work.push(*t);
                    }
                });
            }
        }
        let by = by.clone();
        Some(Copied { holds, clone, by })
    });
    copies.collect()
}

/// The copy made of the method `m` of `imp` for the types `proof` uses it at,
/// or `m`.
pub(crate) fn copy_of(
    cx: &Cx,
    proof: &TraitRef,
    imp: &TraitImpl,
    m: FunDeclId,
    without_copy: &mut BTreeSet<FunDeclId>,
) -> FunDeclId {
    match &proof.kind {
        TraitRefKind::TraitImpl(r) if r.id == imp.def_id => {
            let f = FnPtr::new(FnPtrKind::Fun(m), *r.generics.clone());
            let f = cx.to_copy_or(f, without_copy);
            inst::callee(cx, &f).map_or(m, |(id, _)| id)
        }
        _ => m,
    }
}

/// The impl `proof` names and the impls of its supertraits.
pub(crate) fn with_supertraits(
    k: &TranslatedCrate,
    proof: &TraitRef,
    out: &mut BTreeSet<TraitImplId>,
) {
    if let TraitRefKind::TraitImpl(r) = &proof.kind
        && let Some(imp) = k.trait_impls.get(r.id)
        && out.insert(r.id)
    {
        for parent in &imp.implied_trait_refs {
            with_supertraits(k, &parent.0.skip_binder, out);
        }
    }
}

/// The methods of the impl `proof` names and of the impls of its supertraits.
fn impl_methods(k: &TranslatedCrate, proof: &TraitRef, out: &mut BTreeSet<FunDeclId>) {
    let mut impls = BTreeSet::new();
    with_supertraits(k, proof, &mut impls);
    for imp in impls.into_iter().map(|id| &k.trait_impls[id]) {
        if imp.item_meta.is_local {
            out.extend(imp.methods.iter().map(|m| m.skip_binder.id));
        }
    }
}
