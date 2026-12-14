//! Diagnostics of a runtime compile, owned and free of the compiler
//! database, with the fields `reflect.errors.CompilationError` and
//! `reflect.Diagnostic` carry (the same data as the VM's
//! `RuntimeCompileDiagnostic`).

use std::path::Path;

use baml_db::{
    ProjectDatabase,
    baml_compiler_diagnostics::{
        DiagnosticIdentifierKind, DiagnosticMessageHighlight, DiagnosticMessageKind,
        DiagnosticPhase as CompilerPhase, Severity,
    },
};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::compile::RUNTIME_VIRTUAL_ROOT;

/// Diagnostic severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticSeverity {
    Error,
    Warning,
    Info,
}

/// The compiler phase that reported a diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticPhase {
    Parse,
    Hir,
    Validation,
    Type,
}

/// What a highlighted range inside diagnostic text names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum DiagnosticHighlightKind {
    IdentifierType,
    IdentifierFunction,
    IdentifierField,
    IdentifierVariable,
    IdentifierEnumVariant,
    IdentifierAttribute,
    TypeExpression,
    Code,
}

/// A byte range inside a diagnostic message or label.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticHighlight {
    pub start: u32,
    pub end: u32,
    pub kind: DiagnosticHighlightKind,
}

/// A byte range in one of the files submitted to the compile, named by the
/// path the request gave it.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct SourceSpan {
    pub file: String,
    pub start: u32,
    pub end: u32,
}

/// A primary or secondary source annotation.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticAnnotation {
    pub span: SourceSpan,
    pub message: Option<String>,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub is_primary: bool,
}

/// A related location attached to a diagnostic.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticRelatedInfo {
    pub span: SourceSpan,
    pub message: String,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub file_path: Option<String>,
}

/// Detail a compiler diagnostic carries. Diagnostics produced by this crate
/// itself (mounting, lowering, and linking failures) have none.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DiagnosticDetails {
    pub headline: String,
    pub primary_label: Option<String>,
    pub phase: DiagnosticPhase,
    pub message_highlights: Vec<DiagnosticHighlight>,
    pub annotations: Vec<DiagnosticAnnotation>,
    pub related_info: Vec<DiagnosticRelatedInfo>,
}

/// One diagnostic of a runtime compile.
///
/// `code` is the compiler's diagnostic code (`E0001`, …) or, for failures
/// outside the compiler proper, one of: `E_RUNTIME_REQUEST` (an inconsistent
/// request), `E_RUNTIME_STDLIB` (the host image's stdlib interfaces), `E_RUNTIME_MOUNT`
/// (a package that cannot be mounted), `E_RUNTIME_LOWER` (MIR lowering),
/// `E_RUNTIME_INTERFACE` (encoding the package's artifacts), `E_RUNTIME_LINK`
/// (the MIR link), and `E_RUNTIME_INTERNAL` (a compiler panic caught on a
/// target that unwinds).
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub severity: DiagnosticSeverity,
    pub span: Option<SourceSpan>,
    pub details: Option<Box<DiagnosticDetails>>,
}

impl Diagnostic {
    /// An error with no span or details.
    pub(crate) fn error(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            severity: DiagnosticSeverity::Error,
            span: None,
            details: None,
        }
    }

    /// Whether this diagnostic is an error.
    pub fn is_error(&self) -> bool {
        self.severity == DiagnosticSeverity::Error
    }
}

/// A submitted file's path as the request spelled it: the virtual path with
/// the synthetic `<runtime>` root removed.
pub(crate) fn runtime_relative_virtual_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    normalized
        .strip_prefix(RUNTIME_VIRTUAL_ROOT)
        .map(|path| path.strip_prefix('/').unwrap_or(path))
        .unwrap_or(&normalized)
        .to_string()
}

fn clamp_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn owned_span(db: &ProjectDatabase, span: baml_db::Span) -> Option<SourceSpan> {
    db.file_id_to_path(span.file_id).map(|path| SourceSpan {
        file: runtime_relative_virtual_path(path),
        start: clamp_u32(usize::from(span.range.start())),
        end: clamp_u32(usize::from(span.range.end())),
    })
}

fn highlight_kind(kind: DiagnosticMessageKind) -> DiagnosticHighlightKind {
    match kind {
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Type) => {
            DiagnosticHighlightKind::IdentifierType
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Function) => {
            DiagnosticHighlightKind::IdentifierFunction
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Field) => {
            DiagnosticHighlightKind::IdentifierField
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Variable) => {
            DiagnosticHighlightKind::IdentifierVariable
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::EnumVariant) => {
            DiagnosticHighlightKind::IdentifierEnumVariant
        }
        DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Attribute) => {
            DiagnosticHighlightKind::IdentifierAttribute
        }
        DiagnosticMessageKind::TypeExpression => DiagnosticHighlightKind::TypeExpression,
        DiagnosticMessageKind::Code => DiagnosticHighlightKind::Code,
    }
}

/// Highlights that fall on character boundaries of `text`; others are
/// dropped rather than trusted.
fn owned_highlights(
    text: &str,
    highlights: &[DiagnosticMessageHighlight],
) -> Vec<DiagnosticHighlight> {
    highlights
        .iter()
        .filter_map(|highlight| {
            let start = usize::try_from(highlight.start).ok()?;
            let end = usize::try_from(highlight.end).ok()?;
            if start > end
                || end > text.len()
                || !text.is_char_boundary(start)
                || !text.is_char_boundary(end)
            {
                return None;
            }
            Some(DiagnosticHighlight {
                start: u32::try_from(start).ok()?,
                end: u32::try_from(end).ok()?,
                kind: highlight_kind(highlight.kind),
            })
        })
        .collect()
}

/// Convert a compiler diagnostic into an owned [`Diagnostic`].
pub(crate) fn owned_diagnostic(
    db: &ProjectDatabase,
    diagnostic: &baml_db::baml_compiler_diagnostics::Diagnostic,
) -> Diagnostic {
    let span = diagnostic
        .primary_span()
        .and_then(|span| owned_span(db, span));
    let message_highlights = owned_highlights(&diagnostic.message, &diagnostic.message_highlights);
    let primary_label = diagnostic
        .annotations
        .iter()
        .find(|annotation| annotation.is_primary)
        .and_then(|annotation| annotation.message.clone());
    let annotations = diagnostic
        .annotations
        .iter()
        .filter_map(|annotation| {
            let span = owned_span(db, annotation.span)?;
            let message_highlights = annotation.message.as_deref().map_or_else(Vec::new, |text| {
                owned_highlights(text, &annotation.message_highlights)
            });
            Some(DiagnosticAnnotation {
                span,
                message: annotation.message.clone(),
                message_highlights,
                is_primary: annotation.is_primary,
            })
        })
        .collect();
    let related_info = diagnostic
        .related_info
        .iter()
        .filter_map(|related| {
            let span = owned_span(db, related.span).or_else(|| {
                related.file_path.as_ref().map(|file| SourceSpan {
                    file: file.clone(),
                    start: clamp_u32(usize::from(related.span.range.start())),
                    end: clamp_u32(usize::from(related.span.range.end())),
                })
            })?;
            Some(DiagnosticRelatedInfo {
                span,
                message: related.message.clone(),
                message_highlights: owned_highlights(&related.message, &related.message_highlights),
                file_path: related.file_path.clone(),
            })
        })
        .collect();
    Diagnostic {
        code: diagnostic.code().to_string(),
        message: diagnostic.message_with_primary_label().into_owned(),
        severity: match diagnostic.severity {
            Severity::Error => DiagnosticSeverity::Error,
            Severity::Warning => DiagnosticSeverity::Warning,
            Severity::Info => DiagnosticSeverity::Info,
        },
        span,
        details: Some(Box::new(DiagnosticDetails {
            headline: diagnostic.message.clone(),
            primary_label,
            phase: match diagnostic.phase {
                CompilerPhase::Parse => DiagnosticPhase::Parse,
                CompilerPhase::Hir => DiagnosticPhase::Hir,
                CompilerPhase::Validation => DiagnosticPhase::Validation,
                CompilerPhase::Type => DiagnosticPhase::Type,
            },
            message_highlights,
            annotations,
            related_info,
        })),
    }
}
