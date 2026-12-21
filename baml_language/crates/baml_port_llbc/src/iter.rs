//! Iterators BAML pulls from lazily, as `baml.iter.Iterator`s.
//!
//! An iterator over a slice or `Vec` ports to the list itself (see
//! `std_table`). One whose source is not a list can't: its elements may be
//! unbounded, or have effects that must happen as each is asked for. Those
//! are a trait object, a type parameter bounded by `Iterator`, and the std
//! adapters over either or over a local type that implements `Iterator`.

use crate::cx::{Adt, Cx, Support, is_of};
use crate::futures::{FUTURE, Held};
use crate::ir::{Expr, Op, Origin, Stmt};
use crate::lower::{Lower, big};
use crate::std_num;
use crate::std_table::{Mapped, clamped, is_range, range_items, rstd, take};
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast::StatementKind;
use charon_lib::ast::{
    AssocTypeId, AstVisitable, Body, BodyVisitable, DeBruijnVar, DynPredicate, FieldId, FloatTy,
    FnOperand, FnPtr, FnPtrKind, FunDecl, FunDeclId, FunSig, GenericArgs, GenericParams, RefKind,
    Region, ScalarTy, TraitImpl, TraitImplId, TraitMethodId, TraitRef, TraitRefKind, Ty, TyKind,
    TypeDeclId, TypeDeclKind, TypeDeclRef, TypeSource, TypeVarId,
};
use std::collections::{BTreeMap, BTreeSet};

const ITERATOR: &str = "core::iter::traits::iterator::Iterator";
const EXACT_SIZE: &str = "core::iter::traits::exact_size::ExactSizeIterator";
const DOUBLE_ENDED: &str = "core::iter::traits::double_ended::DoubleEndedIterator";
const INTO_ITERATOR: &str = "core::iter::traits::collect::IntoIterator";

/// What an iterator is in BAML.
pub(crate) enum Source {
    /// A `baml.iter.Iterator` over elements of this type.
    Lazy(B),
    /// A local type whose `Iterator` impl is this one, with the type of its
    /// elements.
    Local(TraitImplId, B),
}

/// `baml.iter.Iterator<Item = item>`.
pub(crate) fn iterator_ty(item: B) -> B {
    B::Apply(
        "baml.iter.Iterator".into(),
        vec![B::Assoc("Item".into(), Box::new(item))],
    )
}

impl Cx<'_> {
    /// What the iterator type `t` is in BAML; `None` for a list, or a type
    /// that is no iterator.
    pub(crate) fn iterator(&self, t: &Ty, g: &GenericParams) -> Option<Source> {
        let of_source = |t: &Ty| match self.iterator(t, g) {
            Some(Source::Lazy(item) | Source::Local(_, item)) => Some(item),
            // An adapter of one leaves the rest of the list to its owner.
            None => self.lent_items(t, g),
        };
        match t.kind() {
            TyKind::Ref(_, t, RefKind::Mut) => self.iterator(t, g),
            TyKind::DynTrait(p) => self.dyn_item(p, g).map(Source::Lazy),
            TyKind::TypeVar(v) => self.bound_item(var(*v), g).map(Source::Lazy),
            // `T::IntoIter`, whose `T` is the iterator already.
            TyKind::TraitType(tref, id, _)
                if *id != AssocTypeId::ZERO
                    && self.item_key(tref.trait_decl_ref.id) == INTO_ITERATOR =>
            {
                let of = type_var(tref.trait_decl_ref.generics.types.iter().next()?)?;
                self.bound_item(of, g).map(Source::Lazy)
            }
            TyKind::Adt(r) => {
                let arg = |i: usize| r.generics.types.get(TypeVarId::new(i));
                let key = match self.adt(r) {
                    Adt::Box => return self.iterator(arg(0)?, g),
                    Adt::Foreign(key) => key,
                    Adt::Struct(_) | Adt::DataEnum(_) => return self.local_iterator(r, g),
                    _ => return None,
                };
                let results = |of: B| {
                    let error = B::Named("root.rstd.IoError".into());
                    B::Union(vec![
                        B::Apply("Ok".into(), vec![of]),
                        B::Apply("Err".into(), vec![error]),
                    ])
                };
                if key == "std::fs::ReadDir" {
                    self.need(Support::Os);
                    let entry = B::Named("root.rstd.DirEntry".into());
                    return Some(Source::Lazy(results(entry)));
                }
                if key.contains("::io::") && key.ends_with("::Lines") {
                    self.need(Support::Std);
                    return Some(Source::Lazy(results(B::String)));
                }
                match key.as_str() {
                    "core::iter::sources::from_fn::FromFn" => {
                        return match self.closure_output(arg(0)?, g)? {
                            B::Optional(t) => Some(Source::Lazy(*t)),
                            _ => None,
                        };
                    }
                    "core::iter::sources::repeat_with::RepeatWith" => {
                        return self.closure_output(arg(0)?, g).map(Source::Lazy);
                    }
                    // One value over and over, which only copies can be.
                    "core::iter::sources::repeat::Repeat" => {
                        let item = self.ty(arg(0)?, g);
                        let copied = matches!(item, B::Int | B::BigInt | B::Bool | B::String);
                        return copied.then_some(Source::Lazy(item));
                    }
                    "std::sync::mpsc::Iter" | "std::sync::mpsc::IntoIter" => {
                        let item = self.ty(arg(0)?, g);
                        return (!nullable(&item)).then_some(Source::Lazy(item));
                    }
                    "core::iter::adapters::cycle::Cycle" => {
                        // Over a list, which can start again.
                        return match self.ty(arg(0)?, g) {
                            B::Array(item) => Some(Source::Lazy(*item)),
                            _ => None,
                        };
                    }
                    _ => {}
                }
                let item = match key.strip_prefix("core::iter::adapters::")? {
                    "map::Map" => {
                        of_source(arg(0)?)?;
                        self.closure_output(arg(1)?, g)?
                    }
                    "filter_map::FilterMap" => {
                        of_source(arg(0)?)?;
                        match self.closure_output(arg(1)?, g)? {
                            B::Optional(t) => *t,
                            _ => return None,
                        }
                    }
                    "enumerate::Enumerate" => B::Tuple(vec![B::BigInt, of_source(arg(0)?)?]),
                    // After a list, it is one itself.
                    "zip::Zip" => {
                        let a = of_source(arg(0)?)?;
                        let b = of_source(arg(1)?);
                        let b = match b {
                            Some(item) => item,
                            None => crate::cx::element(self.ty(arg(1)?, g)),
                        };
                        B::Tuple(vec![a, b])
                    }
                    "filter::Filter"
                    | "skip::Skip"
                    | "take::Take"
                    | "step_by::StepBy"
                    | "take_while::TakeWhile"
                    | "skip_while::SkipWhile"
                    | "fuse::Fuse"
                    | "peekable::Peekable"
                    | "copied::Copied"
                    | "cloned::Cloned" => of_source(arg(0)?)?,
                    // Of lists alone, it is one itself.
                    "chain::Chain" | "flatten::FlatMap" => {
                        let (a, b) = (of_source(arg(0)?), of_source(arg(1)?));
                        if a.is_none() && b.is_none() {
                            return None;
                        }
                        let of = if key.ends_with("Chain") { a } else { b };
                        let at = usize::from(key.ends_with("FlatMap"));
                        match of {
                            Some(item) => item,
                            None => match self.ty(arg(at)?, g) {
                                B::Array(item) => *item,
                                _ => return None,
                            },
                        }
                    }
                    _ => return None,
                };
                Some(Source::Lazy(item))
            }
            _ => None,
        }
    }

    /// The type of the items of `t`, a `&mut` to an iterator over a list.
    fn lent_items(&self, t: &Ty, g: &GenericParams) -> Option<B> {
        let TyKind::Ref(_, t, RefKind::Mut) = t.kind() else {
            return None;
        };
        let TyKind::Adt(r) = t.kind() else {
            return None;
        };
        match (self.adt(r), self.ty(t, g)) {
            (Adt::Foreign(_), B::Array(item)) if !nullable(&item) && *item != B::Unknown => {
                Some(*item)
            }
            _ => None,
        }
    }

    /// The elements of the type parameter `id`, when its bounds name those of
    /// an iterator, or of what gives one.
    pub(crate) fn bound_item(&self, id: TypeVarId, g: &GenericParams) -> Option<B> {
        let bounds = g.trait_type_constraints.iter().map(|c| &c.skip_binder);
        let mut bounds = bounds.filter(|c| is_of(&c.trait_ref.trait_decl_ref, id));
        let pinned = bounds.find_map(|c| {
            match self.item_key(c.trait_ref.trait_decl_ref.id).as_str() {
                ITERATOR => Some(self.ty(&c.ty, g)),
                // Its first type is `Item`, the other the iterator.
                INTO_ITERATOR if c.type_id == AssocTypeId::ZERO => Some(self.ty(&c.ty, g)),
                INTO_ITERATOR => match self.iterator(&c.ty, g)? {
                    Source::Lazy(item) | Source::Local(_, item) => Some(item),
                },
                _ => None,
            }
        });
        pinned.or_else(|| Some(B::Named(self.item_param(id, g)?.name)))
    }

    /// The type parameter that stands for the items of the iterator `id`,
    /// in place of its own: one for which `g` bounds them by an interface.
    pub(crate) fn item_param(
        &self,
        id: TypeVarId,
        g: &GenericParams,
    ) -> Option<baml_codegen::TypeParam> {
        let bounds: Vec<B> = g
            .trait_clauses
            .iter()
            .filter(|c| {
                let bound = &c.trait_.skip_binder;
                let of = bound.generics.types.iter().next();
                self.is_local_trait(bound.id) && of.is_some_and(|t| self.items_of(t) == Some(id))
            })
            .filter_map(|c| self.bound(c, g))
            .collect();
        if bounds.is_empty() {
            return None;
        }
        Some(baml_codegen::TypeParam {
            name: format!("{}_Item", g.types.get(id)?.name),
            bounds,
        })
    }

    /// The type parameter whose items `t`, a projection, are.
    pub(crate) fn items_of(&self, t: &Ty) -> Option<TypeVarId> {
        let TyKind::TraitType(tref, aid, _) = t.kind() else {
            return None;
        };
        let of = &tref.trait_decl_ref;
        (*aid == AssocTypeId::ZERO
            && matches!(self.item_key(of.id).as_str(), ITERATOR | INTO_ITERATOR))
        .then(|| type_var(of.generics.types.iter().next()?))?
    }

    /// The type argument that a call gives for the parameter `id`, for which
    /// the Rust one is `t`; `None` when BAML has no such parameter.
    pub(crate) fn type_arg(
        &self,
        id: TypeVarId,
        params: &GenericParams,
        t: &Ty,
        g: &GenericParams,
    ) -> Option<B> {
        if self.item_param(id, params).is_some() {
            return Some(match self.iterator(t, g) {
                Some(Source::Lazy(item) | Source::Local(_, item)) => item,
                None => match self.ty(t, g) {
                    B::Array(item) => *item,
                    _ => B::Unknown,
                },
            });
        }
        if self.is_erased(id, params) {
            return None;
        }
        // A parameter for a future stands for what that gives.
        Some(
            match self.future(&TyKind::TypeVar(DeBruijnVar::Free(id)).into_ty(), params) {
                Some(_) => self.future(t, g).map_or(B::Unknown, Held::output),
                None => self.ty(t, g),
            },
        )
    }

    /// The type arguments of the local type `r`. One that its methods iterate
    /// over is a `baml.iter.Iterator` whatever its type, as it is in them.
    pub(crate) fn local_type_args(&self, r: &TypeDeclRef, g: &GenericParams) -> Vec<B> {
        let iterated = self.iterated();
        let params = &self.k.type_decls[r.id].generics;
        let args = r.generics.types.iter_enumerated();
        args.map(|(i, t)| match self.ty(t, g) {
            _ if self.item_param(i, params).is_some() => {
                self.type_arg(i, params, t, g).unwrap_or(B::Unknown)
            }
            B::Array(item) if iterated.contains(&(r.id, i)) => iterator_ty(*item),
            t => t,
        })
        .collect()
    }

    /// Whether the function of type `sig` gives a local type that iterates
    /// over a parameter for which `args` have a list.
    pub(crate) fn wraps_list(&self, sig: &FunSig, args: &GenericArgs) -> bool {
        let mut wraps = false;
        sig.output.visit_once(|r: &TypeDeclRef| {
            for (i, t) in r.generics.types.iter_enumerated() {
                wraps |= self.iterated().contains(&(r.id, i))
                    && type_var(t)
                        .and_then(|v| args.types.get(v))
                        .is_some_and(|t| {
                            matches!(self.ty(t, &GenericParams::empty()), B::Array(_))
                        });
            }
        });
        wraps
    }

    /// The fields of the struct `r` that hold an iterator whatever `r` is
    /// given for their type, with what that is.
    pub(crate) fn iterated_fields(&self, r: &TypeDeclRef) -> BTreeMap<usize, Ty> {
        let fields = self.field_tys(r.id).enumerate();
        fields
            .filter_map(|(i, t)| {
                let of = type_var(t)?;
                let given = r.generics.types.get(of)?.clone();
                self.iterated().contains(&(r.id, of)).then_some((i, given))
            })
            .collect()
    }

    /// The type parameters of local types that their methods iterate over. One
    /// whose length they read, or whose items they give without a name for
    /// their type, stays a list, as those methods are copies.
    fn iterated(&self) -> &BTreeSet<(TypeDeclId, TypeVarId)> {
        self.iterated_params.get_or_init(|| {
            let iterated = |d: &FunDecl| {
                let (mut out, mut measured) = (vec![], vec![]);
                let bounded = |by: &str| -> Vec<TypeVarId> {
                    let bounds = d.generics.trait_clauses.iter();
                    bounds
                        .map(|c| &c.trait_.skip_binder)
                        .filter(|of| self.item_key(of.id) == by)
                        .filter_map(|of| type_var(of.generics.types.iter().next()?))
                        .collect()
                };
                let iterators = bounded(ITERATOR);
                let mut exact = bounded(EXACT_SIZE);
                if self.gives_items(&d.signature, &d.generics) {
                    exact.extend(&iterators);
                }
                if iterators.is_empty() && exact.is_empty() {
                    return (out, measured);
                }
                d.signature.visit_once(|s: &TypeDeclRef| {
                    for (i, t) in s.generics.types.iter_enumerated() {
                        if type_var(t).is_some_and(|v| iterators.contains(&v)) {
                            out.push((s.id, i));
                        }
                        if type_var(t).is_some_and(|v| exact.contains(&v)) {
                            measured.push((s.id, i));
                        }
                    }
                });
                (out, measured)
            };
            self.facts.iterated.of(self.k, iterated, |fns| {
                let (mut out, mut measured) = (BTreeSet::new(), BTreeSet::new());
                for (_, (iterated, exact)) in fns {
                    out.extend(iterated);
                    measured.extend(exact);
                }
                &out - &measured
            })
        })
    }

    pub(crate) fn dyn_item(&self, p: &DynPredicate, g: &GenericParams) -> Option<B> {
        let params = &p.binder.params;
        let clause = params.trait_clauses.iter().next()?;
        if self.item_key(clause.trait_.skip_binder.id) != ITERATOR {
            return None;
        }
        let item = params.trait_type_constraints.iter().next()?;
        Some(self.ty(&item.skip_binder.ty, g))
    }

    /// The elements of a std adapter over a list, which is a list itself.
    pub(crate) fn adapted_list(&self, r: &TypeDeclRef, g: &GenericParams) -> Option<B> {
        if self.conventions.lists.contains(&r.id) {
            return Some(self.ty(&self.leaf_item(r)?, g));
        }
        let arg = |i: usize| r.generics.types.get(TypeVarId::new(i));
        let elements = |i: usize| match self.ty(arg(i)?, g) {
            B::Array(item) => Some(*item),
            other => crate::cx::range_bound(&other),
        };
        let Adt::Foreign(key) = self.adt(r) else {
            return None;
        };
        match key.strip_prefix("core::iter::adapters::")? {
            "map::Map" => {
                elements(0)?;
                self.closure_output(arg(1)?, g)
            }
            "filter_map::FilterMap" => {
                elements(0)?;
                match self.closure_output(arg(1)?, g)? {
                    B::Optional(t) => Some(*t),
                    _ => None,
                }
            }
            "filter::Filter"
            | "chain::Chain"
            | "take_while::TakeWhile"
            | "skip_while::SkipWhile" => elements(0),
            "flatten::FlatMap" => {
                elements(0)?;
                elements(1)
            }
            _ => None,
        }
    }

    /// The `Iterator` impl of the local type `r`, if it is for `r` at any
    /// type arguments.
    fn local_iterator(&self, r: &TypeDeclRef, g: &GenericParams) -> Option<Source> {
        let (imp, item) = self.impl_item(r)?;
        Some(Source::Local(imp, self.ty(&item, g)))
    }

    /// The type of the items of `r`, a list by convention.
    pub(crate) fn leaf_item(&self, r: &TypeDeclRef) -> Option<Ty> {
        Some(self.impl_item(r)?.1)
    }

    pub(crate) fn iterator_impl(&self, id: TypeDeclId) -> Option<TraitImplId> {
        let impls = self.iterator_impls.get_or_init(|| {
            let mut out = BTreeMap::new();
            for imp in self.k.trait_impls.iter() {
                if self.item_key(imp.impl_trait.id) == ITERATOR
                    && let Some(TyKind::Adt(s)) =
                        imp.impl_trait.generics.types.iter().next().map(Ty::kind)
                {
                    out.entry(s.id).or_insert(imp.def_id);
                }
            }
            out
        });
        impls.get(&id).copied()
    }

    /// The `Iterator` impl of `r`, and its `Item`.
    fn impl_item(&self, r: &TypeDeclRef) -> Option<(TraitImplId, Ty)> {
        let imp = &self.k.trait_impls[self.iterator_impl(r.id)?];
        let of = imp.impl_trait.generics.types.iter().next()?;
        let TyKind::Adt(of) = of.kind() else {
            return None;
        };
        let any = |(i, t): (TypeVarId, &Ty)| matches!(t.kind(), TyKind::TypeVar(v) if var(*v) == i);
        if !of.generics.types.iter_enumerated().all(any) || !of.generics.const_generics.is_empty() {
            return None;
        }
        let item = imp.types.iter().next()?.skip_binder.value.clone();
        let item = self.with_items(item, &r.generics);
        // It can be in terms of the impl's own bounds, which `r` doesn't have.
        let item = crate::inst::try_instantiate(item, &r.generics)?;
        Some((imp.def_id, item))
    }

    /// The items of `r`, a std adapter whose impl names them by a parameter
    /// of its own.
    fn std_item(&self, r: &TypeDeclRef) -> Option<Ty> {
        let of = r.generics.types.iter().next()?;
        let lent = |kind| TyKind::Ref(Region::Erased, of.clone(), kind).into_ty();
        match self.item_key(r.id).as_str() {
            "core::slice::iter::Iter" => return Some(lent(RefKind::Shared)),
            "core::slice::iter::IterMut" => return Some(lent(RefKind::Mut)),
            "alloc::vec::into_iter::IntoIter" => return Some(of.clone()),
            _ => {}
        }
        let mut args = r.generics.types.iter().map(Ty::kind);
        let (Some(TyKind::Adt(of)), f) = (args.next(), args.next()) else {
            return None;
        };
        match self.item_key(r.id).strip_prefix("core::iter::adapters::")? {
            "copied::Copied" | "cloned::Cloned" => {
                let item = self.std_item(of).or_else(|| Some(self.impl_item(of)?.1))?;
                match item.kind() {
                    TyKind::Ref(_, t, _) => Some(t.clone()),
                    _ => None,
                }
            }
            "map::Map" => {
                let Some(TyKind::Adt(f)) = f else {
                    return None;
                };
                let TypeSource::Closure { info } = &self.k.type_decls.get(f.id)?.src else {
                    return None;
                };
                Some(info.signature.skip_binder.output.clone())
            }
            _ => None,
        }
    }

    /// The `next` of the iterator, or the `poll` of the future, that `bound` is
    /// a local impl for.
    pub(crate) fn step_of(&self, bound: &TraitRef) -> Option<FnPtr> {
        let TraitRefKind::TraitImpl(of) = &bound.kind else {
            return None;
        };
        let imp = self.k.trait_impls.get(of.id)?;
        let of_trait = self.item_key(imp.impl_trait.id);
        if !imp.item_meta.is_local || !matches!(of_trait.as_str(), ITERATOR | FUTURE) {
            return None;
        }
        let id = imp.methods.get(TraitMethodId::ZERO)?.skip_binder.id;
        // The lifetime of `&mut self` comes after those of the impl.
        let mut args = of.generics.clone();
        for _ in args.regions.len()..self.k.fun_decls[id].generics.regions.len() {
            args.regions.push(Region::Erased);
        }
        Some(FnPtr::new(FnPtrKind::Fun(id), *args))
    }

    /// Whether `sig`, of a function with the parameters `g`, gives items of
    /// an iterator that no bound names, so BAML has no type for them.
    pub(crate) fn gives_items(&self, sig: &FunSig, g: &GenericParams) -> bool {
        let named = |of: TypeVarId| {
            let constraints = g.trait_type_constraints.iter();
            let mut bounds = g.trait_clauses.iter().map(|c| &c.trait_.skip_binder);
            constraints
                .map(|c| &c.skip_binder.trait_ref.trait_decl_ref)
                .any(|c| is_of(c, of))
                || bounds.any(|c| {
                    let t = c.generics.types.iter().next();
                    self.is_local_trait(c.id) && t.is_some_and(|t| self.items_of(t) == Some(of))
                })
        };
        let mut gives = false;
        sig.output.visit_once(|t: &Ty| {
            gives |= self.items_of(t).is_some_and(|of| !named(of));
        });
        gives
    }

    /// `t`, with the items of its type parameters as they are for `args`.
    fn with_items(&self, mut t: Ty, args: &GenericArgs) -> Ty {
        if !crate::inst::is_concrete(args) {
            return t;
        }
        t.dyn_visit_mut(|part: &mut Ty| {
            if let Some(of) = self.items_of(part)
                && let Some(TyKind::Adt(of)) = args.types.get(of).map(Ty::kind)
                && let Some(item) = self.std_item(of).or_else(|| Some(self.impl_item(of)?.1))
            {
                *part = item;
            }
        });
        t
    }

    /// What the closure or function of type `t` returns.
    pub(crate) fn closure_output(&self, t: &Ty, g: &GenericParams) -> Option<B> {
        if let TyKind::FnDef(f) = t.kind() {
            let sig = crate::inst::signature_of(self, &f.skip_binder)?;
            return Some(self.ty(&sig.output, g));
        }
        let TyKind::Adt(r) = t.kind() else {
            return None;
        };
        let TypeSource::Closure { info } = &self.k.type_decls.get(r.id)?.src else {
            return None;
        };
        Some(self.ty(&info.signature.skip_binder.output, g))
    }
}

/// `call`, marked when it is `it.next()` through the `Iterator` impl of the
/// type of `it`.
pub(crate) fn marked_next(l: &Lower, f: &FnPtr, it: Option<&Expr>, t: &Ty, call: Expr) -> Expr {
    let is_next = matches!(l.cx.iterator(t, l.g), Some(Source::Local(imp, _))
        if impl_next(&l.cx.k.trait_impls[imp], t)
            .and_then(|n| l.cx.local_callee(&l.cx.to_copy(n)))
            == l.cx.local_callee(f));
    match it {
        Some(it) if is_next => Expr::Op(Op::Next, vec![it.clone(), call]),
        _ => call,
    }
}

/// The `next` of the `Iterator` impl for `t`.
fn impl_next(imp: &TraitImpl, t: &Ty) -> Option<FnPtr> {
    let args = match t.kind() {
        TyKind::Ref(_, t, _) => return impl_next(imp, t),
        TyKind::Adt(r) => r.generics.clone(),
        _ => Box::new(GenericArgs::empty()),
    };
    let m = imp.methods.get(TraitMethodId::ZERO)?;
    Some(FnPtr::new(FnPtrKind::Fun(m.skip_binder.id), *args))
}

fn type_var(t: &Ty) -> Option<TypeVarId> {
    match t.kind() {
        TyKind::TypeVar(v) => Some(var(*v)),
        _ => None,
    }
}

pub(crate) fn var<Id>(v: DeBruijnVar<Id>) -> Id {
    match v {
        DeBruijnVar::Free(v) | DeBruijnVar::Bound(_, v) => v,
    }
}

/// The iterator `it`, of the Rust type `t`, as a `baml.iter.Iterator`, and
/// the type of its elements.
pub(crate) fn lazily(l: &mut Lower, it: Expr, t: &Ty) -> Option<(Expr, B)> {
    match l.cx.iterator(t, l.g)? {
        Source::Lazy(item) => Some((it, item)),
        Source::Local(imp, item) => {
            let cx = l.cx;
            let next = cx.to_copy(impl_next(&cx.k.trait_impls[imp], t)?);
            let id = cx.local_callee(&next)?;
            if !cx.in_out(id).is_empty() {
                return replaced(l, it, t, &next, id, &item).map(|it| (it, item));
            }
            let mut it = it;
            if !steps_once(cx, t, id) {
                it.rewrite(&mut |e| {
                    if let Expr::Op(Op::IterMut, of) = e {
                        *e = of.remove(0);
                    }
                });
            }
            let source_ty = cx.quiet(|| l.ty(t));
            let source = l.fresh(Some("source".into()), t.clone(), Origin::Lambda);
            let pulled = l.local_call(id, &next, vec![Expr::Local(source)]);
            let (pull, given) = if nullable(&item) {
                cx.need(Support::Some);
                let some = B::Apply("root.Some".into(), vec![item.clone()]);
                ("pull_some", some)
            } else {
                ("pull", item.clone())
            };
            let given = B::Optional(Box::new(given));
            let next = Expr::Lambda(vec![source], given, vec![Stmt::Tail(pulled)]);
            // BAML does not parse a function type in those of a call.
            let targs = if has_function(&source_ty) {
                vec![]
            } else {
                vec![source_ty, item.clone()]
            };
            let it = rstd(l, pull, targs, vec![it, next]);
            Some((it, item))
        }
    }
}

fn has_function(t: &B) -> bool {
    t.to_string().contains("->")
}

/// The type parameter that `t` is, if it can be iterated from both ends.
fn ends_param(cx: &Cx, t: &Ty, g: &GenericParams) -> bool {
    type_var(t).is_some_and(|id| {
        let mut bounds = g.trait_clauses.iter().map(|c| &c.trait_.skip_binder);
        bounds.any(|of| is_of(of, id) && cx.item_key(of.id) == DOUBLE_ENDED)
    })
}

/// The items of `t`, a parameter that can be iterated from both ends.
pub(crate) fn ends_item(l: &Lower, t: &Ty) -> Option<B> {
    let t = crate::std_table::peeled(t);
    match l.cx.iterator(t, l.g)? {
        Source::Lazy(item) if ends_param(l.cx, t, l.g) && !nullable(&item) => Some(item),
        _ => None,
    }
}

/// The argument `it`, of type `t`, for the parameter of type `input` that
/// iterates over items of type `item`.
pub(crate) fn given(
    l: &mut Lower,
    it: Expr,
    (t, input): (&Ty, &Ty),
    item: &B,
    params: &GenericParams,
) -> Expr {
    let is_iterator = |t: &B| matches!(t, B::Apply(name, _) if name == "baml.iter.Iterator");
    let held = match l.cx.iterator(t, l.g) {
        Some(Source::Lazy(held) | Source::Local(_, held)) => Some((true, held)),
        None => match l.ty(t) {
            B::Array(held) => Some((false, *held)),
            _ if is_range(l, t) => l.cx.adt_of(t).and_then(|(_, r)| {
                let item = r.generics.types.iter().next()?;
                Some((false, l.ty(item)))
            }),
            _ => None,
        },
    };
    let ends = ends_param(l.cx, input, params);
    match held {
        // Each of its items is iterated too.
        Some((lazy, B::Array(of))) if is_iterator(item) => {
            let it = coerced(l, it, t);
            let (f, it) = match it {
                Expr::Method(list, m, _) if !lazy && m == "iter" => ("list_iters", *list),
                it => ("iter_iters", it),
            };
            rstd(l, f, vec![*of], vec![it])
        }
        Some((_, held)) if ends => match coerced(l, it, t) {
            Expr::Method(list, m, _) if m == "iter" => {
                rstd(l, "both_ends", vec![held], vec![*list])
            }
            it => rstd(l, "iter_both_ends", vec![held], vec![it]),
        },
        _ => coerced(l, it, t),
    }
}

/// Whether each call of `next`, that of the iterator `t` around an `iter_mut`,
/// gives the next item of that as the second of a pair: it asks for one, and
/// nothing else does.
fn steps_once(cx: &Cx, t: &Ty, next: FunDeclId) -> bool {
    const ITER_MUT: &str = "core::slice::iter::IterMut";
    let holds = |t: &Ty| {
        let mut found = false;
        t.visit_once(|r: &TypeDeclRef| found |= cx.item_key(r.id) == ITER_MUT);
        found
    };
    let TyKind::Adt(r) = crate::std_table::peeled(t).kind() else {
        return false;
    };
    let is_pair = cx.impl_item(r).is_some_and(|(_, item)| {
        matches!(item.kind(), TyKind::Adt(r) if cx.adt(r) == Adt::Tuple
            && r.generics.types.len() == 2
            && matches!(r.generics.types[TypeVarId::new(1)].kind(), TyKind::Ref(_, _, RefKind::Mut)))
    });
    let mut keeps_items = false;
    for t in cx.field_tys(r.id) {
        t.visit_once(|t: &Ty| {
            keeps_items |=
                matches!(t.kind(), TyKind::Ref(_, _, RefKind::Mut)) || cx.items_of(t).is_some();
        });
    }
    let Body::Structured(body) = &cx.k.fun_decls[next].body else {
        return false;
    };
    let (mut asks, mut others) = (0, 0);
    body.body.dyn_visit_in_body(|s: &StatementKind| match s {
        StatementKind::Loop(_) => others += 1,
        StatementKind::Call { call, .. } => {
            let given = call.args.iter().filter(|a| holds(a.ty())).count();
            let is_next = matches!(&call.func, FnOperand::Regular(f)
                if crate::names::std_key(cx, f).starts_with("Iterator")
                    && crate::names::std_key(cx, f).ends_with("::next"));
            if given > 0 && is_next {
                asks += 1;
            } else {
                others += given;
            }
        }
        _ => {}
    });
    is_pair && !keeps_items && asks == 1 && others == 0
}

/// The iterator at the place `it` when each `next`, of the function `id`,
/// gives the place a new value.
fn replaced(
    l: &mut Lower,
    it: Expr,
    t: &Ty,
    next: &FnPtr,
    id: FunDeclId,
    item: &B,
) -> Option<Expr> {
    let is_place = matches!(it, Expr::Local(_) | Expr::Field(..) | Expr::Index(..));
    if !is_place || l.cx.in_out(id).len() != 1 || nullable(item) {
        return None;
    }
    let sig = crate::inst::signature_of(l.cx, next)?;
    let ret = l.fresh(Some("item".into()), sig.output, Origin::Binder);
    let new = l.fresh(Some("rest".into()), t.clone(), Origin::Binder);
    let call = l.local_call(id, next, vec![it.clone()]);
    let mut body = vec![Stmt::LetTuple(vec![ret, new], call)];
    l.write(it, Expr::Local(new), &mut body);
    body.push(Stmt::Tail(Expr::Local(ret)));
    let next = Expr::Lambda(vec![], B::Optional(Box::new(item.clone())), body);
    Some(rstd(l, "generated", vec![item.clone()], vec![next]))
}

/// `it` as a `baml.iter.Iterator` where one is wanted: a list gives one of
/// its own.
pub(crate) fn coerced(l: &mut Lower, it: Expr, t: &Ty) -> Expr {
    match lazily(l, it.clone(), t) {
        Some((it, _)) => it,
        None if let Some(item) = l.cx.lent_items(t, l.g) => {
            rstd(l, "shifted", vec![item], vec![it])
        }
        None => match l.ty(t) {
            B::Optional(item) => rstd(l, "option_items", vec![*item], vec![it]),
            B::Map(..) => crate::std_collections::items(l, it, t)
                .unwrap_or_else(|| l.cx.hole("iterator over a map with such keys")),
            _ if is_range(l, t) && !matches!(it, Expr::Op(Op::Range(_), _)) => {
                range_items(l, it, t)
            }
            _ => it,
        }
        .method("iter", vec![]),
    }
}

/// An `Iterator` method on a lazy iterator; `None` when `tys[0]` is none.
pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut [Expr],
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let method = match key {
        "IntoIterator for T::into_iter" | "IntoIterator::into_iter" => "into_iter",
        _ if key.starts_with("Iterator for ") => key.rsplit("::").next()?,
        _ => key.strip_prefix("Iterator::")?,
    };
    let own = args.first()?.clone();
    let (it, item) = match lazily(l, own.clone(), tys.first()?) {
        Some(found) => found,
        None if matches!(method, "flat_map" | "chain")
            && matches!(l.cx.iterator(dest, l.g), Some(Source::Lazy(_))) =>
        {
            let item = list_item(l, &own, tys.first()?);
            (own.clone().method("iter", vec![]), item)
        }
        None if method == "by_ref" && l.cx.lent_items(tys.first()?, l.g).is_some() => {
            (own.clone(), B::Unknown)
        }
        None if (!borrows_iterator(method) || leaves_rest(l, key, args))
            && let Some(item) = l.cx.lent_items(tys.first()?, l.g) =>
        {
            let rest = rstd(l, "shifted", vec![item.clone()], vec![own.clone()]);
            (rest, item)
        }
        None => pulled(l, method, &own, tys.first()?, dest)?,
    };
    let _ = take(args, 0);
    if method == "by_ref" {
        return Some(Mapped::Alias(own));
    }
    // A loop that is no `for` calls the type's own `next`.
    if method == "into_iter" && own != it {
        return Some(Mapped::Expr(Expr::Op(Op::IntoIter, vec![it, own])));
    }
    l.cx.need(Support::Std);
    let e = match method {
        "into_iter" => Expr::Op(Op::IntoIter, vec![it]),
        "next" => {
            let by_hand = rstd(l, "next_or_null", vec![item], vec![it.clone()]);
            Expr::Op(Op::Next, vec![it, by_hand])
        }
        "map" | "filter" | "filter_map" | "flat_map" | "chain" | "find" | "take_while"
        | "skip_while" => it.method(method, vec![take(args, 1)]),
        "enumerate" => rstd(l, "iter_enumerate", vec![item], vec![it]),
        "zip" => {
            let with = take(args, 1);
            let with = coerced(l, with, tys.get(1)?);
            it.method("zip", vec![with])
        }
        "peekable" if !nullable(&item) => it.method("peekable", vec![]),
        "for_each" => {
            let each = it.method("for_each", vec![take(args, 1)]);
            return Some(Mapped::Stmts(vec![Stmt::Expr(each)]));
        }
        "last" if !nullable(&item) => rstd(l, "iter_last", vec![item], vec![it]),
        "fold" => {
            let initial = take(args, 1);
            it.method("reduce", vec![take(args, 2), initial])
        }
        "find_map" => {
            let found = it.method("filter_map", vec![take(args, 1)]);
            let t = crate::cx::element_of_option(&l.ty(dest))?;
            rstd(l, "next_or_null", vec![t], vec![found])
        }
        "position" => rstd(l, "iter_position", vec![item], vec![it, take(args, 1)]),
        // The length of a lazy iterator is not known.
        "size_hint" => Expr::Tuple(vec![big(Expr::int(0)), Expr::null()]),
        "try_for_each" => {
            let (_, e) = crate::std_table::result_tys(l, dest);
            if e == B::Unknown {
                return Some(Mapped::Expr(
                    l.cx.hole("`try_for_each` whose closure gives no `Result`"),
                ));
            }
            rstd(
                l,
                "iter_try_for_each",
                vec![item, e],
                vec![it, take(args, 1)],
            )
        }
        "any" => it.method("some", vec![take(args, 1)]),
        "all" => it.method("every", vec![take(args, 1)]),
        "skip" | "take" => it.method(method, vec![clamped(l, take(args, 1))]),
        "collect" => crate::std_table::collected(l, it.method("collect", vec![]), dest),
        // A shared item would need a copy of its own.
        "cloned" | "copied"
            if !matches!(
                item,
                B::Int | B::BigInt | B::Float | B::Bool | B::String | B::Null
            ) =>
        {
            l.cx.hole(format!("std call {key} of shared items"))
        }
        "cloned" | "copied" | "fuse" => it,
        "count" => big(it.method("count", vec![])),
        "nth" if !nullable(&item) => rstd(l, "iter_nth", vec![item], vec![it, take(args, 1)]),
        "sum" => sum(l, it, dest).unwrap_or_else(|| l.cx.hole(format!("std call {key}"))),
        _ => l.cx.hole(format!("std call {key} on a lazy iterator")),
    };
    Some(Mapped::Expr(e))
}

/// Whether a `&mut` to an item of the list `t` refers to is a copy in BAML.
pub(crate) fn gives_copies(l: &Lower, t: &Ty) -> bool {
    match crate::std_table::peeled(t).kind() {
        TyKind::Slice(t, _) | TyKind::Array(t, ..) => l.cx.is_copied(t),
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Vec => {
            l.cx.is_copied(&r.generics.types[TypeVarId::new(0)])
        }
        _ => false,
    }
}

/// The list adapter `it`, of type `t`, as an iterator for `method` to pull
/// from, and the type of its elements, when `method` may stop before the end:
/// the closures of the adapter run for no element after that.
fn pulled(l: &Lower, method: &str, it: &Expr, t: &Ty, dest: &Ty) -> Option<(Expr, B)> {
    let stops = [
        "any",
        "all",
        "find",
        "find_map",
        "position",
        "nth",
        "try_for_each",
    ];
    let fails = matches!(dest.kind(), TyKind::Adt(r)
        if matches!(l.cx.adt(r), Adt::Result | Adt::Option));
    if !(stops.contains(&method) || method == "collect" && fails) || !is_own(l, it) {
        return None;
    }
    let mut closures = 0;
    let mut of = crate::std_table::peeled(t);
    while let TyKind::Adt(r) = of.kind()
        && let Adt::Foreign(key) = l.cx.adt(r)
        && let Some("map::Map" | "filter::Filter" | "filter_map::FilterMap") =
            key.strip_prefix("core::iter::adapters::")
    {
        closures += 1;
        of = r.generics.types.get(TypeVarId::new(0))?;
    }
    if closures == 0 && method != "try_for_each" {
        return None;
    }
    let item = match l.cx.quiet(|| l.ty(t)) {
        // `None` would be no item or an item that is `None`.
        B::Array(item) if !nullable(&item) || !matches!(method, "find" | "nth") => *item,
        _ => return None,
    };
    let count = Expr::int(closures);
    Some((Expr::Op(Op::Pulled, vec![it.clone(), count]), item))
}

/// What an `Op::Pulled` of `e` is: the last `closures` adapters of the list
/// `e` applied as each element is asked for.
pub(crate) fn pull(e: Expr, closures: usize) -> Expr {
    match e {
        Expr::Method(list, f, args)
            if closures > 0 && matches!(f.as_str(), "map" | "filter" | "filter_map") =>
        {
            pull(*list, closures - 1).method(&f, args)
        }
        e => e.method("iter", vec![]),
    }
}

/// What `from_fn` or `repeat_with` gives for `f`, a `t`: an iterator of what
/// each call of `f` does.
pub(crate) fn generated(l: &mut Lower, t: &Ty, f: Expr) -> Option<Expr> {
    let Source::Lazy(item) = l.cx.iterator(t, l.g)? else {
        return None;
    };
    if nullable(&item) {
        return None;
    }
    Some(rstd(l, "generated", vec![item], vec![f]))
}

fn nullable(t: &B) -> bool {
    matches!(t, B::Optional(_) | B::Null)
}

/// The sum of what `it` gives, as a `dest`.
fn sum(l: &Lower, it: Expr, dest: &Ty) -> Option<Expr> {
    if matches!(dest.kind(), TyKind::Scalar(ScalarTy::Float(FloatTy::F64))) {
        return Some(rstd(l, "float_sum", vec![], vec![it]));
    }
    let w = std_num::of_ty(dest)?;
    let big = l.ty(dest) == B::BigInt;
    Some(std_num::ranged(l, "sum", it, w, big))
}

/// Whether `t` applies a closure to each element, or may: `nth` calls it
/// for no element past the one it gives, and BAML's list has them all.
fn runs_closure(l: &Lower, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => runs_closure(l, t),
        TyKind::Adt(r) => {
            l.cx.adt(r) == Adt::Closure || r.generics.types.iter().any(|t| runs_closure(l, t))
        }
        TyKind::FnDef(_) | TyKind::FnPtr(_) | TyKind::DynTrait(_) | TyKind::TypeVar(_) => true,
        _ => false,
    }
}

/// The Rust type of the place `e`, if it is a local or a field of one.
fn place_ty(l: &Lower, e: &Expr) -> Option<Ty> {
    match e {
        Expr::Local(i) => l.rty.get(*i).cloned(),
        Expr::Field(base, name) => {
            let (Adt::Struct(_), r) = l.cx.adt_of(&place_ty(l, base)?)? else {
                return None;
            };
            let TypeDeclKind::Struct(fields) = &l.cx.k.type_decls[r.id].kind else {
                return None;
            };
            let mut fields = fields.iter().enumerate();
            let (_, found) =
                fields.find(|(i, _)| l.cx.field_name(r.id, None, FieldId::new(*i)) == *name)?;
            Some(found.ty.clone())
        }
        _ => None,
    }
}

/// Whether `t` is a list rather than an iterator over one, both a list in BAML.
pub(crate) fn is_collection(l: &Lower, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => is_collection(l, t),
        TyKind::Array(..) | TyKind::Slice(..) => true,
        TyKind::Adt(r) => l.cx.adt(r) == Adt::Vec,
        _ => false,
    }
}

/// Whether `it` is a local or a field that holds a list, not an iterator.
pub(crate) fn is_collection_place(l: &Lower, it: &Expr) -> bool {
    place_ty(l, it).is_some_and(|t| is_collection(l, &t))
}

/// Whether the list `it` was made for the call it is given to, so nothing
/// sees that the call leaves items in it.
fn is_own(l: &Lower, it: &Expr) -> bool {
    match it {
        Expr::Local(i) if l.locals[*i].is_temp() => true,
        it => is_collection_place(l, it),
    }
}

/// Whether `method` takes its iterator by reference even where the source does
/// not say so.
fn borrows_iterator(method: &str) -> bool {
    matches!(
        method,
        "next"
            | "size_hint"
            | "find"
            | "find_map"
            | "position"
            | "rposition"
            | "any"
            | "all"
            | "try_fold"
            | "try_for_each"
            | "nth"
    )
}

/// Whether an `Iterator` method that can stop part way is called on a list
/// iterator the source names, whose owner could go on with the rest.
pub(crate) fn leaves_rest(l: &Lower, key: &str, args: &[Expr]) -> bool {
    key.starts_with("Iterator")
        && matches!(
            key.rsplit("::").next(),
            Some("find" | "position" | "any" | "all" | "try_fold" | "try_for_each" | "nth")
        )
        && matches!(args.first(), Some(Expr::Local(it))
            if matches!(l.locals[*it].origin, Origin::User | Origin::Param))
        && !is_own(l, &args[0])
}

/// The type of the items of `it`, a list or a range made one, of the Rust
/// type `t`.
pub(crate) fn list_item(l: &Lower, it: &Expr, t: &Ty) -> B {
    match it {
        Expr::Op(Op::Range(true), _) => B::BigInt,
        Expr::Op(Op::Range(false), _) => B::Int,
        // What `std_table` makes of a range it walks.
        Expr::Call(path, _) if path.last().is_some_and(|f| f == "big_range_list") => B::BigInt,
        Expr::Call(path, _) if path.last().is_some_and(|f| f == "range_list") => B::Int,
        _ => crate::cx::element(l.cx.quiet(|| l.ty(t))),
    }
}

/// An `Iterator` method on an iterator over a list, which is the list.
pub(crate) fn on_list(
    l: &Lower,
    key: &str,
    args: &mut [Expr],
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let method = match key.strip_prefix("Iterator::") {
        Some(m) => m,
        None => key.strip_prefix("Iterator for ")?.rsplit("::").next()?,
    };
    let list = |t: &Ty| match l.cx.quiet(|| l.ty(t)) {
        B::Array(item) => Some(*item),
        _ => None,
    };
    let item = match list_item(l, args.first()?, tys.first()?) {
        B::Unknown => return None,
        item => item,
    };
    let it = take(args, 0);
    let e = match method {
        "all" => it.method("every", vec![take(args, 1)]),
        "any" => it.method("some", vec![take(args, 1)]),
        "find" if !nullable(&item) => it.method("find", vec![take(args, 1)]),
        // Through `by_ref`, the iterator goes on from where this one stops.
        "take_while" | "skip_while" if !matches!(tys.first()?.kind(), TyKind::Ref(..)) => it
            .method("iter", vec![])
            .method(method, vec![take(args, 1)])
            .method("collect", vec![]),
        "position" => {
            let at = it.method("find_index", vec![take(args, 1)]);
            rstd(l, "option_big", vec![], vec![at])
        }
        "rposition" => {
            let at = it.method("find_last_index", vec![take(args, 1)]);
            rstd(l, "option_big", vec![], vec![at])
        }
        "filter_map" | "flat_map" => {
            list(dest).filter(|t| !nullable(t))?;
            it.method(method, vec![take(args, 1)])
        }
        "fold" => {
            let initial = take(args, 1);
            it.method("reduce", vec![take(args, 2), initial])
        }
        "for_each" => {
            let each = it
                .method("iter", vec![])
                .method("for_each", vec![take(args, 1)]);
            return Some(Mapped::Stmts(vec![Stmt::Expr(each)]));
        }
        "find_map" => {
            let (t, u) = (item, crate::cx::element_of_option(&l.ty(dest))?);
            rstd(l, "list_find_map", vec![t, u], vec![it, take(args, 1)])
        }
        "cycle" if !nullable(&item) => rstd(l, "list_cycle", vec![item], vec![it]),
        "count" => big(it.method("length", vec![])),
        "sum" => sum(l, it, dest)?,
        "nth" if !nullable(&item) && is_own(l, &it) && !runs_closure(l, tys.first()?) => {
            let n = clamped(l, take(args, 1));
            it.method("at", vec![n])
        }
        "last" if !nullable(&item) => it.method("at", vec![Expr::int(-1)]),
        "peekable" => it,
        "chain" if list(tys.get(1)?).is_some() => it.method("concat", vec![take(args, 1)]),
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
