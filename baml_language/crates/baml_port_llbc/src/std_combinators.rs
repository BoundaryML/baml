//! `Option` and `Result` combinators, `mem::replace` and friends. The
//! combinators call `rstd` helpers with explicit type arguments, since BAML
//! does not infer a type parameter through `Ok<T> | Err<E>`.

use crate::ir::{Expr, Lit, Origin, Stmt};
use crate::lower::Lower;
use crate::std_table::{Mapped, in_some, result_tys, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{Ty, TyKind};

/// `T` of an `Option<T>` that is `T?` in BAML; `None` when it is `Some<T>?`.
fn payload(t: B) -> Option<B> {
    match t {
        B::Optional(t) if !matches!(*t, B::Apply(ref n, _) if n == "Some") => Some(*t),
        _ => None,
    }
}

/// Reads `place`, then stores `new` in it; the value is the old one.
fn swap(l: &mut Lower, place: Expr, new: Expr, ty: &Ty) -> Mapped {
    let old = l.fresh(None, ty.clone(), Origin::Temp);
    let value = l.detached(&place);
    Mapped::StmtsThen(
        vec![Stmt::Set(old, value), Stmt::Assign(place, new)],
        Expr::Local(old),
    )
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let opt = |l: &Lower, i: usize| payload(l.ty(tys.get(i)?));
    let e = match key {
        "Option::map" | "Option::and_then"
            if payload(l.ty(&tys[0])).is_some() && payload(l.ty(dest)).is_some() =>
        {
            let f = if key.ends_with("map") {
                "option_map"
            } else {
                "option_and_then"
            };
            let targs = vec![opt(l, 0)?, payload(l.ty(dest))?];
            rstd(l, f, targs, std::mem::take(args))
        }
        // What they hold is in a `Some`.
        "Option::map" | "Option::and_then" => {
            let wrap = key.ends_with("map") && in_some(&l.ty(dest));
            let (x, f) = (take(args, 0), take(args, 1));
            let unwrap = in_some(&l.ty(&tys[0]));
            let held = l.fresh(Some("held".into()), Ty::mk_unit(), Origin::Lambda);
            let B::Optional(from) = l.ty(&tys[0]) else {
                return None;
            };
            let B::Optional(to) = l.ty(dest) else {
                return None;
            };
            l.locals[held].ty = (*from).clone();
            let given = if unwrap {
                Expr::Local(held).field("value")
            } else {
                Expr::Local(held)
            };
            let made = Expr::Invoke(Box::new(f), vec![given]);
            let (result, made) = if wrap {
                let some = Expr::Construct((*to).clone(), vec![("value".into(), made)]);
                ((*to).clone(), some)
            } else if key.ends_with("map") {
                ((*to).clone(), made)
            } else {
                (B::Optional(to.clone()), made)
            };
            let f = Expr::Lambda(vec![held], result, vec![Stmt::Tail(made)]);
            let name = if key.ends_with("map") {
                "option_map"
            } else {
                "option_and_then"
            };
            rstd(l, name, vec![*from, *to], vec![x, f])
        }
        "Option::map_or" | "Option::map_or_else" => {
            let f = if key.ends_with("else") {
                "option_map_or_else"
            } else {
                "option_map_or"
            };
            let targs = vec![opt(l, 0)?, l.ty(dest)];
            rstd(l, f, targs, std::mem::take(args))
        }
        "Option::is_some_and" | "Option::is_none_or" => {
            let none = Expr::Lit(Lit::Bool(key.ends_with("is_none_or")));
            args.insert(1, none);
            let targs = vec![opt(l, 0)?, B::Bool];
            rstd(l, "option_map_or", targs, std::mem::take(args))
        }
        "bool::then" | "bool::then_some" => {
            let t = payload(l.ty(dest))?;
            rstd(l, &key.replace("::", "_"), vec![t], std::mem::take(args))
        }
        "Option::unwrap_or_else" => {
            let targs = vec![opt(l, 0)?];
            rstd(l, "option_unwrap_or_else", targs, std::mem::take(args))
        }
        // It gives the value as it is, even in a `Some`.
        "Option::or_else" => {
            let B::Optional(held) = l.ty(dest) else {
                return None;
            };
            rstd(l, "option_or_else", vec![*held], std::mem::take(args))
        }
        "Result::transpose" | "Option::transpose" => {
            let of = if key.starts_with("Result") {
                dest
            } else {
                &tys[0]
            };
            let result = match of.kind() {
                TyKind::Adt(r) => r.generics.types.iter().next()?,
                _ => return None,
            };
            let (ok, error) = l.cx.result_args(result)?;
            if l.cx.needs_some(ok) {
                return None;
            }
            let targs = vec![l.ty(ok), l.ty(error)];
            let f = format!("{}_transpose", key[..key.find(':')?].to_lowercase());
            rstd(l, &f, targs, std::mem::take(args))
        }
        "Option::filter" => {
            let targs = vec![opt(l, 0)?];
            rstd(l, "option_filter", targs, std::mem::take(args))
        }
        "Option::ok_or" | "Option::ok_or_else" => {
            let (t, e) = result_tys(l, dest);
            let f = if key.ends_with("else") {
                "option_ok_or_else"
            } else {
                "option_ok_or"
            };
            rstd(l, f, vec![t, e], std::mem::take(args))
        }
        "Option::unwrap_or_default" => {
            let t = opt(l, 0)?;
            let d = crate::passes::default_value(&t)?;
            Expr::bin("??", take(args, 0), d)
        }
        "Option::copied" | "Option::cloned" => crate::copies::copied(l, take(args, 0), dest),
        "Option::as_mut" => {
            let held = take(args, 0);
            l.lent.push(held.clone());
            return Some(Mapped::Alias(held));
        }
        "Option::as_ref" | "Option::as_deref" | "Option::as_deref_mut" => {
            return Some(Mapped::Alias(take(args, 0)));
        }
        "Option::take" => {
            let place = take(args, 0);
            return Some(swap(l, place, Expr::null(), dest));
        }
        "Option::replace" => {
            let place = take(args, 0);
            let new = take(args, 1);
            return Some(swap(l, place, new, dest));
        }
        "Cell::replace" | "RefCell::replace" => {
            let place = take(args, 0).field("value");
            let new = take(args, 1);
            return Some(swap(l, place, new, dest));
        }
        "core::mem::replace" | "core::mem::swap" if args.len() == 2 && key.ends_with("replace") => {
            let place = take(args, 0);
            let new = take(args, 1);
            return Some(swap(l, place, new, dest));
        }
        "core::mem::take" => {
            let place = take(args, 0);
            let new = crate::defaults::of(l, dest)?;
            return Some(swap(l, place, new, dest));
        }
        "Result::map" | "Result::and_then" => {
            let (t, e) = result_tys(l, tys.first()?);
            let (u, _) = result_tys(l, dest);
            let f = if key.ends_with("map") {
                "result_map"
            } else {
                "result_and_then"
            };
            rstd(l, f, vec![t, e, u], std::mem::take(args))
        }
        "Result::and" => {
            let (t, e) = result_tys(l, tys.first()?);
            let (u, _) = result_tys(l, dest);
            rstd(l, "result_and", vec![t, e, u], std::mem::take(args))
        }
        "Result::is_ok_and" | "Result::is_err_and" => {
            let (t, e) = result_tys(l, tys.first()?);
            let f = format!("result_{}", key.trim_start_matches("Result::"));
            rstd(l, &f, vec![t, e], std::mem::take(args))
        }
        "Result::map_or" => {
            let (t, e) = result_tys(l, tys.first()?);
            let targs = vec![t, e, l.ty(dest)];
            rstd(l, "result_map_or", targs, std::mem::take(args))
        }
        "Result::map_err" => {
            let (t, e) = result_tys(l, tys.first()?);
            let (_, f) = result_tys(l, dest);
            rstd(l, "result_map_err", vec![t, e, f], std::mem::take(args))
        }
        "Result::ok" | "Result::err" | "Result::unwrap_or" | "Result::unwrap_or_else" => {
            let (t, e) = result_tys(l, tys.first()?);
            let method = key.trim_start_matches("Result::");
            let of = l.cx.result_args(crate::std_table::peeled(tys.first()?))?;
            let some = match method {
                "ok" => l.cx.needs_some(of.0),
                "err" => l.cx.needs_some(of.1),
                _ => false,
            };
            let f = format!("result_{method}{}", if some { "_some" } else { "" });
            rstd(l, &f, vec![t, e], std::mem::take(args))
        }
        "Result::unwrap_or_default" => {
            let (t, e) = result_tys(l, tys.first()?);
            let d = crate::passes::default_value(&t)?;
            let r = take(args, 0);
            rstd(l, "result_unwrap_or", vec![t, e], vec![r, d])
        }
        _ => return None,
    };
    Some(Mapped::Expr(e))
}
