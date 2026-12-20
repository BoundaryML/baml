//! Rust std APIs mapped to BAML, keyed as `names::std_key` describes.
//!
//! A key with no entry becomes a hole naming the key, so gaps are visible in
//! the output and in the hole report.

use crate::boundary::Access;
use crate::copies::copied;
use crate::cx::{Adt, Cx, Support};
use crate::ir::{Arm, Expr, Lit, Op, Origin, Pattern, Shown, Stmt};
use crate::lower::{Lower, big, small};
use crate::std_enums::StdEnum;
use crate::std_path::{holds_path, is_path};
use baml_codegen::Ty as B;
use charon_lib::ast::{
    BinOp, FloatTy, FnPtr, FnPtrKind, GenericArgs, IntTy, IntegerTy, OverflowMode, RefKind,
    ScalarTy, Ty, TyKind, VariantId,
};

pub(crate) enum Mapped {
    Expr(Expr),
    Stmts(Vec<Stmt>),
    /// Statements, then the call's value.
    StmtsThen(Vec<Stmt>, Expr),
    /// The call returns its argument, or a view of it (`as_str`, `deref`).
    Alias(Expr),
    /// Statements, then the place the call gives a `&mut` to.
    Place(Vec<Stmt>, Expr),
    /// The call has no BAML counterpart (drops).
    Drop,
}

pub(crate) fn take(args: &mut [Expr], i: usize) -> Expr {
    std::mem::replace(&mut args[i], Expr::null())
}

fn bin(op: &'static str, a: Expr, b: Expr) -> Expr {
    Expr::bin(op, a, b)
}

/// Whether `t` is the bytes `ascii::escape_default` gives, which print as text.
fn is_escape(l: &Lower, t: &Ty) -> bool {
    matches!(l.cx.adt_of(t), Some((crate::cx::Adt::Foreign(key), _)) if key == "core::ascii::EscapeDefault")
}

/// Whether `t`, or the item of the list it is, is a type parameter or an
/// associated type of one.
fn is_parameter(t: &Ty) -> bool {
    match peeled(t).kind() {
        TyKind::TypeVar(_) | TyKind::TraitType(..) => true,
        TyKind::Slice(t, _) | TyKind::Array(t, ..) => is_parameter(t),
        _ => false,
    }
}

pub(crate) fn peeled(t: &Ty) -> &Ty {
    match t.kind() {
        TyKind::Ref(_, t, _) => peeled(t),
        _ => t,
    }
}

/// What the first argument is, or refers to.
fn of_ref(tys: &[Ty]) -> Option<&TyKind> {
    tys.first().map(|t| peeled(t).kind())
}

/// Whether BAML infers `t` from a value of it. A `Some(1)` in a list gives an
/// `int[]`, where Rust has a `Vec<Option<i32>>`.
fn is_inferred(l: &Lower, t: &Ty, in_args: bool) -> bool {
    match t.kind() {
        TyKind::Scalar(_) | TyKind::Never | TyKind::TypeVar(_) => true,
        TyKind::Ref(_, t, _) => is_inferred(l, t, in_args),
        TyKind::Array(e, ..) | TyKind::Slice(e, _) => is_inferred(l, e, true),
        TyKind::Adt(r) => {
            let args = |inside| {
                let mut args = r.generics.types.iter();
                args.all(|t| is_inferred(l, t, inside))
            };
            match l.cx.adt(r) {
                Adt::Unit | Adt::Str | Adt::String => true,
                // A list of one variant is of that variant's type.
                Adt::UnitEnum(_) => !in_args,
                Adt::Box | Adt::Shared | Adt::Tuple => args(in_args),
                Adt::Option => !in_args && args(false),
                Adt::DataEnum(_) | Adt::Result => !in_args && args(true),
                _ => args(true),
            }
        }
        _ => false,
    }
}

/// `x`, an operand of `==`. Two lists, or values of one generic class, are
/// equal only when their type arguments are too, so where BAML could infer
/// narrower ones than Rust has, they are given.
fn comparable(l: &Lower, x: Expr, t: &Ty) -> Expr {
    let declared = match &x {
        Expr::Field(..) => true,
        Expr::Call(path, _) => !path
            .iter()
            .any(|s| s.starts_with("root.rstd") || s == "rstd" || s == "baml"),
        _ => false,
    };
    if declared || is_inferred(l, t, false) {
        return x;
    }
    rstd(l, "typed", vec![l.ty(t)], vec![x])
}

/// What `collect` makes of the list `xs` when its result is a `dest`.
pub(crate) fn collected(l: &Lower, xs: Expr, dest: &Ty) -> Expr {
    match l.cx.pointee(dest) {
        crate::writes::Pointee::List => xs,
        _ if matches!(dest.kind(), TyKind::Adt(r) if l.cx.adt(r) == Adt::String) => {
            xs.method("join", vec![Expr::str("")])
        }
        _ if !crate::std_collections::keyed_by_path(l, dest)
            && let B::Map(k, v) = l.cx.quiet(|| l.ty(dest)) =>
        {
            if is_set(l, dest) {
                rstd(l, "set_from", vec![*k], vec![xs])
            } else {
                rstd(l, "map_from", vec![*k, *v], vec![xs])
            }
        }
        _ => until_failure(l, xs, dest)
            .unwrap_or_else(|| l.cx.hole(format!("collect into {}", l.cx.ty_str(dest)))),
    }
}

/// `collect` into a `Result` or an `Option` of a list, which ends at the first
/// item that is an `Err` or a `None`.
fn until_failure(l: &Lower, xs: Expr, dest: &Ty) -> Option<Expr> {
    let TyKind::Adt(r) = dest.kind() else {
        return None;
    };
    let of = r.generics.types.iter().next()?;
    let (f, targs) = match (l.cx.adt(r), l.ty(of)) {
        (Adt::Result, B::Array(item)) => {
            let (_, error) = l.cx.result_args(dest)?;
            ("collect_results", vec![*item, l.ty(error)])
        }
        (Adt::Option, B::Array(item)) if !matches!(*item, B::Optional(_) | B::Null) => {
            ("collect_options", vec![*item])
        }
        _ => return None,
    };
    let it = match xs {
        Expr::Method(it, m, _) if m == "collect" => *it,
        xs => xs.method("iter", vec![]),
    };
    Some(rstd(l, f, targs, vec![it]))
}

/// The length of the array in the `Result` of type `t`.
fn array_length(t: &Ty) -> Option<i128> {
    let TyKind::Adt(r) = t.kind() else {
        return None;
    };
    let TyKind::Array(_, n, ..) = peeled(r.generics.types.iter().next()?).kind() else {
        return None;
    };
    crate::sizes::number(n)
}

/// Whether `t` is an `Option<&mut T>` of a `T` that BAML copies.
pub(crate) fn gives_copy(l: &Lower, t: &Ty) -> bool {
    let arg = match t.kind() {
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Option => r.generics.types.iter().next(),
        _ => None,
    };
    arg.is_some_and(|t| l.cx.copied_target(t).is_some())
}

pub(crate) fn is_set(l: &Lower, t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Adt(r) if matches!(
        l.cx.adt(r),
        Adt::Foreign(k) if matches!(crate::cx::foreign_ty(&k), Some(crate::cx::Foreign::Set))
    ))
}

fn duration_unit(rust: &str) -> &'static str {
    match rust {
        "secs" => "seconds",
        "millis" => "milliseconds",
        "micros" => "microseconds",
        _ => "nanoseconds",
    }
}

/// The std calls that clone elements, and copy them in BAML too.
pub(crate) fn copies_elements(key: &str) -> bool {
    key.starts_with("Clone for ")
        || matches!(
            key,
            "[T]::to_vec"
                | "Vec::extend_from_slice"
                | "alloc::vec::from_elem"
                | "alloc::vec::from_elem_global"
                | "Option::cloned"
                | "Option::copied"
                | "Vec::resize"
        )
        // `cloned` copies each item, and what follows it clones no more.
        || (key.starts_with("Iterator::") && key != "Iterator::cycle")
        || key.starts_with("Iterator for Cloned::")
        || key == "IntoIterator for T::into_iter"
}

/// The operation of an arithmetic trait's method on a std type, its BAML
/// operator, and whether it is the assigning one.
fn arithmetic(key: &str) -> Option<(BinOp, &'static str, bool)> {
    let (name, _) = key.split_once(" for ")?;
    let base = name.strip_suffix("Assign").unwrap_or(name);
    let (op, symbol) = match base {
        "Add" => (BinOp::Add(OverflowMode::Panic), "+"),
        "Sub" => (BinOp::Sub(OverflowMode::Panic), "-"),
        "Mul" => (BinOp::Mul(OverflowMode::Panic), "*"),
        "Div" => (BinOp::Div(OverflowMode::Panic), "/"),
        "Rem" => (BinOp::Rem(OverflowMode::Panic), "%"),
        "BitAnd" => (BinOp::BitAnd, "&"),
        "BitOr" => (BinOp::BitOr, "|"),
        "BitXor" => (BinOp::BitXor, "^"),
        _ => return None,
    };
    Some((op, symbol, base != name))
}

/// `op` on `bool`s, which evaluates both.
fn bool_operation(l: &Lower, op: BinOp, x: Expr, y: Expr) -> Expr {
    match op {
        BinOp::BitAnd => rstd(l, "bool_and", vec![], vec![x, y]),
        BinOp::BitOr => rstd(l, "bool_or", vec![], vec![x, y]),
        _ => bin("!=", x, y),
    }
}

/// The reader or writer `e` of type `t`, as one that goes into a class which
/// wants its interface.
fn read_from(l: &mut Lower, e: Expr, t: &Ty) -> Expr {
    match l.cx.io_class(t) {
        Some((_, make)) => rstd(l, make, vec![], vec![e]),
        None => held(l, e, t),
    }
}

/// The reader or writer `e`, or a hole if BAML has no form for its type `t`.
fn held(l: &Lower, e: Expr, t: &Ty) -> Expr {
    if l.ty(t) == B::Unknown {
        return l.cx.hole("a reader or writer BAML can't hold");
    }
    e
}

/// A call of the `rstd` support function `name`.
pub(crate) fn rstd(l: &Lower, name: &str, targs: Vec<B>, args: Vec<Expr>) -> Expr {
    l.cx.need(Support::Std);
    let path = vec!["root".into(), "rstd".into(), name.into()];
    if targs.is_empty() {
        Expr::Call(path, args)
    } else {
        let f = Expr::Path(path);
        Expr::Invoke(Box::new(Expr::TypeArgs(Box::new(f), targs)), args)
    }
}

/// The `usize` `n`, a count or an index that may be past the end of any
/// list, as an `int`.
pub(crate) fn clamped(l: &Lower, n: Expr) -> Expr {
    match small(n.clone()) {
        Expr::Lit(Lit::Int(i)) if i64::try_from(i).is_err() => Expr::call("int.max_value", vec![]),
        Expr::Call(path, _) if path == ["to_int"] => rstd(l, "clamped", vec![], vec![n]),
        n => n,
    }
}

/// `xs.get(at)`, a `dest`; a negative `at` counts from the end.
fn at_index(l: &Lower, xs: Expr, at: Expr, dest: &Ty) -> Expr {
    let found = l.ty(dest);
    match &found {
        B::Optional(some)
            if let B::Apply(name, of) = &**some
                && name == "Some" =>
        {
            rstd(l, "list_at", of.clone(), vec![xs, at])
        }
        _ => xs.method("at", vec![at]),
    }
}

/// The collection and the index or key when `e` is what a `get` of it gives.
pub(crate) fn found_at(e: &Expr) -> Option<(Expr, Expr)> {
    match e {
        Expr::Method(of, get, at) if matches!(get.as_str(), "get" | "at") && at.len() == 1 => {
            Some(((**of).clone(), at[0].clone()))
        }
        Expr::Invoke(f, args)
            if let Expr::TypeArgs(f, _) = &**f
                && matches!(&**f, Expr::Path(p) if p.iter().eq(["root", "rstd", "list_at"])) =>
        {
            Some((args[0].clone(), args[1].clone()))
        }
        _ => None,
    }
}

/// Whether an option of type `t` holds its value in a `Some`.
pub(crate) fn in_some(t: &B) -> bool {
    matches!(t, B::Optional(t) if matches!(&**t, B::Apply(n, _) if n == "Some"))
}

fn panic(msg: &str) -> Expr {
    Expr::call("baml.sys.panic", vec![Expr::str(msg)])
}

/// The type arguments of the `ControlFlow` `t`, or of one it refers to.
fn flow_tys(l: &Lower, t: &Ty) -> Vec<B> {
    let of = l.cx.adt_of(t).into_iter();
    of.flat_map(|(_, r)| r.generics.types.iter().map(|t| l.ty(t)).collect::<Vec<_>>())
        .collect()
}

/// `(T, E)` of a `Result<T, E>` type, mapped to BAML.
pub(crate) fn result_tys(l: &Lower, t: &Ty) -> (B, B) {
    l.cx.need(Support::Result);
    match l.ty(t) {
        B::Union(ms) => match ms.as_slice() {
            [B::Apply(_, t), B::Apply(_, e)] => (t[0].clone(), e[0].clone()),
            _ => (B::Unknown, B::Unknown),
        },
        _ => (B::Unknown, B::Unknown),
    }
}

pub(crate) fn is_range(l: &Lower, t: &Ty) -> bool {
    l.cx.adt_of(t).is_some_and(|(a, _)| a == Adt::Range)
}

fn range_is_char(t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => range_is_char(t),
        TyKind::Adt(r) => {
            let item = r.generics.types.iter().next();
            item.is_some_and(|t| matches!(t.kind(), TyKind::Scalar(ScalarTy::Char)))
        }
        _ => false,
    }
}

/// The list of what the range `r`, of type `t`, goes over.
pub(crate) fn range_items(l: &Lower, r: Expr, t: &Ty) -> Expr {
    let f = if range_is_char(t) {
        "char_range_list"
    } else if crate::cx::range_is_big(t) {
        "big_range_list"
    } else {
        "range_list"
    };
    let (start, end) = match r {
        Expr::Construct(_, fields) if fields.len() == 2 => {
            let mut ends = fields.into_iter().map(|(_, x)| x);
            (
                ends.next().unwrap_or(Expr::null()),
                ends.next().unwrap_or(Expr::null()),
            )
        }
        r => (r.clone().field("start"), r.field("end")),
    };
    rstd(l, f, vec![], vec![start, end])
}

/// `Iterator::next(it)`: a marker a `for` loop absorbs, carrying the value
/// to use where the iterator is advanced by hand.
fn next(l: &mut Lower, it: Expr, ty: &Ty, dest: &Ty) -> Expr {
    // A `for` loop needs no mapping of the iterator's type.
    let iterated = l.cx.quiet(|| l.ty(ty));
    let by_hand = match (crate::cx::range_bound(&iterated), iterated) {
        (Some(B::Int), _) => rstd(l, "int_range_next", vec![], vec![it.clone()]),
        (Some(B::BigInt), _) => rstd(l, "big_range_next", vec![], vec![it.clone()]),
        // An iterator made for this call: its list is the one it goes over.
        (_, B::Array(_)) if crate::iter::is_collection_place(l, &it) => {
            at_index(l, it.clone(), Expr::int(0), dest)
        }
        // Consumed from the front; `own_hand_advanced` gives the local its own copy.
        (_, B::Array(item)) if !matches!(*item, B::Optional(_) | B::Null) => {
            it.clone().method("shift", vec![])
        }
        (_, B::Array(item)) => rstd(l, NEXT_FRONT, vec![*item], vec![it.clone()]),
        (_, B::Apply(n, t)) if n == "root.rstd.ChunksExact" => {
            rstd(l, "chunks_exact_next", t, vec![it.clone()])
        }
        (_, t) => Expr::Hole(format!("next on {t:?}"), Some(l.ty(dest)), l.cx.at.get()),
    };
    Expr::Op(Op::Next, vec![it, by_hand])
}

/// The size of the buffer `BufWriter::new` makes.
const BUFFER_SIZE: i128 = 8192;

/// Takes the last item of an iterator's list.
pub(crate) const NEXT_BACK: &str = "next_back";

/// Takes the first one, of items that can be `null`.
pub(crate) const NEXT_FRONT: &str = "next_front";

/// The type that formats a `t`: what it refers to, or is a box of. `None`
/// when that depends on a format's options.
fn shown_by(cx: &Cx, t: &Ty) -> Option<Ty> {
    let t = peeled(t);
    match t.kind() {
        TyKind::Adt(r) if matches!(cx.adt(r), Adt::Box | Adt::Shared) => {
            shown_by(cx, r.generics.types.iter().next()?)
        }
        TyKind::Scalar(ScalarTy::Float(_)) | TyKind::TypeVar(_) => None,
        _ => Some(t.clone()),
    }
}

/// Whether a type parameter formats a `t`: it is one, refers to one or is a
/// box of one.
fn shows_parameter(cx: &Cx, t: &Ty) -> bool {
    let t = peeled(t);
    match t.kind() {
        TyKind::Adt(r) if matches!(cx.adt(r), Adt::Box | Adt::Shared) => {
            let mut types = r.generics.types.iter();
            types.next().is_some_and(|t| shows_parameter(cx, t))
        }
        TyKind::TypeVar(_) => true,
        _ => false,
    }
}

pub(crate) fn utf8_bytes(text: Expr) -> Expr {
    text.method("to_utf8", vec![]).method("to_array", vec![])
}

/// Whether `key` calls a function value.
pub(crate) fn is_value_call(key: &str) -> bool {
    matches!(
        key,
        "Fn::call"
            | "FnMut::call_mut"
            | "FnOnce::call_once"
            | "Fn for Box::call"
            | "FnMut for Box::call_mut"
            | "FnOnce for Box::call_once"
            | "Fn for &F::call"
    )
}

fn is_float(t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Scalar(ScalarTy::Float(_)))
}

/// The accessor that formats a value of `t`, a handle or a reference to
/// one, by `Debug` when `debug`, else by `Display`; or the function that
/// does so with the copy of a `Display` impl's `fmt` made for `t`.
pub(crate) fn fmt_accessor(l: &Lower, t: &Ty, debug: bool) -> Option<String> {
    match t.kind() {
        TyKind::Ref(_, t, _) => fmt_accessor(l, t, debug),
        TyKind::Adt(r) => {
            let copy = || crate::traits::copy_text(l.cx, r).filter(|_| !debug);
            l.cx.accessor(r, &Access::Fmt { debug }).or_else(copy)
        }
        _ => None,
    }
}

/// `fmt(x, f)` through the accessor that formats the handle `x`: its text,
/// written to the formatter `f`.
pub(crate) fn write_formatted(l: &Lower, accessor: String, mut args: Vec<Expr>, dest: &Ty) -> Expr {
    let (_, e) = result_tys(l, dest);
    let x = take(&mut args, 0);
    let f = take(&mut args, 1);
    let text = Expr::Call(vec![accessor], vec![x, f.clone().field("alternate")]);
    rstd(l, "formatter_write", vec![e], vec![f, text])
}

/// Whether `t`, or what it refers to, is the support class `name`.
pub(crate) fn is_support(l: &Lower, t: &Ty, name: &str) -> bool {
    matches!(l.ty(t), B::Named(n) if n.strip_prefix("root.rstd.") == Some(name))
}

/// The call for a list that does what `key` does for a `VecDeque`, which BAML
/// has as a list.
fn as_list(key: &str) -> &str {
    match key {
        "VecDeque::new" | "VecDeque::with_capacity" => "Vec::new",
        "VecDeque::push_back" => "Vec::push",
        "VecDeque::pop_back" => "Vec::pop",
        "VecDeque::len" => "Vec::len",
        "VecDeque::is_empty" => "Vec::is_empty",
        "VecDeque::clear" => "Vec::clear",
        "VecDeque::truncate" => "Vec::truncate",
        "VecDeque::front" => "[T]::first",
        "VecDeque::back" => "[T]::last",
        "VecDeque::iter" => "[T]::iter",
        "VecDeque::iter_mut" => "[T]::iter_mut",
        _ => key,
    }
}

pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    mut args: Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
    targs: &[Ty],
) -> Mapped {
    let key = as_list(key);
    if let Some(m) = crate::iter::call(l, key, &mut args, tys, dest) {
        return m;
    }
    // An adapter works on the list of a range's items, as on any other list.
    if (key.starts_with("Iterator::") || key == "Iterator for Range::count")
        && !matches!(key, "Iterator::next" | "Iterator::by_ref")
        && tys.first().is_some_and(|t| is_range(l, t))
        && !matches!(args[0], Expr::Op(Op::Range(_), _))
        && !crate::iter::leaves_rest(l, key, &args)
    {
        args[0] = range_items(l, args[0].clone(), &tys[0]);
    }
    if let Some(m) = crate::std_str::call(l, key, &mut args, tys) {
        return m;
    }
    if let Some(e) = crate::any_error::call(l, key, &mut args, tys, dest, targs) {
        return Mapped::Expr(e);
    }
    if let Some(e) = crate::debug::call(l, key, &mut args, tys, dest, targs) {
        return Mapped::Expr(e);
    }
    if crate::drops::drops_items(key) && tys.first().is_some_and(|t| l.cx.drops_by_hand(peeled(t)))
    {
        if key != "Vec::clear" {
            return Mapped::Expr(l.cx.hole(format!("std call {key} of values with a `Drop`")));
        }
        let mut stmts = l.dropped(&args[0], peeled(&tys[0]));
        stmts.push(Stmt::Expr(take(&mut args, 0).method("clear", vec![])));
        return Mapped::Stmts(stmts);
    }
    if let Some(m) = crate::threads::call(l, key, &mut args, tys, dest) {
        return m;
    }
    if let Some(m) = crate::futures::call(l, key, &mut args, dest) {
        return m;
    }
    if let Some(e) = crate::process::call(l, key, &mut args, tys, dest) {
        return Mapped::Expr(e);
    }
    let method = key.rsplit("::").next().unwrap_or(key);
    let e = match key {
        // ---- drops and identity conversions ----
        "core::mem::drop" if l.cx.drops(&tys[0]) => {
            return Mapped::Stmts(l.dropped(&args[0], &tys[0]));
        }
        "core::mem::drop" | "core::ptr::drop_in_place" => return Mapped::Drop,
        _ if key.starts_with("Destruct::") => return Mapped::Drop,
        // `vec![..]` allocates uninitialized, writes the array, then converts.
        "Box::new_uninit" => return Mapped::Drop,
        "core::hint::unreachable_unchecked" => {
            return Mapped::Stmts(vec![Stmt::Expr(panic("unreachable"))]);
        }
        // The length of an iterator of a type not known here.
        "Iterator::size_hint" if matches!(peeled(&tys[0]).kind(), TyKind::TypeVar(_)) => {
            Expr::Tuple(vec![big(Expr::int(0)), Expr::null()])
        }
        "core::hint::must_use" | "core::convert::identity" => {
            return Mapped::Alias(take(&mut args, 0));
        }

        // ---- String and str ----
        "String::new" | "String::with_capacity" => Expr::str(""),
        "Vec::reserve" | "Vec::reserve_exact" | "Vec::shrink_to_fit" => Expr::null(),
        "String::push" | "String::push_str" => {
            let s = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Assign(
                s.clone(),
                bin("+", s, take(&mut args, 1)),
            )]);
        }
        _ if key.ends_with("::as_ref")
            && l.ty(dest) == B::Array(Box::new(B::Int))
            && matches!(l.ty(&tys[0]), B::String) =>
        {
            utf8_bytes(take(&mut args, 0))
        }
        _ if key.ends_with("::as_ref")
            && let Some(method) = crate::as_ref::local_method(l, &tys[0], dest) =>
        {
            let f = FnPtr::new(FnPtrKind::Fun(method), GenericArgs::empty());
            l.local_call(method, &f, args)
        }
        // What it gives depends on the type; a copy knows it.
        "Borrow::borrow" if is_parameter(&tys[0]) => {
            l.cx.hole("a borrow of a type parameter's value")
        }
        "String::as_str"
        | "String::into_boxed_str"
        | "Deref for String::deref"
        | "Borrow for String::borrow"
        | "AsRef for String::as_ref"
        | "ToString for str::to_string"
        | "ToOwned for str::to_owned"
        | "From for String::from"
        | "alloc::borrow::Cow::Borrowed"
        | "alloc::borrow::Cow::Owned"
        | "Clone for String::clone"
        | "SpecToString for str::spec_to_string"
        | "str::to_string" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        "LazyLock::new" => Expr::Invoke(Box::new(take(&mut args, 0)), vec![]),
        "Deref for LazyLock::deref" | "LazyLock::force" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        "OsString::into_string" => {
            l.cx.need(Support::Result);
            rstd(l, "path_into_string", vec![], vec![take(&mut args, 0)])
        }
        "OsStr::to_str" | "Path::to_str" => {
            rstd(l, "path_to_str", vec![], vec![take(&mut args, 0)])
        }
        "[T]::windows" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let xs = take(&mut args, 0);
            rstd(l, "windows", vec![t], vec![xs, small(take(&mut args, 1))])
        }
        "[T]::chunks" | "[T]::chunks_exact" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let xs = take(&mut args, 0);
            let f = method.to_owned();
            rstd(l, &f, vec![t], vec![xs, small(take(&mut args, 1))])
        }
        "ChunksExact::remainder" => take(&mut args, 0).field("rest"),
        "Path::to_string_lossy" | "OsStr::to_string_lossy" | "Path::display" | "OsStr::display" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        "Cow::to_mut" if l.ty(&tys[0]) == B::String => {
            let held = take(&mut args, 0);
            let owned = l.cow_flag(&held);
            let set = owned.map(|flag| Stmt::Set(flag, Expr::Lit(Lit::Bool(true))));
            return Mapped::Place(set.into_iter().collect(), held);
        }
        "AddAssign for Cow::add_assign" => {
            let held = take(&mut args, 0);
            let more = take(&mut args, 1);
            let Some(flag) = l.cow_flag(&held) else {
                return Mapped::Stmts(vec![Stmt::Assign(held.clone(), bin("+", held, more))]);
            };
            // An empty `Cow` becomes `more`, and nothing happens for an empty `more`.
            let empty = |x: &Expr| bin("==", x.clone(), Expr::str(""));
            let grows = Expr::Not(Box::new(empty(&held)));
            let kept = bin("&&", empty(&more), Expr::Local(flag));
            let adds = bin("&&", grows, Expr::Not(Box::new(empty(&more))));
            let owned = bin("||", kept, adds);
            return Mapped::Stmts(vec![
                Stmt::Set(flag, owned),
                Stmt::Assign(held.clone(), bin("+", held, more)),
            ]);
        }
        "From for T::from" => return Mapped::Alias(take(&mut args, 0)),
        "From for PathBuf::from"
        | "From for OsString::from"
        | "From for Cow::from"
        | "From for Box::from"
        | "Cow::into_owned"
        | "Into for T::into"
        | "Into::into"
        | "AsRef::as_ref"
            if l.ty(&tys[0]) == B::String && l.ty(dest) == B::String =>
        {
            return Mapped::Alias(take(&mut args, 0));
        }
        "From for Vec::from"
            if l.ty(&tys[0]) == B::String && l.ty(dest) == B::Array(Box::new(B::Int)) =>
        {
            utf8_bytes(take(&mut args, 0))
        }
        "From for Arc::from"
        | "From for Rc::from"
        | "From for Box::from"
        | "From for Vec::from"
        | "From for VecDeque::from"
            if l.ty(&tys[0]) == l.ty(dest) =>
        {
            let x = take(&mut args, 0);
            return Mapped::Alias(match tys[0].kind() {
                TyKind::Ref(..) => copied(l, x, &tys[0]),
                _ => x,
            });
        }
        "[T]::concat" if l.ty(dest) == B::String => {
            take(&mut args, 0).method("join", vec![Expr::str("")])
        }
        "str::len" | "String::len" => big(take(&mut args, 0).method("byte_length", vec![])),
        "str::is_empty" | "String::is_empty" => bin(
            "==",
            take(&mut args, 0).method("byte_length", vec![]),
            Expr::int(0),
        ),
        "Chars::as_str" => take(&mut args, 0).method("join", vec![Expr::str("")]),
        "str::chars" | "str::lines" => take(&mut args, 0).method(method, vec![]),
        "ToString for T::to_string" if is_float(peeled(&tys[0])) => match peeled(&tys[0]).kind() {
            TyKind::Scalar(ScalarTy::Float(FloatTy::F64)) => rstd(l, "float_text", vec![], args),
            _ => l.cx.hole("`Display` of an `f32`"),
        },
        "ToString for T::to_string" if is_escape(l, peeled(&tys[0])) => {
            rstd(l, "str_from_utf8_unchecked", vec![], args)
        }
        "ToString for T::to_string" if crate::debug::is_io_kind(l.cx, peeled(&tys[0])) => {
            rstd(l, "io_kind_text", vec![], args)
        }
        "ToString for T::to_string"
            if let Some(f) =
                shown_by(l.cx, &tys[0]).and_then(|t| crate::traits::object_text(l.cx, &t, l.g)) =>
        {
            Expr::Call(
                vec![f],
                vec![take(&mut args, 0), Expr::Lit(Lit::Bool(false))],
            )
        }
        "ToString for T::to_string" if let Some(f) = fmt_accessor(l, &tys[0], false) => Expr::Call(
            vec![f],
            vec![take(&mut args, 0), Expr::Lit(Lit::Bool(false))],
        ),
        "ToString for T::to_string" => take(&mut args, 0).method("to_string", vec![]),

        // ---- Vec and slices ----
        "Vec::new" | "Vec::with_capacity" => Expr::Array(vec![]),
        "Vec::push" => {
            let v = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Expr(v.method("push", vec![take(&mut args, 1)]))]);
        }
        "Vec::pop" => take(&mut args, 0).method("pop", vec![]),
        "VecDeque::pop_front" => take(&mut args, 0).method("shift", vec![]),
        "VecDeque::push_front" => {
            let v = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Expr(
                v.method("unshift", vec![take(&mut args, 1)]),
            )]);
        }
        "Vec::len" | "[T]::len" => big(take(&mut args, 0).method("length", vec![])),
        "Vec::is_empty" | "[T]::is_empty" => bin(
            "==",
            take(&mut args, 0).method("length", vec![]),
            Expr::int(0),
        ),
        "Vec::clear" => {
            return Mapped::Stmts(vec![Stmt::Expr(take(&mut args, 0).method("clear", vec![]))]);
        }
        "Vec::insert" => {
            let (v, i, x) = (take(&mut args, 0), take(&mut args, 1), take(&mut args, 2));
            let insert = rstd(l, "list_insert", vec![], vec![v, i, x]);
            return Mapped::Stmts(vec![Stmt::Expr(insert)]);
        }
        "Vec::remove" => {
            let v = take(&mut args, 0);
            let last = bin("-", v.clone().method("length", vec![]), Expr::int(1));
            let at = rstd(l, "index_up_to", vec![], vec![take(&mut args, 1), last]);
            let removed = v.method("remove_at", vec![at]);
            match l.ty(dest) {
                B::Optional(_) | B::Null => removed,
                _ => bin("??", removed, panic("index out of bounds")),
            }
        }
        "Vec::drain" => {
            let v = take(&mut args, 0);
            Expr::Op(Op::Drain, vec![v, take(&mut args, 1)])
        }
        "Peekable::peek" if l.cx.iterator(&tys[0], l.g).is_some() => {
            let B::Optional(item) = l.ty(dest) else {
                return Mapped::Expr(l.cx.hole("std call Peekable::peek of a nullable item"));
            };
            let peeked = take(&mut args, 0).method("peek", vec![]);
            rstd(l, "or_null", vec![*item], vec![peeked])
        }
        "Peekable::peek"
            if matches!(l.ty(dest), B::Optional(_)) && matches!(l.ty(&tys[0]), B::Array(_)) =>
        {
            take(&mut args, 0).method("at", vec![Expr::int(0)])
        }
        "Vec::truncate" => {
            let v = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Assign(
                v.clone(),
                v.method("slice", vec![Expr::int(0), clamped(l, take(&mut args, 1))]),
            )]);
        }
        "Vec::append" => {
            let (v, o) = (take(&mut args, 0), take(&mut args, 1));
            return Mapped::Stmts(vec![
                Stmt::Expr(rstd(l, "list_append", vec![], vec![v, o.clone()])),
                Stmt::Expr(o.method("clear", vec![])),
            ]);
        }
        "Vec::extend_from_slice" => {
            let v = take(&mut args, 0);
            let more = take(&mut args, 1);
            let more = if crate::copies::shares_elements(l.cx, &tys[1]) {
                copied(l, more, &tys[1])
            } else {
                more
            };
            return Mapped::Stmts(vec![Stmt::Expr(rstd(
                l,
                "list_append",
                vec![],
                vec![v, more],
            ))]);
        }
        "[T]::iter_mut" if crate::iter::gives_copies(l, &tys[0]) => {
            return Mapped::Alias(Expr::Op(Op::IterMut, vec![take(&mut args, 0)]));
        }
        "[T]::iter"
        | "[T]::iter_mut"
        | "Iter::as_slice"
        | "IntoIter::as_slice"
        | "Deref for Vec::deref"
        | "DerefMut for Vec::deref_mut"
        | "Vec::as_slice"
        | "[T; N]::as_slice"
        | "Vec::as_mut_slice"
        | "[T]::into_vec"
        | "Box::into_vec" => return Mapped::Alias(take(&mut args, 0)),
        "[T]::last" | "[T]::first" => {
            let at = if method == "last" { -1 } else { 0 };
            at_index(l, take(&mut args, 0), Expr::int(at), dest)
        }
        "[T]::get" | "str::get" if !matches!(tys[1].kind(), TyKind::Scalar(_)) => {
            let op = if key == "str::get" {
                Op::StrGet
            } else {
                Op::Get
            };
            Expr::Op(op, args)
        }
        "[T]::get" => {
            let v = take(&mut args, 0);
            let at = clamped(l, take(&mut args, 1));
            at_index(l, v, at, dest)
        }
        "[T]::first_mut" | "[T]::last_mut" | "[T]::get_mut"
            if method != "get_mut" || matches!(tys[1].kind(), TyKind::Scalar(_)) =>
        {
            let v = take(&mut args, 0);
            let at = match method {
                "first_mut" => Expr::int(0),
                "last_mut" => bin("-", v.clone().method("length", vec![]), Expr::int(1)),
                _ => clamped(l, take(&mut args, 1)),
            };
            if !gives_copy(l, dest) {
                let last = if method == "last_mut" {
                    Expr::int(-1)
                } else {
                    at
                };
                return Mapped::Expr(at_index(l, v, last, dest));
            }
            let int = TyKind::Scalar(ScalarTy::Integer(IntegerTy::Signed(IntTy::Isize)));
            let i = l.fresh(Some("at".into()), int.into_ty(), Origin::Temp);
            let place = at_index(l, v, Expr::Local(i), dest);
            return Mapped::Place(vec![Stmt::Set(i, at)], place);
        }
        // The element itself, for a write to reach it.
        "Option::unwrap" | "Option::expect"
            if l.cx.copied_target(dest).is_some()
                && let Some((of, at)) = found_at(&args[0]) =>
        {
            let found = take(&mut args, 0);
            let missing = panic("called `Option::unwrap()` on a `None` value");
            return Mapped::Place(
                vec![Stmt::Expr(bin("??", found, missing))],
                Expr::Index(Box::new(of), Box::new(at)),
            );
        }
        "Option::unwrap" | "Option::expect"
            if l.cx.copied_target(dest).is_some()
                && l.lent.contains(&args[0])
                && !in_some(&l.ty(&tys[0])) =>
        {
            let held = take(&mut args, 0);
            let missing = panic("called `Option::unwrap()` on a `None` value");
            let check = Stmt::Expr(bin("??", held.clone(), missing.clone()));
            return Mapped::Place(vec![check], bin("??", held, missing));
        }
        "Option::get_or_insert" | "Option::get_or_insert_with" if !in_some(&l.ty(&tys[0])) => {
            let held = take(&mut args, 0);
            let new = match take(&mut args, 1) {
                make if method.ends_with("with") => Expr::Invoke(Box::new(make), vec![]),
                new => new,
            };
            let store = Stmt::Assign(held.clone(), bin("??", held.clone(), new));
            let missing = panic("an `Option` that was just filled is `None`");
            return Mapped::Place(vec![store], bin("??", held, missing));
        }
        "[T]::contains" if is_path(l.cx, &tys[1]) => {
            let v = take(&mut args, 0);
            let c = l.fresh(Some("x".into()), peeled(&tys[1]).clone(), Origin::Lambda);
            let same = rstd(
                l,
                "path_eq",
                vec![],
                vec![Expr::Local(c), take(&mut args, 1)],
            );
            v.method(
                "some",
                vec![Expr::Lambda(vec![c], B::Bool, vec![Stmt::Tail(same)])],
            )
        }
        "[T]::contains" => {
            let v = take(&mut args, 0);
            v.method("includes", vec![take(&mut args, 1)])
        }
        "[T]::join" | "Join for [S]::join" => {
            let v = take(&mut args, 0);
            v.method("join", vec![take(&mut args, 1)])
        }
        "[T]::starts_with" | "[T]::ends_with" | "[T]::strip_prefix" | "[T]::strip_suffix"
            if !holds_path(l.cx, &tys[0]) =>
        {
            let f = key.replace("[T]::", "list_");
            let t = crate::cx::element(l.ty(&tys[0]));
            rstd(l, &f, vec![t], args)
        }
        "[T]::split_at" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let at = small(take(&mut args, 1));
            rstd(l, "list_split_at", vec![t], vec![take(&mut args, 0), at])
        }
        "[T]::binary_search_by" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            rstd(l, "list_binary_search_by", vec![t], args)
        }
        "[T]::binary_search_by_key" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let k = l.ty(peeled(&tys[1]));
            rstd(l, "list_binary_search_by_key", vec![t, k], args)
        }
        "PartialOrd for [T]::partial_cmp"
        | "Ord for [T]::cmp"
        | "PartialOrd for Vec::partial_cmp"
        | "Ord for Vec::cmp"
            if ordered_list(l, &tys[0]) =>
        {
            let t = crate::cx::element(l.ty(&tys[0]));
            rstd(l, "list_cmp", vec![t], args)
        }
        "f64::classify" | "f32::classify" => {
            let least = if key == "f64::classify" {
                f64::MIN_POSITIVE
            } else {
                f64::from(f32::MIN_POSITIVE)
            };
            let x = take(&mut args, 0);
            let least = Expr::Lit(Lit::Float(format!("{least:e}")));
            rstd(l, "float_category", vec![], vec![x, least])
        }
        "[T; N]::map" => {
            let v = take(&mut args, 0);
            v.method("map", vec![take(&mut args, 1)])
        }
        "[T]::split_first" | "[T]::split_last" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            rstd(l, method, vec![t], args)
        }
        "f64::is_finite" | "f32::is_finite" | "f64::is_nan" | "f32::is_nan"
        | "f64::is_infinite" | "f32::is_infinite" | "f64::abs" | "f32::abs" => {
            take(&mut args, 0).method(method, vec![])
        }
        "[T]::to_vec" | "Clone for Vec::clone" => copied(l, take(&mut args, 0), &tys[0]),
        "[T]::reverse" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let v = take(&mut args, 0);
            let reversed = v.clone().method("reverse", vec![]);
            return Mapped::Stmts(vec![Stmt::Expr(rstd(
                l,
                "copy_into",
                vec![t],
                vec![v, reversed],
            ))]);
        }
        // BAML's sorts are stable, as an unstable one may be.
        // BAML has no bound for what Rust orders; a copy for the type has none.
        "PartialOrd::lt"
        | "PartialOrd::le"
        | "PartialOrd::gt"
        | "PartialOrd::ge"
        | "PartialOrd::partial_cmp"
        | "Ord::cmp"
        | "Ord::min"
        | "Ord::max"
        | "Ord::clamp"
        | "core::cmp::min"
        | "core::cmp::max"
        | "[T]::sort"
        | "[T]::sort_unstable"
            if is_parameter(&tys[0]) =>
        {
            l.cx.hole("an order of a type parameter's values")
        }
        "[T]::sort" | "[T]::sort_unstable" if targs.first().is_some_and(|t| is_path(l.cx, t)) => {
            l.cx.need(Support::Std);
            let by = Expr::Path(vec!["root".into(), "rstd".into(), "path_cmp".into()]);
            let sort = take(&mut args, 0).method("sort_by", vec![by]);
            return Mapped::Stmts(vec![Stmt::Expr(sort)]);
        }
        "[T]::sort" | "[T]::sort_unstable" => {
            return Mapped::Stmts(vec![Stmt::Expr(take(&mut args, 0).method("sort", vec![]))]);
        }
        "[T]::sort_by"
        | "[T]::sort_unstable_by"
        | "[T]::sort_by_key"
        | "[T]::sort_unstable_by_key" => {
            let v = take(&mut args, 0);
            let sort = method.replace("_unstable", "");
            return Mapped::Stmts(vec![Stmt::Expr(v.method(&sort, vec![take(&mut args, 1)]))]);
        }
        "Index for Vec::index"
        | "IndexMut for Vec::index_mut"
        | "Index for [T]::index"
        | "IndexMut for [T]::index_mut"
        | "Index for String::index"
        | "Index for str::index"
        | "Index for [T; N]::index"
        | "IndexMut for [T; N]::index_mut" => {
            let v = take(&mut args, 0);
            let i = take(&mut args, 1);
            // `&mut xs[..]` is the list itself.
            if method == "index_mut" && tys.get(1).is_some_and(|t| l.ty(t) == B::Null) {
                return Mapped::Alias(v);
            }
            // A `Range` value slices by its bounds.
            let i = match &i {
                Expr::Op(..) => i,
                _ if tys
                    .get(1)
                    .and_then(|t| l.cx.adt_of(t))
                    .is_some_and(|(a, _)| a == crate::cx::Adt::Range) =>
                {
                    let big = tys.get(1).is_some_and(crate::cx::range_is_big);
                    Expr::Op(
                        Op::Range(big),
                        vec![i.clone().field("start"), i.field("end")],
                    )
                }
                _ => i,
            };
            if matches!(peeled(&tys[0]).kind(), TyKind::Adt(r)
                if matches!(l.cx.adt(r), Adt::Str | Adt::String))
            {
                Expr::Op(Op::StrIndex, vec![v, i])
            } else if !method.ends_with("_mut") {
                Expr::Op(Op::IndexOf, vec![v, i])
            } else if tys
                .get(1)
                .is_some_and(|t| matches!(t.kind(), TyKind::Scalar(_)))
            {
                return Mapped::Alias(Expr::Op(Op::IndexOf, vec![v, i]));
            } else {
                let hole = Expr::Hole("mutable slice of a list".into(), None, l.cx.at.get());
                return Mapped::Alias(Expr::Op(Op::SliceMut, vec![v, i, hole]));
            }
        }
        "alloc::vec::from_elem" | "alloc::vec::from_elem_global" => {
            let (x, n) = (take(&mut args, 0), take(&mut args, 1));
            crate::copies::repeated(l, x, small(n), &tys[0])
        }
        "Vec::resize" => {
            let t = l.ty(&tys[2]);
            let copies = l.cx.shares(&tys[2]);
            if copies && !l.cx.deep_copies(&tys[2]) {
                return Mapped::Expr(l.cx.hole("repeats a value that holds shared state"));
            }
            let v = take(&mut args, 0);
            let (n, x) = (take(&mut args, 1), take(&mut args, 2));
            let copies = Expr::Lit(Lit::Bool(copies));
            let resized = rstd(l, "resized", vec![t], vec![v.clone(), n, x, copies]);
            return Mapped::Stmts(vec![Stmt::Assign(v, resized)]);
        }
        // A test that writes an item BAML copies is a hole of its own.
        "Vec::retain" | "Vec::retain_mut" => {
            let v = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Assign(
                v.clone(),
                v.method("filter", vec![take(&mut args, 1)]),
            )]);
        }

        "Vec::dedup" | "Vec::dedup_by" | "Vec::dedup_by_key" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let v = take(&mut args, 0);
            let call = match method {
                "dedup" if targs.first().is_some_and(|t| is_path(l.cx, t)) => {
                    let same = Expr::Path(vec!["root".into(), "rstd".into(), "path_eq".into()]);
                    rstd(l, "deduped_by", vec![t], vec![v.clone(), same])
                }
                "dedup" => rstd(l, "deduped", vec![t], vec![v.clone()]),
                "dedup_by" => {
                    let same = take(&mut args, 1);
                    rstd(l, "deduped_by", vec![t], vec![v.clone(), same])
                }
                _ => match l.cx.closure_output(&tys[1], l.g) {
                    Some(key) if !targs.iter().skip(1).any(|t| is_path(l.cx, t)) => {
                        let f = take(&mut args, 1);
                        rstd(l, "deduped_by_key", vec![t, key], vec![v.clone(), f])
                    }
                    _ => return Mapped::Expr(l.cx.hole(format!("std call {key}"))),
                },
            };
            return Mapped::Stmts(vec![Stmt::Assign(v, call)]);
        }

        // ---- iteration ----
        "IntoIterator for T::into_iter" | "IntoIterator::into_iter"
            if is_range(l, &tys[0]) && !matches!(args[0], Expr::Op(Op::Range(_), _)) =>
        {
            // A loop that is no `for` advances the range itself.
            let range = take(&mut args, 0);
            let items = range_items(l, range.clone(), &tys[0]);
            Expr::Op(Op::IntoIter, vec![items, range])
        }
        "IntoIterator for &mut Vec::into_iter" | "IntoIterator for &mut [T]::into_iter"
            if crate::iter::gives_copies(l, &tys[0]) =>
        {
            let items = Expr::Op(Op::IterMut, vec![take(&mut args, 0)]);
            Expr::Op(Op::IntoIter, vec![items])
        }
        "IntoIterator for Option::into_iter"
        | "IntoIterator for &Option::into_iter"
        | "Option::iter"
            if let B::Optional(item) = l.ty(&tys[0])
                && !matches!(*item, B::Null) =>
        {
            rstd(l, "option_items", vec![*item], args)
        }
        // What `&T: IntoIterator` iterates is up to the type; callers hand over
        // the items only of a `T: IntoIterator`.
        "IntoIterator::into_iter" if matches!(tys[0].kind(), TyKind::Ref(_, t, _) if t.is_type_var()) =>
        {
            return Mapped::Expr(l.cx.hole("iterates a reference to a type parameter"));
        }
        "IntoIterator for T::into_iter"
        | "IntoIterator for &mut Vec::into_iter"
        | "IntoIterator for &mut [T]::into_iter"
        | "IntoIterator for Vec::into_iter"
        | "IntoIterator for &Vec::into_iter"
        | "IntoIterator for [T; N]::into_iter"
        | "IntoIterator for &[T]::into_iter"
        | "IntoIterator for &[T; N]::into_iter"
        | "IntoIterator::into_iter" => Expr::Op(Op::IntoIter, vec![take(&mut args, 0)]),
        "Iterator for Chars::next"
        | "Iterator for Iter::next"
        | "Iterator for IntoIter::next"
        | "Iterator::next"
        | "Iterator for Range::next"
        | "Iterator for Rev::next" => next(l, take(&mut args, 0), &tys[0], dest),
        "DoubleEndedIterator for Iter::next_back"
            if crate::iter::is_collection_place(l, &args[0]) =>
        {
            take(&mut args, 0).method("at", vec![Expr::int(-1)])
        }
        k if k.starts_with("DoubleEndedIterator")
            && k.ends_with("::next_back")
            && matches!(l.ty(&tys[0]), B::Array(ref t) if !matches!(**t, B::Optional(_) | B::Null)) =>
        {
            let item = crate::cx::element(l.ty(&tys[0]));
            rstd(l, NEXT_BACK, vec![item], args)
        }
        "DoubleEndedIterator::next_back" if let Some(item) = crate::iter::ends_item(l, &tys[0]) => {
            rstd(l, "iter_next_back", vec![item], args)
        }
        k if k.starts_with("ExactSizeIterator")
            && k.ends_with("::len")
            && matches!(l.ty(&tys[0]), B::Array(_)) =>
        {
            big(take(&mut args, 0).method("length", vec![]))
        }
        "Iterator for Iter::size_hint"
        | "Iterator for IntoIter::size_hint"
        | "Iterator for Drain::size_hint"
        | "Iterator for Enumerate::size_hint"
        | "Iterator for Copied::size_hint"
            if matches!(l.ty(&tys[0]), B::Array(_)) =>
        {
            rstd(
                l,
                "list_size_hint",
                vec![],
                vec![take(&mut args, 0).method("length", vec![])],
            )
        }
        _ if crate::iter::leaves_rest(l, key, &args) => {
            l.cx.hole(format!("std call {key} on an iterator used after it"))
        }
        "Iterator::map" => {
            let it = take(&mut args, 0);
            it.method("map", vec![take(&mut args, 1)])
        }
        "Iterator::filter" => {
            let it = take(&mut args, 0);
            it.method("filter", vec![take(&mut args, 1)])
        }
        "Iterator::all" => {
            let it = take(&mut args, 0);
            it.method("every", vec![take(&mut args, 1)])
        }
        "Iterator::any" => {
            let it = take(&mut args, 0);
            it.method("some", vec![take(&mut args, 1)])
        }
        "Iterator::collect"
        | "FromIterator for BTreeSet::from_iter"
        | "FromIterator for HashSet::from_iter"
        | "FromIterator for BTreeMap::from_iter"
        | "FromIterator for HashMap::from_iter"
        | "From for BTreeSet::from"
        | "From for HashSet::from"
        | "From for BTreeMap::from"
        | "From for HashMap::from"
            if key == "Iterator::collect"
                || matches!(l.cx.quiet(|| l.ty(&tys[0])), B::Array(_)) =>
        {
            collected(l, take(&mut args, 0), dest)
        }
        "Iterator::cloned" | "Iterator::copied"
            if let Some(t) = targs.get(1)
                && l.cx.shares(t) =>
        {
            let x = l.fresh(Some("x".into()), t.clone(), Origin::Lambda);
            let own = copied(l, Expr::Local(x), t);
            let copy = Expr::Lambda(vec![x], l.ty(t), vec![Stmt::Tail(own)]);
            take(&mut args, 0).method("map", vec![copy])
        }
        "Iterator::cloned" | "Iterator::copied" | "FromIterator for Vec::from_iter" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        "Iterator::rev" => take(&mut args, 0).method("reverse", vec![]),
        _ if key.starts_with("Iterator for ") && method == "next" => {
            next(l, take(&mut args, 0), &tys[0], dest)
        }
        "Iterator::enumerate" => {
            let t = crate::iter::list_item(l, &args[0], &tys[0]);
            rstd(l, "enumerate", vec![t], vec![take(&mut args, 0)])
        }
        "core::option::Option::Some" | "core::result::Result::Ok" | "core::result::Result::Err"
            if let TyKind::Adt(r) = dest.kind() =>
        {
            let variant = usize::from(method != "Ok");
            l.aggregate_adt(r, Some(VariantId::new(variant)), args)
        }
        "Iterator::zip" => {
            let a = crate::iter::list_item(l, &args[0], &tys[0]);
            let x = take(&mut args, 0);
            let mut y = take(&mut args, 1);
            if matches!(tys[1].kind(), TyKind::Ref(_, _, RefKind::Mut))
                && crate::iter::gives_copies(l, &tys[1])
            {
                y = Expr::Op(Op::IterMut, vec![y]);
            }
            match crate::iter::lazily(l, y.clone(), &tys[1]) {
                Some((y, b)) => rstd(l, "zip_iter", vec![a, b], vec![x, y]),
                None => {
                    let (y, b) = match l.ty(&tys[1]) {
                        B::Map(k, v) => {
                            let item = if is_set(l, peeled(&tys[1])) {
                                *k
                            } else {
                                B::Tuple(vec![*k, *v])
                            };
                            let items = crate::std_collections::items(l, y, &tys[1]);
                            let hole = || l.cx.hole("iterator over a map with such keys");
                            (items.unwrap_or_else(hole), item)
                        }
                        _ => {
                            let b = crate::iter::list_item(l, &y, &tys[1]);
                            (y, b)
                        }
                    };
                    rstd(l, "zip", vec![a, b], vec![x, y])
                }
            }
        }
        "Iterator::skip" => {
            let it = take(&mut args, 0);
            let len = it.clone().method("length", vec![]);
            it.method("slice", vec![clamped(l, take(&mut args, 1)), len])
        }
        "Iterator::take" => {
            let it = take(&mut args, 0);
            it.method("slice", vec![Expr::int(0), clamped(l, take(&mut args, 1))])
        }
        _ if let Some(bound) = key
            .strip_prefix("RangeBounds for ")
            .filter(|k| !k.starts_with("RangeFrom::") && !k.starts_with('(')) =>
        {
            let of = match dest.kind() {
                TyKind::Adt(r) => l.ty(r.generics.types.iter().next().unwrap()),
                _ => B::Unknown,
            };
            let range = take(&mut args, 0);
            let end = method == "end_bound";
            let (variant, value) = match bound.split("::").next().unwrap_or_default() {
                "RangeFull" => (2, None),
                "RangeTo" | "RangeToInclusive" if !end => (2, None),
                "RangeInclusive" | "RangeToInclusive" if end => {
                    let one = if of == B::BigInt {
                        Lit::BigInt(1i128.into())
                    } else {
                        Lit::Int(1)
                    };
                    (0, Some(bin("-", range.field("end"), Expr::Lit(one))))
                }
                _ if end => (1, Some(range.field("end"))),
                _ => (0, Some(range.field("start"))),
            };
            if !matches!(of, B::Int | B::BigInt) {
                return Mapped::Expr(l.cx.hole(format!("std call {key} of {of:?}")));
            }
            let value = value.map(|e| ("value".into(), e));
            Expr::Construct(
                StdEnum::Bound.class(variant, |_| of.clone()),
                value.into_iter().collect(),
            )
        }
        "RangeInclusive::new" => {
            let big = crate::cx::ty_is_big(&tys[0]);
            let a = take(&mut args, 0);
            let last = take(&mut args, 1);
            if matches!(tys[0].kind(), TyKind::Scalar(ScalarTy::Char)) {
                let end = rstd(l, "char_end", vec![], vec![last]);
                return Mapped::Expr(Expr::Construct(
                    crate::cx::range_ty(B::String),
                    vec![("start".into(), a), ("end".into(), end)],
                ));
            }
            let item = l.ty(&tys[0]);
            if !matches!(item, B::Int | B::BigInt) {
                return Mapped::Expr(l.cx.hole(format!("a range of {item:?}")));
            }
            let one = if big {
                Expr::Lit(Lit::BigInt(1i128.into()))
            } else {
                Expr::int(1)
            };
            Expr::Op(Op::Range(big), vec![a, bin("+", last, one)])
        }
        "Range::contains" | "RangeInclusive::contains" => {
            let r = take(&mut args, 0);
            let x = take(&mut args, 1);
            bin(
                "&&",
                bin(">=", x.clone(), r.clone().field("start")),
                bin("<", x, r.field("end")),
            )
        }
        "Range::is_empty" | "RangeInclusive::is_empty" => {
            let r = take(&mut args, 0);
            bin(">=", r.clone().field("start"), r.field("end"))
        }
        "RangeInclusive::start" => take(&mut args, 0).field("start"),
        "RangeInclusive::end" if range_is_char(&tys[0]) => {
            let end = take(&mut args, 0).field("end");
            rstd(l, "char_last", vec![], vec![end])
        }
        "RangeInclusive::end" => {
            let one = if crate::cx::range_is_big(&tys[0]) {
                Expr::Lit(Lit::BigInt(1i128.into()))
            } else {
                Expr::int(1)
            };
            bin("-", take(&mut args, 0).field("end"), one)
        }
        "Extend for Vec::extend" => {
            let v = take(&mut args, 0);
            let mut more = take(&mut args, 1);
            if let Some((lazy, _)) = crate::iter::lazily(l, more.clone(), &tys[1]) {
                more = lazy.method("collect", vec![]);
            } else if let B::Optional(item) = l.ty(&tys[1]) {
                more = rstd(l, "option_items", vec![*item], vec![more]);
            }
            return Mapped::Stmts(vec![Stmt::Expr(rstd(
                l,
                "list_append",
                vec![],
                vec![v, more],
            ))]);
        }
        "[T]::copy_from_slice" | "[T]::clone_from_slice" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let d = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Expr(rstd(
                l,
                "copy_into",
                vec![t],
                vec![d, take(&mut args, 1)],
            ))]);
        }
        "Iterator::max" | "Iterator::min"
            if let B::Optional(t) = l.ty(dest)
                && matches!(*t, B::Int | B::BigInt) =>
        {
            rstd(l, &format!("list_{method}"), vec![*t], args)
        }
        "Iterator::count" | "Iterator for Chars::count" => {
            big(take(&mut args, 0).method("length", vec![]))
        }

        // ---- Option and Result ----
        "Option::is_some" => bin("!=", take(&mut args, 0), Expr::null()),
        "Option::is_none" => bin("==", take(&mut args, 0), Expr::null()),
        "Option::unwrap" | "Option::expect" => {
            let missing = panic("called `Option::unwrap()` on a `None` value");
            let found = bin("??", take(&mut args, 0), missing);
            if in_some(&l.ty(&tys[0])) {
                found.field("value")
            } else {
                found
            }
        }
        "Option::unwrap_or" if in_some(&l.ty(&tys[0])) => {
            let t = l.ty(dest);
            rstd(l, "some_or", vec![t], args)
        }
        "Option::unwrap_or" | "Option::or" => {
            let x = take(&mut args, 0);
            bin("??", x, take(&mut args, 1))
        }
        "Result::unwrap" | "Result::expect" | "Result::unwrap_err" | "Result::expect_err" => {
            let (ok, error) = result_tys(l, &tys[0]);
            let err = method.ends_with("_err");
            Expr::Unwrap {
                value: Box::new(take(&mut args, 0)),
                ok,
                error,
                err,
            }
        }
        "Result::is_ok" | "Result::is_err" => {
            let (ok, _) = result_tys(l, &tys[0]);
            let is_ok = method == "is_ok";
            let arm = |pat, v: bool| Arm {
                pat,
                guard: None,
                body: vec![Stmt::Tail(Expr::Lit(Lit::Bool(v)))],
            };
            Expr::Match(
                Box::new(take(&mut args, 0)),
                vec![
                    arm(Pattern::Type(B::Apply("Ok".into(), vec![ok])), is_ok),
                    arm(Pattern::Wild, !is_ok),
                ],
            )
        }

        // ---- `?` ----
        "Try for Result::branch" => Expr::Op(Op::Try, vec![take(&mut args, 0)]),
        "FromResidual for Result::from_residual" => {
            Expr::Op(Op::FromResidual, vec![take(&mut args, 0)])
        }
        "Try for ControlFlow::branch" => {
            let held = flow_tys(l, &tys[0]);
            rstd(l, "flow_branch", held, vec![take(&mut args, 0)])
        }
        "ControlFlow::is_break" | "ControlFlow::is_continue" => {
            let name = format!("flow_{method}");
            let held = flow_tys(l, &tys[0]);
            rstd(l, &name, held, vec![take(&mut args, 0)])
        }
        "Try for Option::branch"
        | "FromResidual for Option::from_residual"
        | "FromResidual for ControlFlow::from_residual" => {
            return Mapped::Alias(take(&mut args, 0));
        }

        // ---- formatting ----
        "Argument::new_display" | "Argument::new_debug" => {
            let debug = method == "new_debug";
            let mut r = vec![take(&mut args, 0)];
            let t = targs.first();
            if let Some(f) = t.and_then(|t| fmt_accessor(l, t, debug)) {
                r.push(Expr::Path(vec![f]));
            } else if !debug
                && let Some(f) = t
                    .and_then(|t| shown_by(l.cx, t))
                    .and_then(|t| crate::traits::object_text(l.cx, &t, l.g))
            {
                r.push(Expr::Path(vec![f]));
            } else if !debug && t.is_some_and(|t| is_support(l, peeled(t), crate::any_error::CLASS))
            {
                l.cx.need(Support::Std);
                r.push(Expr::Path(vec![
                    "root".into(),
                    "rstd".into(),
                    "any_text".into(),
                ]));
            } else if !debug && t.is_some_and(|t| crate::debug::is_io_kind(l.cx, peeled(t))) {
                let x = r.remove(0);
                r.push(rstd(l, "io_kind_text", vec![], vec![x]));
            } else if !debug && t.is_some_and(|t| is_escape(l, peeled(t))) {
                let x = r.remove(0);
                r.push(rstd(l, "str_from_utf8_unchecked", vec![], vec![x]));
            } else if debug && let Some(t) = t {
                let x = r.remove(0);
                r.push(crate::debug::text(l, x, peeled(t)));
            }
            let shown = match t.map(peeled) {
                Some(t) if debug => match t.kind() {
                    TyKind::Scalar(ScalarTy::Integer(_)) => Shown::Integer,
                    _ => Shown::Other,
                },
                Some(t) => match t.kind() {
                    TyKind::Scalar(ScalarTy::Integer(_)) => Shown::Integer,
                    TyKind::Scalar(ScalarTy::Float(f)) => Shown::Float {
                        single: !matches!(f, FloatTy::F64),
                    },
                    _ if is_escape(l, t) => Shown::Text,
                    _ if l.ty(t) == B::String || l.ty(t) == B::Bool => Shown::Text,
                    _ => Shown::Other,
                },
                None => Shown::Other,
            };
            Expr::Op(Op::FmtArg(shown), r)
        }
        "Argument::new_lower_hex" | "Argument::new_upper_hex"
            if targs.first().is_some_and(|t| {
                matches!(
                    peeled(t).kind(),
                    TyKind::Scalar(ScalarTy::Integer(IntegerTy::Unsigned(_)))
                )
            }) =>
        {
            let upper = method == "new_upper_hex";
            Expr::Op(Op::FmtArg(Shown::Hex { upper }), args)
        }
        "Arguments::new" => {
            let t = take(&mut args, 0);
            Expr::Op(Op::Format, vec![t, take(&mut args, 1)])
        }
        "Arguments::from_str" | "Arguments::from_str_nonconst" | "alloc::fmt::format" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        // `None` is always a right answer.
        "Arguments::as_str" => Expr::null(),
        "std::io::stdio::stdout" | "std::io::stdio::stderr" => {
            l.cx.need(Support::Std);
            Expr::Construct(
                B::Named("root.rstd.StdStream".into()),
                vec![("stderr".into(), Expr::Lit(Lit::Bool(method == "stderr")))],
            )
        }
        // One write never splits another's text, but holding a lock across
        // writes keeps no other task out.
        "Stdout::lock" | "Stderr::lock" => return Mapped::Alias(take(&mut args, 0)),
        "std::io::stdio::stdin" => {
            l.cx.need(Support::Std);
            Expr::Construct(B::Named("root.rstd.Stdin".into()), vec![])
        }
        "Stdin::lock" => return Mapped::Alias(take(&mut args, 0)),
        "IsTerminal for Stdin::is_terminal"
        | "IsTerminal for StdinLock::is_terminal"
        | "IsTerminal for Stdout::is_terminal"
        | "IsTerminal for StdoutLock::is_terminal"
        | "IsTerminal for Stderr::is_terminal"
        | "IsTerminal for StderrLock::is_terminal" => {
            let stream = key.trim_start_matches("IsTerminal for ").to_lowercase();
            let stream = ["stdin", "stdout", "stderr"]
                .into_iter()
                .find(|s| stream.starts_with(s))
                .unwrap_or_default();
            rstd(l, "std_is_terminal", vec![], vec![Expr::str(stream)])
        }
        "std::env::current_dir" | "std::env::current_exe" => {
            l.cx.need(Support::Result);
            rstd(l, &format!("env_{method}"), vec![], vec![])
        }
        "Instant::now" | "SystemTime::now" => Expr::call("baml.time.Instant.now", vec![]),
        "std::env::args_os" | "std::env::args" => {
            l.cx.need(Support::Os);
            rstd(l, "os_args", vec![], vec![])
        }
        "Path::canonicalize" | "std::fs::canonicalize" | "std::path::absolute" => {
            l.cx.need(Support::Os);
            let resolve = Expr::Lit(Lit::Bool(method == "canonicalize"));
            args.push(resolve);
            rstd(l, "absolute_path", vec![], args)
        }
        "core::io::util::empty" | "std::io::util::empty" => rstd(l, "empty", vec![], vec![]),
        "core::slice::raw::from_ref" => Expr::Array(vec![take(&mut args, 0)]),
        "core::iter::sources::repeat::repeat" if l.cx.iterator(dest, l.g).is_some() => {
            let item = l.ty(&tys[0]);
            rstd(l, "iter_repeat", vec![item], args)
        }
        "core::iter::sources::from_fn::from_fn"
        | "core::iter::sources::repeat_with::repeat_with" => {
            match crate::iter::generated(l, dest, take(&mut args, 0)) {
                Some(it) => it,
                None => return Mapped::Expr(l.cx.hole(format!("std call {key}"))),
            }
        }
        // See `byte_compares`: the arguments are the slices.
        "core::intrinsics::compare_bytes"
            if l.cx.ty(&tys[0], l.g) == B::Array(Box::new(B::Int)) =>
        {
            rstd(l, "compare_bytes", vec![], args)
        }
        "core::mem::swap" => {
            let (a, b) = (take(&mut args, 0), take(&mut args, 1));
            let held = l.fresh(None, peeled(&tys[0]).clone(), crate::ir::Origin::Temp);
            let value = l.detached(&a);
            return Mapped::Stmts(vec![
                Stmt::Set(held, value),
                Stmt::Assign(a, b.clone()),
                Stmt::Assign(b, Expr::Local(held)),
            ]);
        }
        "core::ascii::escape_default" | "u8::escape_ascii" => rstd(l, "ascii_escape", vec![], args),
        "char::encode_utf8" => rstd(l, "char_encode_utf8", vec![], args),
        "Instant::duration_since" => rstd(l, "duration_since", vec![], args),
        "Instant::elapsed" => take(&mut args, 0).method("elapsed", vec![]),
        "std::process::exit" => Expr::call("baml.sys.exit", vec![take(&mut args, 0)]),
        "std::io::stdio::_print" => Expr::call("baml.io.print", vec![take(&mut args, 0)]),
        "std::io::stdio::_eprint" => Expr::call("baml.io.eprint", vec![take(&mut args, 0)]),
        "Error::new" if is_support(l, dest, "IoError") && tys.len() == 2 => {
            let kind = take(&mut args, 0);
            let text = crate::any_error::message(l, take(&mut args, 1), &tys[1]);
            rstd(l, "io_error", vec![], vec![kind, text])
        }
        "Error::other" if is_support(l, dest, "IoError") => {
            let text = crate::any_error::message(l, take(&mut args, 0), &tys[0]);
            rstd(l, "io_error", vec![], vec![Expr::str("Other"), text])
        }
        "From for Error::from"
            if is_support(l, dest, "IoError") && crate::debug::is_io_kind(l.cx, &tys[0]) =>
        {
            rstd(l, "io_error_of", vec![], args)
        }
        "Error::from_raw_os_error" if is_support(l, dest, "IoError") => {
            l.cx.need(Support::Os);
            rstd(l, "os_error", vec![], args)
        }
        "Error::raw_os_error" if is_support(l, &tys[0], "IoError") => {
            take(&mut args, 0).field("code")
        }
        // BAML keeps the text of an `io::Error`, not the error it was made of.
        "Error for Error::source" if is_support(l, &tys[0], "IoError") => Expr::null(),
        "Error::kind" if is_support(l, &tys[0], "IoError") => take(&mut args, 0).field("kind"),
        "Write::write_fmt"
        | "Write for String::write_fmt"
        | "Write::write_str"
        | "Write for String::write_str"
            if l.ty(peeled(&tys[0])) == B::String =>
        {
            l.cx.need(Support::Result);
            let out = take(&mut args, 0);
            let ok = Expr::Construct(
                B::Apply("Ok".into(), vec![B::Null]),
                vec![("value".into(), Expr::null())],
            );
            return Mapped::StmtsThen(
                vec![Stmt::Assign(out.clone(), bin("+", out, take(&mut args, 1)))],
                ok,
            );
        }

        // ---- closures, smart pointers, cells ----
        _ if is_value_call(key) => {
            let mut f = take(&mut args, 0);
            if l.cx.owns(peeled(&tys[0])) {
                f = f.field("value");
            }
            let xs = match args.pop() {
                Some(Expr::Tuple(xs)) => xs,
                Some(Expr::Lit(Lit::Null)) | None => vec![],
                Some(x) => vec![Expr::Op(Op::Untuple, vec![x])],
            };
            let tys: Vec<Ty> = match tys.get(1).map(Ty::kind) {
                Some(TyKind::Adt(r)) => r.generics.types.iter().cloned().collect(),
                _ => vec![],
            };
            return l.value_call(f, xs, &tys, dest);
        }
        "Box::new"
        | "Arc::new"
        | "Rc::new"
        | "Clone for Arc::clone"
        | "Clone for Rc::clone"
        | "Clone for Weak::clone"
        | "Arc::downgrade"
        | "Rc::downgrade" => {
            return Mapped::Alias(take(&mut args, 0));
        }
        "RefCell::get_mut" | "RefCell::into_inner" | "Cell::into_inner" => {
            return Mapped::Alias(take(&mut args, 0).field("value"));
        }
        "Cell::new" | "RefCell::new" => {
            l.cx.need(Support::Cell);
            let t = l.ty(&tys[0]);
            Expr::Construct(
                B::Apply("Cell".into(), vec![t]),
                vec![("value".into(), take(&mut args, 0))],
            )
        }
        "Cell::get" => take(&mut args, 0).field("value"),
        "RefCell::borrow" | "RefCell::borrow_mut" | "Cell::get_mut" | "Atomic::get_mut" => {
            return Mapped::Alias(take(&mut args, 0).field("value"));
        }
        "Atomic::new" | "Mutex::new" => {
            l.cx.need(Support::Cell);
            let t = l.ty(&tys[0]);
            Expr::Construct(
                B::Apply("Cell".into(), vec![t]),
                vec![("value".into(), take(&mut args, 0))],
            )
        }
        "core::sync::atomic::fence" | "core::sync::atomic::compiler_fence" => {
            return Mapped::Stmts(vec![]);
        }
        "std::thread::functions::available_parallelism" => {
            l.cx.need(Support::Result);
            rstd(l, "available_parallelism", vec![], vec![])
        }
        "NonZero::get" => return Mapped::Alias(take(&mut args, 0)),
        "TryFrom for u8::try_from" if matches!(tys[0].kind(), TyKind::Scalar(ScalarTy::Char)) => {
            l.cx.need(Support::Result);
            rstd(l, "char_to_byte", vec![], args)
        }
        // An `ExitCode` is its `u8` code, both BAML `int`.
        "From for ExitCode::from" => return Mapped::Alias(take(&mut args, 0)),

        // A type that converts into another never fails to.
        "TryFrom for T::try_from"
            if matches!(tys[0].kind(), TyKind::Scalar(_))
                && let TyKind::Adt(r) = dest.kind()
                && let Some(TyKind::Scalar(to)) = r.generics.types.iter().next().map(Ty::kind) =>
        {
            let value = l.cast(take(&mut args, 0), &tys[0], *to);
            crate::threads::ok(l, value, dest)
        }

        _ if key.starts_with("From for")
            && method == "from"
            && matches!(tys[0].kind(), TyKind::Scalar(_))
            && let TyKind::Scalar(to) = dest.kind() =>
        {
            l.cast(take(&mut args, 0), &tys[0], *to)
        }

        // ---- Default, ordering ----
        _ if key == "Default::default"
            || (key.starts_with("Default for") && method == "default") =>
        {
            match crate::defaults::of(l, dest) {
                Some(e) => e,
                None => return Mapped::Expr(l.cx.hole(format!("std call {key}"))),
            }
        }
        "[T]::to_ascii_uppercase"
        | "[T]::to_ascii_lowercase"
        | "str::to_ascii_uppercase"
        | "str::to_ascii_lowercase" => {
            let f = if key.starts_with("str") {
                "str_ascii_case"
            } else {
                "ascii_case"
            };
            args.push(Expr::Lit(Lit::Bool(method == "to_ascii_uppercase")));
            rstd(l, f, vec![], args)
        }
        _ if matches!(method, "min" | "max")
            && (matches!(key, "core::cmp::min" | "core::cmp::max") || key.starts_with("Ord"))
            && !is_path(l.cx, &tys[0]) =>
        {
            let a = take(&mut args, 0);
            a.method(method, vec![take(&mut args, 1)])
        }
        "PartialOrd::lt" | "PartialOrd::le" | "PartialOrd::gt" | "PartialOrd::ge"
            if ordered_option(l, &tys[0]) =>
        {
            let order = rstd(l, "option_cmp", vec![], args);
            rstd(l, &format!("is_{method}"), vec![], vec![order])
        }
        "PartialOrd::lt" | "PartialOrd::le" | "PartialOrd::gt" | "PartialOrd::ge"
            if ordered_list(l, &tys[0]) =>
        {
            let t = crate::cx::element(l.ty(&tys[0]));
            let order = rstd(l, "list_cmp", vec![t], args);
            rstd(l, &format!("is_{method}"), vec![], vec![order])
        }
        "Ord::cmp" | "PartialOrd::partial_cmp" if ordered_option(l, &tys[0]) => {
            rstd(l, "option_cmp", vec![], args)
        }
        _ if matches!(method, "cmp" | "partial_cmp")
            && (key.starts_with("Ord for ") || key.starts_with("PartialOrd for "))
            && ordered_option(l, &tys[0]) =>
        {
            rstd(l, "option_cmp", vec![], args)
        }
        "PartialOrd::lt" | "PartialOrd::le" | "PartialOrd::gt" | "PartialOrd::ge" => {
            let op = match method {
                "lt" => "<",
                "le" => "<=",
                "gt" => ">",
                _ => ">=",
            };
            let a = take(&mut args, 0);
            bin(op, a, take(&mut args, 1))
        }
        _ if method == "cmp" && key.starts_with("Ord for ") && is_path(l.cx, &tys[0]) => {
            rstd(l, "path_cmp", vec![], args)
        }
        "Path::metadata"
        | "std::fs::metadata"
        | "Path::symlink_metadata"
        | "std::fs::symlink_metadata" => {
            l.cx.need(Support::Os);
            args.push(Expr::Lit(Lit::Bool(method == "metadata")));
            rstd(l, "metadata", vec![], args)
        }
        "DirEntry::metadata" => {
            l.cx.need(Support::Os);
            let path = take(&mut args, 0).field("path");
            rstd(
                l,
                "metadata",
                vec![],
                vec![path, Expr::Lit(Lit::Bool(false))],
            )
        }
        "File::open" | "File::create" => {
            l.cx.need(Support::Os);
            rstd(l, &format!("file_{method}"), vec![], args)
        }
        "std::fs::write" => {
            let bytes = match l.ty(peeled(&tys[1])) {
                B::String => utf8_bytes(take(&mut args, 1)),
                B::Array(of) if *of == B::Int => take(&mut args, 1),
                _ => return Mapped::Expr(l.cx.hole(format!("std call {key} of no bytes"))),
            };
            l.cx.need(Support::Os);
            rstd(l, "fs_write", vec![], vec![take(&mut args, 0), bytes])
        }
        "std::fs::read"
        | "std::fs::read_to_string"
        | "std::fs::remove_file"
        | "std::fs::remove_dir"
        | "std::fs::remove_dir_all" => {
            l.cx.need(Support::Os);
            rstd(l, &format!("fs_{method}"), vec![], args)
        }
        "std::fs::rename" | "std::fs::hard_link" | "std::os::unix::fs::symlink" => {
            l.cx.need(Support::Os);
            args.push(Expr::str(method));
            rstd(l, "fs_link", vec![], args)
        }
        "std::fs::set_permissions" => {
            l.cx.need(Support::Os);
            rstd(l, "fs_set_permissions", vec![], args)
        }
        "PermissionsExt for Permissions::from_mode" => big(take(&mut args, 0)),
        "std::env::temp_dir" => {
            l.cx.need(Support::Os);
            rstd(l, "os_temp_dir", vec![], vec![])
        }
        "std::fs::create_dir" | "std::fs::create_dir_all" => {
            l.cx.need(Support::Os);
            args.push(Expr::Lit(Lit::Bool(method == "create_dir_all")));
            rstd(l, "fs_create_dir", vec![], args)
        }
        "OpenOptions::new" | "File::options" => {
            l.cx.need(Support::Os);
            rstd(l, "open_options", vec![], vec![])
        }
        "OpenOptions::read"
        | "OpenOptions::write"
        | "OpenOptions::append"
        | "OpenOptions::truncate"
        | "OpenOptions::create"
        | "OpenOptions::create_new" => {
            let (options, value) = (take(&mut args, 0), take(&mut args, 1));
            rstd(
                l,
                "open_option",
                vec![],
                vec![options, Expr::str(method), value],
            )
        }
        "OpenOptions::open" => rstd(l, "open_with", vec![], args),
        "File::metadata" => {
            l.cx.need(Support::Os);
            rstd(l, "file_metadata", vec![], args)
        }
        "std::fs::read_dir" | "Path::read_dir" => {
            l.cx.need(Support::Os);
            rstd(l, "read_dir", vec![], args)
        }
        "DirEntry::path" => take(&mut args, 0).field("path"),
        "DirEntry::file_name" => take(&mut args, 0).field("name"),
        "DirEntryExt for DirEntry::ino" => take(&mut args, 0).field("ino"),
        "DirEntry::file_type" => {
            let (t, e) = result_tys(l, dest);
            rstd(l, "ok", vec![t, e], vec![take(&mut args, 0).field("kind")])
        }
        "Metadata::file_type" => take(&mut args, 0).field("kind"),
        "Metadata::permissions" => take(&mut args, 0).field("mode"),
        "PermissionsExt for Permissions::mode" => small(take(&mut args, 0)),
        "Permissions::readonly" => {
            let writable = Expr::Lit(Lit::BigInt(0o222i128.into()));
            let none = Expr::Lit(Lit::BigInt(0i128.into()));
            bin("==", bin("&", take(&mut args, 0), writable), none)
        }
        "Metadata::len" | "MetadataExt for Metadata::size" => take(&mut args, 0).field("len"),
        "MetadataExt for Metadata::dev" | "MetadataExt for Metadata::ino" => {
            take(&mut args, 0).field(method)
        }
        "Metadata::is_file"
        | "Metadata::is_dir"
        | "Metadata::is_symlink"
        | "FileType::is_file"
        | "FileType::is_dir"
        | "FileType::is_symlink"
        | "FileTypeExt for FileType::is_fifo"
        | "FileTypeExt for FileType::is_socket"
        | "FileTypeExt for FileType::is_char_device"
        | "FileTypeExt for FileType::is_block_device" => {
            let x = take(&mut args, 0);
            let kind = if key.starts_with("Metadata") {
                x.field("kind")
            } else {
                x
            };
            bin("==", kind, Expr::str(method.trim_start_matches("is_")))
        }
        "BufReader::new" => {
            let inner = read_from(l, take(&mut args, 0), &tys[0]);
            rstd(l, "buf_reader", vec![], vec![inner])
        }
        "BufWriter::new" => {
            let inner = read_from(l, take(&mut args, 0), &tys[0]);
            let capacity = Expr::int(BUFFER_SIZE);
            rstd(l, "buf_writer", vec![], vec![inner, capacity])
        }
        "BufWriter::with_capacity" => {
            let capacity = small(take(&mut args, 0));
            let inner = read_from(l, take(&mut args, 1), &tys[1]);
            rstd(l, "buf_writer", vec![], vec![inner, capacity])
        }
        "BufWriter::get_ref" | "BufWriter::get_mut" => take(&mut args, 0).field("inner"),
        "Read::take" => {
            let inner = read_from(l, take(&mut args, 0), &tys[0]);
            rstd(l, "read_take", vec![], vec![inner, take(&mut args, 1)])
        }
        "BufRead::lines" | "BufRead for BufReader::lines" => {
            let reader = held(l, take(&mut args, 0), &tys[0]);
            rstd(l, "buf_lines", vec![], vec![reader])
        }
        "std::io::read_to_string" | "alloc::io::read::read_to_string" => {
            let reader = held(l, take(&mut args, 0), &tys[0]);
            rstd(l, "read_to_string", vec![], vec![reader])
        }
        "Metadata::modified" | "Metadata::accessed" | "Metadata::created" => {
            let time = take(&mut args, 0).field(method);
            rstd(l, "file_time", vec![], vec![time])
        }
        _ if matches!(method, "cmp" | "partial_cmp")
            && (key.starts_with("Ord for ") || key.starts_with("PartialOrd for "))
            && let Some(held) = held_list(l, &tys[0]) =>
        {
            let list = |e: Expr| if held.in_cell { e.field("value") } else { e };
            let (a, b) = (list(take(&mut args, 0)), list(take(&mut args, 1)));
            rstd(l, "list_cmp", vec![held.item], vec![a, b])
        }
        _ if key.starts_with("Ord for ") && method == "cmp"
            || key.starts_with("PartialOrd for ")
                && method == "partial_cmp"
                && matches!(
                    peeled(&tys[0]).kind(),
                    TyKind::Scalar(ScalarTy::Integer(_) | ScalarTy::Bool | ScalarTy::Char)
                ) =>
        {
            let a = take(&mut args, 0);
            a.method("cmp", vec![take(&mut args, 1)])
        }
        "Ord::cmp" | "PartialOrd::partial_cmp" => {
            let a = take(&mut args, 0);
            a.method("cmp", vec![take(&mut args, 1)])
        }

        "Duration::from_secs"
        | "Duration::from_millis"
        | "Duration::from_micros"
        | "Duration::from_nanos" => {
            let unit = duration_unit(method.trim_start_matches("from_"));
            let path = format!("baml.time.Duration.from_{unit}");
            Expr::call(&path, vec![take(&mut args, 0)])
        }
        "Duration::as_secs_f64" => rstd(l, "duration_secs", vec![], args),
        "Duration::subsec_nanos" | "Duration::subsec_micros" | "Duration::subsec_millis" => {
            let unit = match method {
                "subsec_nanos" => 1,
                "subsec_micros" => 1_000,
                _ => 1_000_000,
            };
            args.push(Expr::Lit(Lit::BigInt(i128::from(unit).into())));
            rstd(l, "duration_subsec", vec![], args)
        }
        "Duration::as_secs"
        | "Duration::as_millis"
        | "Duration::as_micros"
        | "Duration::as_nanos" => {
            let unit = duration_unit(method.trim_start_matches("as_"));
            take(&mut args, 0).method(&format!("to_{unit}"), vec![])
        }
        "Ordering::reverse" => rstd(l, "ordering_reverse", vec![], args),

        "core::mem::size_of" | "core::mem::align_of" => match targs
            .first()
            .and_then(|t| l.cx.size_of(t, method == "size_of"))
        {
            Some(n) => Expr::Lit(Lit::BigInt(n.into())),
            None => return Mapped::Expr(l.cx.hole(format!("std call {key}"))),
        },

        // ---- bytes ----
        "str::as_bytes" | "String::as_bytes" | "String::into_bytes" => {
            utf8_bytes(take(&mut args, 0))
        }
        "AsRef::as_ref" | "AsMut::as_mut"
            if matches!(peeled(&tys[0]).kind(), TyKind::TypeVar(_)) =>
        {
            let x = take(&mut args, 0);
            crate::as_ref::call(l, x, dest, method == "as_mut")
                .unwrap_or_else(|| l.cx.hole(format!("`{method}` of a type parameter")))
        }
        _ if key.ends_with("::as_mut")
            && matches!(l.ty(&tys[0]), B::Array(_))
            && l.ty(&tys[0]) == l.ty(dest) =>
        {
            return Mapped::Alias(take(&mut args, 0));
        }
        "core::str::converts::from_utf8_unchecked" | "String::from_utf8_unchecked" => {
            rstd(l, "str_from_utf8_unchecked", vec![], args)
        }
        "Utf8Error::valid_up_to" | "Utf8Error::error_len" => {
            let field = key.trim_start_matches("Utf8Error::");
            take(&mut args, 0).field(field)
        }
        "[T]::utf8_chunks" => rstd(l, "utf8_chunks", vec![], args),
        "Utf8Chunk::valid" | "Utf8Chunk::invalid" => {
            let field = key.trim_start_matches("Utf8Chunk::");
            take(&mut args, 0).field(field)
        }
        "String::from_utf8" => rstd(l, "string_from_utf8", vec![], vec![take(&mut args, 0)]),
        "FromUtf8Error::as_bytes" | "FromUtf8Error::into_bytes" => {
            take(&mut args, 0).field("bytes")
        }
        "FromUtf8Error::utf8_error" => take(&mut args, 0).field("error"),
        "core::str::converts::from_utf8" => {
            rstd(l, "str_from_utf8", vec![], vec![take(&mut args, 0)])
        }
        "String::from_utf8_lossy" => {
            rstd(l, "str_from_utf8_lossy", vec![], vec![take(&mut args, 0)])
        }

        // ---- panic ----
        "Location::file" => take(&mut args, 0).field("0"),
        "Location::line" => take(&mut args, 0).field("1"),
        "Location::column" => take(&mut args, 0).field("2"),

        // ---- fmt ----
        "Formatter::alternate" => take(&mut args, 0).field("alternate"),
        _ if (key.starts_with("Display for ") || key.starts_with("Debug for "))
            && method == "fmt"
            && let Some(t) = shown_by(l.cx, &tys[0]) =>
        {
            let (_, e) = result_tys(l, dest);
            let x = take(&mut args, 0);
            let text = if key.starts_with("Debug") {
                crate::debug::text(l, x, &t)
            } else {
                crate::any_error::message(l, x, &t)
            };
            rstd(
                l,
                "formatter_write",
                vec![e],
                vec![take(&mut args, 1), text],
            )
        }
        // A value of a type parameter formats as `{}` in a template has it.
        "Display::fmt" | "Display for &T::fmt" | "Display for &mut T::fmt"
            if shows_parameter(l.cx, &tys[0]) =>
        {
            let (_, e) = result_tys(l, dest);
            let x = take(&mut args, 0);
            let text = Expr::Template(vec![(String::new(), Some(x)), (String::new(), None)]);
            rstd(
                l,
                "formatter_write",
                vec![e],
                vec![take(&mut args, 1), text],
            )
        }
        // A BAML formatter has no width or precision for `pad` to apply.
        "Formatter::write_str"
        | "Formatter::write_fmt"
        | "Formatter::pad"
        | "Write for Formatter::write_char" => {
            let (_, e) = result_tys(l, dest);
            let f = take(&mut args, 0);
            rstd(l, "formatter_write", vec![e], vec![f, take(&mut args, 1)])
        }

        // ---- more str ----
        "str::starts_with" | "str::ends_with" => {
            let s = take(&mut args, 0);
            s.method(method, vec![take(&mut args, 1)])
        }
        "str::contains" => {
            let s = take(&mut args, 0);
            s.method("includes", vec![take(&mut args, 1)])
        }
        "str::repeat" => {
            let s = take(&mut args, 0);
            s.method("repeat", vec![small(take(&mut args, 1))])
        }
        "str::split" | "str::split_once" | "str::rsplit_once" | "str::strip_prefix"
        | "str::strip_suffix" | "str::find" | "str::rfind"
            if l.ty(&tys[1]) == B::String =>
        {
            rstd(l, &format!("str_{method}"), vec![], args)
        }
        "str::to_lowercase" => take(&mut args, 0).method("to_lower_case", vec![]),
        "str::to_uppercase" => take(&mut args, 0).method("to_upper_case", vec![]),
        "str::trim" | "str::trim_start" | "str::trim_end" => {
            take(&mut args, 0).method(method, vec![])
        }
        "str::replacen" if l.ty(&tys[1]) == B::String => rstd(l, "str_replacen", vec![], args),
        // `T` is `Copy`, so the copies share nothing.
        "[T]::repeat" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let xs = take(&mut args, 0);
            rstd(
                l,
                "list_repeat",
                vec![t],
                vec![xs, small(take(&mut args, 1))],
            )
        }
        "str::replace" => {
            let s = take(&mut args, 0);
            let a = take(&mut args, 1);
            s.method("replace_all", vec![a, take(&mut args, 2)])
        }
        "String::truncate" => {
            let s = take(&mut args, 0);
            let cut = vec![s.clone(), take(&mut args, 1)];
            return Mapped::Stmts(vec![Stmt::Assign(s, rstd(l, "str_truncated", vec![], cut))]);
        }
        // The index is checked here, where Rust trusts the caller.
        "[T]::get_unchecked" if matches!(tys[1].kind(), TyKind::Scalar(_)) => {
            let v = take(&mut args, 0);
            Expr::Op(Op::IndexOf, vec![v, take(&mut args, 1)])
        }
        "[T]::swap" => return Mapped::Stmts(vec![Stmt::Expr(rstd(l, "list_swap", vec![], args))]),
        "Vec::splice" if is_range(l, &tys[1]) => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let (xs, range) = (take(&mut args, 0), take(&mut args, 1));
            let bounds = match range {
                Expr::Op(Op::Range(_), bounds) => bounds,
                range => vec![range.clone().field("start"), range.field("end")],
            };
            let new = take(&mut args, 2);
            let new = match crate::iter::lazily(l, new.clone(), &tys[2]) {
                Some((it, _)) => it.method("collect", vec![]),
                None if matches!(l.ty(&tys[2]), B::Array(_)) => new,
                None => return Mapped::Expr(l.cx.hole("std call Vec::splice of no list")),
            };
            let mut all = vec![xs];
            all.extend(bounds.into_iter().map(small));
            all.push(new);
            rstd(l, "list_splice", vec![t], all)
        }
        "core::iter::sources::empty::empty" => {
            let t = l.ty(dest);
            rstd(l, "typed", vec![t], vec![Expr::Array(vec![])])
        }
        "core::iter::sources::once::once" => Expr::Array(vec![take(&mut args, 0)]),
        "[T]::binary_search" if !is_parameter(peeled(&tys[1])) && !is_path(l.cx, &tys[1]) => {
            let t = crate::cx::element(l.ty(&tys[0]));
            let x = l.fresh(Some("x".into()), peeled(&tys[1]).clone(), Origin::Lambda);
            let order = Expr::Local(x).method("cmp", vec![take(&mut args, 1)]);
            let ordering = B::Named("baml.ops.Ordering".into());
            let cmp = Expr::Lambda(vec![x], ordering, vec![Stmt::Tail(order)]);
            rstd(
                l,
                "list_binary_search_by",
                vec![t],
                vec![take(&mut args, 0), cmp],
            )
        }
        "Vec::split_off" => {
            let t = crate::cx::element(l.ty(&tys[0]));
            rstd(l, "list_split_off", vec![t], args)
        }
        // What a list has room for beyond its length can't be seen.
        "Vec::capacity" => big(take(&mut args, 0).method("length", vec![])),
        "Vec::into_boxed_slice" => return Mapped::Alias(take(&mut args, 0)),
        "TryFrom for [T; N]::try_from" | "TryFrom for &[T; N]::try_from" => {
            let Some(n) = array_length(dest) else {
                return Mapped::Expr(l.cx.hole(format!("std call {key} of an unknown length")));
            };
            l.cx.need(Support::Result);
            let t = crate::cx::element(l.ty(&tys[0]));
            args.push(Expr::int(n));
            rstd(l, "array_from", vec![t], args)
        }
        "[T]::copy_within" => {
            let xs = take(&mut args, 0);
            let part = Expr::Op(Op::IndexOf, vec![xs.clone(), take(&mut args, 1)]);
            let to = small(take(&mut args, 2));
            let copy = rstd(l, "fill_part", vec![], vec![xs, to, part]);
            return Mapped::Stmts(vec![Stmt::Expr(copy)]);
        }
        "String::clear" => {
            let s = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Assign(s, Expr::str(""))]);
        }
        "char::is_whitespace"
        | "char::is_alphanumeric"
        | "char::is_alphabetic"
        | "char::is_numeric"
        | "char::is_ascii"
        | "char::is_ascii_alphabetic"
        | "char::is_ascii_alphanumeric"
        | "char::is_ascii_uppercase"
        | "char::is_ascii_lowercase"
        | "char::is_ascii_digit" => {
            let m = if method == "is_ascii_digit" {
                "is_ascii_numeric"
            } else {
                method
            };
            take(&mut args, 0).method(m, vec![])
        }
        "Cell::set" => {
            let c = take(&mut args, 0);
            return Mapped::Stmts(vec![Stmt::Assign(c.field("value"), take(&mut args, 1))]);
        }

        // ---- comparison and arithmetic through references ----
        _ if key.starts_with("PartialEq")
            && matches!(method, "eq" | "ne")
            && tys.iter().any(|t| is_path(l.cx, t)) =>
        {
            let same = rstd(l, "path_eq", vec![], args);
            if method == "eq" {
                same
            } else {
                Expr::Not(Box::new(same))
            }
        }
        _ if key.starts_with("PartialEq")
            && matches!(method, "eq" | "ne")
            && tys.iter().any(|t| holds_path(l.cx, t)) =>
        {
            l.cx.hole("`==` on a container of paths")
        }
        _ if key.starts_with("PartialEq") && matches!(method, "eq" | "ne") => {
            let x = comparable(l, take(&mut args, 0), peeled(&tys[0]));
            let y = comparable(l, take(&mut args, 1), peeled(tys.get(1).unwrap_or(&tys[0])));
            bin(if method == "eq" { "==" } else { "!=" }, x, y)
        }
        _ if key.starts_with("Clone") && method == "clone" => {
            let x = take(&mut args, 0);
            if !l.cx.shares(peeled(&tys[0])) {
                return Mapped::Alias(x);
            }
            copied(l, x, &tys[0])
        }
        _ if let Some((op, symbol, assigns)) = arithmetic(key)
            && crate::copies::has_arithmetic(l.cx, &tys[0]) =>
        {
            let x = take(&mut args, 0);
            let of = peeled(&tys[0]);
            let y = take(&mut args, 1);
            let value = if matches!(of.kind(), TyKind::Scalar(ScalarTy::Bool)) {
                bool_operation(l, op, x.clone(), y)
            } else {
                crate::std_num::operation(l, op, bin(symbol, x.clone(), y), of)
            };
            if assigns {
                return Mapped::Stmts(vec![Stmt::Assign(x, value)]);
            }
            value
        }
        _ if key.starts_with("Not for &") && matches!(of_ref(tys), Some(TyKind::Scalar(_))) => {
            let x = take(&mut args, 0);
            match of_ref(tys) {
                Some(TyKind::Scalar(ScalarTy::Bool)) => Expr::Not(Box::new(x)),
                _ => crate::std_num::not(x, peeled(&tys[0])),
            }
        }
        _ if key.starts_with("Neg for &") && is_float(peeled(&tys[0])) => {
            Expr::Neg(Box::new(take(&mut args, 0)))
        }
        _ if key.starts_with("Neg for &") && matches!(of_ref(tys), Some(TyKind::Scalar(_))) => {
            let of = peeled(&tys[0]);
            crate::std_num::negation(l, take(&mut args, 0), of)
        }
        _ if matches!(
            method,
            "deref" | "deref_mut" | "borrow" | "as_ref" | "assume_init"
        ) =>
        {
            if l.cx.owns(peeled(&tys[0])) {
                return Mapped::Alias(take(&mut args, 0).field("value"));
            }
            return Mapped::Alias(take(&mut args, 0));
        }
        _ => {
            if let Some(m) = crate::std_num::call(l, key, &mut args, tys, dest) {
                return m;
            }
            if let Some(m) = crate::std_path::call(l, key, &mut args, tys) {
                return m;
            }
            if let Some(m) = crate::std_sync::call(l, key, &mut args, tys, dest) {
                return m;
            }
            if let Some(m) = crate::std_combinators::call(l, key, &mut args, tys, dest) {
                return m;
            }
            if let Some(m) = crate::std_collections::call(l, key, &mut args, tys, dest) {
                return m;
            }
            if let Some(m) = crate::iter::on_list(l, key, &mut args, tys, dest) {
                return m;
            }
            let shown = format!("std call {key}");
            return Mapped::Expr(l.cx.hole(shown));
        }
    };
    Mapped::Expr(e)
}

/// Whether `t` is a list of what BAML has an order of.
fn ordered_list(l: &Lower, t: &Ty) -> bool {
    !holds_path(l.cx, t)
        && matches!(l.cx.quiet(|| l.ty(t)), B::Array(t)
            if matches!(*t, B::Int | B::BigInt | B::String))
}

/// A list that a pointer or a cell holds.
struct HeldList {
    item: B,
    in_cell: bool,
}

/// The list in `t`, an `Rc<RefCell<Vec<T>>>` or the like, when BAML has an
/// order of its items.
fn held_list(l: &Lower, t: &Ty) -> Option<HeldList> {
    if ordered_list(l, t) {
        let item = crate::cx::element(l.ty(t));
        return Some(HeldList {
            item,
            in_cell: false,
        });
    }
    let TyKind::Adt(r) = peeled(t).kind() else {
        return None;
    };
    let of = r.generics.types.iter().next()?;
    match l.cx.adt(r) {
        Adt::Shared | Adt::Box => held_list(l, of),
        Adt::Cell => {
            let held = held_list(l, of).filter(|h| !h.in_cell)?;
            Some(HeldList {
                in_cell: true,
                ..held
            })
        }
        _ => None,
    }
}

/// Whether `t` is an `Option` of what BAML has an order of.
fn ordered_option(l: &Lower, t: &Ty) -> bool {
    matches!(l.cx.quiet(|| l.ty(t)), B::Optional(t) if match &*t {
        B::Int | B::BigInt | B::Bool | B::String => true,
        B::Named(class) => matches!(&class[..], "baml.time.Instant" | "baml.time.Duration"),
        _ => false,
    })
}
