//! Span-free borrow-checking diagnostics and rendering to [`Diagnostic`].
//!
//! All diagnostics anchor via AST arena IDs ([`BorrowLocation`]) so whitespace
//! edits cut off in Salsa before MIR lowering.

use baml_base::{SourceFile, Span};
use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, DiagnosticPhase};
use baml_compiler2_ast::{AstSourceMap, ExprId, PatId, StmtId};
use baml_compiler2_hir::body::BodyOwnerId;
use text_size::TextRange;

/// Span-free anchor for a borrow-checker diagnostic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BorrowLocation {
    Expr(ExprId),
    Stmt(StmtId),
    Pat(PatId),
    LambdaCapture(ExprId, usize),
    FunctionHeader,
}

impl From<ExprId> for BorrowLocation {
    fn from(id: ExprId) -> Self {
        Self::Expr(id)
    }
}

impl From<StmtId> for BorrowLocation {
    fn from(id: StmtId) -> Self {
        Self::Stmt(id)
    }
}

impl From<PatId> for BorrowLocation {
    fn from(id: PatId) -> Self {
        Self::Pat(id)
    }
}

/// One span-free borrow-checker diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorrowDiagnostic {
    pub id: DiagnosticId,
    pub location: BorrowLocation,
    pub message: String,
}

impl BorrowDiagnostic {
    pub fn new(
        id: DiagnosticId,
        location: impl Into<BorrowLocation>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            id,
            location: location.into(),
            message: message.into(),
        }
    }

    pub fn resolve_range(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'_>,
        source_map: Option<&AstSourceMap>,
    ) -> TextRange {
        match self.location {
            BorrowLocation::Expr(id) => source_map.map(|sm| sm.expr_span(id)).unwrap_or_default(),
            BorrowLocation::Stmt(id) => source_map.map(|sm| sm.stmt_span(id)).unwrap_or_default(),
            BorrowLocation::Pat(id) => source_map.map(|sm| sm.pattern_span(id)).unwrap_or_default(),
            BorrowLocation::LambdaCapture(expr, idx) => source_map
                .map(|sm| sm.lambda_capture_span(expr, idx))
                .unwrap_or_default(),
            BorrowLocation::FunctionHeader => match owner {
                BodyOwnerId::Function(func_loc) => {
                    baml_compiler2_hir::item_data::function_source_map(db, func_loc).name_span
                }
                BodyOwnerId::Let(let_loc) => {
                    baml_compiler2_hir::item_data::let_source_map(db, let_loc).name_span
                }
                _ => TextRange::default(),
            },
        }
    }

    pub fn render(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        file: SourceFile,
        owner: BodyOwnerId<'_>,
        source_map: Option<&AstSourceMap>,
    ) -> Diagnostic {
        let range = self.resolve_range(db, owner, source_map);
        let span = Span::new(file.file_id(db), range);
        Diagnostic::error(self.id, self.message.clone())
            .with_phase(DiagnosticPhase::Type)
            .with_primary_span(span)
    }
}
