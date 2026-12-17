//! `==` through `PartialEq` impls that BAML's own `==` does not stand for:
//! ones written by hand, and ones that stay in Rust. Also the order of
//! tuples through such `Ord` impls.

use crate::cx::Adt;
use crate::ir::{Expr, Origin, Stmt};
use crate::lower::Lower;
use crate::std_table::{peeled, rstd};
use baml_codegen::Ty as B;
use charon_lib::ast::{FnPtr, FnPtrKind, FunDeclId, GenericArgs, Ty, TyKind, TypeVarId};

/// The method that compares an `a` with a `b`.
fn method(l: &Lower, a: &Ty, b: &Ty) -> Option<FunDeclId> {
    let (TyKind::Adt(a), TyKind::Adt(b)) = (a.kind(), b.kind()) else {
        return None;
    };
    let imp = l.cx.k.trait_impls.iter().find(|imp| {
        let mut sides = imp.impl_trait.generics.types.iter();
        imp.item_meta.is_local
            && l.cx.short(imp.impl_trait.id) == "PartialEq"
            && [a, b].iter().all(
                |r| matches!(sides.next().map(Ty::kind), Some(TyKind::Adt(of)) if of.id == r.id),
            )
    })?;
    if l.cx.is_builtin_impl(imp.def_id) {
        return None;
    }
    let id = imp.methods.iter().next()?.skip_binder.id;
    (!crate::boundary::is_generic(l.cx, id)).then_some(id)
}

/// `x == y`, values of the types `a` and `b`, where a method compares them
/// or what they hold.
pub(crate) fn test(l: &mut Lower, x: Expr, y: Expr, a: &Ty, b: &Ty) -> Option<Expr> {
    let (a, b) = (peeled(a), peeled(b));
    if let Some(id) = method(l, a, b) {
        let f = FnPtr::new(FnPtrKind::Fun(id), GenericArgs::empty());
        return Some(l.local_call(id, &f, vec![x, y]));
    }
    let item = |t: &Ty| match t.kind() {
        TyKind::Array(t, ..) | TyKind::Slice(t, _) => Some((t.clone(), Adt::Vec)),
        TyKind::Adt(r) => {
            let of = l.cx.adt(r);
            let of = if of == Adt::Shared { Adt::Box } else { of };
            let t = r.generics.types.get(TypeVarId::new(0))?;
            matches!(of, Adt::Vec | Adt::Option | Adt::Box).then(|| (t.clone(), of))
        }
        _ => None,
    };
    let ((a, kind), (b, other)) = (item(a)?, item(b)?);
    if kind != other {
        return None;
    }
    let f = match kind {
        Adt::Box => return test(l, x, y, &a, &b),
        Adt::Option if l.cx.needs_some(&a) => return None,
        Adt::Option => "options_equal",
        _ => "lists_equal",
    };
    let params = [("a", &a), ("b", &b)].map(|(name, t)| {
        let t = peeled(t).clone();
        l.fresh(Some(name.into()), t, Origin::Lambda)
    });
    let equal = test(l, Expr::Local(params[0]), Expr::Local(params[1]), &a, &b)?;
    let by = Expr::Lambda(params.to_vec(), B::Bool, vec![Stmt::Tail(equal)]);
    let types = vec![l.ty(&a), l.ty(&b)];
    Some(rstd(l, f, types, vec![x, y, by]))
}

/// `x.cmp(y)`, values of type `t`, where a method of the crate's orders them
/// or a part of them.
pub(crate) fn order(l: &mut Lower, x: Expr, y: Expr, t: &Ty) -> Option<Expr> {
    let t = peeled(t);
    let TyKind::Adt(r) = t.kind() else {
        let plain = matches!(l.ty(t), B::Int | B::BigInt | B::Bool | B::String);
        return plain.then(|| x.method("cmp", vec![y]));
    };
    if l.cx.adt(r) != Adt::Tuple {
        let imp = l.cx.k.trait_impls.iter().find(|imp| {
            imp.item_meta.is_local
                && l.cx.short(imp.impl_trait.id) == "Ord"
                && matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
                    Some(TyKind::Adt(of)) if of.id == r.id)
        })?;
        let id = imp.methods.iter().next()?.skip_binder.id;
        if crate::boundary::is_generic(l.cx, id) {
            return None;
        }
        let f = FnPtr::new(FnPtrKind::Fun(id), GenericArgs::empty());
        return Some(l.local_call(id, &f, vec![x, y]));
    }
    let mut stmts = vec![];
    let mut parts = [x, y].map(|side| match side {
        Expr::Tuple(xs) => xs,
        side => {
            let held = l.fresh(None, t.clone(), Origin::Lambda);
            stmts.push(Stmt::Let(held, None, side));
            let fields = 0..r.generics.types.iter().count();
            fields
                .map(|i| Expr::Local(held).field(i.to_string()))
                .collect()
        }
    });
    let mut orders = vec![];
    for t in &r.generics.types {
        let [x, y] = parts.each_mut().map(|side| side.remove(0));
        orders.push(order(l, x, y, t)?);
    }
    let first = orders.remove(0);
    let whole = orders.into_iter().fold(first, |before, next| {
        let next = Expr::Lambda(
            vec![],
            B::Named("baml.ops.Ordering".into()),
            vec![Stmt::Tail(next)],
        );
        rstd(l, "ordering_then", vec![], vec![before, next])
    });
    if stmts.is_empty() {
        return Some(whole);
    }
    stmts.push(Stmt::Tail(whole));
    Some(Expr::Block(stmts))
}
