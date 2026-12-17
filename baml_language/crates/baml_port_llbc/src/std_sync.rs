//! Atomics, and what is written once (`OnceLock` and `OnceCell`), each a
//! `Cell` that other tasks may share. A load is one read.
//! Whatever writes does so inside `baml.sync.atomic`, so that no write falls
//! between the read and the write of another task's `fetch_add`.

use crate::ir::{Expr, Stmt};
use crate::lower::Lower;
use crate::std_num;
use crate::std_table::{Mapped, result_tys, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{Ty, TyKind};

/// `T` of an `Atomic<T>`, or of a reference to one.
fn held(t: &Ty) -> Option<&Ty> {
    match t.kind() {
        TyKind::Ref(_, t, _) => held(t),
        TyKind::Adt(r) => r.generics.types.iter().next(),
        _ => None,
    }
}

/// A method of `OnceLock` or `OnceCell`, a `Cell` that holds `null` at first.
fn once(
    l: &mut Lower,
    method: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let cell_ty = if method == "new" { dest } else { tys.first()? };
    let B::Apply(_, held) = l.ty(cell_ty) else {
        return None;
    };
    let [B::Optional(item)] = held.as_slice() else {
        return None;
    };
    let item = (**item).clone();
    let e = match method {
        "new" => Expr::Construct(
            B::Apply("Cell".into(), held),
            vec![("value".into(), Expr::null())],
        ),
        "get" | "into_inner" => take(args, 0).field("value"),
        "get_mut" => {
            let held = take(args, 0).field("value");
            l.lent.push(held.clone());
            return Some(Mapped::Alias(held));
        }
        // The value the cell holds is in a `Some`.
        "set" | "get_or_init"
            if let B::Apply(some, inner) = &item
                && some == "Some" =>
        {
            if method == "set" {
                result_tys(l, dest);
            }
            let f = format!("once_some_{method}");
            rstd(l, &f, inner.clone(), std::mem::take(args))
        }
        "set" => {
            result_tys(l, dest);
            rstd(l, "once_set", vec![item], std::mem::take(args))
        }
        "get_or_init" => rstd(l, "once_get_or_init", vec![item], std::mem::take(args)),
        _ => return None,
    };
    Some(Mapped::Expr(e))
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    if let Some((_, method)) = key
        .split_once("::")
        .filter(|(owner, _)| matches!(*owner, "OnceLock" | "OnceCell"))
    {
        return once(l, method, args, tys, dest);
    }
    let method = key.strip_prefix("Atomic::")?;
    let t = held(tys.first()?)?;
    let item = l.ty(t);
    if !matches!(item, B::Int | B::BigInt | B::Bool) {
        return None;
    }
    if method == "load" {
        return Some(Mapped::Expr(take(args, 0).field("value")));
    }
    // The memory orderings: every `baml.sync.atomic` block is ordered.
    let operands = if method.starts_with("compare_exchange") {
        3
    } else {
        2
    };
    if args.len() < operands {
        return None;
    }
    args.truncate(operands);
    let args = std::mem::take(args);
    let e = match method {
        "store" => {
            let store = rstd(l, "atomic_swap", vec![item], args);
            return Some(Mapped::Stmts(vec![Stmt::Expr(store)]));
        }
        "swap" => rstd(l, "atomic_swap", vec![item], args),
        // The weak one may fail when it needn't, but doesn't have to.
        "compare_exchange" | "compare_exchange_weak" => {
            result_tys(l, dest);
            rstd(l, "atomic_compare_exchange", vec![item], args)
        }
        "fetch_add" | "fetch_sub" => {
            let w = std_num::of_ty(t)?;
            let prefix = if item == B::BigInt { "big" } else { "int" };
            let args = args.into_iter().chain(std_num::width_args(w)).collect();
            rstd(l, &format!("{prefix}_{method}"), vec![], args)
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
