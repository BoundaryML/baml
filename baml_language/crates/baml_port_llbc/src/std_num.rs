//! Integer std APIs: conversions between widths, and checked, wrapping and
//! saturating arithmetic. Each Rust integer type is `int` or `bigint` in BAML
//! (see `cx::is_big`), so a width is enforced by a range check in `rstd`.

use crate::cx::Support;
use crate::ir::{BigLit, Expr, Lit};
use crate::lower::{Lower, big, small};
use crate::std_table::{Mapped, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{BinOp, IntTy, IntegerTy, OverflowMode, ScalarTy, Ty, TyKind, UIntTy};

/// Width and signedness of a Rust integer type named as in a std key.
fn named(name: &str) -> Option<(i128, bool)> {
    Some(match name {
        "u8" => (8, false),
        "u16" => (16, false),
        "u32" => (32, false),
        "u64" | "usize" => (64, false),
        "u128" => (128, false),
        "i8" => (8, true),
        "i16" => (16, true),
        "i32" => (32, true),
        "i64" | "isize" => (64, true),
        "i128" => (128, true),
        _ => return None,
    })
}

pub(crate) fn of_ty(t: &Ty) -> Option<(i128, bool)> {
    let TyKind::Scalar(ScalarTy::Integer(i)) = t.kind() else {
        return None;
    };
    Some(width(*i))
}

/// Width and signedness of a Rust integer type.
pub(crate) fn width(i: IntegerTy) -> (i128, bool) {
    match i {
        IntegerTy::Unsigned(u) => match u {
            UIntTy::U8 => (8, false),
            UIntTy::U16 => (16, false),
            UIntTy::U32 => (32, false),
            UIntTy::U64 | UIntTy::Usize => (64, false),
            UIntTy::U128 => (128, false),
        },
        IntegerTy::Signed(s) => match s {
            IntTy::I8 => (8, true),
            IntTy::I16 => (16, true),
            IntTy::I32 => (32, true),
            IntTy::I64 | IntTy::Isize => (64, true),
            IntTy::I128 => (128, true),
        },
    }
}

/// The result `e` of `op` on integers of type `t`, brought to the range of
/// `t` as Rust does. A sum of unsigned 64-bit integers is left as it is: a
/// count or an index never gets near their range.
pub(crate) fn operation(l: &Lower, op: BinOp, e: Expr, t: &Ty) -> Expr {
    let Some(w) = of_ty(t) else {
        return e;
    };
    let wide = w.0 >= 64;
    match op {
        BinOp::Add(mode) | BinOp::Sub(mode) | BinOp::Mul(mode) if w == LONG => {
            if matches!(mode, OverflowMode::Panic) {
                small(ranged(l, "fits", exactly(e), w, true))
            } else {
                e
            }
        }
        // The least value has no negation, so dividing it by -1 panics.
        BinOp::Div(_) | BinOp::Rem(_) if w.1 && !divisor_is_safe(&e) => {
            let Expr::Binary(op, x, y) = e else {
                return e;
            };
            let f = match (op, is_big(w)) {
                ("/", false) => "int_signed_div",
                ("/", true) => "big_signed_div",
                (_, false) => "int_signed_rem",
                (_, true) => "big_signed_rem",
            };
            rstd(l, f, vec![], vec![*x, *y, Expr::int(w.0)])
        }
        BinOp::Shl(_) if w != LONG => ranged(l, "wrapping", e, w, is_big(w)),
        BinOp::Add(OverflowMode::Wrap)
        | BinOp::Sub(OverflowMode::Wrap)
        | BinOp::Mul(OverflowMode::Wrap) => ranged(l, "wrapping", e, w, is_big(w)),
        BinOp::Sub(OverflowMode::Panic) if wide && !w.1 => rstd(l, "unsigned", vec![], vec![e]),
        BinOp::Mul(OverflowMode::Panic) if wide && !w.1 => ranged(l, "fits", e, w, true),
        BinOp::Add(OverflowMode::Panic)
        | BinOp::Sub(OverflowMode::Panic)
        | BinOp::Mul(OverflowMode::Panic)
            if !wide =>
        {
            ranged(l, "fits", e, w, false)
        }
        _ => e,
    }
}

/// `i64` and `isize`, whose operations wrap in BAML's `int`.
const LONG: (i128, bool) = (64, true);

/// Whether the divisor in `e` is a literal other than -1.
fn divisor_is_safe(e: &Expr) -> bool {
    match e {
        Expr::Binary(_, _, y) => match &**y {
            Expr::Lit(Lit::Int(n)) => *n != -1,
            Expr::Lit(Lit::BigInt(n)) => n.to_i128() != Some(-1),
            _ => false,
        },
        _ => true,
    }
}

/// The arithmetic `e` on `int`s as one on `bigint`s, which has no limits.
fn exactly(e: Expr) -> Expr {
    match e {
        Expr::Binary(op, x, y) => Expr::bin(op, big(*x), big(*y)),
        e => e,
    }
}

/// `-e` for a number `e` of type `t`, which overflows for the least integer.
pub(crate) fn negation(l: &Lower, e: Expr, t: &Ty) -> Expr {
    let Some(w) = of_ty(t) else {
        return Expr::Neg(Box::new(e));
    };
    let zero = if is_big(w) {
        Lit::BigInt(0i128.into())
    } else {
        Lit::Int(0)
    };
    let negated = Expr::bin("-", Expr::Lit(zero), e);
    operation(l, BinOp::Sub(OverflowMode::Panic), negated, t)
}

/// `!e` for an integer `e` of type `t`.
pub(crate) fn not(e: Expr, t: &Ty) -> Expr {
    let w = of_ty(t).unwrap_or((64, true));
    let ones = match w {
        (_, true) => BigLit::from(-1i128),
        (bits, false) => BigLit::from(u128::MAX >> (128 - bits)),
    };
    let ones = match ones.to_i128() {
        Some(n) if !is_big(w) => Lit::Int(n),
        _ => Lit::BigInt(ones),
    };
    Expr::bin("^", e, Expr::Lit(ones))
}

fn is_big((bits, signed): (i128, bool)) -> bool {
    bits == 128 || (bits == 64 && !signed)
}

/// `e`, of BAML type `from`, as a value of BAML type `to`.
pub(crate) fn convert(e: Expr, from: &B, to: &B) -> Option<Expr> {
    Some(match (from, to) {
        (B::Int, B::BigInt) => big(e),
        (B::BigInt, B::Int) => small(e),
        (a, b) if a == b => e,
        _ => return None,
    })
}

pub(crate) fn width_args(w: (i128, bool)) -> [Expr; 2] {
    [Expr::int(w.0), Expr::Lit(Lit::Bool(w.1))]
}

/// `e` passed through the `rstd` helper `{int|big}_{kind}` for width `w`;
/// `big` says which representation `e` has.
pub(crate) fn ranged(l: &Lower, kind: &str, e: Expr, w: (i128, bool), big: bool) -> Expr {
    let prefix = if big { "big" } else { "int" };
    let [bits, signed] = width_args(w);
    rstd(
        l,
        &format!("{prefix}_{kind}"),
        vec![],
        vec![e, bits, signed],
    )
}

/// The ASCII tests of `u8`, and those of `char` that BAML's `string` has no
/// method for.
fn ascii_class(l: &Lower, owner: &str, method: &str, args: &mut [Expr]) -> Option<Expr> {
    if !matches!(owner, "u8" | "char") {
        return None;
    }
    let class = method.strip_prefix("is_ascii")?;
    let x = take(args, 0);
    let code = if owner == "u8" {
        x
    } else {
        rstd(l, "char_code", vec![], vec![x])
    };
    Some(match class {
        "" => Expr::bin("<", code, Expr::int(128)),
        "_alphabetic" | "_alphanumeric" | "_digit" | "_hexdigit" | "_lowercase" | "_uppercase"
        | "_punctuation" | "_graphic" | "_whitespace" | "_control" => {
            rstd(l, &format!("byte_is{class}"), vec![], vec![code])
        }
        _ => l.cx.hole(format!("std call {owner}::{method}")),
    })
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut [Expr],
    tys: &[Ty],
    dest: &Ty,
) -> Option<Mapped> {
    let (owner, method) = key.rsplit_once("::")?;
    let owner = owner.rsplit(' ').next().unwrap_or(owner);
    if let Some(e) = ascii_class(l, owner, method, args) {
        return Some(Mapped::Expr(e));
    }
    let e = match method {
        "new" if owner == "NonZero" => {
            let zero = match l.ty(tys.first()?) {
                B::BigInt => Lit::BigInt(0i128.into()),
                B::Int => Lit::Int(0),
                _ => return None,
            };
            let item = l.ty(tys.first()?);
            let n = take(args, 0);
            rstd(l, "not_equal_to", vec![item], vec![n, Expr::Lit(zero)])
        }
        "from" | "into" if args.len() == 1 => {
            let (from, to) = (l.ty(tys.first()?), l.ty(dest));
            of_ty(tys.first()?)?;
            of_ty(dest)?;
            convert(take(args, 0), &from, &to)?
        }
        "try_from" | "try_into" if args.len() == 1 => {
            let TyKind::Adt(r) = dest.kind() else {
                return None;
            };
            let target = r.generics.types.iter().next()?;
            let w = of_ty(target)?;
            let from = l.ty(tys.first()?);
            of_ty(tys.first()?)?;
            l.cx.need(Support::Result);
            // Every value of a smaller type fits.
            if r.generics.types.iter().nth(1).map(|t| l.ty(t)) == Some(B::Never) {
                let n = convert(take(args, 0), &from, &l.ty(target))?;
                return Some(Mapped::Expr(crate::threads::ok(l, n, dest)));
            }
            let n = convert(take(args, 0), &from, &B::BigInt)?;
            let [bits, signed] = width_args(w);
            let f = if is_big(w) { "big_try" } else { "int_try" };
            rstd(l, f, vec![], vec![n, bits, signed])
        }
        "to_le_bytes" | "to_ne_bytes" | "to_be_bytes" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let n = if is_big(w) { n } else { big(n) };
            let last_first = Expr::Lit(Lit::Bool(method == "to_be_bytes"));
            rstd(
                l,
                "number_bytes",
                vec![],
                vec![n, Expr::int(w.0 / 8), last_first],
            )
        }
        "from_le_bytes" | "from_ne_bytes" | "from_be_bytes" => {
            let w = named(owner)?;
            let last_first = Expr::Lit(Lit::Bool(method == "from_be_bytes"));
            let n = rstd(l, "bytes_number", vec![], vec![take(args, 0), last_first]);
            let n = if w.1 {
                ranged(l, "wrapping", n, w, true)
            } else {
                n
            };
            if is_big(w) { n } else { small(n) }
        }
        "count_ones" | "count_zeros" | "leading_zeros" | "trailing_zeros" | "leading_ones"
        | "trailing_ones" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let n = if is_big(w) { n } else { big(n) };
            rstd(l, method, vec![], vec![n, Expr::int(w.0)])
        }
        "is_multiple_of" => {
            let (n, of) = (take(args, 0), take(args, 1));
            let zero = || {
                if is_big(named(owner)?) {
                    Some(big(Expr::int(0)))
                } else {
                    Some(Expr::int(0))
                }
            };
            let none = Expr::bin("==", of.clone(), zero()?);
            let whole = Expr::bin("==", Expr::bin("%", n.clone(), of), zero()?);
            // Only zero is a multiple of zero.
            Expr::If(
                Box::new(none),
                vec![crate::ir::Stmt::Tail(Expr::bin("==", n, zero()?))],
                vec![crate::ir::Stmt::Tail(whole)],
            )
        }
        "is_power_of_two" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let n = if is_big(w) { n } else { big(n) };
            rstd(l, method, vec![], vec![n])
        }
        "next_power_of_two" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let n = if is_big(w) { n } else { big(n) };
            let n = ranged(l, "fits", rstd(l, method, vec![], vec![n]), w, true);
            if is_big(w) { n } else { small(n) }
        }
        "checked_shl" | "checked_shr" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let [bits, signed] = width_args(w);
            let prefix = if is_big(w) { "big" } else { "int" };
            let args = vec![n, take(args, 1), bits, signed];
            rstd(l, &format!("{prefix}_{method}"), vec![], args)
        }
        // Both count modulo the width.
        "wrapping_shl" | "wrapping_shr" => {
            let w = named(owner)?;
            let n = take(args, 0);
            let [bits, signed] = width_args(w);
            let prefix = if is_big(w) { "big" } else { "int" };
            let by = Expr::bin("&", take(args, 1), Expr::int(w.0 - 1));
            let args = vec![n, by, bits, signed];
            rstd(l, &format!("{prefix}_{method}"), vec![], args)
        }
        "parse" | "from_str" | "from_str_radix" => {
            let TyKind::Adt(r) = dest.kind() else {
                return None;
            };
            let w = of_ty(r.generics.types.iter().next()?)?;
            l.cx.need(Support::Result);
            l.cx.need(Support::BigConv);
            let text = take(args, 0);
            let radix = if args.len() == 2 {
                take(args, 1)
            } else {
                Expr::int(10)
            };
            let [bits, signed] = width_args(w);
            let f = if is_big(w) { "big_parse" } else { "int_parse" };
            rstd(l, f, vec![], vec![text, radix, bits, signed])
        }
        _ => {
            let w = named(owner)?;
            let (kind, op) = method.split_once('_')?;
            let op = match op {
                "add" => "+",
                "sub" => "-",
                "mul" => "*",
                _ => return None,
            };
            if !matches!(kind, "checked" | "wrapping" | "saturating") || args.len() != 2 {
                return None;
            }
            let a = take(args, 0);
            let sum = Expr::bin(op, a, take(args, 1));
            match kind {
                "wrapping" if w == LONG => sum,
                "checked" if w == LONG => rstd(l, "long_checked", vec![], vec![exactly(sum)]),
                _ if w == LONG => small(ranged(l, kind, exactly(sum), w, true)),
                _ => ranged(l, kind, sum, w, is_big(w)),
            }
        }
    };
    Some(Mapped::Expr(e))
}
