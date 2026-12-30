//! HIR2 per-file diagnostics.
//!
//! These are produced during `SemanticIndexBuilder::build()` and stored in
//! `FileSemanticIndex::extra`. They use `TextRange` (not `Span`) because
//! the file is known from context. Conversion to the shared `Diagnostic`
//! type happens lazily via `to_diagnostic(file_id)`.

use baml_base::{AttributePosition, FileId, Name, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use text_size::TextRange;

use crate::contributions::DefinitionKind;

/// A definition site within a scope, with its kind tag and source range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSite {
    pub range: TextRange,
    pub kind: DefinitionKind,
}

/// Per-file diagnostic produced during HIR2 semantic indexing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hir2Diagnostic {
    /// A name is defined more than once within the same scope.
    ///
    /// The `sites` vector contains all definition sites in source order;
    /// the first entry is the "winner" (kept for downstream resolution).
    ///
    /// `scope` is the parent scope name (e.g. `Some("Foo")` for members
    /// inside `class Foo`). `None` for file-level scopes.
    DuplicateDefinition {
        name: Name,
        scope: Option<Name>,
        sites: Vec<MemberSite>,
    },
    /// A `@` tag written on a declaration position that admits no tags
    /// (interface, interface field, or function).
    UnknownAttribute {
        attr_name: Name,
        position: AttributePosition,
        span: TextRange,
    },
    /// Builtin-only syntax used outside builtin stdlib files.
    BuiltinOnlySyntax { feature: String, span: TextRange },
    /// A rust class declared a field; `span` is the first one's name.
    RustClassHasFields { class_name: Name, span: TextRange },
    /// A `rust "<crate>"` declaration used an invalid Rust crate identifier.
    InvalidRustCrateName { crate_name: Name, span: TextRange },
    /// A `self` method on a `rust class` explicitly named a different rust
    /// crate than the enclosing `rust class`.
    RustMethodCrateMismatch {
        class_name: Name,
        method_name: Name,
        class_crate: Name,
        method_crate: Name,
        span: TextRange,
    },
    /// A binding, item, or type parameter named `root`, the path to the
    /// package itself.
    RootIsReserved { span: TextRange },
    /// Generic single-span diagnostic for builtin contract validation.
    DiagnosticMessage {
        diagnostic_id: DiagnosticId,
        message: String,
        span: TextRange,
    },
    /// A pattern introduces the same name more than once (e.g.
    /// `Foo { a, a }`, `let Foo { x }: let x = ...`). Each binding inside a
    /// single pattern must use a unique name — otherwise it would shadow
    /// itself within the same scope.
    ///
    /// `sites` lists every binding site for `name` in source order. The
    /// first site is treated as the original; the rest are reported as
    /// duplicates.
    DuplicatePatternBinding { name: Name, sites: Vec<TextRange> },
    /// A class destructure names the same field more than once.
    DuplicatePatternField { name: Name, sites: Vec<TextRange> },
    /// A class literal names the same field more than once (e.g.
    /// `Pair { a: null, a: 1 }`). `sites` lists every field-name span for
    /// `name` in source order; the first is the original.
    DuplicateObjectField { name: Name, sites: Vec<TextRange> },
    /// An `Or` pattern's alternatives don't all bind the same name set.
    /// A name introduced in some alternatives but not others would only
    /// sometimes be in scope in the arm body — semantically incoherent.
    ///
    /// Example: `(Foo { a } | Bar { a, b })` — `b` is bound by the `Bar`
    /// alternative but not by `Foo`.
    OrPatternBindingMismatch {
        /// Span of the `Or` pattern itself.
        or_span: TextRange,
        /// Names that appear in some alternatives but not all.
        mismatched_names: Vec<Name>,
    },
}

impl Hir2Diagnostic {
    /// Convert to the shared `Diagnostic` type for rendering, against the file
    /// this diagnostic was produced in.
    pub fn to_diagnostic(&self, file_id: FileId) -> Diagnostic {
        let at = |range: TextRange| Span { file_id, range };
        let error = |id, message: String, span: TextRange, label: &str| {
            Diagnostic::error(id, message).with_primary(at(span), label)
        };
        // The first of `sites` is the original, the rest repeat it.
        let repeated = |id, message: String, sites: &[TextRange], first: String, again: String| {
            let mut diag = Diagnostic::error(id, message).with_secondary(at(sites[0]), first);
            for range in &sites[1..] {
                diag = diag.with_primary(at(*range), &again);
            }
            diag
        };
        let diag = match self {
            Self::DuplicateDefinition { name, scope, sites } => {
                let first = &sites[0];
                let rest = &sites[1..];

                // A member is named `Scope.member`; a local, `local` in `Scope`.
                let subject = match scope {
                    Some(scope) if first.kind.is_member() => format!("`{scope}.{name}`"),
                    Some(scope) => format!("`{name}` in `{scope}`"),
                    None => format!("`{name}`"),
                };
                let message = if rest.iter().all(|site| site.kind == first.kind) {
                    format!("duplicate {} {subject}", first.kind)
                } else {
                    let kinds: Vec<&str> = sites.iter().map(|site| site.kind.as_str()).collect();
                    format!(
                        "name {subject} defined {} times as: {}",
                        sites.len(),
                        kinds.join(", ")
                    )
                };
                let mut diag = Diagnostic::error(DiagnosticId::DuplicateField, message)
                    .with_secondary(
                        at(first.range),
                        format!("first defined as {} here", first.kind),
                    );
                for site in rest {
                    diag = diag.with_primary(
                        at(site.range),
                        format!("duplicate {} definition", site.kind),
                    );
                }
                diag
            }
            Self::UnknownAttribute {
                attr_name,
                position,
                span,
            } => error(
                DiagnosticId::InvalidAttributeContext,
                format!(
                    "tags are not allowed on {}; `@{attr_name}` cannot be attached here",
                    position.describe(),
                ),
                *span,
                "tags are not allowed here",
            ),
            Self::BuiltinOnlySyntax { feature, span } => error(
                DiagnosticId::InvalidAttributeContext,
                format!("builtin-only syntax `{feature}` is only allowed in builtin stdlib files"),
                *span,
                "builtin-only syntax",
            ),
            Self::RustClassHasFields { class_name, span } => error(
                DiagnosticId::RustClassHasFields,
                format!(
                    "`{class_name}` is a rust class and cannot declare fields: its state is a \
                     Rust value"
                ),
                *span,
                "field on a rust class",
            ),
            Self::InvalidRustCrateName { crate_name, span } if crate_name == "baml_runtime" => {
                error(
                    DiagnosticId::InvalidRustCrateName,
                    "rust crate name `baml_runtime` is reserved for the BAML standard library"
                        .to_owned(),
                    *span,
                    "reserved rust crate name",
                )
            }
            Self::InvalidRustCrateName { crate_name, span } => error(
                DiagnosticId::InvalidRustCrateName,
                format!(
                    "invalid rust crate name `{crate_name}`: must be a non-empty ASCII \
                     identifier matching `[a-z][a-z0-9_]*`"
                ),
                *span,
                "invalid rust crate name",
            ),
            Self::RustMethodCrateMismatch {
                class_name,
                method_name,
                class_crate,
                method_crate,
                span,
            } => error(
                DiagnosticId::RustMethodCrateMismatch,
                format!(
                    "`self` method `{class_name}.{method_name}` specifies rust crate \
                     `{method_crate}`, but enclosing `rust class` `{class_name}` uses \
                     `{class_crate}`"
                ),
                *span,
                &format!("conflicts with enclosing class crate `{class_crate}`"),
            ),
            Self::RootIsReserved { span } => error(
                DiagnosticId::RootIsReserved,
                "`root` is the path to this package and cannot name a binding, an item, or a \
                 type parameter"
                    .to_owned(),
                *span,
                "`root` is this package",
            ),
            Self::DiagnosticMessage {
                diagnostic_id,
                message,
                span,
            } => error(
                *diagnostic_id,
                message.clone(),
                *span,
                "invalid builtin declaration",
            ),
            Self::DuplicatePatternBinding { name, sites } => repeated(
                DiagnosticId::DuplicateBinding,
                format!("duplicate binding `{name}` in pattern"),
                sites,
                format!("`{name}` first bound here"),
                format!("`{name}` bound again here"),
            ),
            Self::DuplicatePatternField { name, sites } => repeated(
                DiagnosticId::DuplicateField,
                format!("duplicate field `{name}` in class destructure pattern"),
                sites,
                format!("field `{name}` first destructured here"),
                format!("field `{name}` destructured again here"),
            ),
            Self::DuplicateObjectField { name, sites } => repeated(
                DiagnosticId::DuplicateField,
                format!("duplicate field `{name}` in class literal"),
                sites,
                format!("field `{name}` first set here"),
                format!("field `{name}` set again here"),
            ),
            Self::OrPatternBindingMismatch {
                or_span,
                mismatched_names,
            } => {
                let names: Vec<&str> = mismatched_names.iter().map(Name::as_str).collect();
                error(
                    DiagnosticId::DuplicateBinding,
                    format!(
                        "or-pattern alternatives must bind the same names. \
                         Inconsistent across branches: {}",
                        names.join(", ")
                    ),
                    *or_span,
                    "alternatives bind different names",
                )
            }
        };
        diag.with_phase(DiagnosticPhase::Hir)
    }
}
