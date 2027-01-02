//! Phase parameterization for 2-stage MIR (`PreMir` -> `RuntimeMir`).

use std::fmt;

use super::{BlockId, Operand};
use crate::ids::BcuSpan;

/// BEP-110 local binding kind (1-to-1 with BAML's 4 modes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LocalKind {
    /// Lexical drop & movable anywhere via `AccessMode::Own`.
    Own,
    /// NLL drop, may hold borrows, NEVER movable via `AccessMode::Own`
    /// (can only leave a function via `PreTerm::Lend(LendKind::MoveExclusive)`).
    Exclusive,
    /// Shared borrow — NLL release, no drop.
    Borrow,
    /// Mutable exclusive borrow — NLL release, no drop.
    BorrowMut,
}

/// Mandatory access mode stamped onto every operand in `PreMir` (never `Option`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccessMode {
    Own,
    /// Move-exclusive transfer of a `LocalKind::Exclusive` value into an
    /// `Exclusive`-accepting position (clears source drop flag, preserves `BORROWED`
    /// bit, transfers active loans).
    Exclusive,
    Copy,
    Borrow,
    BorrowMut,
}

/// Type-level MIR compilation phase parameterizing [`super::MirBody`].
pub trait MirPhase: fmt::Debug + Clone + Copy + PartialEq + Eq {
    type Operand: fmt::Debug + Clone + PartialEq;
    type PhaseStmt: fmt::Debug + Clone + PartialEq;
    type PhaseTerm: fmt::Debug + Clone + PartialEq;
    type LocalMeta: fmt::Debug + Clone + PartialEq;
    type Loc: fmt::Debug + Clone + PartialEq;

    fn phase_term_successors(term: &Self::PhaseTerm) -> Vec<BlockId>;
}

/// Finalized runtime MIR stored in `.bcu` modules and consumed by
/// `baml_mir_linker`, `baml_cranelift`, and `baml_wasm`.
///
/// Uses `std::convert::Infallible` for `PhaseStmt` and `PhaseTerm` as a
/// compile-time proof that `borrowck`, NLL `close_borrows`, `BORROWED`
/// marking, and drop elaboration have all completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RuntimeMir;

impl MirPhase for RuntimeMir {
    type Operand = Operand;
    type PhaseStmt = std::convert::Infallible;
    type PhaseTerm = std::convert::Infallible;
    type LocalMeta = ();
    type Loc = Option<BcuSpan>;

    fn phase_term_successors(term: &Self::PhaseTerm) -> Vec<BlockId> {
        match *term {}
    }
}
