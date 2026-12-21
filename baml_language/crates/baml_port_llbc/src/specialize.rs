//! Copies of generic functions for the types they are used at.
//!
//! A generic function that must stay in Rust can keep none of its statements
//! there on their own, and BAML has no counterpart of an impl for a type
//! parameter (`impl<E: Error> Context for E`). A copy with its type
//! arguments filled in is an ordinary function, which has neither limit.
//!
//! A copy keeps its original's name and source, so a call of it from the
//! generated shim is a call of the original at the copy's types.

use crate::boundary::{self, Blocker, Boundary};
use crate::cx::{Adt, Cx};
use crate::inst::{self, TypeInst};
use crate::visit::VisitOnce;
use charon_lib::ast::{
    AstVisitable, Body, BoxedArgs, Disambiguator, FnPtr, FnPtrKind, FunDecl, FunDeclId, FunSource,
    GenericArgs, GenericParams, ItemId, Name, PathElem, Region, TraitRef, TraitRefKind,
    TranslatedCrate, Ty, TyKind, TypeDeclId, TypeDeclRef, TypeSource,
};
use rustc_hash::{FxHashMap, FxHashSet};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// A function with more uses than this keeps its generic form.
const MAX_COPIES: usize = 24;

/// A function and what tells the uses of it that share a copy from others.
pub(crate) type Key = (FunDeclId, String);

#[derive(Default)]
pub(crate) struct Specializer {
    pub copies: BTreeMap<Key, FunDeclId>,
    /// How many copies each function has.
    counts: BTreeMap<FunDeclId, usize>,
    /// What names the types each copy is for.
    pub names: BTreeMap<FunDeclId, String>,
    /// The function each copy is of, and the arguments it is the copy for.
    pub origins: BTreeMap<FunDeclId, (FunDeclId, GenericArgs)>,
    /// The calls in each function that may be of a generic function, each
    /// once, in the order of its body.
    calls: RefCell<FxHashMap<FunDeclId, Rc<[FnPtr]>>>,
}

/// A use of a generic function to make a copy for.
struct Wanted {
    key: Key,
    args: GenericArgs,
    types: String,
}

/// Calls of generic functions to send to copies.
#[derive(Default)]
pub(crate) struct Plan {
    new: Vec<Wanted>,
    calls: Vec<(FunDeclId, BTreeMap<FnPtr, Key>)>,
}

impl Plan {
    /// The functions it changes.
    pub(crate) fn callers(&self) -> impl Iterator<Item = FunDeclId> {
        self.calls.iter().map(|(f, _)| *f)
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.new.is_empty() && self.calls.is_empty()
    }
}

/// The functions whose calls may go to copies, and the generic functions
/// worth copying: those `main` and the tests reach through functions that are
/// ported or are kept in Rust for reasons a copy may not have, and those of
/// the crates `is_member` names, which the port has whether they are reached
/// or not.
pub(crate) fn candidates(
    cx: &Cx,
    b: &Boundary,
    is_member: &dyn Fn(&str) -> bool,
) -> (BTreeSet<FunDeclId>, BTreeSet<FunDeclId>) {
    let movable = |id: &FunDeclId| {
        b.unportable.get(id).is_some_and(|why| {
            why.iter().all(|w| {
                matches!(
                    w,
                    Blocker::Calls(_)
                        | Blocker::Opaque(_)
                        | Blocker::Handle(_)
                        | Blocker::Unported
                        | Blocker::Holed
                        | Blocker::Static(_)
                )
            })
        })
    };
    let callers = match boundary::reach(cx, b) {
        Some(r) => {
            // A copy may let its caller port, and that one its own.
            let mut all = r.ported;
            all.extend(cx.k.fun_decls.iter().map(|d| d.def_id).filter(|f| {
                let krate = match cx.k.item_name(*f).first() {
                    Some(PathElem::Ident(name, _)) => is_member(name),
                    _ => false,
                };
                krate && !b.in_rust(*f)
            }));
            let mut work: Vec<FunDeclId> = all.iter().copied().collect();
            while let Some(f) = work.pop() {
                for g in b.callees(f).filter(|g| !b.in_rust(*g) || movable(g)) {
                    if all.insert(g) {
                        work.push(g);
                    }
                }
            }
            all
        }
        None => cx.k.fun_decls.iter().map(|d| d.def_id).collect(),
    };
    let generic = |id: &FunDeclId| boundary::is_generic(cx, *id) && movable(id);
    let generic = b.unportable.keys().copied().filter(generic).collect();
    (callers, generic)
}

impl Specializer {
    /// The calls that `callers` make of generic functions to send to copies:
    /// those where the copy may port and the original, one of `generic`, does
    /// not.
    pub(crate) fn plan(
        &self,
        cx: &Cx,
        callers: impl IntoIterator<Item = FunDeclId>,
        wanted: &Wants,
    ) -> Plan {
        let mut plan = Plan::default();
        let mut known: BTreeSet<Key> = self.copies.keys().cloned().collect();
        let mut counts = self.counts.clone();
        for id in callers {
            let d = &cx.k.fun_decls[id];
            if !d.item_meta.is_local {
                continue;
            }
            let mut calls = BTreeMap::new();
            let made = Rc::clone(self.calls.borrow_mut().entry(id).or_insert_with(|| {
                let mut seen = FxHashSet::default();
                let mut all = vec![];
                d.body.visit_once(|f: &FnPtr| {
                    let g = &f.generics;
                    let plain = matches!(&*f.kind, FnPtrKind::Fun(_))
                        && g.types.is_empty()
                        && g.const_generics.is_empty()
                        && g.trait_refs.is_empty();
                    if !plain && seen.insert(f.clone()) {
                        all.push(f.clone());
                    }
                });
                all.into()
            }));
            for f in made.iter() {
                for m in called_for(cx, f).into_iter().chain(shown_with(cx, f)) {
                    if let Some(w) = wanted_use(cx, wanted, &m)
                        && known.insert(w.key.clone())
                    {
                        *counts.entry(w.key.0).or_default() += 1;
                        plan.new.push(w);
                    }
                }
                let Some(w) = wanted_use(cx, wanted, f) else {
                    continue;
                };
                if !known.contains(&w.key) {
                    let n = counts.entry(w.key.0).or_default();
                    if *n == MAX_COPIES {
                        continue;
                    }
                    *n += 1;
                    known.insert(w.key.clone());
                    calls.insert(f.clone(), w.key.clone());
                    plan.new.push(w);
                } else {
                    calls.insert(f.clone(), w.key);
                }
            }
            if !calls.is_empty() {
                plan.calls.push((id, calls));
            }
        }
        plan
    }

    /// Makes the copies, and gives the functions that are new.
    pub(crate) fn apply(&mut self, k: &mut TranslatedCrate, plan: Plan) -> Vec<FunDeclId> {
        let old = k.fun_decls.slot_count();
        for w in plan.new {
            *self.counts.entry(w.key.0).or_default() += 1;
            let copy = Copier::of(k, w.key.0).copy_fn(w.key.0, &w.args);
            self.names.insert(copy, w.types);
            self.origins.insert(copy, (w.key.0, w.args));
            self.copies.insert(w.key, copy);
        }
        for (caller, calls) in plan.calls {
            self.calls.get_mut().remove(&caller);
            k.fun_decls[caller].body.dyn_visit_mut(|f: &mut FnPtr| {
                if let Some(key) = calls.get(f) {
                    *f = FnPtr::new(FnPtrKind::Fun(self.copies[key]), GenericArgs::empty());
                }
            });
        }
        k.fun_decls
            .all_indices()
            .skip(old)
            .filter(|f| k.fun_decls.get(*f).is_some())
            .collect()
    }
}

/// What tells the uses of generic functions that get copies.
pub(crate) struct Wants {
    /// The generic functions that stay in Rust for reasons a copy may not
    /// have.
    pub generic: BTreeSet<FunDeclId>,
    /// The uses of types that are handles.
    pub handles: BTreeSet<TypeInst>,
}

fn wanted_use(cx: &Cx, wanted: &Wants, f: &FnPtr) -> Option<Wanted> {
    let generic = &wanted.generic;
    let (id, args) = inst::callee(cx, f)?;
    let d = &cx.k.fun_decls[id];
    if is_concrete(&d.generics)
        || !matches!(d.body, Body::Structured(_))
        || !inst::is_concrete(&args)
        || !(generic.contains(&id)
            || takes_blanket_impl(cx, &args)
            || takes_kept_impl(cx, generic, &args)
            || bounds_no_class(cx, &args)
            || cx.wraps_list(&d.signature, &args)
            || cx.gives_items(&d.signature, &d.generics)
            || cx.wraps_future(d, &args)
            || takes_handle(cx, &wanted.handles, d, &args)
            || cx.cloned_arg(f, false).is_some())
    {
        return None;
    }
    let args = inst::without_lifetimes(args);
    let (key, types) = key_of(cx, id, &args);
    Some(Wanted { key, args, types })
}

/// What tells the use of `id` at `args` from others, and a name for it.
fn key_of(cx: &Cx, id: FunDeclId, args: &GenericArgs) -> (Key, String) {
    let d = &cx.k.fun_decls[id];
    let mut key = vec![];
    let mut types = vec![];
    for (i, t) in args.types.iter_enumerated() {
        // BAML sees only the function type of a closure.
        if cx.is_erased(i, &d.generics) {
            key.push(cx.ty(t, &GenericParams::empty()).to_string());
        } else {
            key.push(cx.ty_str(t));
            types.push(inst::mangle(&cx.ty_str(t)));
        }
    }
    key.extend(args.const_generics.iter().map(|c| format!("{c:?}")));
    ((id, key.join(", ")), types.join("_"))
}

/// Whether the function `d` has in its signature a type with parameters
/// whose use at `args` is a handle: the generic function has the class.
fn takes_handle(cx: &Cx, handles: &BTreeSet<TypeInst>, d: &FunDecl, args: &GenericArgs) -> bool {
    let mut takes = false;
    let sig = &d.signature;
    for t in sig.inputs.iter().chain([&sig.output]) {
        t.visit_once(|r: &TypeDeclRef| {
            if inst::is_concrete(&r.generics) {
                return;
            }
            let at = inst::try_instantiate(r.clone(), args);
            let used = at.and_then(|r| inst::type_use(cx, &r));
            takes |= used.is_some_and(|u| handles.contains(&u));
        });
    }
    takes
}

fn is_concrete(g: &GenericParams) -> bool {
    g.types.is_empty() && g.const_generics.is_empty()
}

/// Whether one of `args` is an impl of a ported trait for a type parameter,
/// or for what refers to one.
fn takes_blanket_impl(cx: &Cx, args: &GenericArgs) -> bool {
    args.trait_refs.iter().any(|t| {
        let TraitRefKind::TraitImpl(r) = &t.0.skip_binder.kind else {
            return false;
        };
        cx.k.trait_impls.get(r.id).is_some_and(|imp| {
            let mut types = imp.impl_trait.generics.types.iter();
            cx.is_local_trait(imp.impl_trait.id)
                && types.next().is_some_and(|t| {
                    let t = crate::std_table::peeled(t);
                    matches!(t.kind(), TyKind::TypeVar(_))
                })
        })
    })
}

/// Whether one of `args` is a generic impl with a method among `generic`,
/// or an impl that is given one: a copy calls the copies of those instead.
fn takes_kept_impl(cx: &Cx, generic: &BTreeSet<FunDeclId>, args: &GenericArgs) -> bool {
    args.trait_refs.iter().any(|t| {
        let TraitRefKind::TraitImpl(r) = &t.0.skip_binder.kind else {
            return false;
        };
        let kept = cx.k.trait_impls.get(r.id).is_some_and(|imp| {
            imp.item_meta.is_local
                && (imp.methods.iter()).any(|m| generic.contains(&m.skip_binder.id))
        });
        kept || takes_kept_impl(cx, generic, &r.generics)
    })
}

/// Whether one of `args` is an enum or a trait object for a type parameter
/// that BAML bounds by an interface: only a class can be the argument then.
fn bounds_no_class(cx: &Cx, args: &GenericArgs) -> bool {
    args.trait_refs.iter().any(|t| {
        let t = &t.0.skip_binder;
        let bound = &t.trait_decl_ref;
        // Nor does a class implement it whose own argument doesn't.
        let within =
            matches!(&t.kind, TraitRefKind::TraitImpl(r) if bounds_no_class(cx, &r.generics));
        cx.is_interface(bound.id)
            && (within
                || bound.generics.types.iter().next().is_some_and(|t| {
                    matches!(t.kind(), TyKind::Adt(r)
                        if matches!(cx.adt(r), Adt::DataEnum(_) | Adt::UnitEnum(_)))
                        // `AnyRead` and `AnyWrite` wrap those of `std::io`.
                        || (cx.is_local_trait(bound.id) && is_object(cx, t))
                }))
    })
}

/// Whether `t` is a trait object, or a pointer to one.
fn is_object(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::DynTrait(_) => true,
        TyKind::Ref(_, t, _) => is_object(cx, t),
        TyKind::Adt(r) if matches!(cx.adt(r), Adt::Box | Adt::Shared) => {
            let mut types = r.generics.types.iter();
            types.next().is_some_and(|t| is_object(cx, t))
        }
        _ => false,
    }
}

/// The impl whose method `f` calls, or whose trait's own method.
fn called_impl(cx: &Cx, f: &FnPtr) -> Option<(charon_lib::ast::TraitImplId, GenericArgs)> {
    match &*f.kind {
        FnPtrKind::Trait(tref, _) => match &tref.kind {
            TraitRefKind::TraitImpl(r) => Some((r.id, r.generics.as_ref().clone())),
            _ => None,
        },
        FnPtrKind::Fun(id) => match &cx.k.fun_decls.get(*id)?.src {
            // In terms of the method's parameters, which a copy has none of.
            FunSource::TraitImpl { impl_ref, .. } => {
                let args = inst::try_instantiate(impl_ref.generics.as_ref().clone(), &f.generics)?;
                Some((impl_ref.id, args))
            }
            // Its first clause is that `Self` implements the trait.
            FunSource::TraitDefault { .. } => {
                match &f.generics.trait_refs.iter().next()?.0.skip_binder.kind {
                    TraitRefKind::TraitImpl(r) => Some((r.id, r.generics.as_ref().clone())),
                    _ => None,
                }
            }
            _ => None,
        },
    }
}

/// The method `name` that `imp` has itself.
fn own_method(
    cx: &Cx,
    imp: &charon_lib::ast::TraitImpl,
    args: &GenericArgs,
    name: &str,
) -> Option<FnPtr> {
    let mut methods = imp.methods.iter();
    let id = methods.find(|m| cx.short(m.skip_binder.id) == name)?;
    let id = id.skip_binder.id;
    // The method's own lifetimes come after those of the impl.
    let mut args = args.clone();
    let own = cx.k.fun_decls[id].generics.regions.len();
    for _ in args.regions.len()..own {
        args.regions.push(Region::Erased);
    }
    Some(FnPtr::new(FnPtrKind::Fun(id), args))
}

/// The `write_str` that `f`, a method `fmt::Write` itself defines, writes
/// with, for a type of the crate.
pub(crate) fn text_writer(cx: &Cx, f: &FnPtr) -> Option<FnPtr> {
    let (imp, args) = called_impl(cx, f)?;
    let imp = cx.k.trait_impls.get(imp)?;
    (imp.item_meta.is_local && cx.item_key(imp.impl_trait.id) == "core::fmt::Write")
        .then(|| own_method(cx, imp, &args, "write_str"))?
}

/// The `write` and `flush` of the writer that `f`, a method `io::Write`
/// itself defines, is called on, where its type implements no interface in
/// BAML: they go to the method as functions.
pub(crate) fn writer_methods(cx: &Cx, f: &FnPtr) -> Option<[FnPtr; 2]> {
    let (imp, args) = called_impl(cx, f)?;
    let imp = cx.k.trait_impls.get(imp)?;
    if !imp.item_meta.is_local || cx.io_trait(imp.impl_trait.id)?.name != "Write" {
        return None;
    }
    let of = imp.impl_trait.generics.types.iter().next()?;
    let is_enum = matches!(of.kind(), TyKind::Adt(r)
        if matches!(cx.adt(r), Adt::DataEnum(_) | Adt::UnitEnum(_)));
    if !is_enum && !bounds_no_class(cx, &args) {
        return None;
    }
    let method = |name| own_method(cx, imp, &args, name);
    Some([method("write")?, method("flush")?])
}

/// The methods of the writer, iterator or future `f` is called on that its port calls
/// instead.
pub(crate) fn called_for(cx: &Cx, f: &FnPtr) -> Vec<FnPtr> {
    let bytes = writer_methods(cx, f).into_iter().flatten();
    let mut all: Vec<FnPtr> = bytes.chain(text_writer(cx, f)).collect();
    let of_trait = match &*f.kind {
        FnPtrKind::Trait(tref, _) => cx.step_of(tref),
        FnPtrKind::Fun(_) => None,
    };
    let given = f.generics.trait_refs.iter();
    all.extend(of_trait);
    all.extend(given.filter_map(|t| cx.step_of(&t.0.skip_binder)));
    all
}

/// The `Display` impls `f` is given for types with parameters.
const DISPLAY: &str = "core::fmt::Display";

/// The `fmt` of each impl of `Display` for a type with parameters that `f`
/// is given, as what formats a value is: a copy of it is for the types of
/// that value alone, so it has their constants and their own `fmt`.
fn shown_with(cx: &Cx, f: &FnPtr) -> Vec<FnPtr> {
    let mut given: Vec<&TraitRef> = f
        .generics
        .trait_refs
        .iter()
        .map(|t| &t.0.skip_binder)
        .collect();
    if let FnPtrKind::Trait(of, _) = &*f.kind {
        given.push(of);
        if let TraitRefKind::TraitImpl(r) = &of.kind {
            given.extend(r.generics.trait_refs.iter().map(|t| &t.0.skip_binder));
        }
    }
    let fmt = |proof: &TraitRef| {
        let TraitRefKind::TraitImpl(r) = &proof.kind else {
            return None;
        };
        let imp = cx.k.trait_impls.get(r.id)?;
        let generic = imp.item_meta.is_local && !imp.generics.types.is_empty();
        (generic && cx.item_key(imp.impl_trait.id) == DISPLAY)
            .then(|| own_method(cx, imp, &r.generics, "fmt"))?
    };
    given.into_iter().filter_map(fmt).collect()
}

impl Cx<'_> {
    /// The copy of its `Display` impl's `fmt` that formats a value of `r`,
    /// a use of a type with parameters.
    pub(crate) fn shown_by_copy(&self, r: &TypeDeclRef) -> Option<FunDeclId> {
        if r.generics.types.is_empty() || self.copy_ids.is_empty() {
            return None;
        }
        let mut impls = self.impls_for(r.id);
        let imp = impls.find(|imp| self.item_key(imp.impl_trait.id) == DISPLAY)?;
        let args = inst::without_lifetimes(inst::impl_args(imp, r)?);
        let fmt = imp.methods.iter().next()?.skip_binder.id;
        self.copy_ids.get(&key_of(self, fmt, &args).0).copied()
    }

    /// The call `f`, of the copy made for it if there is one.
    pub(crate) fn to_copy(&self, f: FnPtr) -> FnPtr {
        self.to_copy_or(f, &mut BTreeSet::new())
    }

    /// [`Cx::to_copy`]; `without` gets the function `f` calls when its use
    /// of it has no copy.
    pub(crate) fn to_copy_or(&self, f: FnPtr, without: &mut BTreeSet<FunDeclId>) -> FnPtr {
        let Some((id, args)) = inst::callee(self, &f) else {
            return f;
        };
        match self.copy_ids.get(&key_of(self, id, &args).0) {
            Some(copy) => FnPtr::new(FnPtrKind::Fun(*copy), GenericArgs::empty()),
            None => {
                without.insert(id);
                f
            }
        }
    }
}

/// Copies a function with the closures declared in it.
struct Copier<'k> {
    k: &'k mut TranslatedCrate,
    /// The name of the function, which those of its closures start with.
    name: Vec<PathElem>,
    /// The copy of each closure met so far. A closure can name itself, and
    /// those around and next to it, so each is copied once.
    closures: BTreeMap<TypeDeclId, TypeDeclId>,
}

impl<'k> Copier<'k> {
    fn of(k: &'k mut TranslatedCrate, id: FunDeclId) -> Self {
        let name = k.fun_decls[id].item_meta.name.elems().cloned().collect();
        Self {
            k,
            name,
            closures: BTreeMap::new(),
        }
    }

    fn copy_fn(&mut self, id: FunDeclId, args: &GenericArgs) -> FunDeclId {
        let copy = self.k.fun_decls.reserve_slot();
        let mut d = self.k.fun_decls[id].clone();
        self.copy_closures(&d.body, args);
        d.def_id = copy;
        d.item_meta.name = renamed(&d.item_meta.name, copy.index());
        let lasting = inst::lasting(self.k, &d.generics, args);
        d.generics = GenericParams::empty();
        d.signature = Box::new(inst::instantiate(*d.signature, &lasting));
        d.src = inst::instantiate(d.src, args);
        d.body = inst::instantiate(d.body, args);
        self.finish(&mut *d.signature);
        self.finish(&mut d.body);
        if let Body::Structured(b) = &mut d.body {
            for (local, t) in b.locals.locals.iter_mut().skip(1).zip(&d.signature.inputs) {
                local.ty = t.clone();
            }
        }
        self.k
            .item_names
            .insert(ItemId::Fun(copy), d.item_meta.name.clone());
        self.k.fun_decls.set_slot(copy, d);
        copy
    }

    /// Copies the function's closures that `x`, a part of it, names.
    fn copy_closures<T: AstVisitable>(&mut self, x: &T, args: &GenericArgs) {
        let mut new = BTreeMap::new();
        x.visit_once(|r: &TypeDeclRef| {
            if !self.closures.contains_key(&r.id)
                && !new.contains_key(&r.id)
                && let Some(t) = self.k.type_decls.get(r.id)
                && matches!(t.src, TypeSource::Closure { .. })
                && t.item_meta
                    .name
                    .elems()
                    .zip(&self.name)
                    .filter(|(a, b)| a == b)
                    .count()
                    == self.name.len()
            {
                new.insert(r.id, r.generics.clone());
            }
        });
        for id in new.keys() {
            let copy = self.k.type_decls.reserve_slot();
            self.closures.insert(*id, copy);
        }
        for (id, generics) in new {
            let generics = inst::instantiate(generics, args);
            self.copy_closure(id, &generics);
        }
    }

    fn copy_closure(&mut self, id: TypeDeclId, args: &GenericArgs) {
        let copy = self.closures[&id];
        let mut d = self.k.type_decls[id].clone();
        self.copy_closures(&d.kind, args);
        d.def_id = copy;
        d.item_meta.name = renamed(&d.item_meta.name, copy.index());
        d.generics = GenericParams::empty();
        d.kind = inst::instantiate(d.kind, args);
        d.src = inst::instantiate(d.src, args);
        self.finish(&mut d.kind);
        normalize(self.k, &mut d.src);
        let TypeSource::Closure { info } = &mut d.src else {
            unreachable!("only closures are copied")
        };
        let body = info.closure_body.clone();
        self.k
            .item_names
            .insert(ItemId::Type(copy), d.item_meta.name.clone());
        info.closure_body.id = self.copy_fn(body.id, &body.generics);
        info.closure_body.generics = BoxedArgs::new(GenericArgs::empty());
        self.k.type_decls.set_slot(copy, d);
    }

    /// Has `x` name the copies, and the types its arguments make known.
    fn finish<T: AstVisitable>(&self, x: &mut T) {
        x.dyn_visit_mut(|r: &mut TypeDeclRef| renumber(r, &self.closures));
        normalize(self.k, x);
    }
}

fn renumber(r: &mut TypeDeclRef, copies: &BTreeMap<TypeDeclId, TypeDeclId>) {
    if let Some(copy) = copies.get(&r.id) {
        r.id = *copy;
        r.generics = BoxedArgs::new(GenericArgs::empty());
    }
}

/// `name` with another number, which keeps names unique and is not printed
/// in paths.
fn renamed(name: &Name, n: usize) -> Name {
    let mut name = name.clone();
    name.with_last_mut(|e| {
        if let PathElem::Ident(_, d) | PathElem::Builtin(_, d) = e {
            *d = Disambiguator::new(n);
        }
    });
    name
}

/// Replaces the associated types of impls now known by what those set them
/// to, and what their traits require by the impls that give it.
fn normalize<T: AstVisitable>(k: &TranslatedCrate, x: &mut T) {
    x.dyn_visit_mut(|t: &mut TraitRef| prove(k, t));
    x.dyn_visit_mut(|t: &mut Ty| {
        while let Some(known) = projected(k, t) {
            *t = known;
        }
    });
    x.dyn_visit_mut(|t: &mut TraitRef| prove(k, t));
}

fn prove(k: &TranslatedCrate, t: &mut TraitRef) {
    let TraitRefKind::ParentClause(parent, clause, args) = &t.kind else {
        return;
    };
    let mut parent = parent.clone();
    prove(k, &mut parent);
    let proof = match &parent.kind {
        TraitRefKind::TraitImpl(r) => (k.trait_impls.get(r.id))
            .and_then(|imp| imp.implied_trait_refs.get(*clause))
            .map(|proof| inst::instantiate(proof.clone(), &r.generics)),
        TraitRefKind::BuiltinOrAuto {
            parent_trait_refs, ..
        } => parent_trait_refs.get(*clause).cloned(),
        _ => None,
    };
    if let Some(proof) = proof {
        let mut proof = proof.apply(args.clone());
        prove(k, &mut proof);
        *t = proof;
    }
}

fn projected(k: &TranslatedCrate, t: &Ty) -> Option<Ty> {
    let TyKind::TraitType(tref, aid, args) = t.kind() else {
        return None;
    };
    match &tref.kind {
        TraitRefKind::TraitImpl(r) => {
            let value = k.trait_impls.get(r.id)?.types.get(*aid)?.clone();
            Some(inst::instantiate(value, &r.generics).apply(args).value)
        }
        TraitRefKind::BuiltinOrAuto { types, .. } => Some(types.get(*aid)?.value.clone()),
        _ => None,
    }
}
