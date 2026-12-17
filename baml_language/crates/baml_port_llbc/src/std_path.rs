//! `Path`, `PathBuf`, `OsStr` and `OsString`, which BAML holds as text. What
//! Rust defines by a path's components, the `rstd` helpers do too: `a//b/`
//! and `a/b` are one path.

use crate::cx::{Adt, Cx, Support};
use crate::ir::{Expr, Origin, Stmt};
use crate::lower::{Lower, big};
use crate::std_table::{Mapped, rstd, take};
use baml_codegen::Ty as B;
use charon_lib::ast::{Ty, TyKind, VariantId};
use std::collections::BTreeSet;

/// Held as its text, which tells the variants apart: a `Normal` one is never
/// one of the others'.
pub(crate) const COMPONENT: &str = "std::path::Component";

/// The text of a `Component` of the variant `v`, empty for a `Normal` one, and
/// for a `Prefix`, which only Windows has, one that no path holds.
pub(crate) fn component_text(v: VariantId) -> &'static str {
    match v.index() {
        0 => "//",
        1 => "/",
        2 => ".",
        3 => "..",
        _ => "",
    }
}

/// The variants of `Component` that `named` has none of, but `Normal`.
pub(crate) fn other_components(named: &BTreeSet<VariantId>) -> Vec<VariantId> {
    let fixed = (0..4).map(VariantId::new);
    fixed.filter(|v| !named.contains(v)).collect()
}

/// Whether `t`, or what it refers to or borrows, is a path, which Rust
/// compares by its components.
pub(crate) fn is_path(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::Ref(_, t, _) => is_path(cx, t),
        TyKind::Adt(r) => match cx.adt(r) {
            Adt::Foreign(k) if k == "alloc::borrow::Cow" => {
                let mut types = r.generics.types.iter();
                types.next().is_some_and(|t| is_path(cx, t))
            }
            Adt::Foreign(k) => k == "std::path::Path" || k == "std::path::PathBuf",
            _ => false,
        },
        _ => false,
    }
}

/// Whether `t` is an owned or borrowed path or `OsStr`.
pub(crate) fn is_os_text(cx: &Cx, t: &Ty) -> bool {
    is_path(cx, t)
        || matches!(t.kind(), TyKind::Adt(r) if matches!(
            cx.adt(r),
            Adt::Foreign(k) if k == "std::ffi::os_str::OsStr" || k == "std::ffi::os_str::OsString"
        ))
}

/// Whether `t` is a path or a container of them, which BAML's own equality
/// and maps compare as text.
pub(crate) fn holds_path(cx: &Cx, t: &Ty) -> bool {
    is_path(cx, t)
        || match t.kind() {
            TyKind::Ref(_, t, _) | TyKind::Array(t, ..) | TyKind::Slice(t, _) => holds_path(cx, t),
            TyKind::Adt(r) => r.generics.types.iter().any(|t| holds_path(cx, t)),
            _ => false,
        }
}

/// Stores `new` in `place`, when it is not null; the value is whether it was.
fn replaced(l: &mut Lower, place: Expr, new: Expr, owner: &Ty) -> Mapped {
    // Named after the path it may become, which `null` is not one of.
    let next = l.fresh(None, owner.clone(), Origin::Temp);
    let held = || Expr::Local(next);
    let some = Expr::bin("!=", held(), Expr::null());
    let store = Stmt::Assign(place.clone(), Expr::bin("??", held(), place));
    Mapped::StmtsThen(vec![Stmt::Let(next, None, new), store], some)
}

pub(crate) fn call(l: &mut Lower, key: &str, args: &mut Vec<Expr>, tys: &[Ty]) -> Option<Mapped> {
    if key.ends_with("OsStringExt for OsString::from_vec")
        || key.ends_with("OsStrExt for OsStr::from_bytes")
    {
        let args = std::mem::take(args);
        return Some(Mapped::Expr(rstd(
            l,
            "str_from_utf8_unchecked",
            vec![],
            args,
        )));
    }
    // An argument of another type reaches its text through an `AsRef` impl.
    if !tys.iter().all(|t| l.ty(t) == B::String) {
        return None;
    }
    let f = match key {
        "Path::new"
        | "OsStr::new"
        | "Path::as_os_str"
        | "Path::to_path_buf"
        | "PathBuf::as_path"
        | "PathBuf::into_os_string"
        | "OsStr::to_os_string"
        | "OsString::as_os_str"
        | "Component::as_os_str" => return Some(Mapped::Alias(take(args, 0))),
        "PathBuf::new" | "OsString::new" => return Some(Mapped::Expr(Expr::str(""))),
        "OsStr::len" => {
            let len = take(args, 0).method("byte_length", vec![]);
            return Some(Mapped::Expr(big(len)));
        }
        "OsStr::is_empty" => {
            let len = take(args, 0).method("byte_length", vec![]);
            return Some(Mapped::Expr(Expr::bin("==", len, Expr::int(0))));
        }
        "Path::join" => {
            let parts = Expr::Array(std::mem::take(args));
            return Some(Mapped::Expr(Expr::call("baml.path.join", vec![parts])));
        }
        "Path::has_root" => {
            let path = std::mem::take(args);
            return Some(Mapped::Expr(Expr::call("baml.path.is_absolute", path)));
        }
        "PathBuf::push" => {
            let path = take(args, 0);
            let parts = Expr::Array(vec![path.clone(), take(args, 1)]);
            let joined = Expr::call("baml.path.join", vec![parts]);
            return Some(Mapped::Stmts(vec![Stmt::Assign(path, joined)]));
        }
        "PathBuf::pop" => {
            let path = take(args, 0);
            let parent = Expr::call("baml.path.parent", vec![path.clone()]);
            return Some(replaced(l, path, parent, &tys[0]));
        }
        "Path::parent" | "Path::is_absolute" => {
            let f = key.replace("Path::", "baml.path.");
            return Some(Mapped::Expr(Expr::call(&f, std::mem::take(args))));
        }
        "Path::is_relative" => {
            let absolute = Expr::call("baml.path.is_absolute", std::mem::take(args));
            return Some(Mapped::Expr(Expr::Not(Box::new(absolute))));
        }
        "Path::strip_prefix" => {
            l.cx.need(Support::Result);
            "path_strip_prefix"
        }
        "Path::starts_with" => "path_starts_with",
        "Path::ends_with" => "path_ends_with",
        "Path::components" => "path_components",
        "Path::ancestors" => "path_ancestors",
        "Path::file_name" => "path_file_name",
        "Path::extension" => "path_extension",
        "Path::with_extension" => "path_with_extension",
        "Path::exists" => "path_exists",
        "Path::is_file" => "path_is_file",
        "Path::is_dir" => "path_is_dir",
        "OsStr::as_encoded_bytes"
        | "OsStrExt for OsStr::as_bytes"
        | "OsStringExt for OsString::into_vec" => {
            let bytes = crate::std_table::utf8_bytes(take(args, 0));
            return Some(Mapped::Expr(bytes));
        }
        "std::env::var_os" => "env_var_os",
        "std::env::home_dir" => "env_home_dir",
        "std::env::split_paths" => "env_split_paths",
        _ => return None,
    };
    Some(Mapped::Expr(rstd(l, f, vec![], std::mem::take(args))))
}
