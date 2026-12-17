//! References to a newtype made from references to what it wraps, as in
//! `unsafe { &*(slice as *const [u8] as *const BStr) }`.
//!
//! BAML has an object for each of the two, which share their contents, so
//! such a cast wraps or unwraps the value the pointer is to. That needs no
//! pointer, so long as nothing else is done with it.

use crate::visit::VisitOnce;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementKind};
use charon_lib::ast::{
    BodyVisitable, CastKind, FieldId, FunDecl, GenericArgs, IntegerTy, LocalId, Operand, Place,
    ProjectionElem, Rvalue, ScalarTy, Ty, TyKind, TypeDeclId, TypeDeclKind, TypeDeclRef,
    TypeSource, UIntTy, UnOp,
};

use std::collections::BTreeSet;

use crate::boundary::{Overrides, in_leaf};
use crate::cx::{Adt, Cx};

/// The structs that are their one field in BAML: `Copy` ones around a number,
/// a `bool`, a `char` or another such struct, as `struct StateID(u32)` is.
/// BAML tells the types of values apart only by their class, so none that
/// implements an interface is one, and none whose `Display` a `${x}` runs.
pub(crate) fn scalars(cx: &Cx, ov: &Overrides) -> BTreeSet<TypeDeclId> {
    let mut held = BTreeSet::new();
    for imp in &cx.k.trait_impls {
        if let Some(TyKind::Adt(r)) = imp.impl_trait.generics.types.iter().next().map(Ty::kind) {
            let of = imp.impl_trait.id;
            if cx.is_interface(of) || matches!(cx.short(of).as_str(), "Display" | "Iterator") {
                held.insert(r.id);
            }
        }
    }
    let mut out = BTreeSet::new();
    loop {
        let is_scalar = |t: &Ty| match t.kind() {
            TyKind::Scalar(_) => true,
            TyKind::Adt(r) => {
                out.contains(&r.id)
                    || cx.item_key(r.id) == "core::num::nonzero::NonZero"
                        && matches!(
                            r.generics.types.iter().next().map(Ty::kind),
                            Some(TyKind::Scalar(_))
                        )
            }
            _ => false,
        };
        let found: Vec<TypeDeclId> =
            cx.k.type_decls
                .iter()
                .filter(|d| {
                    let TypeDeclKind::Struct(fields) = &d.kind else {
                        return false;
                    };
                    d.item_meta.is_local
                        && !matches!(d.src, TypeSource::Closure { .. })
                        && d.generics.is_empty()
                        && fields.len() == 1
                        && fields.iter().all(|f| is_scalar(&f.ty))
                        && cx.is_copy(
                            &TyKind::Adt(TypeDeclRef::new(d.def_id, GenericArgs::empty(), None))
                                .into_ty(),
                        )
                        && !held.contains(&d.def_id)
                        && !out.contains(&d.def_id)
                        && !in_leaf(cx, ov, d.def_id)
                })
                .map(|d| d.def_id)
                .collect();
        if found.is_empty() {
            return out;
        }
        out.extend(found);
    }
}

impl Cx<'_> {
    /// `t` with each struct that is its field in BAML as that field.
    pub(crate) fn unwrapped(&self, t: &Ty) -> Ty {
        match t.kind() {
            TyKind::Slice(item, len) => TyKind::Slice(self.unwrapped(item), len.clone()).into_ty(),
            TyKind::Adt(r) if self.scalars.contains(&r.id) => {
                let field = self.field_tys(r.id).next();
                self.unwrapped(field.expect("a scalar has one field"))
            }
            _ => t.clone(),
        }
    }
}

/// How a pointer cast changes what the pointer is to.
pub(crate) enum Recast {
    Same,
    Wraps(TypeDeclRef),
    Unwraps(TypeDeclRef),
    /// A slice of numbers to one of their bytes, so many each.
    Bytes(i128),
}

/// What the cast of a raw pointer from type `from` to `to` does, when it is
/// between a type and a struct with nothing else in it.
pub(crate) fn recast(cx: &Cx, from: &Ty, to: &Ty) -> Option<Recast> {
    let (from, to) = (target(from)?, target(to)?);
    if cx.unwrapped(from) == cx.unwrapped(to) {
        return Some(Recast::Same);
    }
    if let (TyKind::Slice(from, _), TyKind::Slice(to, _)) = (from.kind(), to.kind())
        && *to.kind() == TyKind::Scalar(ScalarTy::Integer(IntegerTy::Unsigned(UIntTy::U8)))
        && matches!(from.kind(), TyKind::Scalar(ScalarTy::Integer(_)))
    {
        return cx.size_of(from, true).map(Recast::Bytes);
    }
    let wraps = |outer: &Ty, inner: &Ty| match outer.kind() {
        TyKind::Adt(r) if matches!(cx.adt(r), Adt::Struct(_)) => {
            let TypeDeclKind::Struct(fields) = &cx.k.type_decls.get(r.id)?.kind else {
                return None;
            };
            let field = crate::boundary::field_of(cx, r, None, FieldId::new(0))?;
            (fields.len() == 1 && field == *inner).then(|| r.clone())
        }
        _ => None,
    };
    wraps(to, from)
        .map(Recast::Wraps)
        .or_else(|| wraps(from, to).map(Recast::Unwraps))
}

fn target(t: &Ty) -> Option<&Ty> {
    match t.kind() {
        TyKind::RawPtr(t, _) | TyKind::Ref(_, t, _) => Some(t),
        _ => None,
    }
}

fn pointee(t: &Ty) -> Option<&Ty> {
    match t.kind() {
        TyKind::RawPtr(t, _) => Some(t),
        _ => None,
    }
}

fn holds_pointer(t: &Ty) -> bool {
    let mut found = false;
    t.visit_once(|t: &Ty| found |= pointee(t).is_some());
    found
}

/// Whether the raw pointers of `d`, if any, are only made from references,
/// cast as [`recast`] has it, and made references again.
pub(crate) fn only_recasts(cx: &Cx, d: &FunDecl, body: &ExprBody) -> bool {
    let signature = &d.signature;
    if signature
        .inputs
        .iter()
        .chain([&signature.output])
        .any(holds_pointer)
    {
        return false;
    }
    let locals = &body.locals.locals;
    if locals
        .iter()
        .any(|l| pointee(&l.ty).map_or_else(|| holds_pointer(&l.ty), holds_pointer))
    {
        return false;
    }
    let is_pointer = |p: &Place| {
        p.as_local()
            .is_some_and(|l: LocalId| pointee(&locals[l].ty).is_some())
    };
    let target =
        |p: &Place| matches!(p.as_projection(), Some((p, ProjectionElem::Deref)) if is_pointer(p));
    let mentions = |s: &Statement| {
        let mut found = false;
        s.dyn_visit_in_body(|p: &Place| found |= is_pointer(p));
        found
    };
    let mut only = true;
    body.body.dyn_visit_in_body(|s: &Statement| {
        only &= match &s.kind {
            StatementKind::Assign(dest, value) => match &**value {
                Rvalue::RawPtr { place, .. } if is_pointer(dest) => {
                    !mentions_place(place, &is_pointer)
                }
                Rvalue::Ref { place, .. } if target(place) => !mentions_place(dest, &is_pointer),
                Rvalue::UnaryOp(
                    UnOp::Cast(CastKind::RawPtr(to)),
                    from @ (Operand::Move(p) | Operand::Copy(p, _)),
                ) if is_pointer(dest) && is_pointer(p) => recast(cx, from.ty(), to).is_some(),
                _ => !mentions(s),
            },
            StatementKind::StorageLive(_)
            | StatementKind::StorageDead(_)
            | StatementKind::Switch { .. }
            | StatementKind::Loop(_) => true,
            _ => !mentions(s),
        };
    });
    only
}

fn mentions_place(p: &Place, is_pointer: &dyn Fn(&Place) -> bool) -> bool {
    let mut found = false;
    p.dyn_visit_in_body(|p: &Place| found |= is_pointer(p));
    found
}
