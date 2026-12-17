//! Which methods mean the same in an outline as in the generic function that
//! its statements are from. There a bound gives the methods of a type
//! parameter; in an outline, which has the concrete type, a method needs its
//! trait in scope, and one of the type's own with that name comes first. Nor
//! does a concrete type tell which `AsRef<T>` is meant, as a bound does.

use crate::cx::Cx;
use charon_lib::ast::llbc_ast::{ExprBody, Statement, StatementId};
use charon_lib::ast::{
    AggregateKind, AstVisitable, Body, FnPtr, FnPtrKind, FunSource, Rvalue, TraitDeclId,
    TraitMethodId, TraitRef, TraitRefKind, TyKind, TypeSource,
};
use std::collections::BTreeSet;

/// The traits of std's prelude that have methods.
const PRELUDE: &[&str] = &[
    "Clone",
    "DoubleEndedIterator",
    "Eq",
    "ExactSizeIterator",
    "IntoIterator",
    "Iterator",
    "Ord",
    "PartialEq",
    "PartialOrd",
    "ToOwned",
    "ToString",
];

/// The traits `std::io::prelude` has.
const IO_PRELUDE: &[&str] = &["BufRead", "Read", "Seek", "Write"];

/// The name of a method that the statements `of` would not find, or would find
/// another for. `written` is the body of the generic function and `copy` that
/// of its copy; `items` are those of the module both are in.
pub(super) fn lost_method<'i>(
    cx: &Cx,
    (written, copy): (&ExprBody, &ExprBody),
    of: &BTreeSet<StatementId>,
    items: &(impl Iterator<Item = &'i syn::Item> + Clone),
) -> Option<String> {
    let mut bound = BTreeSet::new();
    calls(cx, written, of, &mut |t, m| {
        if !matches!(
            t.kind,
            TraitRefKind::TraitImpl(_) | TraitRefKind::BuiltinOrAuto { .. }
        ) {
            bound.insert((t.trait_decl_ref.id, m));
        }
    });
    let name = |t: TraitDeclId, m: TraitMethodId| {
        let m = cx.k.trait_decls.get(t)?.methods.get(m)?;
        Some(m.skip_binder.name.to_string())
    };
    let unseen = bound
        .iter()
        .find(|(t, _)| is_ambiguous(cx, *t) || !in_scope(cx, *t, items.clone()))
        .and_then(|(t, m)| name(*t, *m));
    if unseen.is_some() {
        return unseen;
    }
    let mut hidden = None;
    calls(cx, copy, of, &mut |t, m| {
        if bound.contains(&(t.trait_decl_ref.id, m))
            && let Some(name) = name(t.trait_decl_ref.id, m)
            && has_own(cx, t, &name)
        {
            hidden = Some(name);
        }
    });
    hidden
}

/// Gives `found` each trait method that the statements `of` of `body` call, or
/// a closure they make does.
fn calls(
    cx: &Cx,
    body: &ExprBody,
    of: &BTreeSet<StatementId>,
    found: &mut impl FnMut(&TraitRef, TraitMethodId),
) {
    body.body.dyn_visit(|s: &Statement| {
        if of.contains(&s.id) {
            calls_in(cx, s, found);
        }
    });
}

fn calls_in(cx: &Cx, part: &impl AstVisitable, found: &mut impl FnMut(&TraitRef, TraitMethodId)) {
    part.dyn_visit(|f: &FnPtr| {
        if let FnPtrKind::Trait(t, m) = &*f.kind {
            found(t, *m);
        }
    });
    let mut closures = vec![];
    part.dyn_visit(|r: &Rvalue| {
        if let Rvalue::Aggregate(AggregateKind::Adt(r, ..), _) = r
            && let Some(d) = cx.k.type_decls.get(r.id)
            && let TypeSource::Closure { info } = &d.src
        {
            closures.push(info.closure_body.id);
        }
    });
    for f in closures {
        if let Some(d) = cx.k.fun_decls.get(f)
            && let Body::Structured(body) = &d.body
        {
            calls_in(cx, body, &mut *found);
        }
    }
}

/// Whether the first argument of `t` has a method `name` of its own.
fn has_own(cx: &Cx, t: &TraitRef, name: &str) -> bool {
    let of = t.trait_decl_ref.generics.types.iter().next();
    let Some(TyKind::Adt(of)) = of.map(|t| crate::std_table::peeled(t).kind()) else {
        return false;
    };
    cx.k.fun_decls.iter().any(|d| {
        matches!(&d.src, FunSource::InherentImpl { self_ty }
            if matches!(self_ty.kind(), TyKind::Adt(r) if r.id == of.id))
            && cx.short(d.def_id) == name
    })
}

/// Whether a type can have several impls of `t`. An operand tells which one an
/// operator uses.
fn is_ambiguous(cx: &Cx, t: TraitDeclId) -> bool {
    cx.k.trait_decls
        .get(t)
        .is_none_or(|d| d.generics.types.iter().count() > 1)
        && !is_operator(&cx.item_key(t))
}

fn is_operator(key: &str) -> bool {
    key.starts_with("core::ops::") || key.starts_with("core::cmp::")
}

fn in_scope<'i>(cx: &Cx, t: TraitDeclId, items: impl Iterator<Item = &'i syn::Item>) -> bool {
    let (key, name) = (cx.item_key(t), cx.short(t));
    let of_std = ["core::", "alloc::", "std::"];
    let of_std = of_std.iter().any(|k| key.starts_with(k));
    if of_std && (PRELUDE.contains(&name.as_str()) || is_operator(&key)) {
        return true;
    }
    let mut items = items;
    items.any(|item| match item {
        syn::Item::Use(u) => imports(&u.tree, &name, of_std, &mut vec![]),
        syn::Item::Trait(t) => t.ident == name,
        _ => false,
    })
}

/// Whether `tree`, at the path `at`, imports the trait `name`.
fn imports(tree: &syn::UseTree, name: &str, of_std: bool, at: &mut Vec<String>) -> bool {
    match tree {
        syn::UseTree::Path(p) => {
            at.push(p.ident.to_string());
            let found = imports(&p.tree, name, of_std, at);
            at.pop();
            found
        }
        syn::UseTree::Name(n) => n.ident == name,
        syn::UseTree::Rename(r) => r.ident == name,
        syn::UseTree::Glob(_) => {
            of_std && *at == ["std", "io", "prelude"] && IO_PRELUDE.contains(&name)
        }
        syn::UseTree::Group(g) => g.items.iter().any(|t| imports(t, name, of_std, at)),
    }
}

#[cfg(test)]
mod tests {
    use super::imports;

    #[test]
    fn finds_imported_traits() {
        let finds = |source: &str, name: &str| {
            let u: syn::ItemUse = syn::parse_str(source).unwrap();
            imports(&u.tree, name, true, &mut vec![])
        };
        assert!(finds("use std::io::{self, Write};", "Write"));
        assert!(finds("use std::{fmt::Debug, io::Write as _};", "Write"));
        assert!(finds("use std::io::prelude::*;", "BufRead"));
        assert!(!finds("use std::io::prelude::*;", "Hash"));
        assert!(!finds("use std::io::*;", "Write"));
        assert!(!finds("use std::io::Read;", "Write"));
    }
}
