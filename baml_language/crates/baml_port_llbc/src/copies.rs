//! Copies. BAML shares classes, lists and maps where Rust copies or clones
//! them. Sharing is as good as a copy when nothing ever changes the value,
//! so only a type the crate can change gets a real one.

use crate::cx::{Adt, Cx, Foreign, Time, foreign_ty};
use crate::ir::{Expr, Origin, Stmt};
use crate::lower::Lower;
use crate::std_table::rstd;
use crate::visit::VisitOnce;
use charon_lib::ast::from_rustc::AttributeKind;
use charon_lib::ast::llbc_ast::{Statement, StatementKind};
use charon_lib::ast::{
    Attribute, Body, BodyVisitable, BorrowKind, FnPtr, FnPtrKind, FunDecl, FunDeclId, FunSource,
    GenericArgs, Place, ProjectionElem, RefKind, Rvalue, ScalarTy, TraitImpl, TraitImplId,
    TraitRefKind, Ty, TyKind, TypeDeclId, TypeDeclKind, TypeDeclRef,
};
use std::collections::BTreeSet;

impl Cx<'_> {
    /// Whether a change to a value of type `t` would show through another
    /// reference to it.
    pub(crate) fn shares(&self, t: &Ty) -> bool {
        if let Some(known) = self.shares.borrow().get(t) {
            return *known;
        }
        let shares = self.shares_in(t, &mut BTreeSet::new());
        self.shares.borrow_mut().insert(t.clone(), shares);
        shares
    }

    fn shares_in(&self, t: &Ty, seen: &mut BTreeSet<TypeDeclId>) -> bool {
        match t.kind() {
            TyKind::Array(..) | TyKind::Slice(..) => true,
            TyKind::Adt(r) if self.rust_type_ref(r).is_some() => true,
            TyKind::Adt(r) => {
                let mut args = r.generics.types.iter();
                match self.adt(r) {
                    Adt::Vec | Adt::Cell | Adt::Range | Adt::RangeFrom | Adt::RangeTo => true,
                    Adt::Unit | Adt::Str | Adt::String | Adt::Shared | Adt::Closure => false,
                    Adt::UnitEnum(_) => false,
                    Adt::Struct(_) | Adt::DataEnum(_) => {
                        args.any(|t| self.shares_in(t, seen))
                            || self.changed().contains(&r.id)
                            || (seen.insert(r.id)
                                && self.field_tys(r.id).any(|t| self.shares_in(t, seen)))
                    }
                    Adt::Foreign(key) => match foreign_ty(&key) {
                        Some(Foreign::Is(t)) => matches!(t, baml_codegen::Ty::Array(_)),
                        // Nothing changes an error.
                        Some(Foreign::Support(class)) => !class.ends_with("Error"),
                        Some(Foreign::Arg(_)) => args.any(|t| self.shares_in(t, seen)),
                        Some(Foreign::Process("ExitStatus") | Foreign::Os(_)) => false,
                        _ => true,
                    },
                    _ => args.any(|t| self.shares_in(t, seen)),
                }
            }
            _ => false,
        }
    }

    pub(crate) fn field_tys(&self, id: TypeDeclId) -> impl Iterator<Item = &Ty> {
        let fields: Vec<&Ty> = match self.k.type_decls.get(id).map(|d| &d.kind) {
            Some(TypeDeclKind::Struct(fields)) => fields.iter().map(|f| &f.ty).collect(),
            Some(TypeDeclKind::Enum(variants)) => variants
                .iter()
                .flat_map(|v| v.fields.iter().map(|f| &f.ty))
                .collect(),
            _ => vec![],
        };
        fields.into_iter()
    }

    /// The local types some function writes a field of, replaces through a
    /// reference, or hands to other crates to change.
    fn changed(&self) -> &BTreeSet<TypeDeclId> {
        self.changed.get_or_init(|| {
            let changed = |d: &FunDecl| {
                let mut out = BTreeSet::new();
                let Body::Structured(body) = &d.body else {
                    return out;
                };
                if !d.item_meta.is_local {
                    return out;
                }
                body.body.dyn_visit_in_body(|s: &Statement| match &s.kind {
                    StatementKind::Assign(dest, value) => {
                        mark(dest, true, &mut out);
                        if let Rvalue::Ref { place, kind, .. } = &**value
                            && !matches!(kind, BorrowKind::Shared | BorrowKind::Shallow)
                        {
                            mark(place, false, &mut out);
                        }
                    }
                    StatementKind::Call { call, dest, .. } => {
                        mark(dest, true, &mut out);
                        let local = match &call.func {
                            charon_lib::ast::FnOperand::Regular(f) => self.local_callee(f),
                            charon_lib::ast::FnOperand::Dynamic(..) => None,
                        };
                        if local.is_none() {
                            for a in &call.args {
                                if let TyKind::Ref(_, t, RefKind::Mut) = a.ty().kind()
                                    && let TyKind::Adt(r) = t.kind()
                                {
                                    out.insert(r.id);
                                }
                            }
                        }
                    }
                    _ => {}
                });
                out
            };
            let all = |fns: &mut dyn Iterator<Item = (&FunDecl, &BTreeSet<TypeDeclId>)>| {
                fns.flat_map(|(_, changed)| changed).copied().collect()
            };
            self.facts.changed.of(self.k, changed, all)
        })
    }

    /// Whether `baml.deep_copy` of a value of type `t` is its clone: it
    /// holds nothing Rust shares, and no type with a `Clone` of its own.
    pub(crate) fn deep_copies(&self, t: &Ty) -> bool {
        self.deep_copies_in(t, false, &mut BTreeSet::new())
    }

    /// `field`: `t` is the type of one, whose type parameters stand for the
    /// arguments of the type it is in, which are checked on their own.
    fn deep_copies_in(&self, t: &Ty, field: bool, seen: &mut BTreeSet<TypeDeclId>) -> bool {
        match t.kind() {
            TyKind::Scalar(_) => true,
            TyKind::Array(t, ..) | TyKind::Slice(t, _) => self.deep_copies_in(t, field, seen),
            TyKind::Ref(_, t, RefKind::Shared) => !self.shares(t),
            TyKind::Adt(r) if self.rust_type_ref(r).is_some() => false,
            TyKind::Adt(r) => {
                let args = match self.adt(r) {
                    Adt::Cell | Adt::Closure => false,
                    // Two copies of what can't change are as good as one.
                    Adt::Shared => r
                        .generics
                        .types
                        .iter()
                        .all(|t| crate::boundary::frozen_through(self, t)),
                    Adt::Foreign(key) => match foreign_ty(&key) {
                        Some(Foreign::Is(_)) => return true,
                        Some(Foreign::Arg(_) | Foreign::Map | Foreign::Set) => true,
                        _ => false,
                    },
                    _ => true,
                } && self
                    .held_types(r)
                    .iter()
                    .all(|t| self.deep_copies_in(t, field, seen));
                args && (!matches!(self.adt(r), Adt::Struct(_) | Adt::DataEnum(_))
                    || !seen.insert(r.id)
                    || (!self.clones_by_hand(r)
                        && self
                            .field_tys(r.id)
                            .all(|t| self.deep_copies_in(t, true, seen))))
            }
            TyKind::TypeVar(_) => field,
            _ => false,
        }
    }

    /// The type arguments of `r` a value holds: all but how a map hashes.
    fn held_types<'t>(&self, r: &'t TypeDeclRef) -> Vec<&'t Ty> {
        let held = match self.adt(r) {
            Adt::Foreign(key) => match foreign_ty(&key) {
                Some(Foreign::Map) => 2,
                Some(Foreign::Set) => 1,
                _ => usize::MAX,
            },
            _ => usize::MAX,
        };
        r.generics.types.iter().take(held).collect()
    }

    /// The method that clones an `id`, a type of the crate's own.
    pub(crate) fn clone_method(&self, id: TypeDeclId) -> Option<FunDeclId> {
        let mut impls = self.impls_for(id);
        let imp = impls.find(|imp| self.item_key(imp.impl_trait.id) == "core::clone::Clone")?;
        // Those of a derived impl are the type's own.
        if !is_derived(imp) && !imp.generics.types.is_empty() {
            return None;
        }
        let clone = imp.methods.iter().next()?.skip_binder.id;
        self.k
            .fun_decls
            .get(clone)?
            .item_meta
            .is_local
            .then_some(clone)
    }

    /// Whether `t` is `Copy`, going by its impls.
    pub(crate) fn is_copy(&self, t: &Ty) -> bool {
        match t.kind() {
            TyKind::Scalar(_) | TyKind::Ref(_, _, RefKind::Shared) => true,
            TyKind::Adt(r) => {
                let types = self.copy_types.get_or_init(|| {
                    let is_copy = |id| self.item_key(id) == "core::marker::Copy";
                    let impls = self.k.trait_impls.iter();
                    impls
                        .filter(|imp| is_copy(imp.impl_trait.id))
                        .filter_map(|imp| {
                            match imp.impl_trait.generics.types.iter().next()?.kind() {
                                TyKind::Adt(s) => Some(s.id),
                                _ => None,
                            }
                        })
                        .collect()
                });
                let args = || r.generics.types.iter().all(|t| self.is_copy(t));
                (types.contains(&r.id) || self.adt(r) == Adt::Tuple) && args()
            }
            _ => false,
        }
    }

    fn clones_by_hand(&self, r: &TypeDeclRef) -> bool {
        self.impls_for(r.id)
            .any(|imp| !is_derived(imp) && self.item_key(imp.impl_trait.id) == "core::clone::Clone")
    }

    /// Whether BAML's own operation stands for the methods of the local impl
    /// `id` of a std trait: structural equality, or a copy.
    pub(crate) fn is_builtin_impl(&self, id: TraitImplId) -> bool {
        if let Some(known) = self.builtin_impls.borrow().get(&id) {
            return *known;
        }
        // An impl for a recursive type reaches itself.
        self.builtin_impls.borrow_mut().insert(id, true);
        let Some(imp) = self.k.trait_impls.get(id) else {
            return true;
        };
        let builtin = match self.short(imp.impl_trait.id).as_str() {
            "Eq" | "Copy" | "Destruct" => true,
            "Debug" => matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
                Some(TyKind::Adt(r)) if self.prints_variants(r)),
            "PartialEq" | "Hash" => {
                let of = imp.impl_trait.generics.types.iter().next();
                let by_component = |t: &Ty| match t.kind() {
                    TyKind::Adt(r) => self
                        .field_tys(r.id)
                        .any(|t| crate::std_path::holds_path(self, t)),
                    _ => false,
                };
                is_derived(imp)
                    && !of.is_some_and(by_component)
                    && imp
                        .methods
                        .iter()
                        .all(|m| self.by_hand(m.skip_binder.id).is_none())
            }
            // The order of the one number such a struct is.
            "PartialOrd" | "Ord" => {
                let of = imp.impl_trait.generics.types.iter().next();
                is_derived(imp)
                    && of.is_some_and(|t| {
                        matches!(
                            self.unwrapped(t).kind(),
                            TyKind::Scalar(ScalarTy::Integer(_) | ScalarTy::Char)
                        )
                    })
            }
            "Clone" => {
                let of = imp.impl_trait.generics.types.iter().next();
                is_derived(imp) && of.is_some_and(|t| self.copy_clones(t))
            }
            _ => false,
        };
        self.builtin_impls.borrow_mut().insert(id, builtin);
        builtin
    }

    /// Whether a copy BAML makes of a value of type `t` is its derived clone.
    fn copy_clones(&self, t: &Ty) -> bool {
        !self.shares(t) || self.deep_copies(t)
    }

    /// Whether `id` is the copy of a `clone` made for types whose values
    /// BAML has no copy for, as a handle is one: the impl is built in, and
    /// this method of it is not.
    pub(crate) fn clones_by_parts(&self, id: FunDeclId) -> bool {
        let FunSource::TraitImpl { impl_ref, .. } = &self.k.fun_decls[id].src else {
            return false;
        };
        let imp = &self.k.trait_impls[impl_ref.id];
        self.copies.contains_key(&id)
            && self.short(imp.impl_trait.id) == "Clone"
            && (imp.impl_trait.generics.types.iter().next())
                .and_then(|t| crate::inst::try_instantiate(t.clone(), &impl_ref.generics))
                .is_some_and(|t| !self.copy_clones(&t))
    }

    /// The first impl the body of `id` uses that BAML has nothing built in for.
    fn by_hand(&self, id: FunDeclId) -> Option<TraitImplId> {
        let mut found = None;
        self.k.fun_decls.get(id)?.body.visit_once(|f: &FnPtr| {
            if found.is_none() {
                found = self.hand_written_arg(f).or_else(|| {
                    let callee = self.local_callee(f)?;
                    let imp = self.impl_of(callee)?;
                    (std_operation(&self.short(self.k.trait_impls[imp].impl_trait.id))
                        && !self.is_builtin_impl(imp))
                    .then_some(imp)
                });
            }
        });
        found
    }

    pub(crate) fn impl_of(&self, id: FunDeclId) -> Option<TraitImplId> {
        match &self.k.fun_decls.get(id)?.src {
            FunSource::TraitImpl { impl_ref, .. } => Some(impl_ref.id),
            _ => None,
        }
    }

    /// An impl of equality, order or hashing that a type argument of `f`
    /// brings, and that BAML's own operation would not call.
    pub(crate) fn hand_written_arg(&self, f: &FnPtr) -> Option<TraitImplId> {
        let mut found = None;
        f.visit_once(|k: &TraitRefKind| {
            if let TraitRefKind::TraitImpl(r) = k
                && let Some(imp) = self.k.trait_impls.get(r.id)
                && imp.item_meta.is_local
                && matches!(
                    self.short(imp.impl_trait.id).as_str(),
                    "PartialEq" | "PartialOrd" | "Ord" | "Hash"
                )
                && !self.is_builtin_impl(r.id)
            {
                found.get_or_insert(r.id);
            }
        });
        found
    }

    /// Whether keys ordered by the derived `imp` are the same key exactly when
    /// they are equal, as a BAML map has it, so that only their order needs
    /// `imp`.
    pub(crate) fn orders_keys(&self, imp: TraitImplId) -> bool {
        let imp = &self.k.trait_impls[imp];
        let equality = |r: &TypeDeclRef| {
            self.impls_for(r.id)
                .find(|eq| self.short(eq.impl_trait.id) == "PartialEq")
        };
        self.short(imp.impl_trait.id) == "Ord"
            && is_derived(imp)
            && imp.generics.is_empty()
            && matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
                Some(TyKind::Adt(r))
                    if equality(r).is_some_and(|eq| self.is_builtin_impl(eq.def_id)))
    }

    /// Whether `{:?}` of an `r` is the name of a variant, and nothing else.
    pub(crate) fn prints_variants(&self, r: &TypeDeclRef) -> bool {
        matches!(self.adt(r), Adt::UnitEnum(_))
            && self
                .impls_for(r.id)
                .any(|imp| is_derived(imp) && self.short(imp.impl_trait.id) == "Debug")
    }

    /// The method that orders keys of type `t`, when it is one
    /// [`Self::orders_keys`] accepts.
    pub(crate) fn key_order(&self, t: &Ty) -> Option<FunDeclId> {
        let TyKind::Adt(r) = t.kind() else {
            return None;
        };
        let mut impls = self.impls_for(r.id);
        let imp = impls.find(|imp| self.orders_keys(imp.def_id))?;
        Some(imp.methods.iter().next()?.skip_binder.id)
    }

    /// A type `f` is told how to clone, and whose clone must be a copy.
    /// `own`: only one of the crate's types.
    pub(crate) fn cloned_arg(&self, f: &FnPtr, own: bool) -> Option<Ty> {
        let mut found = None;
        f.visit_once(|k: &TraitRefKind| {
            if let TraitRefKind::TraitImpl(r) = k
                && let Some(imp) = self.k.trait_impls.get(r.id)
                && self.item_key(imp.impl_trait.id) == "core::clone::Clone"
                && (imp.item_meta.is_local || !own)
                && let Some(t) = imp.impl_trait.generics.types.iter().next()
                && self.shares(t)
            {
                found.get_or_insert(t.clone());
            }
        });
        found
    }
}

/// The std traits whose methods the std table maps to BAML operations.
fn std_operation(name: &str) -> bool {
    matches!(
        name,
        "PartialEq" | "PartialOrd" | "Ord" | "Hash" | "Clone" | "Deref" | "DerefMut"
    )
}

pub(crate) fn is_derived(imp: &TraitImpl) -> bool {
    let attributes = &imp.item_meta.attr_info.attributes;
    attributes
        .iter()
        .any(|a| matches!(a, Attribute::Builtin(AttributeKind::AutomaticallyDerived)))
}

/// Records the types whose objects a write to `p`, or a `&mut` of it, changes.
fn mark(p: &Place, write: bool, out: &mut BTreeSet<TypeDeclId>) {
    let mut p = p;
    if write
        && matches!(p.as_projection(), Some((_, ProjectionElem::Deref)))
        && let TyKind::Adt(r) = p.ty.kind()
    {
        out.insert(r.id);
    }
    while let Some((base, elem)) = p.as_projection() {
        if matches!(elem, ProjectionElem::Field(..))
            && let TyKind::Adt(r) = base.ty.kind()
        {
            out.insert(r.id);
        }
        p = base;
    }
}

/// Whether `t` is an iterator over a list it borrows, which is that list in
/// BAML. To advance one is to take items from the list.
fn borrows_list(cx: &Cx, t: &Ty) -> bool {
    let TyKind::Adt(r) = t.kind() else {
        return false;
    };
    let Adt::Foreign(key) = cx.adt(r) else {
        return false;
    };
    match key.as_str() {
        "core::slice::iter::Iter" | "core::slice::iter::IterMut" => true,
        key if key.starts_with("core::iter::adapters::") => {
            matches!(foreign_ty(key), Some(Foreign::Arg(_)))
                && r.generics.types.iter().any(|t| borrows_list(cx, t))
        }
        _ => false,
    }
}

/// `e`, of type `t`, for a struct or a function to keep: an iterator over a
/// list gets one of its own.
pub(crate) fn kept(cx: &Cx, e: Expr, t: &Ty) -> Expr {
    if borrows_list(cx, t) {
        return whole(e);
    }
    e
}

/// A new list of the items of `e`.
fn whole(e: Expr) -> Expr {
    e.method("concat", vec![Expr::Array(vec![])])
}

/// `e`, of type `t`, as a value of its own.
pub(crate) fn copied(l: &mut Lower, e: Expr, t: &Ty) -> Expr {
    if let TyKind::Ref(_, t, _) = t.kind() {
        return copied(l, e, t);
    }
    if !l.cx.shares(t) {
        return e;
    }
    if borrows_list(l.cx, t) {
        return whole(e);
    }
    let element = match t.kind() {
        TyKind::Array(e, ..) | TyKind::Slice(e, _) => Some(e.clone()),
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Vec => r.generics.types.iter().next().cloned(),
        _ => None,
    };
    if element.is_some_and(|t| !l.cx.shares(&t)) {
        let len = e.clone().method("length", vec![]);
        return e.method("slice", vec![Expr::int(0), len]);
    }
    cloned(l, e, t).unwrap_or_else(|| l.cx.hole("copy of a value that holds shared state"))
}

/// The clone of `e`, of type `t`, made part by part where it holds something
/// Rust shares or clones in a way of its own.
fn cloned(l: &mut Lower, e: Expr, t: &Ty) -> Option<Expr> {
    if !l.cx.shares(t) || matches!(t.kind(), TyKind::Ref(_, _, RefKind::Shared)) {
        return Some(e);
    }
    if borrows_list(l.cx, t) {
        return Some(whole(e));
    }
    if l.cx.deep_copies(t) {
        return Some(Expr::call("baml.deep_copy", vec![e]));
    }
    let each = |l: &mut Lower, t: &Ty| {
        let x = l.fresh(Some("x".into()), t.clone(), Origin::Lambda);
        let own = cloned(l, Expr::Local(x), t)?;
        Some(Expr::Lambda(vec![x], l.ty(t), vec![Stmt::Tail(own)]))
    };
    let r = match t.kind() {
        TyKind::Array(t, ..) | TyKind::Slice(t, _) => {
            let f = each(l, t)?;
            return Some(e.method("map", vec![f]));
        }
        TyKind::Adt(r) => r,
        _ => return None,
    };
    let arg = |i: usize| r.generics.types.iter().nth(i);
    match l.cx.adt(r) {
        Adt::Shared => Some(e),
        Adt::Box => cloned(l, e, arg(0)?),
        Adt::Vec => {
            let f = each(l, arg(0)?)?;
            Some(e.method("map", vec![f]))
        }
        Adt::Option => cloned_option(l, e, arg(0)?),
        // What a `?` breaks with holds no value: it is an `Err`, and BAML
        // reads the error of one, not of a union with an `Ok`.
        Adt::Result if l.cx.is_never(arg(0)?) => {
            let error = cloned(l, e.field("error"), arg(1)?)?;
            let class = baml_codegen::Ty::Apply("Err".into(), vec![l.ty(arg(1)?)]);
            Some(Expr::Construct(class, vec![("error".into(), error)]))
        }
        Adt::Result => {
            let value = each(l, arg(0)?)?;
            let error = each(l, arg(1)?)?;
            let types = vec![l.ty(arg(0)?), l.ty(arg(1)?)];
            Some(rstd(l, "result_cloned", types, vec![e, value, error]))
        }
        Adt::Foreign(key) if matches!(foreign_ty(&key), Some(Foreign::Map)) => {
            let key = each(l, arg(0)?)?;
            let value = each(l, arg(1)?)?;
            let types = vec![l.ty(arg(0)?), l.ty(arg(1)?)];
            Some(rstd(l, "map_cloned", types, vec![e, key, value]))
        }
        Adt::Cell => {
            let held = cloned(l, e.field("value"), arg(0)?)?;
            Some(Expr::Construct(l.ty(t), vec![("value".into(), held)]))
        }
        Adt::Foreign(key) if matches!(foreign_ty(&key), Some(Foreign::Once)) => {
            let held = cloned_option(l, e.field("value"), arg(0)?)?;
            Some(Expr::Construct(l.ty(t), vec![("value".into(), held)]))
        }
        Adt::Tuple => {
            let x = l.fresh(Some("x".into()), t.clone(), Origin::Lambda);
            let parts = r.generics.types.iter().enumerate();
            let parts = parts
                .map(|(i, t)| cloned(l, Expr::Local(x).field(i.to_string()), t))
                .collect::<Option<_>>()?;
            let body = vec![Stmt::Let(x, None, e), Stmt::Tail(Expr::Tuple(parts))];
            Some(Expr::Block(body))
        }
        Adt::Scalar => Some(e),
        Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_) => {
            // A generic clone has no way to copy what its parameters share.
            if r.generics.types.iter().any(|t| l.cx.shares(t)) {
                return None;
            }
            let clone = l.cx.clone_method(r.id)?;
            // The `clone` of a `Copy` type is itself such a copy.
            if l.of == Some(clone) {
                return None;
            }
            let mut given = GenericArgs::empty();
            if !l.cx.k.fun_decls[clone].generics.types.is_empty() {
                given.types = r.generics.types.clone();
            }
            let f = FnPtr::new(FnPtrKind::Fun(clone), given);
            Some(l.local_call(clone, &f, vec![e]))
        }
        _ => None,
    }
}

/// The clone of `e`, an `Option<t>`.
fn cloned_option(l: &mut Lower, e: Expr, t: &Ty) -> Option<Expr> {
    let x = l.fresh(Some("x".into()), t.clone(), Origin::Lambda);
    let (of, own) = if l.cx.needs_some(t) {
        let some = l.some_ty(t);
        l.locals[x].ty = some.clone();
        let own = cloned(l, Expr::Local(x).field("value"), t)?;
        let own = Expr::Construct(some.clone(), vec![("value".into(), own)]);
        (some, own)
    } else {
        (l.ty(t), cloned(l, Expr::Local(x), t)?)
    };
    let f = Expr::Lambda(vec![x], of.clone(), vec![Stmt::Tail(own)]);
    Some(rstd(l, "option_map", vec![of.clone(), of], vec![e, f]))
}

/// Whether the elements of the list type `t` need a copy of their own.
pub(crate) fn shares_elements(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => shares_elements(cx, t),
        TyKind::Array(e, ..) | TyKind::Slice(e, _) => cx.shares(e),
        TyKind::Adt(r) => r.generics.types.iter().any(|t| cx.shares(t)),
        _ => false,
    }
}

/// `[x; n]`.
pub(crate) fn repeated(l: &mut Lower, x: Expr, n: Expr, t: &Ty) -> Expr {
    if !l.cx.shares(t) {
        return Expr::call("baml.Array.filled", vec![n, x]);
    }
    if !l.cx.deep_copies(t) {
        return l.cx.hole("repeats a value that holds shared state");
    }
    let t = l.ty(t);
    rstd(l, "repeated", vec![t], vec![x, n])
}

/// Whether `t` has BAML's arithmetic operators.
pub(crate) fn has_arithmetic(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => has_arithmetic(cx, t),
        TyKind::Scalar(_) => true,
        TyKind::Adt(r) => {
            cx.adt(r) == Adt::String
                || matches!(
                    cx.time(r),
                    Some(Time::Duration | Time::Instant | Time::System)
                )
        }
        _ => false,
    }
}
