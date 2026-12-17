//! `core::panic::Location`, which only the compiler can make: BAML holds one
//! as its file, line and column.

use charon_lib::ast::from_rustc::AttributeKind;
use charon_lib::ast::{Attribute, FileName, FunDecl, FunDeclId, SpanData, TyKind};

use crate::cx::{Adt, Cx};
use crate::ir::Expr;

pub(crate) const KEY: &str = "core::panic::location::Location";

fn is_tracked(d: &FunDecl) -> bool {
    let attributes = &d.item_meta.attr_info.attributes;
    attributes
        .iter()
        .any(|a| matches!(a, Attribute::Builtin(AttributeKind::TrackCaller(_))))
}

/// Whether `f` is a `#[track_caller]` function which does nothing but return
/// `Location::caller()`.
pub(crate) fn returns_caller(cx: &Cx, f: FunDeclId) -> bool {
    let Some(d) = cx.k.fun_decls.get(f) else {
        return false;
    };
    let returns_location = matches!(d.signature.output.kind(), TyKind::Ref(_, t, _)
        if matches!(t.kind(), TyKind::Adt(r) if cx.adt(r) == Adt::Foreign(KEY.into())));
    d.signature.inputs.is_empty() && returns_location && is_tracked(d)
}

/// The location that a call at `at` of `f` gives, when `f`
/// [`returns_caller`].
pub(crate) fn of_caller(cx: &Cx, f: FunDeclId, at: Option<SpanData>) -> Option<Expr> {
    returns_caller(cx, f).then(|| location(cx, at?)).flatten()
}

/// The `(file, line, column)` of `at`.
fn location(cx: &Cx, at: SpanData) -> Option<Expr> {
    let (FileName::Local(file) | FileName::Virtual(file)) = &cx.k.files[at.file_id].name else {
        return None;
    };
    Some(Expr::Tuple(vec![
        Expr::str(file.to_str()?),
        Expr::int(at.beg.line.into()),
        Expr::int(i128::from(at.beg.col) + 1),
    ]))
}
