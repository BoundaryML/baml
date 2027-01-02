//! Pure-CFG ownership and borrow checker for BAML (`baml_compiler2_borrowck`).
//!
//! Operates exclusively over Phase 1 MIR ([`MirBody<PreMir>`](baml_bcu::mir::MirBody))
//! with zero AST walking:
//! 1. [`close_borrows::close_borrows`] — Hylo `Module+CloseBorrows.swift`-style CFG
//!    borrow closure, inserting [`PreStmt::EndBorrow`] and [`PreStmt::DropIfOwned`]
//!    at every exact CFG upper boundary.
//! 2. [`check_and_close_borrows`] — forward abstract interpretation over the
//!    borrow-closed CFG verifying every BEP-110 ownership, borrowing, lending
//!    (`lends`), `defer`, `drop`, closure capture, `scope`/`spawn`/`global_spawn`,
//!    `binding_lifetime`, and inline MIR (`//baml:trust_me_bro`) invariant, and
//!    inserting explicit lexical [`PreStmt::DropLocal`] statements.

mod binding_lifetime;
mod check;
pub mod close_borrows;
mod ctx;
mod diagnostics;
mod pre_mir;

use baml_base::SourceFile;
use baml_compiler_diagnostics::Diagnostic;
pub use baml_compiler_diagnostics::DiagnosticId;
use baml_compiler2_ast::ExprId;
use baml_compiler2_hir::body::BodyOwnerId;
use rustc_hash::FxHashMap;

pub use crate::{
    binding_lifetime::{BindingLevel, BindingLifetimeInfo},
    check::check_and_close_borrows,
    ctx::{BorrowCheckCtx, CallSigInfo, ElemMeta, FieldMeta, LendsClauseInfo, LendsPlaceInfo},
    diagnostics::{BorrowDiagnostic, BorrowLocation},
    pre_mir::{
        CheckedPreMir, ConstructKind, LendKind, PreCapture, PreLocalMeta, PreMir, PreOperand,
        PrePathSeg, PreStmt, PreTerm,
    },
};

/// Span-free, Salsa-comparable summary of borrow checking a single body.
///
/// Anchors diagnostics via AST arena IDs ([`BorrowLocation`]) so whitespace-only
/// edits cut off cleanly in Salsa before MIR lowering.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BorrowCheckSummary {
    /// Ownership and borrow diagnostics anchored by AST arena IDs.
    pub diagnostics: Vec<BorrowDiagnostic>,
    /// Computed `binding_lifetime` answers keyed by expression ID.
    pub binding_lifetimes: FxHashMap<ExprId, BindingLifetimeInfo>,
}

impl BorrowCheckSummary {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_checked(checked: &CheckedPreMir, diagnostics: Vec<BorrowDiagnostic>) -> Self {
        Self {
            diagnostics,
            binding_lifetimes: checked.binding_lifetimes.clone(),
        }
    }

    pub fn has_errors(&self) -> bool {
        !self.diagnostics.is_empty()
    }
}

/// Render all diagnostics in `summary` to spanned [`Diagnostic`]s for `file`.
pub fn render_borrow_diagnostics(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    owner: BodyOwnerId<'_>,
    summary: &BorrowCheckSummary,
) -> Vec<Diagnostic> {
    if summary.diagnostics.is_empty() {
        return Vec::new();
    }
    let source_map = baml_compiler2_hir::body::body_source_map(db, owner);
    summary
        .diagnostics
        .iter()
        .map(|d| d.render(db, file, owner, source_map))
        .collect()
}
