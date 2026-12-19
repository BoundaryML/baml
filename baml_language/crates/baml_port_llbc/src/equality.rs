//! `==` through `PartialEq` impls that BAML's own `==` does not stand for:
//! ones written by hand, and ones that stay in Rust. Also the order of
//! tuples through such `Ord` impls.

use crate::cx::Adt;
use crate::ir::{Expr, Origin, Stmt};
use crate::lower::Lower;
use crate::std_table::{peeled, rstd};
use baml_codegen::Ty as B;
use charon_lib::ast::{FnPtr, FnPtrKind, FunDeclId, GenericArgs, Ty, TyKind, TypeVarId};

/// The method that compares an `a` with a `b`: the one of the impl for the
/// type `b` is, as Rust chooses it, where a reference on both sides
/// compares what the two refer to. A type has an impl for `str` and another
/// for `&str`.
fn method(l: &Lower, mut a: &Ty, mut b: &Ty) -> Option<FunDeclId> {
    while let (TyKind::Ref(_, x, _), TyKind::Ref(_, y, _)) = (a.kind(), b.kind()) {
        (a, b) = (x, y);
    }
    let TyKind::Adt(a) = a.kind() else {
        return None;
    };
    let imp = l.cx.impls_for(a.id).find(|imp| {
        let other = imp.impl_trait.generics.types.iter().nth(1);
        imp.item_meta.is_local
            && l.cx.short(imp.impl_trait.id) == "PartialEq"
            && other.is_some_and(|other| same_declared(other, b))
    })?;
    if l.cx.is_builtin_impl(imp.def_id) {
        return None;
    }
    let id = imp.methods.iter().next()?.skip_binder.id;
    (!crate::boundary::is_generic(l.cx, id)).then_some(id)
}

/// Whether `a` and `b` are uses of one declared type, behind as many
/// references.
fn same_declared(a: &Ty, b: &Ty) -> bool {
    match (a.kind(), b.kind()) {
        (TyKind::Ref(_, a, _), TyKind::Ref(_, b, _)) => same_declared(a, b),
        (TyKind::Adt(a), TyKind::Adt(b)) => a.id == b.id && a.builtin == b.builtin,
        _ => false,
    }
}

/// `x == y`, values of the types `a` and `b`, where a method compares them
/// or what they hold.
pub(crate) fn test(l: &mut Lower, x: Expr, y: Expr, a: &Ty, b: &Ty) -> Option<Expr> {
    if let Some(id) = method(l, a, b) {
        let f = FnPtr::new(FnPtrKind::Fun(id), GenericArgs::empty());
        return Some(l.local_call(id, &f, vec![x, y]));
    }
    let (a, b) = (peeled(a), peeled(b));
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
        let mut impls = l.cx.impls_for(r.id);
        let imp =
            impls.find(|imp| imp.item_meta.is_local && l.cx.short(imp.impl_trait.id) == "Ord")?;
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
