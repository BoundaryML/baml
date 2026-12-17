//! Errors of a type that is not known, `dyn Error`: the BAML class
//! `rstd.AnyError`, the list of what went wrong from the outside in, which is
//! all that `Display` and `source` show of one.

use crate::cx::{Adt, Cx};
use crate::debug::named;
use crate::inst;
use crate::ir::{Expr, Stmt};
use crate::lower::Lower;
use crate::std_table::{fmt_accessor, is_support, peeled, result_tys, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{DynPredicate, FnPtr, FnPtrKind, Ty, TyKind, TypeDeclRef, TypeVarId};

/// The name of the class in `rstd`.
pub(crate) const CLASS: &str = "AnyError";
const ERROR: &str = "core::error::Error";

/// Whether `p` is `dyn Error`.
pub(crate) fn is_dyn(cx: &Cx, p: &DynPredicate) -> bool {
    let mut of = p.binder.params.trait_clauses.iter();
    of.any(|c| cx.item_key(c.trait_.skip_binder.id) == ERROR)
}

/// The text `{}` prints of `x`, of type `t`.
pub(crate) fn message(l: &mut Lower, x: Expr, t: &Ty) -> Expr {
    let t = peeled(t);
    if l.ty(t) == B::String {
        return x;
    }
    if matches!(t.kind(), TyKind::TypeVar(_)) {
        return l.cx.hole("`{}` of a type parameter");
    }
    match fmt_accessor(l, t, false) {
        Some(f) => Expr::Call(vec![f], vec![x, Expr::Lit(crate::ir::Lit::Bool(false))]),
        None => Expr::Template(vec![(String::new(), Some(x)), (String::new(), None)]),
    }
}

/// The `source` that the local error type `r` has of its own.
fn own_source(l: &Lower, r: &TypeDeclRef) -> Option<FnPtr> {
    let imp = l.cx.k.trait_impls.iter().find(|imp| {
        matches!(imp.impl_trait.generics.types.iter().next().map(Ty::kind),
            Some(TyKind::Adt(of)) if of.id == r.id)
            && l.cx.item_key(imp.impl_trait.id) == ERROR
    })?;
    let names = l.cx.k.assoc_item_names.get(imp.impl_trait.id)?;
    let source = imp
        .methods
        .iter_enumerated()
        .find(|(m, _)| names.methods[*m].0.as_str() == "source")?;
    let source = FnPtr::new(
        FnPtrKind::Fun(source.1.skip_binder.id),
        r.generics.as_ref().clone(),
    );
    l.cx.local_callee(&source).map(|_| source)
}

/// The `AnyError` of `x`, an error of type `t`.
pub(crate) fn from(l: &mut Lower, x: Expr, t: &Ty) -> Expr {
    let t = peeled(t);
    if is_support(l, t, CLASS) {
        return x;
    }
    if is_support(l, t, "IoError") {
        return rstd(l, "any_io", vec![], vec![x]);
    }
    let TyKind::Adt(r) = t.kind() else {
        return l.cx.hole(format!("error of type {}", l.cx.ty_str(t)));
    };
    if l.cx.adt(r) == Adt::Box {
        let inner = r.generics.types[TypeVarId::new(0)].clone();
        return from(l, x, &inner);
    }
    let Some(source) = own_source(l, r) else {
        let text = message(l, x, t);
        return rstd(l, "any_error", vec![], vec![text]);
    };
    let Some((id, _)) = inst::callee(l.cx, &source) else {
        return l.cx.hole(format!("error of type {}", l.cx.ty_str(t)));
    };
    let (x, bind) = named(l, x, t);
    let source = l.local_call(id, &source, vec![x.clone()]);
    let text = message(l, x, t);
    let made = rstd(l, "any_error_of", vec![], vec![text, source]);
    match bind {
        None => made,
        Some(bind) => Expr::Block(vec![bind, Stmt::Tail(made)]),
    }
}

/// The calls `dyn Error` has for an error of any type. `targs`
/// are the type arguments of the call.
pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut [Expr],
    tys: &[Ty],
    dest: &Ty,
    targs: &[Ty],
) -> Option<Expr> {
    let gives = |l: &Lower| is_support(l, dest, CLASS);
    let takes = |l: &Lower| tys.first().is_some_and(|t| is_support(l, t, CLASS));
    Some(match key {
        "From for Box::from" | "Into for T::into" if gives(l) => {
            let x = take(args, 0);
            if l.ty(peeled(&tys[0])) == B::String {
                rstd(l, "any_error", vec![], vec![x])
            } else {
                from(l, x, &tys[0])
            }
        }
        "Error::source" if takes(l) => rstd(l, "any_source", vec![], vec![take(args, 0)]),
        "dyn::downcast_ref"
            if takes(l) && targs.last().is_some_and(|t| is_support(l, t, "IoError")) =>
        {
            rstd(l, "any_as_io", vec![], vec![take(args, 0)])
        }
        "Display for Error::fmt" if takes(l) => {
            let (_, e) = result_tys(l, dest);
            let x = take(args, 0);
            let f = take(args, 1);
            let text = rstd(l, "any_text", vec![], vec![x, f.clone().field("alternate")]);
            rstd(l, "formatter_write", vec![e], vec![f, text])
        }
        _ => return None,
    })
}
