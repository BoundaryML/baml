//! `Debug`. What formats a value is known where the value's type is, so a
//! `&dyn Debug` is the text itself, made when the trait object is.

use crate::cx::{Adt, Cx};
use crate::ir::{self, Arm, Expr, Lit, Origin, Pattern, Stmt};
use crate::lower::Lower;
use crate::results::FnIr;
use crate::std_path::is_os_text;
use crate::std_table::{fmt_accessor, is_support, peeled, result_tys, rstd, take};
use crate::visit::VisitOnce;
use baml_codegen::Ty as B;
use charon_lib::ast::llbc_ast::{ExprBody, StatementKind};
use charon_lib::ast::{
    BodyVisitable, DynPredicate, Field, FnOperand, FnPtr, FnPtrKind, FunDeclId, FunSource,
    PathElem, Rvalue, ScalarTy, TraitImpl, Ty, TyKind, TypeDeclKind, TypeDeclRef, TypeVarId, UnOp,
    VariantId,
};
use std::collections::BTreeSet;

const DEBUG: &str = "core::fmt::Debug";

/// Whether `p` is `dyn Debug`.
pub(crate) fn is_dyn(cx: &Cx, p: &DynPredicate) -> bool {
    let mut of = p.binder.params.trait_clauses.iter();
    of.any(|c| cx.item_key(c.trait_.skip_binder.id) == DEBUG)
}

/// The types of what `body` formats with `{:?}`, or makes a `dyn Debug` of.
pub(crate) fn shown(cx: &Cx, body: &ExprBody) -> Vec<Ty> {
    let mut out = vec![];
    let dynamic = |t: &Ty| match peeled(t).kind() {
        TyKind::DynTrait(p) => is_dyn(cx, p),
        _ => false,
    };
    body.body.dyn_visit_in_body(|s: &StatementKind| match s {
        StatementKind::Assign(to, rv) if dynamic(&to.ty) => {
            if let Rvalue::UnaryOp(UnOp::Cast(_), of) = &**rv {
                out.push(of.ty().clone());
            }
        }
        StatementKind::Call { call, .. } => {
            if let FnOperand::Regular(f) = &call.func
                && crate::names::std_key(cx, f) == "Argument::new_debug"
            {
                out.extend(f.generics.types.iter().cloned());
            }
        }
        _ => {}
    });
    out
}

/// The ported `fmt`s that the text of what `body` shows may call: those of
/// the types it shows, and of what the generic ones among them hold.
pub(crate) fn fmts(cx: &Cx, body: &ExprBody) -> BTreeSet<FunDeclId> {
    let mut out = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut next = shown(cx, body);
    while let Some(t) = next.pop() {
        t.visit_once(|r: &TypeDeclRef| {
            if let Some(f) = fmt(cx, r).and_then(|f| cx.local_callee(&f)) {
                out.insert(f);
            } else if !r.generics.types.is_empty() && seen.insert(r.id) {
                next.extend(cx.field_tys(r.id).cloned());
            }
        });
    }
    out
}

/// Whether `t` is an `io::ErrorKind`, which is held as its variant's name.
pub(crate) fn is_io_kind(cx: &Cx, t: &Ty) -> bool {
    matches!(t.kind(), TyKind::Adt(r)
        if matches!(cx.adt(r), Adt::Foreign(k) if k.ends_with("::io::error::ErrorKind")))
}

/// What `{:?}` prints of `x`, of type `t`, to format with `{}`.
pub(crate) fn text(l: &mut Lower, x: Expr, t: &Ty) -> Expr {
    let items = match t.kind() {
        TyKind::Array(item, ..) | TyKind::Slice(item, _) => {
            Some((vec![item.clone()], "debug_list"))
        }
        TyKind::Adt(r) => {
            let f = match l.cx.adt(r) {
                Adt::Vec => Some((1, "debug_list")),
                Adt::Option if !l.cx.needs_some(&r.generics.types[TypeVarId::new(0)]) => {
                    Some((1, "debug_option"))
                }
                Adt::Result => Some((2, "debug_result")),
                _ => None,
            };
            f.map(|(n, f)| (r.generics.types.iter().take(n).cloned().collect(), f))
        }
        _ => None,
    };
    if let Some((items, f)) = items {
        let mut args = vec![x];
        let mut tys = vec![];
        for item in items {
            let item = peeled(&item).clone();
            let param = l.fresh(Some("x".into()), item.clone(), Origin::Lambda);
            let text = text(l, Expr::Local(param), &item);
            let text = Expr::Template(vec![(String::new(), Some(text)), (String::new(), None)]);
            args.push(Expr::Lambda(vec![param], B::String, vec![Stmt::Tail(text)]));
            tys.push(l.ty(&item));
        }
        return rstd(l, f, tys, args);
    }
    match t.kind() {
        TyKind::Scalar(ScalarTy::Integer(_) | ScalarTy::Bool) => x,
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Unit => Expr::str("()"),
        TyKind::Scalar(ScalarTy::Char) => rstd(l, "debug_char", vec![], vec![x]),
        TyKind::Adt(r) if matches!(l.cx.adt(r), Adt::Str | Adt::String) => {
            rstd(l, "debug_str", vec![], vec![x])
        }
        _ if is_support(l, t, crate::any_error::CLASS) => {
            // It has only the text that `{}` prints.
            l.cx.hole("`{:?}` of a `dyn Error`")
        }
        _ if is_support(l, t, "IoError") => rstd(l, "debug_io", vec![], vec![x]),
        _ if is_support(l, t, "JoinError") => x.method("debug", vec![]),
        _ if is_support(l, t, "Elapsed") => Expr::str("Elapsed(())"),
        _ if is_support(l, t, "Command") => rstd(l, "debug_command", vec![], vec![x]),
        _ if is_support(l, t, "Metadata") => rstd(l, "debug_metadata", vec![], vec![x]),
        TyKind::Adt(r) if matches!(l.cx.adt(r), Adt::Foreign(k) if k == "std::fs::FileType") => {
            rstd(l, "debug_file_type", vec![], vec![x])
        }
        TyKind::Adt(r) if matches!(l.cx.adt(r), Adt::Foreign(k) if k == "std::fs::Permissions") => {
            rstd(l, "debug_permissions", vec![], vec![x])
        }
        _ if is_support(l, t, "ExitStatus") => x.field("debug"),
        TyKind::Adt(r) if l.cx.cow_text(r).is_some() => rstd(l, "debug_str", vec![], vec![x]),
        TyKind::Adt(_) if l.ty(t) == B::String && is_os_text(l.cx, t) => {
            rstd(l, "debug_str", vec![], vec![x])
        }
        // Its variant's name.
        _ if is_io_kind(l.cx, t) => x,
        TyKind::Adt(_) if let Some(accessor) = fmt_accessor(l, t, true) => {
            Expr::Call(vec![accessor], vec![x, Expr::Lit(Lit::Bool(false))])
        }
        TyKind::Adt(r) if l.cx.prints_variants(r) => variant_text(l, x, r),
        TyKind::Adt(r) if let Some(fmt) = fmt(l.cx, r) => fmt_text(l, x, t, &fmt),
        TyKind::Adt(r) if derives_generically(l.cx, r) => {
            let r = r.clone();
            let name = l.cx.k.type_decls[r.id].item_meta.name.clone();
            derived_text(l, x, t, &r).unwrap_or_else(|| l.cx.hole(format!("`{{:?}}` of {name:?}")))
        }
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Tuple && !r.generics.types.is_empty() => {
            let items: Vec<Ty> = r.generics.types.iter().cloned().collect();
            let (value, mut b) = named(l, x, t);
            let mut parts = vec![];
            for (i, item) in items.iter().enumerate() {
                let sep = if i == 0 { "(" } else { ", " };
                let item = text(l, value.clone().field(i.to_string()), peeled(item));
                parts.push((sep.to_string(), Some(item)));
            }
            let close = if items.len() == 1 { ",)" } else { ")" };
            parts.push((close.into(), None));
            let shown = Expr::Template(parts);
            match b.take() {
                None => shown,
                Some(bind) => Expr::Block(vec![bind, Stmt::Tail(shown)]),
            }
        }
        TyKind::Adt(r) if l.cx.adt(r) == Adt::Range => {
            let item = r.generics.types[TypeVarId::new(0)].clone();
            let (value, bind) = named(l, x, t);
            let mut end = value.clone().field("end");
            let inclusive = l.cx.item_key(r.id).ends_with("RangeInclusive");
            if inclusive {
                end = match l.ty(&item) {
                    B::Int => Expr::bin("-", end, Expr::int(1)),
                    B::BigInt => Expr::bin("-", end, Expr::Lit(Lit::BigInt(1i128.into()))),
                    B::String => rstd(l, "char_last", vec![], vec![end]),
                    of => return l.cx.hole(format!("`{{:?}}` of a range of {of:?}")),
                };
            }
            let start = text(l, value.field("start"), &item);
            let end = text(l, end, &item);
            let dots = if inclusive { "..=" } else { ".." };
            let shown = Expr::Template(vec![
                (String::new(), Some(start)),
                (dots.into(), Some(end)),
                (String::new(), None),
            ]);
            match bind {
                None => shown,
                Some(bind) => Expr::Block(vec![bind, Stmt::Tail(shown)]),
            }
        }
        TyKind::Adt(r) if matches!(l.cx.adt(r), Adt::Box | Adt::Shared) => {
            let inner = r.generics.types[TypeVarId::new(0)].clone();
            text(l, x, peeled(&inner))
        }
        // Formatted where it became a `dyn Debug`.
        TyKind::DynTrait(_) if l.ty(t) == B::String => x,
        _ => l.cx.hole(format!("`{{:?}}` of {}", l.cx.ty_str(t))),
    }
}

/// Drops each derived `fmt` that nothing ported calls: most types derive
/// `Debug` for a failed test or an `unwrap` to print.
pub(crate) fn drop_unused(cx: &Cx, fns: &mut Vec<FnIr>) {
    let called = |f: &FnIr| {
        let mut names = BTreeSet::new();
        ir::block_visit(&f.body, &mut |e| {
            if let Expr::Path(p) | Expr::Call(p, _) = e {
                names.insert(p.join("."));
            }
        });
        names
    };
    let (mut unused, mut kept): (Vec<_>, Vec<_>) = std::mem::take(fns)
        .into_iter()
        .partition(|f| f.id.is_some_and(|id| is_derived_fmt(cx, id)));
    let mut names: BTreeSet<String> = kept.iter().flat_map(called).collect();
    loop {
        let (used, rest): (Vec<_>, Vec<_>) =
            unused.into_iter().partition(|f| names.contains(&f.name));
        unused = rest;
        if used.is_empty() {
            break;
        }
        names.extend(used.iter().flat_map(called));
        kept.extend(used);
    }
    let dropped: BTreeSet<String> = unused.into_iter().map(|f| f.decl).collect();
    cx.holes
        .borrow_mut()
        .retain(|h| !h.split(": ").next().is_some_and(|f| dropped.contains(f)));
    *fns = kept;
}

fn is_derived_fmt(cx: &Cx, f: FunDeclId) -> bool {
    let FunSource::TraitImpl {
        impl_ref,
        trait_ref,
        ..
    } = &cx.k.fun_decls[f].src
    else {
        return false;
    };
    let imp = cx.k.trait_impls.get(impl_ref.id);
    imp.is_some_and(crate::copies::is_derived) && cx.item_key(trait_ref.id) == DEBUG
}

/// The name of the variant `x`, a value of the field-less enum `r`, is.
fn variant_text(l: &Lower, x: Expr, r: &TypeDeclRef) -> Expr {
    let adt = l.cx.adt(r);
    let TypeDeclKind::Enum(variants) = &l.cx.k.type_decls[r.id].kind else {
        unreachable!("only an enum has variants to print");
    };
    let arms = variants.iter_enumerated().map(|(v, variant)| Arm {
        pat: l.variant_pattern(r, &adt, v),
        guard: None,
        body: vec![Stmt::Tail(Expr::Lit(Lit::Str(variant.name.clone())))],
    });
    Expr::Match(Box::new(x), arms.collect())
}

/// What `{:?}` prints of `x`, as a string.
pub(crate) fn string(l: &mut Lower, x: Expr, t: &Ty) -> Expr {
    let shown = text(l, x, t);
    match t.kind() {
        TyKind::Scalar(ScalarTy::Integer(_) | ScalarTy::Bool) => {
            Expr::Template(vec![(String::new(), Some(shown)), (String::new(), None)])
        }
        _ => shown,
    }
}

/// `x`, of type `t`, to use more than once: with a statement that names it
/// when it is no place.
pub(crate) fn named(l: &mut Lower, x: Expr, t: &Ty) -> (Expr, Option<Stmt>) {
    if matches!(x, Expr::Local(_)) {
        return (x, None);
    }
    let v = l.fresh(None, t.clone(), Origin::Temp);
    (Expr::Local(v), Some(Stmt::Set(v, x)))
}

/// Whether `r` is a type of the crate with type arguments and a derived
/// `Debug`, and no value of it holds another.
fn derives_generically(cx: &Cx, r: &TypeDeclRef) -> bool {
    let mut recursive = false;
    for t in cx.field_tys(r.id) {
        t.visit_once(|t: &Ty| {
            recursive |= matches!(t.kind(), TyKind::Adt(of) if of.id == r.id);
        });
    }
    !r.generics.types.is_empty()
        && matches!(
            cx.adt(r),
            Adt::Struct(_) | Adt::UnitEnum(_) | Adt::DataEnum(_)
        )
        && cx.rust_type_ref(r).is_none()
        && !recursive
        && debug_impl(cx, r).is_some_and(crate::copies::is_derived)
}

/// What the derived `Debug` of `r` prints of `x`, written out: its own `fmt`
/// can't know how the type arguments are shown.
fn derived_text(l: &mut Lower, x: Expr, t: &Ty, r: &TypeDeclRef) -> Option<Expr> {
    let cx = l.cx;
    let (variants, name) = match &cx.k.type_decls[r.id].kind {
        TypeDeclKind::Enum(vs) => (Some(vs), None),
        TypeDeclKind::Struct(_) => (None, cx.k.type_decls[r.id].item_meta.name.last()),
        _ => return None,
    };
    let Some(variants) = variants else {
        let PathElem::Ident(name, _) = name? else {
            return None;
        };
        let (value, bind) = named(l, x, t);
        let shown = fields_text(l, &value, r, None, name)?;
        return Some(match bind {
            None => shown,
            Some(bind) => Expr::Block(vec![bind, Stmt::Tail(shown)]),
        });
    };
    let adt = cx.adt(r);
    let mut arms = vec![];
    for (v, variant) in variants.iter_enumerated() {
        let pat = l.variant_pattern(r, &adt, v);
        let held = l.fresh(Some("v".into()), t.clone(), Origin::Lambda);
        let shown = fields_text(l, &Expr::Local(held), r, Some(v), &variant.name)?;
        let pat = match pat {
            Pattern::Type(t) if !variant.fields.is_empty() => Pattern::Bind(held, Some(t)),
            pat => pat,
        };
        arms.push(Arm {
            pat,
            guard: None,
            body: vec![Stmt::Tail(shown)],
        });
    }
    Some(Expr::Match(Box::new(x), arms))
}

/// `Name`, `Name(a, b)` or `Name { x: a, y: b }`.
fn fields_text(
    l: &mut Lower,
    value: &Expr,
    r: &TypeDeclRef,
    v: Option<VariantId>,
    name: &str,
) -> Option<Expr> {
    let fields = l.named_fields(r, v)?;
    let written: Vec<&Field> = match (&l.cx.k.type_decls[r.id].kind, v) {
        (TypeDeclKind::Enum(vs), Some(v)) => vs[v].fields.iter().collect(),
        (TypeDeclKind::Struct(fs), _) => fs.iter().collect(),
        _ => return None,
    };
    let labelled = written.iter().any(|f| !f.is_positional);
    let mut before = name.to_owned();
    let mut parts = vec![];
    for (i, ((field, t), own)) in fields.iter().zip(&written).enumerate() {
        before += match (i, labelled) {
            (0, true) => " { ",
            (0, false) => "(",
            _ => ", ",
        };
        if labelled {
            before += &own.name;
            before += ": ";
        }
        let shown = text(l, value.clone().field(field.clone()), peeled(t));
        parts.push((std::mem::take(&mut before), Some(shown)));
    }
    let close = match (fields.is_empty(), labelled) {
        (true, _) => before,
        (false, true) => " }".into(),
        (false, false) => ")".into(),
    };
    parts.push((close, None));
    Some(Expr::Template(parts))
}

fn debug_impl<'k>(cx: &Cx<'k>, r: &TypeDeclRef) -> Option<&'k TraitImpl> {
    cx.impls_for(r.id)
        .find(|imp| cx.item_key(imp.impl_trait.id) == DEBUG)
}

/// The `fmt` of the ported `Debug` impl for `r`. What formats a type argument
/// is not known inside it.
pub(crate) fn fmt(cx: &Cx, r: &TypeDeclRef) -> Option<FnPtr> {
    if !r.generics.types.is_empty() {
        return None;
    }
    let fmt = debug_impl(cx, r)?.methods.iter().next()?.skip_binder.id;
    let fmt = FnPtr::new(FnPtrKind::Fun(fmt), r.generics.as_ref().clone());
    cx.local_callee(&fmt).map(|_| fmt)
}

/// What `fmt` writes for `x`, of type `t`.
fn fmt_text(l: &mut Lower, x: Expr, t: &Ty, fmt: &FnPtr) -> Expr {
    let Some(id) = l.cx.local_callee(fmt) else {
        unreachable!("`fmt` gives local functions");
    };
    let f = l.cx.k.fun_decls[id].signature.inputs.get(1).cloned();
    let f = l.fresh(
        Some("f".into()),
        f.unwrap_or_else(|| t.clone()),
        Origin::Lambda,
    );
    let written = l.local_call(id, fmt, vec![x, Expr::Local(f)]);
    let write = Expr::Lambda(vec![f], B::Void, vec![Stmt::Expr(written)]);
    rstd(l, "written", vec![], vec![write])
}

/// The methods of `Formatter` that derived `Debug` impls call. The first
/// argument after the formatter names the type or variant, and its fields
/// too, each after a space.
pub(crate) fn call(
    l: &mut Lower,
    key: &str,
    args: &mut Vec<Expr>,
    tys: &[Ty],
    dest: &Ty,
    targs: &[Ty],
) -> Option<Expr> {
    match key {
        "Formatter::debug_struct" | "Formatter::debug_tuple" => {
            args.push(Expr::str(key.trim_start_matches("Formatter::debug_")));
            return Some(rstd(l, "debug_builder", vec![], std::mem::take(args)));
        }
        "Formatter::debug_list" | "Formatter::debug_set" => {
            let kind = key.trim_start_matches("Formatter::debug_");
            let args = vec![take(args, 0), Expr::str(""), Expr::str(kind)];
            return Some(rstd(l, "debug_builder", vec![], args));
        }
        "DebugList::entries" | "DebugSet::entries" if matches!(l.ty(&tys[1]), B::Array(_)) => {
            let item = peeled(targs.first()?).clone();
            let x = l.fresh(Some("x".into()), item.clone(), Origin::Lambda);
            let shown = string(l, Expr::Local(x), &item);
            let show = Expr::Lambda(vec![x], B::String, vec![Stmt::Tail(shown)]);
            let texts = take(args, 1).method("map", vec![show]);
            return Some(take(args, 0).method("entries", vec![texts]));
        }
        "DebugList::entry" | "DebugSet::entry" => {
            return Some(take(args, 0).method("field", vec![take(args, 1)]));
        }
        "DebugStruct::field" => {
            let b = take(args, 0);
            let text = Expr::Template(vec![
                (String::new(), Some(take(args, 1))),
                (": ".into(), Some(take(args, 2))),
                (String::new(), None),
            ]);
            return Some(b.method("field", vec![text]));
        }
        "DebugTuple::field" => return Some(take(args, 0).method("field", vec![take(args, 1)])),
        "DebugStruct::finish"
        | "DebugTuple::finish"
        | "DebugList::finish"
        | "DebugSet::finish"
        | "DebugStruct::finish_non_exhaustive" => {
            let exhaustive = Expr::Lit(Lit::Bool(key.ends_with("finish")));
            let all = vec![take(args, 0), exhaustive];
            let (_, e) = result_tys(l, dest);
            return Some(rstd(l, "debug_finish", vec![e], all));
        }
        _ => {}
    }
    let method = key.strip_prefix("Formatter::debug_")?;
    let (kind, _) = method.split_once("_field")?;
    if !matches!(kind, "struct" | "tuple") || !method.ends_with("_finish") {
        return None;
    }
    let (_, e) = result_tys(l, dest);
    let f = take(args, 0);
    let names = take(args, 1);
    let values = if method.ends_with("_fields_finish") {
        take(args, 2)
    } else {
        Expr::Array(args.drain(2..).collect())
    };
    Some(rstd(l, "debug_fields", vec![e], vec![f, names, values]))
}
