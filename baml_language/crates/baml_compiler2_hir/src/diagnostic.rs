//! HIR2 per-file diagnostics.
//!
//! These are produced during `SemanticIndexBuilder::build()` and stored in
//! `FileSemanticIndex::diagnostics`. They use `TextRange` (not `Span`) because
//! the file is known from context. Conversion to the shared `Diagnostic`
//! type happens lazily via `to_diagnostic(file_id)`.

use baml_base::{AttributePosition, FileId, Name, Span};
use baml_compiler_diagnostics::diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase};
use text_size::TextRange;

use crate::contributions::DefinitionKind;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSite {
    pub range: TextRange,
    pub kind: DefinitionKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hir2Diagnostic {
    DuplicateDefinition {
        name: Name,
        scope: Option<Name>,
        sites: Vec<MemberSite>,
    },
    /// A `@` tag written on an interface or one of its fields.
    UnknownAttribute {
        attr_name: Name,
        position: AttributePosition,
        span: TextRange,
    },
    BuiltinOnlySyntax {
        feature: String,
        span: TextRange,
    },
    /// Any other error at one place.
    DiagnosticMessage {
        diagnostic_id: DiagnosticId,
        message: String,
        span: TextRange,
        /// What the underlined source is called.
        label: String,
    },
    DuplicatePatternBinding {
        name: Name,
        sites: Vec<TextRange>,
    },
    DuplicatePatternField {
        name: Name,
        sites: Vec<TextRange>,
    },
    DuplicateObjectField {
        name: Name,
        sites: Vec<TextRange>,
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
                // A member is named `Scope.member`; a local, `local` in `Scope`.
                let subject = match scope {
                    Some(scope) if sites[0].kind.is_member() => format!("`{scope}.{name}`"),
                    Some(scope) => format!("`{name}` in `{scope}`"),
                    None => format!("`{name}`"),
                };
                let sites: Vec<_> = sites.iter().map(|s| (s.kind, at(s.range))).collect();
                duplicate_definition(DiagnosticId::DuplicateField, &subject, &sites)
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
            Self::DiagnosticMessage {
                diagnostic_id,
                message,
                span,
                label,
            } => error(*diagnostic_id, message.clone(), *span, label),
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
        };
        diag.with_phase(DiagnosticPhase::Hir)
    }
}

/// `subject` is declared at each of `sites`, two or more, the first one first.
pub(crate) fn duplicate_definition(
    id: DiagnosticId,
    subject: &str,
    sites: &[(DefinitionKind, Span)],
) -> Diagnostic {
    let ((first, first_span), rest) = (sites[0], &sites[1..]);
    let message = if rest.iter().all(|(kind, _)| *kind == first) {
        format!("duplicate {first} {subject}")
    } else {
        let kinds: Vec<&str> = sites.iter().map(|(kind, _)| kind.as_str()).collect();
        format!(
            "name {subject} defined {} times as: {}",
            sites.len(),
            kinds.join(", ")
        )
    };
    let diag = Diagnostic::error(id, message)
        .with_secondary(first_span, format!("first defined as {first} here"));
    rest.iter().fold(diag, |diag, (kind, span)| {
        diag.with_primary(*span, format!("duplicate {kind} definition"))
    })
}
