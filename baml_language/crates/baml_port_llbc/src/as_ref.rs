//! `as_ref` of a type parameter, which BAML has no trait of std's to call
//! through: it is told by the value which type's `as_ref` that is.

use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::{
    FnPtr, FnPtrKind, FunDeclId, GenericArgs, RefKind, Ty, TyKind, TypeDeclId, TypeVarId,
};

use crate::cx::{Adt, Cx};
use crate::ir::{Arm, Expr, Origin, Pattern, Stmt};
use crate::lower::Lower;
use crate::std_table::{peeled, utf8_bytes};
use std::collections::BTreeSet;

fn holds_pointer(cx: &Cx, t: &Ty, seen: &mut BTreeSet<TypeDeclId>) -> bool {
    let mut found = vec![];
    let mut pointer = false;
    t.visit_once(|t: &Ty| match t.kind() {
        TyKind::RawPtr(..) => pointer = true,
        TyKind::Adt(r) => found.push(r.id),
        _ => {}
    });
    pointer
        || found.into_iter().any(|id| {
            seen.insert(id)
                && cx.k.type_decls.get(id).is_some_and(|d| {
                    let mut held = vec![];
                    d.kind.visit_once(|t: &Ty| held.push(t.clone()));
                    d.item_meta.is_local && held.iter().any(|t| holds_pointer(cx, t, seen))
                })
        })
}

/// The types of the crate's own that give a `to`, with the method that does.
/// `None` when BAML can't tell the values of one by their type.
fn local_impls(cx: &Cx, to: &B, of_trait: &str) -> Option<Vec<(Ty, FunDeclId)>> {
    let mut found = vec![];
    for imp in &cx.k.trait_impls {
        if cx.item_key(imp.impl_trait.id) != of_trait || !imp.item_meta.is_local {
            continue;
        }
        let of = &imp.impl_trait.generics.types[TypeVarId::new(0)];
        let given = &imp.impl_trait.generics.types[TypeVarId::new(1)];
        if cx.ty(given, &imp.generics) != *to {
            continue;
        }
        let TyKind::Adt(r) = of.kind() else {
            return None;
        };
        let told_apart = matches!(
            cx.adt(r),
            Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_)
        );
        if !told_apart || !imp.generics.types.is_empty() {
            return None;
        }
        let method = imp.methods.iter().next()?.skip_binder.id;
        let f = FnPtr::new(FnPtrKind::Fun(method), GenericArgs::empty());
        // A method that stays in Rust needs a binding, as one of a type around
        // a pointer does: BAML has only handles to those.
        let kept = cx.rust_type_ref(r).is_some()
            || cx.kept.borrow().contains(&method)
            || holds_pointer(cx, of, &mut BTreeSet::new());
        if kept && cx.rust_call_ref(&f).is_none() {
            continue;
        }
        found.push((of.clone(), method));
    }
    Some(found)
}

/// The method that gives a `dest` for a value of `t`, where `t` is references
/// to a type of the crate's own.
pub(crate) fn local_method(l: &Lower, t: &Ty, dest: &Ty) -> Option<FunDeclId> {
    let t = peeled(t);
    let TyKind::Adt(r) = t.kind() else {
        return None;
    };
    if !matches!(
        l.cx.adt(r),
        Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_)
    ) {
        return None;
    }
    let found = local_impls(l.cx, &l.ty(dest), "core::convert::AsRef")?;
    found.into_iter().find(|(of, _)| of == t).map(|(_, m)| m)
}

/// `x.as_ref()`, a `dest`, for an `x` whose type is a type parameter.
/// `x.as_mut()` when it is `mutable`, which no text has.
pub(crate) fn call(l: &mut Lower, x: Expr, dest: &Ty, mutable: bool) -> Option<Expr> {
    let to = l.ty(dest);
    if !matches!(to, B::Array(_)) {
        return None;
    }
    let of_trait = if mutable {
        "core::convert::AsMut"
    } else {
        "core::convert::AsRef"
    };
    let mut arms = vec![];
    let mut arm = |pat, value| {
        arms.push(Arm {
            pat,
            guard: None,
            body: vec![Stmt::Tail(value)],
        });
    };
    if to == B::Array(Box::new(B::Int)) && !mutable {
        let text = l.fresh(Some("text".into()), Ty::mk_unit(), Origin::Binder);
        arm(
            Pattern::Bind(text, Some(B::String)),
            utf8_bytes(Expr::Local(text)),
        );
    }
    let list = l.fresh(Some("list".into()), dest.clone(), Origin::Binder);
    arm(Pattern::Bind(list, Some(to.clone())), Expr::Local(list));
    for (of, method) in local_impls(l.cx, &to, of_trait)? {
        let reference =
            TyKind::Ref(charon_lib::ast::Region::Erased, of.clone(), RefKind::Shared).into_ty();
        let value = l.fresh(Some("value".into()), reference, Origin::Binder);
        let f = FnPtr::new(FnPtrKind::Fun(method), GenericArgs::empty());
        let of = l.ty(&of);
        let given = l.local_call(method, &f, vec![Expr::Local(value)]);
        arm(Pattern::Bind(value, Some(of)), given);
    }
    let unknown = Expr::call(
        "baml.sys.panic",
        vec![Expr::str("as_ref or as_mut of another type")],
    );
    arm(Pattern::Wild, unknown);
    Some(Expr::Match(Box::new(x), arms))
}
