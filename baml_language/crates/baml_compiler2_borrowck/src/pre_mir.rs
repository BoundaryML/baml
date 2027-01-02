//! Phase 1 MIR (`MirBody<PreMir>`) types for pure-CFG borrow checking and
//! Hylo-style `close_borrows`.
//!
//! Every operand carries a mandatory [`AccessMode`] (`Own | Copy | Borrow | BorrowMut`)
//! and real [`Constant`] values (no opaque placeholders).

use baml_base::Name;
use baml_bcu::mir::{
    AccessMode, BlockId, ClosureKind, Constant, Local, LocalKind, MirBody, MirPhase, Place, Rvalue,
};
use baml_compiler2_ast::{CaptureMode, ExprId};
use rustc_hash::FxHashMap;

use crate::{binding_lifetime::BindingLifetimeInfo, diagnostics::BorrowLocation};

/// Phase 1 MIR parameterization for [`MirBody<PreMir>`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PreMir;

impl MirPhase for PreMir {
    type Operand = PreOperand;
    type PhaseStmt = PreStmt;
    type PhaseTerm = PreTerm;
    type LocalMeta = PreLocalMeta;
    type Loc = Option<BorrowLocation>;

    fn phase_term_successors(term: &Self::PhaseTerm) -> Vec<BlockId> {
        match term {
            PreTerm::Lend { .. } => Vec::new(),
        }
    }
}

/// Mandatory-access-mode operand in [`PreMir`].
///
/// Every place operand carries an explicit [`AccessMode`] (`Own | Copy | Borrow | BorrowMut`),
/// never `Option`, and constants carry real [`Constant`] values directly.
#[derive(Debug, Clone, PartialEq)]
pub enum PreOperand {
    Place { mode: AccessMode, place: Place },
    Constant(Constant),
}

impl PreOperand {
    pub fn place_with_mode(mode: AccessMode, place: Place) -> Self {
        Self::Place { mode, place }
    }

    pub fn own(place: Place) -> Self {
        Self::Place {
            mode: AccessMode::Own,
            place,
        }
    }

    pub fn exclusive(place: Place) -> Self {
        Self::Place {
            mode: AccessMode::Exclusive,
            place,
        }
    }

    pub fn copy(place: Place) -> Self {
        Self::Place {
            mode: AccessMode::Copy,
            place,
        }
    }

    pub fn borrow(place: Place) -> Self {
        Self::Place {
            mode: AccessMode::Borrow,
            place,
        }
    }

    pub fn borrow_mut(place: Place) -> Self {
        Self::Place {
            mode: AccessMode::BorrowMut,
            place,
        }
    }

    pub fn constant(constant: Constant) -> Self {
        Self::Constant(constant)
    }

    pub fn place(&self) -> Option<&Place> {
        match self {
            Self::Place { place, .. } => Some(place),
            Self::Constant(_) => None,
        }
    }

    pub fn mode(&self) -> Option<AccessMode> {
        match self {
            Self::Place { mode, .. } => Some(*mode),
            Self::Constant(_) => None,
        }
    }

    pub fn base_local(&self) -> Option<Local> {
        self.place().and_then(Place::base_local)
    }
}

/// One projection segment in a place path (field name or dynamic index wildcard).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PrePathSeg {
    Field(Name),
    Index,
}

/// Per-local ownership and borrow metadata stored directly in [`LocalDecl<PreMir>::meta`](baml_bcu::mir::LocalDecl).
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "orthogonal per-local ownership and borrow metadata flags"
)]
pub struct PreLocalMeta {
    pub kind: LocalKind,
    pub decl_seq: u32,
    pub is_param: bool,
    pub is_global: bool,
    pub is_last_self: bool,
    pub is_non_escaping_once: bool,
    pub is_frozen_own: bool,
    pub is_copy: bool,
    pub may_drop: bool,
    pub is_mut_binding: bool,
    pub is_loop_iter: bool,
    pub is_lends_temp: bool,
    pub is_synthetic_temp: bool,
    pub is_match_scrutinee: bool,
    pub is_place_alias: bool,
    pub owns_fresh: bool,
    pub scope_depth: u32,
    pub allowed_mut_paths: Option<Vec<Vec<PrePathSeg>>>,
}

impl PreLocalMeta {
    /// Builder for a compiler-generated temporary local.
    pub fn temp(kind: LocalKind, decl_seq: u32, is_copy: bool, may_drop: bool) -> Self {
        Self {
            kind,
            decl_seq,
            is_param: false,
            is_global: false,
            is_last_self: false,
            is_non_escaping_once: false,
            is_frozen_own: false,
            is_copy,
            may_drop,
            is_mut_binding: kind == LocalKind::BorrowMut,
            is_loop_iter: false,
            is_lends_temp: false,
            is_synthetic_temp: true,
            is_match_scrutinee: false,
            is_place_alias: false,
            owns_fresh: false,
            scope_depth: 0,
            allowed_mut_paths: None,
        }
    }

    /// Builder for a user-declared local binding.
    pub fn binding(
        kind: LocalKind,
        decl_seq: u32,
        is_copy: bool,
        may_drop: bool,
        scope_depth: u32,
    ) -> Self {
        Self {
            kind,
            decl_seq,
            is_param: false,
            is_global: false,
            is_last_self: false,
            is_non_escaping_once: false,
            is_frozen_own: false,
            is_copy,
            may_drop,
            is_mut_binding: kind == LocalKind::BorrowMut,
            is_loop_iter: false,
            is_lends_temp: false,
            is_synthetic_temp: false,
            is_match_scrutinee: false,
            is_place_alias: false,
            owns_fresh: false,
            scope_depth,
            allowed_mut_paths: None,
        }
    }

    /// Builder for a function parameter local.
    pub fn param(kind: LocalKind, decl_seq: u32, is_copy: bool, may_drop: bool) -> Self {
        Self {
            kind,
            decl_seq,
            is_param: true,
            is_global: false,
            is_last_self: false,
            is_non_escaping_once: false,
            is_frozen_own: false,
            is_copy,
            may_drop,
            is_mut_binding: kind == LocalKind::BorrowMut,
            is_loop_iter: false,
            is_lends_temp: false,
            is_synthetic_temp: false,
            is_match_scrutinee: false,
            is_place_alias: false,
            owns_fresh: false,
            scope_depth: 0,
            allowed_mut_paths: None,
        }
    }

    /// Builder for a read-only global view local.
    pub fn global(decl_seq: u32, is_copy: bool) -> Self {
        Self {
            kind: LocalKind::Borrow,
            decl_seq,
            is_param: false,
            is_global: true,
            is_last_self: false,
            is_non_escaping_once: false,
            is_frozen_own: false,
            is_copy,
            may_drop: false,
            is_mut_binding: false,
            is_loop_iter: false,
            is_lends_temp: false,
            is_synthetic_temp: false,
            is_match_scrutinee: false,
            is_place_alias: false,
            owns_fresh: false,
            scope_depth: 0,
            allowed_mut_paths: None,
        }
    }

    /// Returns true if `segments` is allowed for mutation under closure `|mut ...|` restrictions.
    pub fn is_path_allowed(&self, segments: &[PrePathSeg]) -> bool {
        self.allowed_mut_paths
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|prefix| segments.starts_with(prefix)))
    }
}

/// Ownership mode of an aggregate construction in [`PreMir`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConstructKind {
    Own,
    Exclusive,
}

/// How a `lend <expr>` terminator transfers its result out of the function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LendKind {
    Borrow(Place),
    MoveExclusive(Local),
}

/// One captured operand on a [`PreStmt::ClosureBody`].
#[derive(Debug, Clone, PartialEq)]
pub struct PreCapture {
    pub mode: CaptureMode,
    pub operand: PreOperand,
    pub path_segments: Vec<PrePathSeg>,
    pub loc: Option<BorrowLocation>,
}

/// Phase-specific statements in [`PreMir`], elaborated away when finalizing to `RuntimeMir`.
#[derive(Debug, Clone, PartialEq)]
pub enum PreStmt {
    /// Construct an aggregate/list/map/tuple as either `Own` or `Exclusive` view.
    Construct {
        dest: Place,
        kind: ConstructKind,
        rvalue: Rvalue<PreMir>,
        has_mut_struct_field: bool,
    },
    /// Destructure a scrutinee into pattern bindings (discarding uncaptured places).
    Destructure {
        scrutinee: PreOperand,
        bindings: Vec<Local>,
        discarded_places: Vec<Place>,
    },
    /// Begin a borrow binding or `lends` temporary from one or more source operands.
    BeginBorrow {
        dest: Local,
        sources: Vec<PreOperand>,
        is_mut: bool,
        is_lends_result: bool,
    },
    /// End a borrow's live range (inserted by Stage 2 `close_borrows`).
    EndBorrow { local: Local },
    /// Drop an `Exclusive` or `lends`-result binding if runtime `BORROWED == 0`
    /// (inserted by Stage 2 `close_borrows`).
    DropIfOwned { local: Local },
    /// Drop an `Own` local (explicit `drop x;` from Stage 1, or lexical drop inserted by Stage 2).
    DropLocal { local: Local },
    /// Mark local storage initialized / ready for assignment.
    InitLocal { local: Local },
    /// Mark lexical scope exit for `local` (emitted by Stage 1 for escape checks and lexical drops).
    StorageDead { local: Local },
    /// Register a `defer` block with its pinned locals and sub-body.
    DeferRegister {
        defer_id: u32,
        pinned_locals: Vec<Local>,
        body: Box<MirBody<PreMir>>,
    },
    /// Unregister a `defer` block when leaving its lexical scope.
    DeferExit { defer_id: u32 },
    /// Enter a structured concurrency `scope`.
    ScopeEnter { scope_id: u32, tasks_local: Local },
    /// Exit a structured concurrency `scope`, releasing all `LoanHolder::Scope(scope_id)` loans.
    ScopeExit { scope_id: u32 },
    /// Compile-time `binding_lifetime(...)` query (NEVER counts as a use in `close_borrows`).
    BindingLifetime {
        dest: Place,
        expr: ExprId,
        target: Option<Place>,
        is_global: bool,
        global_name: Option<Name>,
    },
    /// Nested closure / `spawn` / `global_spawn` body with captures.
    ClosureBody {
        lambda_idx: usize,
        dest: Place,
        captures: Vec<PreCapture>,
        declared_kind: Option<ClosureKind>,
        is_non_escaping: bool,
        is_spawn: bool,
        is_global_spawn: bool,
        body: Box<MirBody<PreMir>>,
    },
    /// Stamp dynamic call argument ownership mark directly from `src`'s mandatory [`AccessMode`].
    MarkDynamicArg { dest: Place, src: PreOperand },
    /// Record borrow loans attached to a `lends` call result.
    LendsCheck {
        dest: Local,
        call_args: Vec<(PreOperand, bool)>,
        from_unnamed_non_lends: bool,
    },
    /// Surface-syntax ownership error detected in Stage 1 AST lowering and reported in Stage 2.
    SurfaceError {
        id: baml_compiler_diagnostics::DiagnosticId,
        message: String,
    },
}

/// Phase-specific terminators in [`PreMir`].
#[derive(Debug, Clone, PartialEq)]
pub enum PreTerm {
    Lend { kind: LendKind, value: PreOperand },
}

/// Type-state wrapper proving that a [`MirBody<PreMir>`] has passed both
/// `close_borrows` and ownership/borrow checking.
#[derive(Debug, Clone, PartialEq)]
pub struct CheckedPreMir {
    body: MirBody<PreMir>,
    pub binding_lifetimes: FxHashMap<ExprId, BindingLifetimeInfo>,
}

impl CheckedPreMir {
    pub(crate) fn new(
        body: MirBody<PreMir>,
        binding_lifetimes: FxHashMap<ExprId, BindingLifetimeInfo>,
    ) -> Self {
        Self {
            body,
            binding_lifetimes,
        }
    }

    pub fn body(&self) -> &MirBody<PreMir> {
        &self.body
    }

    pub fn into_body(self) -> MirBody<PreMir> {
        self.body
    }

    pub fn into_parts(self) -> (MirBody<PreMir>, FxHashMap<ExprId, BindingLifetimeInfo>) {
        (self.body, self.binding_lifetimes)
    }
}
