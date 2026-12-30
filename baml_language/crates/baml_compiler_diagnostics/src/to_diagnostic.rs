//! Implementation of `ToDiagnostic` for all BAML error types.
//!
//! This module provides conversions from the various compiler error types
//! to the unified `Diagnostic` type.

use baml_base::Span;

use crate::{
    diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase, ToDiagnostic},
    errors::NameError,
    message::DiagnosticText,
};

/// The diagnostic for a parse error in `file_id`.
///
/// The ids predate the typed parser and are kept: an unexpected token is
/// E0010, an escape sequence that does not decode is E0109 and a directive
/// problem is E0105.
pub fn typed_parse_error_diagnostic(
    error: &baml_parser::ParseError,
    file_id: baml_base::FileId,
) -> Diagnostic {
    use baml_parser::ParseError as E;
    let span = Span {
        file_id,
        range: error.range(),
    };
    let diag = match error {
        E::UnexpectedToken {
            expected, found, ..
        } => {
            let label = DiagnosticText::new()
                .text("expected ")
                .code(expected)
                .text(", found ")
                .code(found);
            Diagnostic::error(DiagnosticId::UnexpectedToken, "unexpected token")
                .with_primary(span, label)
        }
        E::UnexpectedEof { expected, .. } => {
            let label = DiagnosticText::new()
                .text("expected ")
                .code(expected)
                .text(", found end of file");
            Diagnostic::error(DiagnosticId::UnexpectedEof, "unexpected end of file")
                .with_primary(span, label)
        }
        E::InvalidSyntax { message, .. } => {
            Diagnostic::error(DiagnosticId::InvalidSyntax, "invalid syntax")
                .with_primary(span, message.clone())
        }
        E::AmbiguousUnion { groupings, .. } => {
            Diagnostic::error(DiagnosticId::AmbiguousUnion, E::AMBIGUOUS_UNION_MESSAGE)
                .with_primary(span, E::ambiguous_union_label(groupings))
        }
        E::InvalidStringEscape { issue, .. } => {
            Diagnostic::error(DiagnosticId::InvalidStringEscape, issue.to_string())
                .with_primary(span, issue.kind.label())
        }
        E::InvalidDirective { message, .. } => {
            Diagnostic::error(DiagnosticId::MalformedAttribute, message.clone())
                .with_primary(span, "invalid directive")
        }
    };
    diag.with_phase(DiagnosticPhase::Parse)
}

// ============================================================================
// NameError
// ============================================================================

impl ToDiagnostic for NameError {
    fn to_diagnostic(&self) -> Diagnostic {
        let diag = match self {
            NameError::DuplicateName {
                name,
                kind,
                first,
                first_path,
                second,
                second_path: _,
            } => Diagnostic::error(
                DiagnosticId::DuplicateName,
                format!("duplicate {kind} `{name}`"),
            )
            .with_primary(*second, format!("{kind} `{name}` redefined here"))
            .with_secondary(*first, format!("`{name}` first defined in {first_path}")),

            NameError::DuplicateTestForFunction {
                test_name,
                function_name,
                first,
                first_path,
                second,
                second_path: _,
            } => Diagnostic::error(
                DiagnosticId::DuplicateName,
                format!("duplicate test `{test_name}` for function `{function_name}`"),
            )
            .with_primary(
                *second,
                format!("test `{test_name}` for `{function_name}` redefined here"),
            )
            .with_secondary(
                *first,
                format!("test `{test_name}` for `{function_name}` first defined in {first_path}"),
            ),

            NameError::UnknownFunctionInTest {
                function_name,
                span,
            } => Diagnostic::error(
                DiagnosticId::UnknownFunctionInTest,
                format!("unknown function `{function_name}` in test block"),
            )
            .with_primary(*span, format!("no function named `{function_name}` exists")),
        };
        diag.with_phase(DiagnosticPhase::Validation)
    }
}

#[cfg(test)]
mod tests {
    use baml_base::Span;
    use text_size::TextRange;

    use super::*;
    use crate::diagnostic::DiagnosticPhase;

    fn test_span() -> Span {
        Span {
            file_id: baml_base::FileId::new(0),
            range: TextRange::new(0.into(), 10.into()),
        }
    }

    #[test]
    fn test_name_error_to_diagnostic() {
        let first_span = test_span();
        let second_span = Span {
            file_id: baml_base::FileId::new(1),
            range: TextRange::new(20.into(), 30.into()),
        };

        let error = NameError::DuplicateName {
            name: "Foo".to_string(),
            kind: "class",
            first: first_span,
            first_path: "first.baml".to_string(),
            second: second_span,
            second_path: "second.baml".to_string(),
        };

        let diag = error.to_diagnostic();
        assert_eq!(diag.code(), "E0011");
        assert!(diag.message.contains("duplicate"));
        assert_eq!(diag.annotations.len(), 2); // primary + secondary
        assert_eq!(diag.phase, DiagnosticPhase::Validation);
    }
}
