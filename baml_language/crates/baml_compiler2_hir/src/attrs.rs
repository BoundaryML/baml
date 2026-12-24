//! Reject `@` / `@@` tags on declarations that do not admit tags (`interface`,
//! interface fields, and functions).
//!
//! Tags on `class`, class fields, `enum`, and enum variants are stored raw in
//! the `ItemTree` and type-checked as typed tag classes in
//! `baml_compiler2_hir_ty::tags`.

use baml_base::{AttributePosition, Name};
use baml_compiler2_ast::ast;

use crate::diagnostic::Hir2Diagnostic;

/// Report every `@` / `@@` tag written on a declaration position that admits no tags.
pub(crate) fn reject_attributes(
    raw: &[ast::TagAttr],
    position: AttributePosition,
    diagnostics: &mut Vec<Hir2Diagnostic>,
) {
    for attr in raw {
        diagnostics.push(Hir2Diagnostic::UnknownAttribute {
            attr_name: Name::new(attr.dotted_name()),
            position,
            span: attr.span,
        });
    }
}
