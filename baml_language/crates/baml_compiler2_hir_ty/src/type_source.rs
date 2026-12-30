//! Where a type in a diagnostic was written.
//!
//! A type has one identity and may have several spellings: `()`, `void` and
//! `null` are one type, as are `int?` and `int | null`. The checker works on
//! identities only, so a type never carries how it was written - two types
//! that differ in spelling alone would then be two types to every map, cache
//! and equality the checker has.
//!
//! What a diagnostic can know is where its type CAME FROM: the annotation an
//! expectation was read off, the declaration a value got its type from. That
//! is a fact about the check, recorded where the check is made (rustc's
//! `ObligationCause`), and it is a [`TypeSource`]: ids only, so it moves with
//! an edit like every other diagnostic anchor. Its spelling is read back from
//! the source when the diagnostic renders, the way its span is.
//!
//! A source is recorded only for a type that IS the written one, as written:
//! nothing inferred, instantiated or narrowed since. Without one, a type
//! renders canonically through the [`Viewpoint`](crate::render::Viewpoint).

use baml_base::SourceFile;
use baml_compiler2_ast::{AstSourceMap, ExprId, PatId};
use baml_compiler2_hir::{
    body_type_refs::{BodyTypeRefId, BodyTypeRefSourceMap},
    item_data::{function_data, function_source_map},
    loc::FunctionLoc,
};
use baml_type::interned::{InferTy, Ty, for_each_child};
use text_size::TextRange;

/// The source node that wrote a type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeSource<'db> {
    /// A function's declared return type.
    Return(FunctionLoc<'db>),
    /// A function parameter's declared type.
    Param(FunctionLoc<'db>, usize),
    /// A type pattern in the body: the `T` of `let x: T`.
    Ascription(PatId),
    /// Any other type written in the body: a lambda's return type, a match
    /// scrutinee's annotation.
    Annotation(BodyTypeRefId),
    /// A unit literal: the unit type and its value share their spellings.
    UnitLiteral(ExprId),
}

/// The sources of the two types a mismatch compares.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TypeSources<'db> {
    pub expected: Option<TypeSource<'db>>,
    pub found: Option<TypeSource<'db>>,
}

/// How the two types of a mismatch are written in the source, where they are.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spellings {
    pub expected: Option<String>,
    pub found: Option<String>,
}

impl Spellings {
    /// The expected type as written, else as `canonical` renders it.
    pub fn expected_or(&self, canonical: impl FnOnce() -> String) -> String {
        self.expected.clone().unwrap_or_else(canonical)
    }

    /// The type found as written, else as `canonical` renders it.
    pub fn found_or(&self, canonical: impl FnOnce() -> String) -> String {
        self.found.clone().unwrap_or_else(canonical)
    }
}

/// The body-relative span maps a source resolves through.
#[derive(Clone, Copy)]
pub(crate) struct BodySpans<'a> {
    pub file: SourceFile,
    pub body: Option<&'a AstSourceMap>,
    pub type_refs: Option<&'a BodyTypeRefSourceMap>,
}

impl TypeSources<'_> {
    pub(crate) fn spellings(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        spans: BodySpans<'_>,
    ) -> Spellings {
        let spell = |source: Option<TypeSource<'_>>| source?.spelling(db, spans);
        Spellings {
            expected: spell(self.expected),
            found: spell(self.found),
        }
    }
}

impl TypeSource<'_> {
    /// The type as its source writes it, or `None` where that would not read
    /// as a type in the diagnostic's own file: the names of another file
    /// resolve there, not here.
    fn spelling(self, db: &dyn baml_compiler2_hir::Db, spans: BodySpans<'_>) -> Option<String> {
        let range = match self {
            TypeSource::Return(function) | TypeSource::Param(function, _)
                if function.file(db) != spans.file =>
            {
                return None;
            }
            TypeSource::Return(function) => {
                let id = function_data(db, function).return_type?;
                function_source_map(db, function).type_refs.span(id)
            }
            TypeSource::Param(function, index) => {
                let id = function_data(db, function).params.get(index)?.type_ref?;
                function_source_map(db, function).type_refs.span(id)
            }
            TypeSource::Ascription(pat) => spans.body?.pattern_span(pat),
            TypeSource::Annotation(id) => spans.type_refs?.span(id),
            TypeSource::UnitLiteral(expr) => spans.body?.expr_span(expr),
        };
        let text = one_line(spans.file.text(db), range)?;
        // Lowering stands the unit value in for an expression that is missing,
        // whose span is not a unit literal's.
        if matches!(self, TypeSource::UnitLiteral(_)) && !matches!(text, "()" | "null") {
            return None;
        }
        Some(text.to_owned())
    }
}

/// The source at `range` when it is fit to quote inline: present, on one
/// line and free of comments.
fn one_line(text: &str, range: TextRange) -> Option<&str> {
    let text = text
        .get(usize::from(range.start())..usize::from(range.end()))?
        .trim();
    (!text.is_empty() && !["\n", "//", "/*"].iter().any(|s| text.contains(s))).then_some(text)
}

/// Whether the source of `ty` says all of it. An inferred part is not in the
/// source at all, and a function type may leave out its `throws`, which can be
/// the very thing a mismatch is about.
pub(crate) fn is_fully_written(ty: &Ty) -> bool {
    fn mentions_function(ty: &Ty) -> bool {
        let mut found = matches!(ty.kind(), InferTy::Function { .. });
        for_each_child(ty.kind(), |child| found = found || mentions_function(child));
        found
    }
    !ty.has_infer() && !ty.has_error() && !mentions_function(ty)
}
