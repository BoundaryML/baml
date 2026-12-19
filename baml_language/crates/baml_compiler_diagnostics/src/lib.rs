pub mod diagnostic;
pub mod errors;
pub mod highlight;
pub mod message;
pub mod render;
pub mod runtime_type;
pub mod to_diagnostic;

pub use diagnostic::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity, ToDiagnostic};
pub use errors::{ErrorContext, NameError, TypeError};
pub use highlight::{
    DiagnosticMessageHighlightError, DiagnosticMessageHighlighter, HighlightAttributes,
    HighlightColor, HighlightSpan, HighlightStyle, SourceHighlights,
};
pub use message::{
    DiagnosticIdentifierKind, DiagnosticMessageHighlight, DiagnosticMessageKind, DiagnosticText,
};
pub use render::{RenderConfig, render_diagnostic};
pub use to_diagnostic::typed_parse_error_diagnostic;
