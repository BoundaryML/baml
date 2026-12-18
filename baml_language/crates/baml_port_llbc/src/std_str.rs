//! `str` methods given a pattern other than text: a test of one character (a
//! closure or a `fn(char) -> bool`), or a list of characters. Also the methods
//! that trim by a pattern, and those that ignore the case of ASCII letters.

use crate::cx::Support;
use crate::ir::{Expr, Lit, Origin, Stmt};
use crate::lower::{Lower, big};
use crate::std_table::{Mapped, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{ScalarTy, Ty, TyKind};

/// The test of a character that the pattern `p`, of type `t`, stands for;
/// `None` when it is text.
fn char_test(l: &mut Lower, p: Expr, t: &Ty) -> Option<Expr> {
    // A function's name, which emits as a lambda or a path.
    if matches!(t.kind(), TyKind::FnDef(_)) {
        return Some(p);
    }
    match l.ty(t) {
        B::Function(inputs, _) if matches!(inputs.as_slice(), [B::String]) => Some(p),
        B::Array(item) if *item == B::String => {
            let char = TyKind::Scalar(ScalarTy::Char).into_ty();
            let c = l.fresh(Some("c".into()), char, Origin::Lambda);
            let found = p.method("includes", vec![Expr::Local(c)]);
            Some(Expr::Lambda(vec![c], B::Bool, vec![Stmt::Tail(found)]))
        }
        _ => None,
    }
}

pub(crate) fn call(l: &mut Lower, key: &str, args: &mut Vec<Expr>, tys: &[Ty]) -> Option<Mapped> {
    let e = match key {
        "std::path::is_separator" => Expr::bin("==", take(args, 0), Expr::str("/")),
        "str::bytes" => take(args, 0)
            .method("to_utf8", vec![])
            .method("to_array", vec![]),
        "str::split_whitespace" | "str::split_ascii_whitespace" => {
            rstd(l, &key.replace("::", "_"), vec![], std::mem::take(args))
        }
        "str::char_indices" => rstd(l, "str_char_indices", vec![], std::mem::take(args)),
        "char::len_utf8" => big(take(args, 0).method("byte_length", vec![])),
        "char::to_digit" | "char::from_digit" | "core::char::methods::from_digit" => {
            let f = if key.ends_with("to_digit") {
                "char_to_digit"
            } else {
                "char_from_digit"
            };
            rstd(l, f, vec![], std::mem::take(args))
        }
        "char::is_digit" => {
            let digit = rstd(l, "char_to_digit", vec![], std::mem::take(args));
            Expr::bin("!=", digit, Expr::null())
        }
        "char::is_control" => rstd(l, "char_is_control", vec![], std::mem::take(args)),
        "char::escape_debug"
        | "char::escape_unicode"
        | "char::escape_default"
        | "str::escape_default" => rstd(l, &key.replace("::", "_"), vec![], std::mem::take(args)),
        "core::char::from_u32" | "core::char::convert::from_u32" | "char::from_u32" => {
            rstd(l, "char_from_u32", vec![], std::mem::take(args))
        }
        "core::char::from_u32_unchecked"
        | "core::char::convert::from_u32_unchecked"
        | "char::from_u32_unchecked" => rstd(l, "char_from", vec![], std::mem::take(args)),
        "String::insert" | "String::insert_str" => {
            let s = take(args, 0);
            let more = rstd(
                l,
                "str_inserted",
                vec![],
                vec![s.clone(), take(args, 1), take(args, 2)],
            );
            return Some(Mapped::Stmts(vec![Stmt::Assign(s, more)]));
        }
        "str::is_char_boundary" => rstd(l, "is_char_boundary", vec![], std::mem::take(args)),
        "str::split_at" => rstd(l, "str_split_at", vec![], std::mem::take(args)),
        "str::match_indices" if l.ty(tys.get(1)?) == B::String => {
            rstd(l, "str_match_indices", vec![], std::mem::take(args))
        }
        "char::is_uppercase" => take(args, 0).method("is_uppercase", vec![]),
        "char::is_lowercase" => take(args, 0).method("is_lowercase", vec![]),
        "str::split_terminator" if l.ty(tys.get(1)?) == B::String => {
            rstd(l, "str_split_terminator", vec![], std::mem::take(args))
        }
        "String::reserve" | "String::shrink_to_fit" => Expr::null(),
        "u8::to_ascii_uppercase" | "u8::to_ascii_lowercase" => {
            args.push(Expr::Lit(Lit::Bool(key.ends_with("uppercase"))));
            rstd(l, "byte_ascii_case", vec![], std::mem::take(args))
        }
        "char::to_ascii_uppercase" | "char::to_ascii_lowercase" => {
            args.push(Expr::Lit(Lit::Bool(key.ends_with("uppercase"))));
            rstd(l, "str_ascii_case", vec![], std::mem::take(args))
        }
        "u8::eq_ignore_ascii_case"
        | "char::eq_ignore_ascii_case"
        | "str::eq_ignore_ascii_case"
        | "[T]::eq_ignore_ascii_case" => {
            let f = match key.split("::").next() {
                Some("u8") => "byte_ascii_case",
                Some("[T]") => "ascii_case",
                _ => "str_ascii_case",
            };
            let mut lower = |i| {
                let upper = Expr::Lit(Lit::Bool(false));
                rstd(l, f, vec![], vec![take(args, i), upper])
            };
            let x = lower(0);
            Expr::bin("==", x, lower(1))
        }
        "str::starts_with"
        | "str::ends_with"
        | "str::contains"
        | "str::find"
        | "str::rfind"
        | "str::split"
        | "str::strip_prefix"
        | "str::strip_suffix"
        | "str::trim_matches"
        | "str::trim_start_matches"
        | "str::trim_end_matches" => {
            let method = key.trim_start_matches("str::");
            let pattern = tys.get(1)?;
            let text = !matches!(pattern.kind(), TyKind::FnDef(_)) && l.ty(pattern) == B::String;
            if text {
                // The table has the rest. A `trim_matches` takes only a `char`.
                if !method.starts_with("trim") {
                    return None;
                }
                return Some(Mapped::Expr(rstd(
                    l,
                    &format!("str_{method}"),
                    vec![],
                    std::mem::take(args),
                )));
            }
            let pattern_arg = take(args, 1);
            let Some(test) = char_test(l, pattern_arg, pattern) else {
                let hole = format!("std call {key} with a {}", l.cx.ty_str(pattern));
                return Some(Mapped::Expr(l.cx.hole(hole)));
            };
            let f = format!("str_{method}_where");
            rstd(l, &f, vec![], vec![take(args, 0), test])
        }
        _ => return None,
    };
    l.cx.need(Support::Std);
    Some(Mapped::Expr(e))
}
