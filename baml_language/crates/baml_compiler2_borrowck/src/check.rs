//! Pure-CFG forward abstract interpretation for BAML ownership and borrow checking.
//!
//! Runs directly over a borrow-closed [`MirBody<PreMir>`] (after [`close_borrows`]),
//! with ZERO AST walking, ZERO AST body access, and ZERO side-tables:
//! 1. Computes converged per-block abstract entry states via RPO forward worklist fixpoint
//!    (emitting no diagnostics during convergence).
//! 2. Runs one deterministic verification pass in RPO order to emit exact
//!    [`BorrowDiagnostic`]s, record [`BindingLifetimeInfo`]s, dry-run `defer` bodies
//!    under active lent loans at [`PreTerm::Lend`], audit inline MIR (`//baml:trust_me_bro`),
//!    and collect exact lexical [`PreStmt::DropLocal`] insertion points.
//! 3. Materializes lexical [`PreStmt::DropLocal`] statements into `MirBody<PreMir>` and
//!    returns [`CheckedPreMir`].

use baml_base::Name;
use baml_bcu::mir::{
    AccessMode, BlockId, CallHeapOp, ClosureKind, DynamicCallKind, FallibleHeapOp, InlineHeapOp,
    Local, LocalKind, MirBody, Place, PureHeapOp, Rvalue, Statement, StatementKind, Terminator,
    cfg,
};
use baml_compiler_diagnostics::DiagnosticId;
use baml_compiler2_ast::{CaptureMode, ExprId};
use baml_words::{
    BORROW, DROP, DROP_INTERFACE, DROP_METHOD, GLOBAL_SPAWN, LAST, LEND, LENDS, MUT, OWN, SCOPE,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    binding_lifetime::{BindingLevel, BindingLifetimeInfo},
    close_borrows::close_borrows,
    ctx::BorrowCheckCtx,
    diagnostics::{BorrowDiagnostic, BorrowLocation},
    pre_mir::{
        CheckedPreMir, ConstructKind, LendKind, PreMir, PreOperand, PrePathSeg, PreStmt, PreTerm,
    },
};

/// Lifecycle status of a tracked local in the forward CFG lattice.
///
/// Monotone join order: `Live < Uninit < Dead < Dropped < Moved`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VarStatus {
    Live,
    Uninit,
    Dead,
    Dropped,
    Moved(String),
}

impl VarStatus {
    fn rank(&self) -> u8 {
        match self {
            Self::Live => 0,
            Self::Uninit => 1,
            Self::Dead => 2,
            Self::Dropped => 3,
            Self::Moved(_) => 4,
        }
    }

    fn join(&self, other: &Self) -> Self {
        if self == other {
            return self.clone();
        }
        if self.rank() >= other.rank() {
            self.clone()
        } else {
            other.clone()
        }
    }

    fn dead_reason(&self) -> String {
        match self {
            Self::Moved(why) if !why.is_empty() => why.clone(),
            Self::Moved(_) => "was given away".to_string(),
            Self::Dropped => "was dropped".to_string(),
            Self::Dead => "is no longer in scope".to_string(),
            Self::Uninit => "is not initialized".to_string(),
            Self::Live => String::new(),
        }
    }
}

/// Canonical place path rooted at a `Local`.
///
/// `segments` is truncated at and including the first [`PrePathSeg::Index`] because
/// distinct dynamic indices cannot be statically disambiguated; `full_segments`
/// retains every projection for diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PlacePath {
    root: Local,
    segments: Vec<PrePathSeg>,
    full_segments: Vec<PrePathSeg>,
}

impl PlacePath {
    fn root(root: Local) -> Self {
        Self {
            root,
            segments: Vec::new(),
            full_segments: Vec::new(),
        }
    }

    fn push_field(&self, field: Name) -> Self {
        let mut segments = self.segments.clone();
        if segments.last() != Some(&PrePathSeg::Index) {
            segments.push(PrePathSeg::Field(field.clone()));
        }
        let mut full_segments = self.full_segments.clone();
        full_segments.push(PrePathSeg::Field(field));
        Self {
            root: self.root,
            segments,
            full_segments,
        }
    }

    fn push_index(&self) -> Self {
        let mut segments = self.segments.clone();
        if segments.last() != Some(&PrePathSeg::Index) {
            segments.push(PrePathSeg::Index);
        }
        let mut full_segments = self.full_segments.clone();
        full_segments.push(PrePathSeg::Index);
        Self {
            root: self.root,
            segments,
            full_segments,
        }
    }

    fn overlap(&self, other: &Self) -> bool {
        if self.root != other.root {
            return false;
        }
        for (a, b) in self.segments.iter().zip(&other.segments) {
            if *a == PrePathSeg::Index || *b == PrePathSeg::Index {
                return true;
            }
            if a != b {
                return false;
            }
        }
        true
    }

    fn is_prefix_of(&self, other: &Self) -> bool {
        if self.root != other.root || self.segments.len() > other.segments.len() {
            return false;
        }
        self.segments
            .iter()
            .zip(&other.segments)
            .all(|(a, b)| a == b)
    }

    fn display_name(&self, root_name: &str) -> String {
        let mut out = root_name.to_string();
        for seg in &self.full_segments {
            if let PrePathSeg::Field(f) = seg {
                out.push('.');
                out.push_str(f.as_str());
            }
        }
        out
    }

    fn display_depends_on(&self, root_name: &str) -> String {
        let mut out = root_name.to_string();
        for seg in &self.segments {
            match seg {
                PrePathSeg::Field(f) => {
                    out.push('.');
                    out.push_str(f.as_str());
                }
                PrePathSeg::Index => out.push_str("[..]"),
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LoanHolder {
    Binding(Local),
    Scope(u32),
    View(u32),
    Temp(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LoanKey {
    root: Local,
    segments: Vec<PrePathSeg>,
    is_mut: bool,
    holder: LoanHolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Loan {
    path: PlacePath,
    is_mut: bool,
    holder: LoanHolder,
    what: String,
}

impl Loan {
    fn key(&self) -> LoanKey {
        LoanKey {
            root: self.path.root,
            segments: self.path.segments.clone(),
            is_mut: self.is_mut,
            holder: self.holder,
        }
    }
}

/// Value origin lattice for inline MIR (`//baml:trust_me_bro`) soundness auditing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineOrigin {
    Fresh,
    MarkedBorrowed,
    UnmarkedBorrow { from_field_copy: bool },
}

impl InlineOrigin {
    fn join(self, other: Self) -> Self {
        match (self, other) {
            (
                Self::UnmarkedBorrow {
                    from_field_copy: f1,
                },
                Self::UnmarkedBorrow {
                    from_field_copy: f2,
                },
            ) => Self::UnmarkedBorrow {
                from_field_copy: f1 || f2,
            },
            (u @ Self::UnmarkedBorrow { .. }, _) | (_, u @ Self::UnmarkedBorrow { .. }) => u,
            (Self::MarkedBorrowed, _) | (_, Self::MarkedBorrowed) => Self::MarkedBorrowed,
            (Self::Fresh, Self::Fresh) => Self::Fresh,
        }
    }
}

/// Forward abstract state at a CFG point.
#[derive(Debug, Clone, PartialEq, Eq)]
struct BlockState {
    status: Vec<VarStatus>,
    /// True if a local has been initialized on at least one CFG path reaching
    /// this point since its most recent `InitLocal` / `StorageDead`.
    maybe_init: Vec<bool>,
    loans: Vec<Loan>,
    /// Active registered defers: `(defer_id, block_id, stmt_idx, defining_unwind)`.
    active_defers: Vec<(u32, BlockId, usize, Option<BlockId>)>,
    /// Locals pinned by active defers: `(defer_id, pinned_locals)`.
    pinned_defers: Vec<(u32, Vec<Local>)>,
    /// Active structured-concurrency scopes: `(scope_id, scope_depth, defining_unwind)`.
    active_scopes: Vec<(u32, u32, Option<BlockId>)>,
    /// Value origin per local (used when `ctx.is_inline_mir()`).
    inline_origins: Vec<InlineOrigin>,
}

impl BlockState {
    fn entry(body: &MirBody<PreMir>, ctx: &dyn BorrowCheckCtx) -> Self {
        let n = body.locals.len();
        let mut status = Vec::with_capacity(n);
        let mut maybe_init = Vec::with_capacity(n);
        let mut inline_origins = Vec::with_capacity(n);
        for (idx, decl) in body.locals.iter().enumerate() {
            let is_live = idx != 0 && (decl.meta.is_param || decl.meta.is_global);
            let st = if is_live {
                VarStatus::Live
            } else {
                VarStatus::Uninit
            };
            status.push(st);
            maybe_init.push(is_live);

            let origin = if ctx.is_inline_mir()
                && idx != 0
                && decl.meta.is_param
                && !decl.meta.is_copy
                && matches!(decl.meta.kind, LocalKind::Borrow | LocalKind::BorrowMut)
            {
                InlineOrigin::UnmarkedBorrow {
                    from_field_copy: false,
                }
            } else {
                InlineOrigin::Fresh
            };
            inline_origins.push(origin);
        }
        Self {
            status,
            maybe_init,
            loans: Vec::new(),
            active_defers: Vec::new(),
            pinned_defers: Vec::new(),
            active_scopes: Vec::new(),
            inline_origins,
        }
    }

    fn mark_live(&mut self, local: Local) {
        if let Some(slot) = self.status.get_mut(local.0) {
            *slot = VarStatus::Live;
        }
        if let Some(init) = self.maybe_init.get_mut(local.0) {
            *init = true;
        }
    }

    fn is_pinned_by_defer(&self, local: Local) -> bool {
        self.pinned_defers
            .iter()
            .any(|(_, locals)| locals.contains(&local))
    }

    fn add_loan(&mut self, loan: Loan) {
        let key = loan.key();
        if !self.loans.iter().any(|existing| existing.key() == key) {
            self.loans.push(loan);
        }
    }

    fn release_holder(&mut self, holder: LoanHolder) {
        self.loans.retain(|l| l.holder != holder);
    }

    /// Join `incoming` into `self`. Returns `true` if `self` changed.
    fn join_from(&mut self, incoming: &Self) -> bool {
        let mut changed = false;

        for (cur, inc) in self.status.iter_mut().zip(&incoming.status) {
            let joined = cur.join(inc);
            if *cur != joined {
                *cur = joined;
                changed = true;
            }
        }
        for (cur, &inc) in self.maybe_init.iter_mut().zip(&incoming.maybe_init) {
            if inc && !*cur {
                *cur = true;
                changed = true;
            }
        }

        let is_dead_holder = |status: &[VarStatus], holder: LoanHolder| -> bool {
            matches!(
                holder,
                LoanHolder::Binding(h)
                    if matches!(status.get(h.0), Some(VarStatus::Dead | VarStatus::Dropped))
            )
        };

        let before_len = self.loans.len();
        let status_ref = &self.status;
        self.loans.retain(|l| !is_dead_holder(status_ref, l.holder));
        if self.loans.len() != before_len {
            changed = true;
        }

        let mut existing: FxHashSet<LoanKey> = self.loans.iter().map(Loan::key).collect();
        for loan in &incoming.loans {
            if is_dead_holder(&self.status, loan.holder) {
                continue;
            }
            if existing.insert(loan.key()) {
                self.loans.push(loan.clone());
                changed = true;
            }
        }

        for entry in &incoming.active_defers {
            if !self.active_defers.contains(entry) {
                self.active_defers.push(*entry);
                changed = true;
            }
        }
        for entry in &incoming.pinned_defers {
            if !self.pinned_defers.iter().any(|(id, _)| *id == entry.0) {
                self.pinned_defers.push(entry.clone());
                changed = true;
            }
        }
        for entry in &incoming.active_scopes {
            if !self.active_scopes.contains(entry) {
                self.active_scopes.push(*entry);
                changed = true;
            }
        }

        for (cur, &inc) in self.inline_origins.iter_mut().zip(&incoming.inline_origins) {
            let joined = cur.join(inc);
            if *cur != joined {
                *cur = joined;
                changed = true;
            }
        }

        changed
    }
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "orthogonal resolved place attributes"
)]
struct ResolvedPlace {
    root: Local,
    path: PlacePath,
    is_frozen: bool,
    is_copy: bool,
    is_index: bool,
    is_drop_class: bool,
}

fn local_display_name(body: &MirBody<PreMir>, local: Local) -> String {
    body.locals
        .get(local.0)
        .and_then(|d| d.name.as_ref())
        .map_or_else(|| format!("_{}", local.0), |n| n.as_str().to_string())
}

fn resolve_place(
    body: &MirBody<PreMir>,
    ctx: &dyn BorrowCheckCtx,
    place: &Place,
) -> Option<ResolvedPlace> {
    fn walk(
        body: &MirBody<PreMir>,
        ctx: &dyn BorrowCheckCtx,
        place: &Place,
    ) -> Option<ResolvedPlace> {
        match place {
            Place::Local(l) => {
                let decl = body.locals.get(l.0)?;
                Some(ResolvedPlace {
                    root: *l,
                    path: PlacePath::root(*l),
                    is_frozen: false,
                    is_copy: decl.meta.is_copy,
                    is_index: false,
                    is_drop_class: ctx.local_is_drop_class(*l),
                })
            }
            Place::Deref(cell) => {
                let l = match cell {
                    baml_bcu::mir::CellId::Local(l) => *l,
                    baml_bcu::mir::CellId::Capture(idx) => ctx.capture_local(*idx)?,
                };
                let decl = body.locals.get(l.0)?;
                Some(ResolvedPlace {
                    root: l,
                    path: PlacePath::root(l),
                    is_frozen: false,
                    is_copy: decl.meta.is_copy,
                    is_index: false,
                    is_drop_class: ctx.local_is_drop_class(l),
                })
            }
            Place::Capture(idx) => {
                let l = ctx.capture_local(*idx)?;
                let decl = body.locals.get(l.0)?;
                Some(ResolvedPlace {
                    root: l,
                    path: PlacePath::root(l),
                    is_frozen: false,
                    is_copy: decl.meta.is_copy,
                    is_index: false,
                    is_drop_class: ctx.local_is_drop_class(l),
                })
            }
            Place::Field { base, .. } => {
                let mut res = walk(body, ctx, base)?;
                let fm = ctx.field_meta(place);
                res.path = res.path.push_field(fm.name);
                res.is_frozen = res.is_frozen || !fm.is_mut;
                res.is_copy = fm.is_copy;
                res.is_drop_class = fm.is_drop_class;
                Some(res)
            }
            Place::Index { base, .. } => {
                let mut res = walk(body, ctx, base)?;
                let em = ctx.elem_meta(place);
                res.path = res.path.push_index();
                res.is_copy = em.is_copy;
                res.is_index = true;
                res.is_drop_class = false;
                Some(res)
            }
        }
    }

    walk(body, ctx, place)
}

fn term_destination_local(term: &Terminator<PreMir>) -> Option<Local> {
    let place = match term {
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::CallDynamic { destination, .. }
        | Terminator::HeapCall { destination, .. }
        | Terminator::Await { destination, .. } => destination,
        Terminator::Spawn { future, .. } => future,
        Terminator::NarrowBind { destination, .. } => return Some(*destination),
        _ => return None,
    };
    match place {
        Place::Local(l) | Place::Deref(baml_bcu::mir::CellId::Local(l)) => Some(*l),
        _ => None,
    }
}

fn collect_index_locals(place: &Place, out: &mut Vec<Local>) {
    match place {
        Place::Index { base, index, .. } => {
            collect_index_locals(base, out);
            out.push(*index);
        }
        Place::Field { base, .. } => collect_index_locals(base, out),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => {}
    }
}

fn collect_rvalue_operands<'a>(rv: &'a Rvalue<PreMir>, out: &mut Vec<&'a PreOperand>) {
    match rv {
        Rvalue::Use(op)
        | Rvalue::Narrow(op)
        | Rvalue::Widen(op)
        | Rvalue::UnaryOp { operand: op, .. }
        | Rvalue::Convert { operand: op, .. }
        | Rvalue::IsType { operand: op, .. }
        | Rvalue::IsTypeTag { operand: op, .. }
        | Rvalue::SatisfiesBound { ty: op, .. }
        | Rvalue::MakeBoundMethod { receiver: op, .. }
        | Rvalue::MakeVirtualBoundMethod { receiver: op, .. }
        | Rvalue::VirtualFieldAccess { receiver: op, .. }
        | Rvalue::MakeGenericFunctionFromValue { value: op, .. } => out.push(op),
        Rvalue::BinaryOp { left, right, .. } => {
            out.push(left);
            out.push(right);
        }
        Rvalue::ConcatStrings(ops)
        | Rvalue::Array(_, ops)
        | Rvalue::Aggregate { fields: ops, .. }
        | Rvalue::MakeClosure { captures: ops, .. }
        | Rvalue::MakeVirtualFunction { type_args: ops, .. }
        | Rvalue::Heap { args: ops, .. } => out.extend(ops.iter()),
        Rvalue::Map(_, _, entries) => {
            for (k, v) in entries {
                out.push(k);
                out.push(v);
            }
        }
        Rvalue::IsOmitted(_)
        | Rvalue::Take(_)
        | Rvalue::Discriminant(_)
        | Rvalue::TypeTag(_)
        | Rvalue::Len(_)
        | Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::Site(_)
        | Rvalue::PackageConst(_) => {}
    }
}

fn collect_rvalue_read_places<'a>(rv: &'a Rvalue<PreMir>, out: &mut Vec<&'a Place>) {
    if let Rvalue::IsOmitted(p)
    | Rvalue::Take(p)
    | Rvalue::Discriminant(p)
    | Rvalue::TypeTag(p)
    | Rvalue::Len(p) = rv
    {
        out.push(p);
    }
}

fn inline_heap_return_origin(op: InlineHeapOp) -> InlineOrigin {
    match op {
        InlineHeapOp::Pure(PureHeapOp::MarkBorrowed) => InlineOrigin::MarkedBorrowed,
        InlineHeapOp::Pure(PureHeapOp::ArrayAt) => InlineOrigin::UnmarkedBorrow {
            from_field_copy: false,
        },
        InlineHeapOp::Pure(PureHeapOp::ClearBorrowed) => InlineOrigin::Fresh,
        _ => InlineOrigin::Fresh,
    }
}

fn call_heap_return_origin(op: CallHeapOp) -> InlineOrigin {
    match op {
        CallHeapOp::Fallible(
            FallibleHeapOp::MapGet | FallibleHeapOp::MapIndex | FallibleHeapOp::MapGetOrInsert,
        ) => InlineOrigin::UnmarkedBorrow {
            from_field_copy: false,
        },
        _ => InlineOrigin::Fresh,
    }
}

fn is_immediately_marked_borrowed(
    stmts: &[Statement<PreMir>],
    after_idx: usize,
    local: Local,
) -> bool {
    let Some(next) = stmts.get(after_idx + 1) else {
        return false;
    };
    match &next.kind {
        StatementKind::Assign {
            value:
                Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
                    args,
                },
            ..
        } => {
            args.len() == 1
                && matches!(
                    &args[0],
                    PreOperand::Place {
                        place: Place::Local(l),
                        ..
                    } if *l == local
                )
        }
        StatementKind::Phase(PreStmt::BeginBorrow {
            sources,
            is_lends_result: true,
            ..
        }) => sources.iter().any(|s| s.base_local() == Some(local)),
        _ => false,
    }
}

struct DropPlan {
    drop_before_stmt: Vec<FxHashMap<usize, Vec<Local>>>,
    drop_before_term: Vec<Vec<Local>>,
    /// Nested drop plans keyed by `(block_idx, stmt_idx)` for `ClosureBody` / `DeferRegister`.
    nested: FxHashMap<(usize, usize), DropPlan>,
}

impl DropPlan {
    fn merge_from(&mut self, other: DropPlan) {
        for (dst, src) in self.drop_before_stmt.iter_mut().zip(other.drop_before_stmt) {
            for (stmt_idx, locals) in src {
                let entry = dst.entry(stmt_idx).or_default();
                for l in locals {
                    if !entry.contains(&l) {
                        entry.push(l);
                    }
                }
            }
        }
        for (dst, src) in self.drop_before_term.iter_mut().zip(other.drop_before_term) {
            for l in src {
                if !dst.contains(&l) {
                    dst.push(l);
                }
            }
        }
        for (key, child_plan) in other.nested {
            match self.nested.entry(key) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    e.get_mut().merge_from(child_plan);
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(child_plan);
                }
            }
        }
    }
}

struct Checker<'a> {
    body: &'a MirBody<PreMir>,
    ctx: &'a dyn BorrowCheckCtx,
    diagnostics: Vec<BorrowDiagnostic>,
    binding_lifetimes: FxHashMap<ExprId, BindingLifetimeInfo>,
    next_holder_id: u32,
    emit_diags: bool,
    is_defer: bool,
    /// If set, loan conflicts with this holder emit [`DiagnosticId::DeferInLendConflict`].
    lend_dry_run_holder: Option<LoanHolder>,
    /// Collected lexical `DropLocal` insertions before `StorageDead` at `(block_idx, stmt_idx)`.
    drop_before_stmt: Vec<FxHashMap<usize, Vec<Local>>>,
    /// Collected lexical `DropLocal` insertions before exit terminators at `block_idx`.
    drop_before_term: Vec<Vec<Local>>,
    /// Collected drop plans for nested `ClosureBody` / `DeferRegister` sub-bodies.
    nested_drops: FxHashMap<(usize, usize), DropPlan>,
    /// Synthetic temps initialized by a `PreStmt::ClosureBody` (so passing a borrowing
    /// lambda by `AccessMode::Own` emits `OwnValueContainsBorrow`, while non-closure
    /// temps such as `lends` iterables do not).
    closure_temps: FxHashSet<Local>,
}

struct CheckOutput {
    diagnostics: Vec<BorrowDiagnostic>,
    binding_lifetimes: FxHashMap<ExprId, BindingLifetimeInfo>,
    drop_plan: DropPlan,
}

impl<'a> Checker<'a> {
    fn new(body: &'a MirBody<PreMir>, ctx: &'a dyn BorrowCheckCtx) -> Self {
        let n_blocks = body.blocks.len();
        let mut closure_temps = FxHashSet::default();
        for bb in &body.blocks {
            for stmt in &bb.statements {
                match &stmt.kind {
                    StatementKind::Phase(PreStmt::ClosureBody {
                        dest: Place::Local(d),
                        ..
                    })
                    | StatementKind::Assign {
                        destination: Place::Local(d),
                        value:
                            Rvalue::MakeBoundMethod { .. } | Rvalue::MakeVirtualBoundMethod { .. },
                    } if body
                        .locals
                        .get(d.0)
                        .is_some_and(|decl| decl.meta.is_synthetic_temp) =>
                    {
                        closure_temps.insert(*d);
                    }
                    StatementKind::Assign {
                        destination: Place::Local(d),
                        value: Rvalue::MakeGenericFunctionFromValue { value: op, .. },
                    } if op
                        .base_local()
                        .is_some_and(|src| closure_temps.contains(&src))
                        && body
                            .locals
                            .get(d.0)
                            .is_some_and(|decl| decl.meta.is_synthetic_temp) =>
                    {
                        closure_temps.insert(*d);
                    }
                    _ => {}
                }
            }
        }
        Self {
            body,
            ctx,
            diagnostics: Vec::new(),
            binding_lifetimes: FxHashMap::default(),
            next_holder_id: 1,
            emit_diags: false,
            is_defer: false,
            lend_dry_run_holder: None,
            drop_before_stmt: vec![FxHashMap::default(); n_blocks],
            drop_before_term: vec![Vec::new(); n_blocks],
            nested_drops: FxHashMap::default(),
            closure_temps,
        }
    }

    fn alloc_holder_id(&mut self) -> u32 {
        let id = self.next_holder_id;
        self.next_holder_id += 1;
        id
    }

    fn emit(&mut self, id: DiagnosticId, loc: BorrowLocation, message: impl Into<String>) {
        if self.emit_diags {
            let msg = message.into();
            if !self
                .diagnostics
                .iter()
                .any(|d| d.id == id && d.location == loc && d.message == msg)
            {
                self.diagnostics.push(BorrowDiagnostic::new(id, loc, msg));
            }
        }
    }

    fn loc_or_header(loc: Option<BorrowLocation>) -> BorrowLocation {
        loc.unwrap_or(BorrowLocation::FunctionHeader)
    }

    fn check_live(&mut self, state: &BlockState, local: Local, loc: BorrowLocation) -> bool {
        let Some(decl) = self.body.locals.get(local.0) else {
            return true;
        };
        let status = &state.status[local.0];
        match status {
            VarStatus::Live => true,
            VarStatus::Uninit => {
                // Allow reading synthetic temps / `_0` without spurious uninit noise.
                decl.meta.is_synthetic_temp || local.0 == 0
            }
            VarStatus::Dropped => {
                let name = local_display_name(self.body, local);
                self.emit(
                    DiagnosticId::UseAfterDrop,
                    loc,
                    format!("`{name}` {}", status.dead_reason()),
                );
                false
            }
            VarStatus::Moved(_) => {
                let name = local_display_name(self.body, local);
                self.emit(
                    DiagnosticId::UseAfterMove,
                    loc,
                    format!("`{name}` {}", status.dead_reason()),
                );
                false
            }
            VarStatus::Dead => {
                let name = local_display_name(self.body, local);
                self.emit(
                    DiagnosticId::UseAfterMove,
                    loc,
                    format!("`{name}` {}", status.dead_reason()),
                );
                false
            }
        }
    }

    fn check_loan_conflicts(
        &mut self,
        state: &BlockState,
        path: &PlacePath,
        is_write: bool,
        is_drop: bool,
        loc: BorrowLocation,
        ignore_holder: Option<LoanHolder>,
    ) {
        let root_name = local_display_name(self.body, path.root);
        let display_name = path.display_name(&root_name);
        let conflicts: Vec<(LoanHolder, bool, String)> = state
            .loans
            .iter()
            .filter(|l| Some(l.holder) != ignore_holder && l.path.overlap(path))
            .map(|l| (l.holder, l.is_mut, l.what.clone()))
            .collect();

        for (holder, loan_is_mut, what) in conflicts {
            let is_lend_dry_run = Some(holder) == self.lend_dry_run_holder;
            if is_write {
                let diag_id = if is_lend_dry_run {
                    DiagnosticId::DeferInLendConflict
                } else if is_drop {
                    DiagnosticId::DropOfBorrowedValue
                } else {
                    DiagnosticId::WriteOfBorrowedValue
                };
                self.emit(diag_id, loc, format!("`{display_name}` is lent to {what}"));
            } else if loan_is_mut {
                let diag_id = if is_lend_dry_run {
                    DiagnosticId::DeferInLendConflict
                } else {
                    DiagnosticId::ReadOfMutablyBorrowedValue
                };
                self.emit(
                    diag_id,
                    loc,
                    format!("`{display_name}` is lent to {what} for change"),
                );
            }
        }
    }

    fn check_writable(&mut self, rp: &ResolvedPlace, loc: BorrowLocation) -> bool {
        let Some(decl) = self.body.locals.get(rp.root.0) else {
            return true;
        };
        let root_name = local_display_name(self.body, rp.root);
        let display_name = rp.path.display_name(&root_name);
        let meta = &decl.meta;
        let mut ok = true;

        if meta.allowed_mut_paths.is_some() {
            if !meta.is_path_allowed(&rp.path.segments) {
                self.emit(
                    DiagnosticId::CaptureNeedsMutMark,
                    loc,
                    format!("list `|{MUT} {display_name}|` to change it inside this closure"),
                );
                ok = false;
            }
        } else if meta.is_global {
            self.emit(
                DiagnosticId::MutateOrMoveGlobal,
                loc,
                format!("`{root_name}` is only a look"),
            );
            ok = false;
        } else if meta.kind == LocalKind::Borrow
            || (meta.kind == LocalKind::Exclusive && !meta.is_mut_binding)
        {
            let msg = if meta.is_match_scrutinee {
                format!(
                    "match scrutinee is only a look — write `match ({BORROW} {MUT} ...)` to change it"
                )
            } else {
                format!("`{root_name}` is only a look")
            };
            self.emit(DiagnosticId::MutateThroughSharedBorrow, loc, msg);
            ok = false;
        }

        if rp.is_frozen {
            self.emit(
                DiagnosticId::MutateFrozenField,
                loc,
                format!("`{display_name}` goes through a frozen field"),
            );
            ok = false;
        }
        if meta.is_frozen_own {
            self.emit(
                DiagnosticId::MutateFrozenField,
                loc,
                format!("`{root_name}` is owned by the closure and frozen"),
            );
            ok = false;
        }
        ok
    }

    fn check_place_read(
        &mut self,
        state: &BlockState,
        place: &Place,
        loc: BorrowLocation,
        ignore_holder: Option<LoanHolder>,
    ) {
        let mut idx_locals = Vec::new();
        collect_index_locals(place, &mut idx_locals);
        for idx_l in idx_locals {
            self.check_live(state, idx_l, loc);
            self.check_loan_conflicts(
                state,
                &PlacePath::root(idx_l),
                false,
                false,
                loc,
                ignore_holder,
            );
        }
        if let Some(rp) = resolve_place(self.body, self.ctx, place) {
            self.check_live(state, rp.root, loc);
            self.check_loan_conflicts(state, &rp.path, false, false, loc, ignore_holder);
        }
    }

    /// Check one [`PreOperand`] with its mandatory [`AccessMode`].
    ///
    /// Returns `Some((path, is_mut))` when the operand borrows a place.
    #[allow(clippy::too_many_arguments)]
    fn check_operand(
        &mut self,
        state: &mut BlockState,
        op: &PreOperand,
        loc: BorrowLocation,
        to_desc: &str,
        ignore_holder: Option<LoanHolder>,
        allow_once_consume: bool,
    ) -> Option<(PlacePath, bool)> {
        let PreOperand::Place { mode, place } = op else {
            return None;
        };

        let mut idx_locals = Vec::new();
        collect_index_locals(place, &mut idx_locals);
        for idx_l in idx_locals {
            self.check_live(state, idx_l, loc);
            self.check_loan_conflicts(
                state,
                &PlacePath::root(idx_l),
                false,
                false,
                loc,
                ignore_holder,
            );
        }

        let rp = resolve_place(self.body, self.ctx, place)?;
        let decl = self.body.locals.get(rp.root.0)?;
        let meta = &decl.meta;
        let root_name = local_display_name(self.body, rp.root);
        let display_name = rp.path.display_name(&root_name);

        match mode {
            AccessMode::Copy => {
                self.check_live(state, rp.root, loc);
                self.check_loan_conflicts(state, &rp.path, false, false, loc, ignore_holder);

                if !rp.is_copy {
                    self.emit(
                        DiagnosticId::MoveOfPartialValue,
                        loc,
                        format!(
                            "raw `copy` of non-Copy place `{display_name}` is forbidden (use `{OWN}`, `exclusive`, `{BORROW}`, or `{BORROW} {MUT}`)"
                        ),
                    );
                }
                None
            }
            AccessMode::Borrow => {
                self.check_live(state, rp.root, loc);
                self.check_loan_conflicts(state, &rp.path, false, false, loc, ignore_holder);
                Some((rp.path, false))
            }
            AccessMode::BorrowMut => {
                self.check_live(state, rp.root, loc);
                self.check_loan_conflicts(state, &rp.path, true, false, loc, ignore_holder);
                self.check_writable(&rp, loc);
                Some((rp.path, true))
            }
            AccessMode::Own => {
                let has_projection = !rp.path.full_segments.is_empty();
                let root_holds_loans = state
                    .loans
                    .iter()
                    .any(|l| l.holder == LoanHolder::Binding(rp.root));
                // `AccessMode::Own` strictly requires `LocalKind::Own` (or non-escaping `Once`).
                // Never accepts `LocalKind::Exclusive`!
                let can_consume = meta.kind == LocalKind::Own
                    || (allow_once_consume && meta.is_non_escaping_once);

                if meta.is_global {
                    self.emit(
                        DiagnosticId::MutateOrMoveGlobal,
                        loc,
                        format!("`{root_name}` is borrowed, not owned"),
                    );
                } else if self.closure_temps.contains(&rp.root)
                    && root_holds_loans
                    && !allow_once_consume
                {
                    self.emit(
                        DiagnosticId::OwnValueContainsBorrow,
                        loc,
                        format!("an `{OWN}` closure cannot `{BORROW}` from its enclosing function"),
                    );
                } else if !can_consume {
                    let msg = if meta.is_match_scrutinee {
                        format!(
                            "match scrutinee is borrowed, not owned — write `match ({OWN} ...)` to move out of it"
                        )
                    } else if meta.is_synthetic_temp && decl.name.is_none() {
                        "value is borrowed, not owned".to_string()
                    } else {
                        format!("`{root_name}` is borrowed, not owned")
                    };
                    self.emit(DiagnosticId::MoveOfBorrowedValue, loc, msg);
                } else if has_projection {
                    self.emit(
                        DiagnosticId::MoveOfPartialValue,
                        loc,
                        format!("`{display_name}` is still owned by `{root_name}`"),
                    );
                }

                self.check_live(state, rp.root, loc);
                self.check_loan_conflicts(state, &rp.path, true, false, loc, ignore_holder);

                if can_consume && !has_projection {
                    if meta.is_last_self {
                        self.emit(
                            DiagnosticId::MoveOfLastSelf,
                            loc,
                            "this is the last owner of `self`",
                        );
                    } else if state.is_pinned_by_defer(rp.root) {
                        self.emit(
                            DiagnosticId::DeferNeedsBinding,
                            loc,
                            format!("a `defer` above still needs `{root_name}`"),
                        );
                    } else if !meta.is_copy {
                        let why = if to_desc.is_empty() {
                            "was given away".to_string()
                        } else {
                            format!("was given to {to_desc}")
                        };
                        state.status[rp.root.0] = VarStatus::Moved(why);
                    }
                }
                None
            }
            AccessMode::Exclusive => {
                let has_projection = !rp.path.full_segments.is_empty();
                let can_consume = allow_once_consume
                    && matches!(meta.kind, LocalKind::Exclusive | LocalKind::Own);

                if meta.is_global {
                    self.emit(
                        DiagnosticId::MutateOrMoveGlobal,
                        loc,
                        format!("`{root_name}` is borrowed, not owned"),
                    );
                } else if !can_consume {
                    let msg = if meta.is_match_scrutinee {
                        format!(
                            "match scrutinee is borrowed, not owned — write `match ({OWN} ...)` to move out of it"
                        )
                    } else if meta.is_synthetic_temp && decl.name.is_none() {
                        "value is borrowed, not owned".to_string()
                    } else {
                        format!("`{root_name}` is borrowed, not owned")
                    };
                    self.emit(DiagnosticId::MoveOfBorrowedValue, loc, msg);
                } else if has_projection {
                    self.emit(
                        DiagnosticId::MoveOfPartialValue,
                        loc,
                        format!("`{display_name}` is still owned by `{root_name}`"),
                    );
                }

                self.check_live(state, rp.root, loc);
                self.check_loan_conflicts(
                    state,
                    &rp.path,
                    true,
                    false,
                    loc,
                    ignore_holder.or(Some(LoanHolder::Binding(rp.root))),
                );

                if can_consume && !has_projection {
                    if meta.is_last_self {
                        self.emit(
                            DiagnosticId::MoveOfLastSelf,
                            loc,
                            "this is the last owner of `self`",
                        );
                    } else if state.is_pinned_by_defer(rp.root) {
                        self.emit(
                            DiagnosticId::DeferNeedsBinding,
                            loc,
                            format!("a `defer` above still needs `{root_name}`"),
                        );
                    } else if !meta.is_copy {
                        let why = if to_desc.is_empty() {
                            "was given away".to_string()
                        } else {
                            format!("was given to {to_desc}")
                        };
                        state.status[rp.root.0] = VarStatus::Moved(why);
                    }
                }
                None
            }
        }
    }

    /// Check writing to `destination` (either whole-local init/reassignment or projection write).
    fn check_write_destination(
        &mut self,
        state: &mut BlockState,
        destination: &Place,
        loc: BorrowLocation,
    ) {
        match destination {
            Place::Local(l) | Place::Deref(baml_bcu::mir::CellId::Local(l)) => {
                let Some(decl) = self.body.locals.get(l.0) else {
                    return;
                };
                let meta = &decl.meta;
                let status = state.status[l.0].clone();
                if matches!(status, VarStatus::Uninit | VarStatus::Dead)
                    || meta.is_synthetic_temp
                    || l.0 == 0
                {
                    state.mark_live(*l);
                } else if matches!(status, VarStatus::Moved(_) | VarStatus::Dropped) {
                    let name = local_display_name(self.body, *l);
                    self.emit(
                        DiagnosticId::AssignToMovedBinding,
                        loc,
                        format!(
                            "`{name}` {}; declare a new `{OWN}` binding instead",
                            status.dead_reason()
                        ),
                    );
                } else {
                    // Live user binding being overwritten.
                    if meta.is_last_self {
                        self.emit(
                            DiagnosticId::MoveOfLastSelf,
                            loc,
                            format!("cannot overwrite `{LAST} self` inside `{DROP_METHOD}`"),
                        );
                    } else if let Some(rp) = resolve_place(self.body, self.ctx, destination) {
                        self.check_loan_conflicts(state, &rp.path, true, false, loc, None);
                        if !self.ctx.is_inline_mir() {
                            self.check_writable(&rp, loc);
                        }
                    }
                }
            }
            other => {
                let mut idx_locals = Vec::new();
                collect_index_locals(other, &mut idx_locals);
                for idx_l in idx_locals {
                    self.check_live(state, idx_l, loc);
                    self.check_loan_conflicts(
                        state,
                        &PlacePath::root(idx_l),
                        false,
                        false,
                        loc,
                        None,
                    );
                }
                if let Some(rp) = resolve_place(self.body, self.ctx, other) {
                    self.check_live(state, rp.root, loc);
                    self.check_loan_conflicts(state, &rp.path, true, false, loc, None);
                    if !self.ctx.is_inline_mir() {
                        self.check_writable(&rp, loc);
                    }
                }
            }
        }
    }

    fn compute_rvalue_inline_origin(
        &self,
        state: &BlockState,
        rv: &Rvalue<PreMir>,
    ) -> InlineOrigin {
        match rv {
            Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) => match op {
                PreOperand::Constant(_) => InlineOrigin::Fresh,
                PreOperand::Place {
                    place: Place::Local(l),
                    ..
                } => {
                    if self.body.locals.get(l.0).is_some_and(|d| d.meta.is_copy) {
                        InlineOrigin::Fresh
                    } else {
                        state
                            .inline_origins
                            .get(l.0)
                            .copied()
                            .unwrap_or(InlineOrigin::Fresh)
                    }
                }
                PreOperand::Place {
                    place: Place::Field { base, .. },
                    ..
                } => {
                    let borrowed = base.base_local().is_some_and(|bl| {
                        let is_borrowed_param = self.body.locals.get(bl.0).is_some_and(|d| {
                            d.meta.is_param
                                && matches!(d.meta.kind, LocalKind::Borrow | LocalKind::BorrowMut)
                        });
                        is_borrowed_param
                            || matches!(
                                state.inline_origins.get(bl.0),
                                Some(
                                    InlineOrigin::UnmarkedBorrow { .. }
                                        | InlineOrigin::MarkedBorrowed
                                )
                            )
                    });
                    if borrowed {
                        InlineOrigin::UnmarkedBorrow {
                            from_field_copy: true,
                        }
                    } else {
                        InlineOrigin::Fresh
                    }
                }
                PreOperand::Place {
                    place: Place::Index { .. },
                    ..
                } => {
                    let is_copy = resolve_place(self.body, self.ctx, op.place().unwrap())
                        .is_some_and(|rp| rp.is_copy);
                    if is_copy {
                        InlineOrigin::Fresh
                    } else {
                        InlineOrigin::UnmarkedBorrow {
                            from_field_copy: false,
                        }
                    }
                }
                PreOperand::Place { .. } => InlineOrigin::Fresh,
            },
            Rvalue::Heap { op, .. } => inline_heap_return_origin(*op),
            _ => InlineOrigin::Fresh,
        }
    }

    /// Resolve a borrow path transitively back to non-`Own` parameters (for `PreTerm::Lend`).
    fn resolve_lend_sources(
        &mut self,
        state: &BlockState,
        path: &PlacePath,
        is_mut: bool,
        loc: BorrowLocation,
        visited: &mut FxHashSet<Local>,
    ) -> Vec<(PlacePath, bool)> {
        let Some(decl) = self.body.locals.get(path.root.0) else {
            return Vec::new();
        };
        let meta = &decl.meta;
        if meta.is_global {
            return Vec::new();
        }
        if meta.is_param && meta.kind != LocalKind::Own {
            return vec![(path.clone(), is_mut)];
        }
        if meta.kind == LocalKind::Own || (meta.kind == LocalKind::Exclusive && meta.owns_fresh) {
            let name = local_display_name(self.body, path.root);
            self.emit(
                DiagnosticId::BorrowEscapesScope,
                loc,
                format!(
                    "`{name}` is local `{OWN}` and ends when this function exits — `return` it instead"
                ),
            );
            return Vec::new();
        }
        if !visited.insert(path.root) {
            return Vec::new();
        }
        let held_loans: Vec<(PlacePath, bool)> = state
            .loans
            .iter()
            .filter(|l| l.holder == LoanHolder::Binding(path.root))
            .map(|l| (l.path.clone(), l.is_mut || is_mut))
            .collect();

        let mut out = Vec::new();
        for (lpath, lmut) in held_loans {
            let mut combined = lpath;
            for seg in &path.segments {
                match seg {
                    PrePathSeg::Field(f) => combined = combined.push_field(f.clone()),
                    PrePathSeg::Index => combined = combined.push_index(),
                }
            }
            out.extend(self.resolve_lend_sources(state, &combined, lmut, loc, visited));
        }
        out
    }

    /// Collect a borrowed place path AND every transitive source loan path held by
    /// re-borrow bindings along `path.root` (used when attaching `LoanHolder::Scope(sid)`
    /// for `spawn` tasks so dropping/mutating an outer root behind a re-borrow is rejected).
    fn resolve_scope_borrow_paths(
        &self,
        state: &BlockState,
        path: &PlacePath,
        is_mut: bool,
        visited: &mut FxHashSet<Local>,
        out: &mut Vec<(PlacePath, bool)>,
    ) {
        out.push((path.clone(), is_mut));
        if !visited.insert(path.root) {
            return;
        }
        let Some(decl) = self.body.locals.get(path.root.0) else {
            return;
        };
        if decl.meta.is_global || decl.meta.is_param {
            return;
        }
        let held_loans: Vec<(PlacePath, bool)> = state
            .loans
            .iter()
            .filter(|l| l.holder == LoanHolder::Binding(path.root))
            .map(|l| (l.path.clone(), l.is_mut || is_mut))
            .collect();
        for (lpath, lmut) in held_loans {
            let mut combined = lpath;
            for seg in &path.segments {
                match seg {
                    PrePathSeg::Field(f) => combined = combined.push_field(f.clone()),
                    PrePathSeg::Index => combined = combined.push_index(),
                }
            }
            self.resolve_scope_borrow_paths(state, &combined, lmut, visited, out);
        }
    }

    fn check_rvalue(
        &mut self,
        state: &mut BlockState,
        rv: &Rvalue<PreMir>,
        dest: &Place,
        stmts: &[Statement<PreMir>],
        stmt_idx: usize,
        loc: BorrowLocation,
    ) {
        let dest_local = match dest {
            Place::Local(l) => Some(*l),
            _ => None,
        };
        let immediately_marked =
            dest_local.is_some_and(|dl| is_immediately_marked_borrowed(stmts, stmt_idx, dl));

        let mut read_places = Vec::new();
        collect_rvalue_read_places(rv, &mut read_places);
        for p in read_places {
            self.check_place_read(state, p, loc, None);
        }

        // Check inline MIR raw Copy(Place::Field) out of borrowed params/values.
        if self.ctx.is_inline_mir() {
            let mut ops = Vec::new();
            collect_rvalue_operands(rv, &mut ops);
            for op in ops {
                if let PreOperand::Place {
                    mode: AccessMode::Copy | AccessMode::Borrow,
                    place: Place::Field { base, field },
                } = op
                {
                    let dest_copy = dest_local.is_some_and(|dl| {
                        self.body.locals.get(dl.0).is_some_and(|d| d.meta.is_copy)
                    });
                    let base_is_borrowed = base.base_local().is_some_and(|bl| {
                        self.body.locals.get(bl.0).is_some_and(|d| {
                            d.meta.is_param
                                && matches!(d.meta.kind, LocalKind::Borrow | LocalKind::BorrowMut)
                        }) || matches!(
                            state.inline_origins.get(bl.0),
                            Some(
                                InlineOrigin::UnmarkedBorrow { .. } | InlineOrigin::MarkedBorrowed
                            )
                        )
                    });
                    if base_is_borrowed
                        && !dest_copy
                        && !(immediately_marked && self.ctx.fn_ret_is_lends())
                        && (dest_local == Some(Local(0)) || !self.ctx.fn_ret_is_lends())
                    {
                        self.emit(
                            DiagnosticId::ReturnBorrowWithoutLend,
                            loc,
                            format!(
                                "`{}`: raw copy of non-Copy field `{base}.{field}` from borrowed value without `heap.mark_borrowed` + `{LENDS}`",
                                self.ctx.fn_name()
                            ),
                        );
                    }
                }
            }
        }

        if let Rvalue::Heap { op, args } = rv {
            for (idx, arg) in args.iter().enumerate() {
                let consumes = self.ctx.inline_heap_op_consumes_arg(op, idx);
                self.check_operand(state, arg, loc, op.name(), None, false);
                if self.ctx.is_inline_mir()
                    && consumes
                    && let PreOperand::Place {
                        mode,
                        place: Place::Local(l),
                    } = arg
                    && *mode != AccessMode::Own
                    && !self.body.locals.get(l.0).is_some_and(|d| d.meta.is_copy)
                {
                    // Inline MIR consuming heap ops move non-Copy arguments even if stamped Borrow.
                    let synthetic_own = PreOperand::own(Place::Local(*l));
                    self.check_operand(state, &synthetic_own, loc, op.name(), None, false);
                }
            }
            return;
        }

        let dest_move_desc = match dest {
            Place::Local(d) => self
                .body
                .locals
                .get(d.0)
                .and_then(|decl| {
                    (!decl.meta.is_synthetic_temp)
                        .then_some(decl.name.as_deref())
                        .flatten()
                })
                .map(|n| format!("`{n}`"))
                .unwrap_or_default(),
            _ => "an assignment".to_string(),
        };
        let dest_accepts_exclusive_temp = match dest {
            Place::Local(d) | Place::Deref(baml_bcu::mir::CellId::Local(d)) => {
                self.body.locals.get(d.0).is_some_and(|decl| {
                    matches!(
                        decl.meta.kind,
                        LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                    )
                })
            }
            _ => false,
        };
        let mut ops = Vec::new();
        collect_rvalue_operands(rv, &mut ops);
        for op in ops {
            self.check_operand(
                state,
                op,
                loc,
                &dest_move_desc,
                None,
                dest_accepts_exclusive_temp,
            );
        }
    }

    #[allow(clippy::too_many_lines)]
    fn step_stmt(
        &mut self,
        state: &mut BlockState,
        bb_id: BlockId,
        stmt_idx: usize,
        stmts: &[Statement<PreMir>],
    ) {
        let stmt = &stmts[stmt_idx];
        let loc = Self::loc_or_header(stmt.span);

        match &stmt.kind {
            StatementKind::Assign { destination, value } => {
                let inline_origin = if self.ctx.is_inline_mir() {
                    Some(self.compute_rvalue_inline_origin(state, value))
                } else {
                    None
                };

                self.check_rvalue(state, value, destination, stmts, stmt_idx, loc);
                self.check_write_destination(state, destination, loc);

                if let Place::Local(dl) | Place::Deref(baml_bcu::mir::CellId::Local(dl)) =
                    destination
                    && let Some(dest_decl) = self.body.locals.get(dl.0)
                    && matches!(
                        dest_decl.meta.kind,
                        LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                    )
                    && let Rvalue::Use(op) | Rvalue::Narrow(op) | Rvalue::Widen(op) = value
                    && let Some(src_p) = op.place()
                    && let Some(rp) = resolve_place(self.body, self.ctx, src_p)
                    && rp.root != *dl
                    && !rp.is_copy
                {
                    let src_decl = self.body.locals.get(rp.root.0);
                    let src_is_borrow =
                        matches!(op.mode(), Some(AccessMode::Borrow | AccessMode::BorrowMut))
                            || src_decl.is_some_and(|sd| {
                                matches!(
                                    sd.meta.kind,
                                    LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                                )
                            });
                    if src_is_borrow {
                        let d_name = local_display_name(self.body, *dl);
                        let is_mut = dest_decl.meta.kind == LocalKind::BorrowMut
                            || dest_decl.meta.is_mut_binding
                            || op.mode() == Some(AccessMode::BorrowMut);
                        let is_exclusive_transfer = op.mode() == Some(AccessMode::Exclusive);
                        let should_adopt = is_exclusive_transfer
                            || src_decl.is_some_and(|sd| {
                                !sd.meta.is_param
                                    && !sd.meta.is_global
                                    && matches!(
                                        sd.meta.kind,
                                        LocalKind::Borrow | LocalKind::BorrowMut
                                    )
                            });
                        let adopted: Vec<(PlacePath, bool)> = if should_adopt {
                            state
                                .loans
                                .iter()
                                .filter(|l| l.holder == LoanHolder::Binding(rp.root))
                                .map(|l| (l.path.clone(), l.is_mut || is_mut))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        if is_exclusive_transfer {
                            state.release_holder(LoanHolder::Binding(rp.root));
                        }
                        if !adopted.is_empty() {
                            for (apath, am) in adopted {
                                state.add_loan(Loan {
                                    path: apath,
                                    is_mut: am,
                                    holder: LoanHolder::Binding(*dl),
                                    what: format!("`{d_name}`"),
                                });
                            }
                        } else if !is_exclusive_transfer {
                            state.add_loan(Loan {
                                path: rp.path,
                                is_mut,
                                holder: LoanHolder::Binding(*dl),
                                what: format!("`{d_name}`"),
                            });
                        }
                    }
                }

                // Bound methods (`Rvalue::MakeBoundMethod` / `MakeVirtualBoundMethod`) whose
                // receiver is borrowed (`Borrow` / `BorrowMut`) hold a loan on that receiver
                // and cannot escape into `Local(0)`, user `Own` bindings, or fields/containers.
                if let Rvalue::MakeBoundMethod { receiver, .. }
                | Rvalue::MakeVirtualBoundMethod { receiver, .. } = value
                    && matches!(
                        receiver.mode(),
                        Some(AccessMode::Borrow | AccessMode::BorrowMut)
                    )
                    && let Some(src_p) = receiver.place()
                    && let Some(rp) = resolve_place(self.body, self.ctx, src_p)
                    && !rp.is_copy
                {
                    let is_mut = receiver.mode() == Some(AccessMode::BorrowMut);
                    let src_decl = self.body.locals.get(rp.root.0);
                    let should_adopt = src_decl.is_some_and(|sd| {
                        !sd.meta.is_param
                            && !sd.meta.is_global
                            && matches!(sd.meta.kind, LocalKind::Borrow | LocalKind::BorrowMut)
                    });
                    let adopted: Vec<(PlacePath, bool)> = if should_adopt {
                        state
                            .loans
                            .iter()
                            .filter(|l| l.holder == LoanHolder::Binding(rp.root))
                            .map(|l| (l.path.clone(), l.is_mut || is_mut))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    match destination {
                        Place::Local(dl) | Place::Deref(baml_bcu::mir::CellId::Local(dl)) => {
                            let is_return_or_user_own = dl.0 == 0
                                || self.body.locals.get(dl.0).is_some_and(|decl| {
                                    !decl.meta.is_synthetic_temp && decl.meta.kind == LocalKind::Own
                                });
                            if is_return_or_user_own {
                                self.emit(
                                    DiagnosticId::OwnValueContainsBorrow,
                                    loc,
                                    format!("an `{OWN}` value cannot contain a `{BORROW}`"),
                                );
                            }
                            if dl.0 != 0 {
                                let d_name = local_display_name(self.body, *dl);
                                if !adopted.is_empty() {
                                    for (apath, am) in adopted {
                                        state.add_loan(Loan {
                                            path: apath,
                                            is_mut: am,
                                            holder: LoanHolder::Binding(*dl),
                                            what: format!("`{d_name}`"),
                                        });
                                    }
                                } else {
                                    state.add_loan(Loan {
                                        path: rp.path,
                                        is_mut,
                                        holder: LoanHolder::Binding(*dl),
                                        what: format!("`{d_name}`"),
                                    });
                                }
                            }
                        }
                        Place::Field { .. } | Place::Index { .. } => {
                            self.emit(
                                DiagnosticId::OwnValueContainsBorrow,
                                loc,
                                format!("an `{OWN}` value cannot contain a `{BORROW}`"),
                            );
                        }
                        Place::Deref(baml_bcu::mir::CellId::Capture(_)) | Place::Capture(_) => {}
                    }
                } else if let Rvalue::MakeGenericFunctionFromValue { value: op, .. } = value
                    && let Some(src_l) = op.base_local()
                {
                    let carried: Vec<(PlacePath, bool)> = state
                        .loans
                        .iter()
                        .filter(|l| l.holder == LoanHolder::Binding(src_l))
                        .map(|l| (l.path.clone(), l.is_mut))
                        .collect();
                    if !carried.is_empty() {
                        match destination {
                            Place::Local(dl) | Place::Deref(baml_bcu::mir::CellId::Local(dl)) => {
                                let is_return_or_user_own = dl.0 == 0
                                    || self.body.locals.get(dl.0).is_some_and(|decl| {
                                        !decl.meta.is_synthetic_temp
                                            && decl.meta.kind == LocalKind::Own
                                    });
                                if is_return_or_user_own {
                                    self.emit(
                                        DiagnosticId::OwnValueContainsBorrow,
                                        loc,
                                        format!("an `{OWN}` value cannot contain a `{BORROW}`"),
                                    );
                                }
                                if dl.0 != 0 {
                                    let d_name = local_display_name(self.body, *dl);
                                    for (apath, am) in carried {
                                        state.add_loan(Loan {
                                            path: apath,
                                            is_mut: am,
                                            holder: LoanHolder::Binding(*dl),
                                            what: format!("`{d_name}`"),
                                        });
                                    }
                                }
                            }
                            Place::Field { .. } | Place::Index { .. } => {
                                self.emit(
                                    DiagnosticId::OwnValueContainsBorrow,
                                    loc,
                                    format!("an `{OWN}` value cannot contain a `{BORROW}`"),
                                );
                            }
                            Place::Deref(baml_bcu::mir::CellId::Capture(_)) | Place::Capture(_) => {
                            }
                        }
                    }
                }

                if let (Some(origin), Place::Local(dl)) = (inline_origin, destination)
                    && let Some(slot) = state.inline_origins.get_mut(dl.0)
                {
                    *slot = origin;
                }
            }
            StatementKind::FreshCell { local, .. } => {
                if let Some(slot) = state.status.get_mut(local.0) {
                    *slot = VarStatus::Live;
                }
            }
            StatementKind::Intrinsic { args, .. } => {
                for a in args {
                    self.check_operand(state, a, loc, "", None, false);
                }
            }
            StatementKind::VirtualFieldStore {
                receiver, value, ..
            } => {
                self.check_operand(state, value, loc, "an assignment", None, false);
                if let Some(p) = receiver.place() {
                    let mut_recv = PreOperand::borrow_mut(p.clone());
                    self.check_operand(state, &mut_recv, loc, "", None, false);
                } else {
                    self.check_operand(state, receiver, loc, "", None, false);
                }
            }
            StatementKind::StoreGlobal { value, .. } => {
                self.check_operand(state, value, loc, "", None, false);
            }
            StatementKind::Nop => {}
            StatementKind::Phase(pre) => match pre {
                PreStmt::Construct {
                    dest,
                    kind,
                    rvalue,
                    has_mut_struct_field,
                } => {
                    if *has_mut_struct_field {
                        self.emit(
                            DiagnosticId::ViewMutFromShared,
                            loc,
                            format!("mutable field in view cannot `{BORROW}` from a shared look"),
                        );
                    }
                    let view_holder = LoanHolder::View(self.alloc_holder_id());
                    let mut collected_loans: Vec<(PlacePath, bool)> = Vec::new();

                    let construct_desc = match dest {
                        Place::Local(d) | Place::Deref(baml_bcu::mir::CellId::Local(d)) => self
                            .body
                            .locals
                            .get(d.0)
                            .and_then(|decl| {
                                (!decl.meta.is_synthetic_temp)
                                    .then_some(decl.name.as_deref())
                                    .flatten()
                            })
                            .map(|n| format!("`{n}`"))
                            .unwrap_or_else(|| "a value".to_string()),
                        _ => "an assignment".to_string(),
                    };

                    let mut ops = Vec::new();
                    collect_rvalue_operands(rvalue, &mut ops);
                    for op in ops {
                        let is_borrow_op =
                            matches!(op.mode(), Some(AccessMode::Borrow | AccessMode::BorrowMut));
                        if *kind == ConstructKind::Own && is_borrow_op {
                            self.emit(
                                DiagnosticId::OwnValueContainsBorrow,
                                loc,
                                format!("an `{OWN}` value cannot contain a `{BORROW}`"),
                            );
                        }
                        let allow_excl_move = *kind == ConstructKind::Exclusive;
                        let mut transferred_excl_root: Option<Local> = None;
                        let adopted_excl_loans: Vec<(PlacePath, bool)> = if allow_excl_move
                            && op.mode() == Some(AccessMode::Exclusive)
                            && let Some(p) = op.place()
                            && let Some(rp) = resolve_place(self.body, self.ctx, p)
                        {
                            transferred_excl_root = Some(rp.root);
                            state
                                .loans
                                .iter()
                                .filter(|l| l.holder == LoanHolder::Binding(rp.root))
                                .map(|l| (l.path.clone(), l.is_mut))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        if let Some((path, is_mut)) = self.check_operand(
                            state,
                            op,
                            loc,
                            &construct_desc,
                            None,
                            allow_excl_move,
                        ) {
                            state.add_loan(Loan {
                                path: path.clone(),
                                is_mut,
                                holder: view_holder,
                                what: "this value".to_string(),
                            });
                            collected_loans.push((path, is_mut));
                        }
                        if let Some(root) = transferred_excl_root {
                            state.release_holder(LoanHolder::Binding(root));
                        }
                        for (apath, am) in adopted_excl_loans {
                            state.add_loan(Loan {
                                path: apath.clone(),
                                is_mut: am,
                                holder: view_holder,
                                what: "this value".to_string(),
                            });
                            collected_loans.push((apath, am));
                        }
                    }
                    state.release_holder(view_holder);

                    self.check_write_destination(state, dest, loc);
                    if *kind == ConstructKind::Exclusive
                        && let Place::Local(d) | Place::Deref(baml_bcu::mir::CellId::Local(d)) =
                            dest
                    {
                        if !collected_loans.is_empty()
                            && matches!(
                                rvalue,
                                Rvalue::Array(..)
                                    | Rvalue::Map(..)
                                    | Rvalue::Aggregate {
                                        kind: baml_bcu::mir::AggregateKind::Tuple { .. },
                                        ..
                                    }
                            )
                            && self.body.locals.get(d.0).is_some_and(|dl| {
                                !dl.meta.is_synthetic_temp && dl.meta.is_mut_binding
                            })
                        {
                            self.emit(
                                DiagnosticId::MutableListWithBorrow,
                                loc,
                                "a list that can change owns its elements, clone borrowed elements"
                                    .to_string(),
                            );
                        }
                        let d_name = local_display_name(self.body, *d);
                        for (path, is_mut) in collected_loans {
                            state.add_loan(Loan {
                                path,
                                is_mut,
                                holder: LoanHolder::Binding(*d),
                                what: format!("`{d_name}`"),
                            });
                        }
                    }
                }
                PreStmt::Destructure {
                    scrutinee,
                    bindings,
                    discarded_places,
                } => {
                    if scrutinee.mode() == Some(AccessMode::Own)
                        && let Some(p) = scrutinee.place()
                        && let Some(rp) = resolve_place(self.body, self.ctx, p)
                        && rp.is_drop_class
                    {
                        self.emit(
                            DiagnosticId::DestructureDropClass,
                            loc,
                            format!(
                                "a class implementing `baml.{DROP_INTERFACE}` cannot be taken apart"
                            ),
                        );
                    }

                    let scrut_borrow = self.check_operand(state, scrutinee, loc, "", None, false);
                    for p in discarded_places {
                        if scrutinee.mode() == Some(AccessMode::Own)
                            && let Some(rp) = resolve_place(self.body, self.ctx, p)
                        {
                            self.check_loan_conflicts(state, &rp.path, true, true, loc, None);
                        }
                    }

                    for &b in bindings {
                        state.mark_live(b);
                        let b_kind = self
                            .body
                            .locals
                            .get(b.0)
                            .map_or(LocalKind::Own, |d| d.meta.kind);
                        if matches!(
                            b_kind,
                            LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                        ) && let Some((ref spath, sm)) = scrut_borrow
                        {
                            let b_name = local_display_name(self.body, b);
                            state.add_loan(Loan {
                                path: spath.clone(),
                                is_mut: sm || b_kind == LocalKind::BorrowMut,
                                holder: LoanHolder::Binding(b),
                                what: format!("`{b_name}`"),
                            });
                        }
                    }
                }
                PreStmt::BeginBorrow {
                    dest,
                    sources,
                    is_mut,
                    is_lends_result,
                } => {
                    state.release_holder(LoanHolder::Binding(*dest));
                    let dest_name = local_display_name(self.body, *dest);
                    let dest_what = if self
                        .body
                        .locals
                        .get(dest.0)
                        .is_some_and(|d| d.meta.is_loop_iter)
                    {
                        "the loop".to_string()
                    } else {
                        format!("`{dest_name}`")
                    };
                    let mut loans_to_add = Vec::new();
                    for src in sources {
                        if let Some(Place::Local(src_l)) = src.place()
                            && self
                                .body
                                .locals
                                .get(src_l.0)
                                .is_some_and(|d| d.meta.is_lends_temp && d.meta.is_synthetic_temp)
                        {
                            self.check_live(state, *src_l, loc);
                            let adopted: Vec<(PlacePath, bool)> = state
                                .loans
                                .iter()
                                .filter(|l| l.holder == LoanHolder::Binding(*src_l))
                                .map(|l| (l.path.clone(), l.is_mut))
                                .collect();
                            if !adopted.is_empty() {
                                state.release_holder(LoanHolder::Binding(*src_l));
                                for (path, sm) in adopted {
                                    loans_to_add.push((path, *is_mut || sm));
                                }
                                continue;
                            }
                        }
                        if let Some((path, src_mut)) =
                            self.check_operand(state, src, loc, "", None, false)
                        {
                            if *is_mut
                                && !*is_lends_result
                                && !self
                                    .body
                                    .locals
                                    .get(dest.0)
                                    .is_some_and(|d| d.meta.is_synthetic_temp)
                                && let Some(p) = src.place()
                                && !self.ctx.place_exact_type_matches_local(*dest, p)
                            {
                                self.emit(
                                    DiagnosticId::MutBorrowTypeMismatch,
                                    loc,
                                    format!(
                                        "`{BORROW} {MUT}` binding `{dest_name}` requires an exact type match"
                                    ),
                                );
                            }
                            loans_to_add.push((path, *is_mut || src_mut));
                        }
                    }
                    for (path, lm) in loans_to_add {
                        state.add_loan(Loan {
                            path,
                            is_mut: lm,
                            holder: LoanHolder::Binding(*dest),
                            what: dest_what.clone(),
                        });
                    }
                    state.mark_live(*dest);
                    if self.ctx.is_inline_mir()
                        && *is_lends_result
                        && let Some(slot) = state.inline_origins.get_mut(dest.0)
                    {
                        *slot = InlineOrigin::MarkedBorrowed;
                    }
                }
                PreStmt::LendsCheck {
                    dest,
                    call_args,
                    from_unnamed_non_lends,
                } => {
                    let dest_decl = self.body.locals.get(dest.0);
                    let dest_is_user = dest_decl.is_some_and(|d| !d.meta.is_synthetic_temp);
                    if *from_unnamed_non_lends && dest_is_user {
                        self.emit(
                            DiagnosticId::BorrowOfTemporary,
                            loc,
                            "name what this came from first",
                        );
                    }
                    if dest_is_user
                        && dest_decl.is_some_and(|d| {
                            d.meta.kind == LocalKind::Own && !d.meta.is_copy && dest.0 != 0
                        })
                    {
                        self.emit(
                            DiagnosticId::MoveOfBorrowedValue,
                            loc,
                            "this is a borrow, it can't be kept",
                        );
                    }
                    state.release_holder(LoanHolder::Binding(*dest));
                    let dest_name = local_display_name(self.body, *dest);
                    for (arg, is_mut_lent) in call_args {
                        if let Some(p) = arg.place()
                            && let Some(rp) = resolve_place(self.body, self.ctx, p)
                        {
                            state.add_loan(Loan {
                                path: rp.path,
                                is_mut: *is_mut_lent,
                                holder: LoanHolder::Binding(*dest),
                                what: format!("`{dest_name}`"),
                            });
                        }
                    }
                    state.mark_live(*dest);
                }
                PreStmt::EndBorrow { local } => {
                    state.release_holder(LoanHolder::Binding(*local));
                    if let Some(decl) = self.body.locals.get(local.0)
                        && matches!(
                            decl.meta.kind,
                            LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                        )
                        && state.status[local.0] == VarStatus::Live
                    {
                        state.status[local.0] = VarStatus::Dead;
                    }
                }
                PreStmt::DropIfOwned { local } => {
                    if state.status.get(local.0) == Some(&VarStatus::Live) {
                        self.check_loan_conflicts(
                            state,
                            &PlacePath::root(*local),
                            true,
                            true,
                            loc,
                            Some(LoanHolder::Binding(*local)),
                        );
                    }
                }
                PreStmt::DropLocal { local } => {
                    let Some(decl) = self.body.locals.get(local.0) else {
                        return;
                    };
                    let meta = &decl.meta;
                    let name = local_display_name(self.body, *local);
                    if meta.is_global {
                        self.emit(
                            DiagnosticId::MutateOrMoveGlobal,
                            loc,
                            format!("`{name}` is a global and can never be dropped with `{DROP}`"),
                        );
                    } else if meta.is_param
                        && matches!(meta.kind, LocalKind::Borrow | LocalKind::BorrowMut)
                    {
                        self.emit(
                            DiagnosticId::MoveOfBorrowedValue,
                            loc,
                            format!("`{name}` is borrowed, not owned"),
                        );
                    } else if matches!(
                        meta.kind,
                        LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                    ) {
                        self.check_live(state, *local, loc);
                        self.check_loan_conflicts(
                            state,
                            &PlacePath::root(*local),
                            true,
                            true,
                            loc,
                            Some(LoanHolder::Binding(*local)),
                        );
                        state.release_holder(LoanHolder::Binding(*local));
                        state.status[local.0] = VarStatus::Dropped;
                    } else if meta.is_last_self {
                        self.emit(
                            DiagnosticId::MoveOfLastSelf,
                            loc,
                            "this is the last owner of `self`",
                        );
                    } else if state.is_pinned_by_defer(*local) {
                        self.emit(
                            DiagnosticId::DeferNeedsBinding,
                            loc,
                            format!("a `defer` above still needs `{name}`"),
                        );
                    } else {
                        self.check_live(state, *local, loc);
                        self.check_loan_conflicts(
                            state,
                            &PlacePath::root(*local),
                            true,
                            true,
                            loc,
                            Some(LoanHolder::Binding(*local)),
                        );
                        state.status[local.0] = VarStatus::Dropped;
                    }
                }
                PreStmt::InitLocal { local } => {
                    if let Some(slot) = state.status.get_mut(local.0) {
                        *slot = VarStatus::Uninit;
                    }
                    if let Some(init) = state.maybe_init.get_mut(local.0) {
                        *init = false;
                    }
                }
                PreStmt::StorageDead { local } => {
                    if let Some(decl) = self.body.locals.get(local.0) {
                        let name = local_display_name(self.body, *local);
                        let escaping: Vec<String> = state
                            .loans
                            .iter()
                            .filter(|l| {
                                l.path.root == *local && l.holder != LoanHolder::Binding(*local)
                            })
                            .map(|l| l.what.clone())
                            .collect();
                        for what in escaping {
                            self.emit(
                                DiagnosticId::BorrowEscapesScope,
                                loc,
                                format!("`{name}` is still lent to {what}"),
                            );
                        }

                        if self.emit_diags
                            && !self.ctx.is_inline_mir()
                            && local.0 != 0
                            && !decl.meta.is_last_self
                            && !decl.meta.is_global
                            && decl.meta.kind == LocalKind::Own
                            && decl.meta.may_drop
                            && (!decl.meta.is_synthetic_temp || decl.meta.owns_fresh)
                            && (matches!(
                                state.status[local.0],
                                VarStatus::Live | VarStatus::Moved(_) | VarStatus::Dropped
                            ) || (state.status[local.0] == VarStatus::Uninit
                                && state.maybe_init.get(local.0).copied().unwrap_or(false)))
                        {
                            self.drop_before_stmt[bb_id.0]
                                .entry(stmt_idx)
                                .or_default()
                                .push(*local);
                        }

                        state.release_holder(LoanHolder::Binding(*local));
                        state.status[local.0] = VarStatus::Dead;
                        if let Some(init) = state.maybe_init.get_mut(local.0) {
                            *init = false;
                        }
                    }
                }
                PreStmt::DeferRegister {
                    defer_id,
                    pinned_locals,
                    body: defer_body,
                } => {
                    let def_unwind = self.body.blocks[bb_id.0].unwind;
                    if !state
                        .active_defers
                        .iter()
                        .any(|(id, _, _, _)| id == defer_id)
                    {
                        state
                            .active_defers
                            .push((*defer_id, bb_id, stmt_idx, def_unwind));
                    }
                    if !state.pinned_defers.iter().any(|(id, _)| id == defer_id) {
                        state.pinned_defers.push((*defer_id, pinned_locals.clone()));
                    }
                    if self.emit_diags && !state.loans.is_empty() {
                        self.dry_run_defer_body(state, defer_body, loc);
                    }
                }
                PreStmt::DeferExit { defer_id } => {
                    if self.emit_diags
                        && let Some(&(_, defer_bb, defer_idx, _)) = state
                            .active_defers
                            .iter()
                            .find(|(id, _, _, _)| id == defer_id)
                    {
                        self.check_defer_at_state(state, defer_bb, defer_idx);
                    }
                    state.active_defers.retain(|(id, _, _, _)| id != defer_id);
                    state.pinned_defers.retain(|(id, _)| id != defer_id);
                }
                PreStmt::ScopeEnter {
                    scope_id,
                    tasks_local,
                } => {
                    let depth = self
                        .body
                        .locals
                        .get(tasks_local.0)
                        .map_or(0, |d| d.meta.scope_depth);
                    let def_unwind = self.body.blocks[bb_id.0].unwind;
                    if !state.active_scopes.iter().any(|(id, _, _)| id == scope_id) {
                        state.active_scopes.push((*scope_id, depth, def_unwind));
                    }
                    state.mark_live(*tasks_local);
                }
                PreStmt::ScopeExit { scope_id } => {
                    state.active_scopes.retain(|(id, _, _)| id != scope_id);
                    state.release_holder(LoanHolder::Scope(*scope_id));
                }
                PreStmt::BindingLifetime {
                    dest,
                    expr,
                    target,
                    is_global,
                    global_name: _,
                } => {
                    if self.emit_diags {
                        if *is_global {
                            let info = BindingLifetimeInfo {
                                level: BindingLevel::Borrows,
                                depends_on: Vec::new(),
                                reason: None,
                            };
                            BindingLifetimeInfo::merge_into(
                                &mut self.binding_lifetimes,
                                *expr,
                                info,
                            );
                        } else if let Some(place) = target
                            && let Some(info) = self.compute_binding_lifetime(state, place)
                        {
                            BindingLifetimeInfo::merge_into(
                                &mut self.binding_lifetimes,
                                *expr,
                                info,
                            );
                        }
                    }
                    self.check_write_destination(state, dest, loc);
                }
                PreStmt::ClosureBody {
                    lambda_idx,
                    dest,
                    captures,
                    declared_kind,
                    is_non_escaping,
                    is_spawn,
                    is_global_spawn,
                    body: closure_body,
                } => {
                    let cap_holder = LoanHolder::Temp(self.alloc_holder_id());
                    let mut borrowed_srcs: Vec<(PlacePath, bool)> = Vec::new();
                    let mut has_mut_capture = false;

                    for cap in captures {
                        let cap_loc = cap.loc.unwrap_or(loc);
                        if cap.mode == CaptureMode::Own && !cap.path_segments.is_empty() {
                            self.emit(
                                DiagnosticId::MoveOfPartialValue,
                                cap_loc,
                                format!("capture a whole name with `{OWN}`"),
                            );
                        }
                        let desc = if *is_spawn || *is_global_spawn {
                            "the task"
                        } else {
                            "the closure"
                        };
                        let allow_once_cap = *declared_kind == Some(ClosureKind::Once)
                            && !*is_global_spawn
                            && *is_non_escaping;
                        if let Some((path, is_mut)) = self.check_operand(
                            state,
                            &cap.operand,
                            cap_loc,
                            desc,
                            None,
                            allow_once_cap,
                        ) {
                            if cap.mode != CaptureMode::Own {
                                let eff_mut = is_mut || cap.mode == CaptureMode::Mut;
                                if eff_mut {
                                    has_mut_capture = true;
                                }
                                state.add_loan(Loan {
                                    path: path.clone(),
                                    is_mut: eff_mut,
                                    holder: cap_holder,
                                    what: desc.to_string(),
                                });
                                borrowed_srcs.push((path, eff_mut));
                            }
                        }
                    }
                    state.release_holder(cap_holder);

                    if *declared_kind == Some(ClosureKind::Shared) && has_mut_capture {
                        self.emit(
                            DiagnosticId::ClosureKindMismatch,
                            loc,
                            "shared closure cannot capture mutably",
                        );
                    }

                    self.check_write_destination(state, dest, loc);

                    if *is_global_spawn {
                        if !borrowed_srcs.is_empty() {
                            self.emit(
                                DiagnosticId::GlobalSpawnBorrows,
                                loc,
                                format!(
                                    "a `{GLOBAL_SPAWN}` task cannot `{BORROW}` from its enclosing function"
                                ),
                            );
                        }
                    } else if *is_spawn {
                        if let Some(&(sid, scope_depth, _)) = state.active_scopes.last() {
                            for (orig_path, orig_mut) in &borrowed_srcs {
                                let mut all_paths = Vec::new();
                                self.resolve_scope_borrow_paths(
                                    state,
                                    orig_path,
                                    *orig_mut,
                                    &mut FxHashSet::default(),
                                    &mut all_paths,
                                );
                                for (path, is_mut) in all_paths {
                                    let decl = &self.body.locals[path.root.0];
                                    if !decl.meta.is_param
                                        && !decl.meta.is_global
                                        && decl.meta.scope_depth >= scope_depth
                                    {
                                        let name = local_display_name(self.body, path.root);
                                        self.emit(
                                            DiagnosticId::SpawnBorrowsScopeLocal,
                                            loc,
                                            format!("`{name}` ends before the task might"),
                                        );
                                    } else {
                                        state.add_loan(Loan {
                                            path,
                                            is_mut,
                                            holder: LoanHolder::Scope(sid),
                                            what: format!("a task until the `{SCOPE}` ends"),
                                        });
                                    }
                                }
                            }
                        } else {
                            self.emit(
                                DiagnosticId::SpawnOutsideScope,
                                loc,
                                format!("`spawn` needs an enclosing `{SCOPE}`"),
                            );
                        }
                    } else {
                        let dest_is_direct_local = matches!(dest, Place::Local(_));
                        if let Place::Local(d) | Place::Deref(baml_bcu::mir::CellId::Local(d)) =
                            dest
                        {
                            if dest_is_direct_local
                                && !*is_non_escaping
                                && let Some(decl) = self.body.locals.get(d.0)
                                && !decl.meta.is_synthetic_temp
                                && decl.meta.kind == LocalKind::Own
                                && !borrowed_srcs.is_empty()
                            {
                                self.emit(
                                    DiagnosticId::OwnValueContainsBorrow,
                                    loc,
                                    format!(
                                        "an `{OWN}` closure cannot `{BORROW}` from its enclosing function"
                                    ),
                                );
                            }
                            let d_name = local_display_name(self.body, *d);
                            for (path, is_mut) in borrowed_srcs {
                                state.add_loan(Loan {
                                    path,
                                    is_mut,
                                    holder: LoanHolder::Binding(*d),
                                    what: format!("`{d_name}`"),
                                });
                            }
                        }
                    }

                    if self.emit_diags {
                        let child_ctx = self.ctx.child_closure_ctx(*lambda_idx).unwrap_or(self.ctx);
                        let sub = Checker::new(closure_body, child_ctx).run();
                        for (eid, info) in sub.binding_lifetimes {
                            BindingLifetimeInfo::merge_into(&mut self.binding_lifetimes, eid, info);
                        }
                        self.diagnostics.extend(sub.diagnostics);
                        self.nested_drops.insert((bb_id.0, stmt_idx), sub.drop_plan);
                    }
                }
                PreStmt::MarkDynamicArg { dest, src: _ } => {
                    self.check_write_destination(state, dest, loc);
                }
                PreStmt::SurfaceError { id, message } => {
                    self.emit(*id, loc, message.clone());
                }
            },
        }
    }

    fn compute_binding_lifetime(
        &self,
        state: &BlockState,
        place: &Place,
    ) -> Option<BindingLifetimeInfo> {
        let rp = resolve_place(self.body, self.ctx, place)?;
        let decl = self.body.locals.get(rp.root.0)?;
        let meta = &decl.meta;
        let status = &state.status[rp.root.0];
        if *status != VarStatus::Live {
            let reason = if *status == VarStatus::Dead
                && matches!(
                    meta.kind,
                    LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                ) {
                "ended".to_string()
            } else {
                status.dead_reason()
            };
            return Some(BindingLifetimeInfo {
                level: BindingLevel::DoesNotExist,
                depends_on: Vec::new(),
                reason: Some(reason),
            });
        }

        let held_by_defer_or_last = meta.is_last_self || state.is_pinned_by_defer(rp.root);
        let mut level = if meta.kind == LocalKind::Own
            && rp.path.segments.is_empty()
            && !meta.is_frozen_own
            && !meta.is_global
            && !held_by_defer_or_last
        {
            BindingLevel::Owns
        } else if meta.kind == LocalKind::Borrow
            || (meta.kind == LocalKind::Exclusive && !meta.is_mut_binding)
            || meta.is_global
            || rp.is_frozen
            || meta.is_frozen_own
            || !meta.is_path_allowed(&rp.path.segments)
        {
            BindingLevel::Borrows
        } else {
            BindingLevel::BorrowMut
        };

        let mut reasons = Vec::new();
        for loan in &state.loans {
            if loan.path.overlap(&rp.path) {
                let cap = if loan.is_mut {
                    BindingLevel::Blocked
                } else {
                    BindingLevel::Borrows
                };
                if cap < level {
                    level = cap;
                }
                let msg = format!("lent to {}", loan.what);
                if !reasons.contains(&msg) {
                    reasons.push(msg);
                }
            }
        }

        let mut depends_on = Vec::new();
        for loan in &state.loans {
            if loan.holder == LoanHolder::Binding(rp.root) {
                if self
                    .body
                    .locals
                    .get(loan.path.root.0)
                    .is_some_and(|d| d.meta.is_global)
                {
                    continue;
                }
                let rname = local_display_name(self.body, loan.path.root);
                let formatted = loan.path.display_depends_on(&rname);
                if !depends_on.contains(&formatted) {
                    depends_on.push(formatted);
                }
            }
        }

        let reason = if !reasons.is_empty() {
            Some(reasons.join("; "))
        } else if rp.is_frozen {
            Some("frozen field".to_string())
        } else {
            None
        };

        Some(BindingLifetimeInfo {
            level,
            depends_on,
            reason,
        })
    }

    fn check_defer_at_state(&mut self, state: &BlockState, defer_bb: BlockId, defer_idx: usize) {
        let Some(stmt) = self.body.blocks[defer_bb.0].statements.get(defer_idx) else {
            return;
        };
        let StatementKind::Phase(PreStmt::DeferRegister {
            body: defer_body, ..
        }) = &stmt.kind
        else {
            return;
        };
        let sub = Checker::new(defer_body, self.ctx).run_as_defer(Some(&state.status));
        for (eid, info) in sub.binding_lifetimes {
            BindingLifetimeInfo::merge_into(&mut self.binding_lifetimes, eid, info);
        }
        for d in sub.diagnostics {
            self.emit(d.id, d.location, d.message);
        }
        match self.nested_drops.entry((defer_bb.0, defer_idx)) {
            std::collections::hash_map::Entry::Occupied(mut e) => {
                e.get_mut().merge_from(sub.drop_plan);
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(sub.drop_plan);
            }
        }
        if !state.loans.is_empty() {
            let fallback_loc = stmt.span.unwrap_or(BorrowLocation::FunctionHeader);
            self.dry_run_defer_body(state, defer_body, fallback_loc);
        }
    }

    fn check_active_defers_at_state(&mut self, state: &BlockState) {
        if !self.emit_diags || self.ctx.is_inline_mir() {
            return;
        }
        let active_defers = state.active_defers.clone();
        for &(_, defer_bb, defer_idx, _) in active_defers.iter().rev() {
            self.check_defer_at_state(state, defer_bb, defer_idx);
        }
    }

    fn record_exit_lexical_drops(&mut self, state: &BlockState, bb_id: BlockId) {
        if !self.emit_diags || self.ctx.is_inline_mir() {
            return;
        }
        self.check_active_defers_at_state(state);
        let mut drops: Vec<Local> = self
            .body
            .locals
            .iter()
            .enumerate()
            .filter_map(|(idx, decl)| {
                if idx != 0
                    && !decl.meta.is_last_self
                    && !decl.meta.is_global
                    && decl.meta.kind == LocalKind::Own
                    && decl.meta.may_drop
                    && (!decl.meta.is_synthetic_temp || decl.meta.owns_fresh)
                    && (!self.is_defer || state.maybe_init.get(idx).copied().unwrap_or(false))
                    && (matches!(
                        state.status[idx],
                        VarStatus::Live | VarStatus::Moved(_) | VarStatus::Dropped
                    ) || (state.status[idx] == VarStatus::Uninit
                        && state.maybe_init.get(idx).copied().unwrap_or(false)))
                {
                    Some(Local(idx))
                } else {
                    None
                }
            })
            .collect();
        drops.sort_by(|a, b| {
            let sa = self.body.locals[a.0].meta.decl_seq;
            let sb = self.body.locals[b.0].meta.decl_seq;
            sb.cmp(&sa).then_with(|| b.0.cmp(&a.0))
        });
        if !drops.is_empty() {
            self.drop_before_term[bb_id.0] = drops;
        }
    }

    fn dry_run_defers_under_lend(
        &mut self,
        state: &BlockState,
        lent_loans: &[(PlacePath, bool)],
        loc: BorrowLocation,
    ) {
        if !self.emit_diags || state.active_defers.is_empty() || lent_loans.is_empty() {
            return;
        }
        let lend_holder = LoanHolder::Temp(self.alloc_holder_id());
        let mut dry_state = state.clone();
        for (path, is_mut) in lent_loans {
            dry_state.add_loan(Loan {
                path: path.clone(),
                is_mut: *is_mut,
                holder: lend_holder,
                what: format!("the `{LEND}` result"),
            });
        }

        let prev_dry = self.lend_dry_run_holder.replace(lend_holder);
        for &(_, defer_bb, defer_idx, _) in state.active_defers.iter().rev() {
            let Some(stmt) = self.body.blocks[defer_bb.0].statements.get(defer_idx) else {
                continue;
            };
            let StatementKind::Phase(PreStmt::DeferRegister {
                body: defer_body, ..
            }) = &stmt.kind
            else {
                continue;
            };
            self.dry_run_defer_body(&dry_state, defer_body, loc);
        }
        self.lend_dry_run_holder = prev_dry;
    }

    /// Inspect every operand / destination in `defer_body` against `outer_state`'s
    /// active lent loans, reporting [`DiagnosticId::DeferInLendConflict`] on overlap.
    fn dry_run_defer_body(
        &mut self,
        outer_state: &BlockState,
        defer_body: &MirBody<PreMir>,
        fallback_loc: BorrowLocation,
    ) {
        for bb in &defer_body.blocks {
            for stmt in &bb.statements {
                let sloc = stmt.span.unwrap_or(fallback_loc);
                match &stmt.kind {
                    StatementKind::Assign { destination, value } => {
                        let mut ops = Vec::new();
                        collect_rvalue_operands(value, &mut ops);
                        for op in ops {
                            self.dry_run_check_operand(outer_state, op, sloc);
                        }
                        let mut read_places = Vec::new();
                        collect_rvalue_read_places(value, &mut read_places);
                        let is_take = matches!(value, Rvalue::Take(_));
                        for p in read_places {
                            if let Some(rp) = resolve_place(self.body, self.ctx, p) {
                                self.check_loan_conflicts(
                                    outer_state,
                                    &rp.path,
                                    is_take,
                                    false,
                                    sloc,
                                    None,
                                );
                            }
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, destination) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                sloc,
                                None,
                            );
                        }
                    }
                    StatementKind::VirtualFieldStore {
                        receiver, value, ..
                    } => {
                        self.dry_run_check_operand(outer_state, value, sloc);
                        if let Some(p) = receiver.place()
                            && let Some(rp) = resolve_place(self.body, self.ctx, p)
                        {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                sloc,
                                None,
                            );
                        }
                    }
                    StatementKind::Intrinsic { args, .. } => {
                        for a in args {
                            self.dry_run_check_operand(outer_state, a, sloc);
                        }
                    }
                    StatementKind::StoreGlobal { value, .. } => {
                        self.dry_run_check_operand(outer_state, value, sloc);
                    }
                    StatementKind::Phase(PreStmt::DropLocal { local }) => {
                        self.check_loan_conflicts(
                            outer_state,
                            &PlacePath::root(*local),
                            true,
                            true,
                            sloc,
                            None,
                        );
                    }
                    StatementKind::Phase(PreStmt::BeginBorrow { sources, .. }) => {
                        for src in sources {
                            self.dry_run_check_operand(outer_state, src, sloc);
                        }
                    }
                    StatementKind::Phase(PreStmt::Construct { dest, rvalue, .. }) => {
                        let mut ops = Vec::new();
                        collect_rvalue_operands(rvalue, &mut ops);
                        for op in ops {
                            self.dry_run_check_operand(outer_state, op, sloc);
                        }
                        let mut read_places = Vec::new();
                        collect_rvalue_read_places(rvalue, &mut read_places);
                        let is_take = matches!(rvalue, Rvalue::Take(_));
                        for p in read_places {
                            if let Some(rp) = resolve_place(self.body, self.ctx, p) {
                                self.check_loan_conflicts(
                                    outer_state,
                                    &rp.path,
                                    is_take,
                                    false,
                                    sloc,
                                    None,
                                );
                            }
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, dest) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                sloc,
                                None,
                            );
                        }
                    }
                    StatementKind::Phase(PreStmt::ClosureBody { dest, captures, .. }) => {
                        for cap in captures {
                            self.dry_run_check_operand(
                                outer_state,
                                &cap.operand,
                                cap.loc.unwrap_or(sloc),
                            );
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, dest) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                sloc,
                                None,
                            );
                        }
                    }
                    StatementKind::Phase(PreStmt::Destructure {
                        scrutinee,
                        discarded_places,
                        ..
                    }) => {
                        self.dry_run_check_operand(outer_state, scrutinee, sloc);
                        if scrutinee.mode() == Some(AccessMode::Own) {
                            for p in discarded_places {
                                if let Some(rp) = resolve_place(self.body, self.ctx, p) {
                                    self.check_loan_conflicts(
                                        outer_state,
                                        &rp.path,
                                        true,
                                        true,
                                        sloc,
                                        None,
                                    );
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if let Some(term) = &bb.terminator {
                let tloc = bb.terminator_span.unwrap_or(fallback_loc);
                match term {
                    Terminator::Call {
                        callee,
                        args,
                        destination,
                        ..
                    }
                    | Terminator::CallValue {
                        callee,
                        args,
                        destination,
                        ..
                    } => {
                        self.dry_run_check_operand(outer_state, callee, tloc);
                        for a in args {
                            self.dry_run_check_operand(outer_state, a, tloc);
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, destination) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                tloc,
                                None,
                            );
                        }
                    }
                    Terminator::VirtualCall {
                        args, destination, ..
                    }
                    | Terminator::HeapCall {
                        args, destination, ..
                    } => {
                        for a in args {
                            self.dry_run_check_operand(outer_state, a, tloc);
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, destination) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                tloc,
                                None,
                            );
                        }
                    }
                    Terminator::CallDynamic {
                        callee,
                        kind,
                        destination,
                        ..
                    } => {
                        self.dry_run_check_operand(outer_state, callee, tloc);
                        match kind {
                            DynamicCallKind::Named {
                                args_map,
                                allow_coercion,
                                ret_ty,
                            } => {
                                self.dry_run_check_operand(outer_state, args_map, tloc);
                                self.dry_run_check_operand(outer_state, allow_coercion, tloc);
                                if let Some(rt) = ret_ty {
                                    self.dry_run_check_operand(outer_state, rt, tloc);
                                }
                            }
                            DynamicCallKind::Positional {
                                args_array,
                                marks_array,
                            } => {
                                self.dry_run_check_operand(outer_state, args_array, tloc);
                                self.dry_run_check_operand(outer_state, marks_array, tloc);
                            }
                        }
                        if let Some(rp) = resolve_place(self.body, self.ctx, destination) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                tloc,
                                None,
                            );
                        }
                    }
                    Terminator::Branch { condition, .. } => {
                        self.dry_run_check_operand(outer_state, condition, tloc);
                    }
                    Terminator::Switch { discriminant, .. } => {
                        self.dry_run_check_operand(outer_state, discriminant, tloc);
                    }
                    Terminator::NarrowBind { source, .. } => {
                        self.dry_run_check_operand(outer_state, source, tloc);
                    }
                    Terminator::Throw { value } => {
                        self.dry_run_check_operand(outer_state, value, tloc);
                    }
                    Terminator::Rethrow { value, context } => {
                        self.dry_run_check_operand(outer_state, value, tloc);
                        self.dry_run_check_operand(outer_state, context, tloc);
                    }
                    Terminator::Spawn { plan, .. } => {
                        self.dry_run_check_operand(outer_state, plan, tloc);
                    }
                    Terminator::Await { future, .. } => {
                        if let Some(rp) = resolve_place(self.body, self.ctx, future) {
                            self.check_loan_conflicts(
                                outer_state,
                                &rp.path,
                                true,
                                false,
                                tloc,
                                None,
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn dry_run_check_operand(
        &mut self,
        outer_state: &BlockState,
        op: &PreOperand,
        loc: BorrowLocation,
    ) {
        let PreOperand::Place { mode, place } = op else {
            return;
        };
        let Some(rp) = resolve_place(self.body, self.ctx, place) else {
            return;
        };
        let is_write = matches!(
            mode,
            AccessMode::BorrowMut | AccessMode::Own | AccessMode::Exclusive
        );
        self.check_loan_conflicts(outer_state, &rp.path, is_write, false, loc, None);
    }

    fn check_call_terminator(
        &mut self,
        state: &mut BlockState,
        callee: &PreOperand,
        args: &[PreOperand],
        type_arg_count: usize,
        destination: &Place,
        loc: BorrowLocation,
    ) {
        self.check_operand(state, callee, loc, "", None, true);
        if callee.mode() == Some(AccessMode::Own)
            && let Some(p) = callee.place()
            && let Some(rp) = resolve_place(self.body, self.ctx, p)
            && matches!(state.status.get(rp.root.0), Some(VarStatus::Moved(_)))
        {
            state.status[rp.root.0] = VarStatus::Moved("was used up by its first call".to_string());
        }
        let sig = self.ctx.call_sig(callee);
        if sig.as_ref().is_some_and(|s| s.is_any_function) {
            self.emit(
                DiagnosticId::CallAnyFunctionDirectly,
                loc,
                "cannot call an opaque function directly",
            );
        }
        let call_holder = LoanHolder::Temp(self.alloc_holder_id());
        let callee_desc = sig
            .as_ref()
            .map_or_else(|| "a call".to_string(), |s| format!("`{}`", s.callee_name));
        for (idx, arg) in args.iter().enumerate() {
            let allow_once = idx
                .checked_sub(type_arg_count)
                .and_then(|val_idx| {
                    sig.as_ref()
                        .and_then(|s| s.is_non_escaping_once_param.get(val_idx))
                        .copied()
                })
                .unwrap_or(false);
            if let Some((path, is_mut)) =
                self.check_operand(state, arg, loc, &callee_desc, None, allow_once)
            {
                state.add_loan(Loan {
                    path,
                    is_mut,
                    holder: call_holder,
                    what: callee_desc.clone(),
                });
            }
        }
        state.release_holder(call_holder);
        self.check_write_destination(state, destination, loc);
        if self.ctx.is_inline_mir()
            && let Place::Local(dl) = destination
            && let Some(slot) = state.inline_origins.get_mut(dl.0)
        {
            *slot = InlineOrigin::Fresh;
        }
    }

    #[allow(clippy::too_many_lines)]
    fn step_terminator(&mut self, state: &mut BlockState, bb_id: BlockId) {
        let bb = &self.body.blocks[bb_id.0];
        let Some(term) = &bb.terminator else {
            return;
        };
        let loc = Self::loc_or_header(bb.terminator_span);

        match term {
            Terminator::Goto { .. } | Terminator::Unreachable => {}
            Terminator::Branch { condition, .. } => {
                self.check_operand(state, condition, loc, "", None, false);
            }
            Terminator::NarrowBind {
                source,
                destination,
                ..
            } => {
                self.check_operand(state, source, loc, "", None, false);
                state.mark_live(*destination);
            }
            Terminator::Switch { discriminant, .. } => {
                self.check_operand(state, discriminant, loc, "", None, false);
            }
            Terminator::Call {
                callee,
                args,
                ntypeargs,
                destination,
                ..
            } => {
                self.check_call_terminator(state, callee, args, *ntypeargs, destination, loc);
            }
            Terminator::CallValue {
                callee,
                args,
                destination,
                ..
            } => {
                self.check_call_terminator(state, callee, args, 0, destination, loc);
            }
            Terminator::VirtualCall {
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                ..
            } => {
                let sig = self.ctx.virtual_call_sig(method, *self_arg);
                let call_holder = LoanHolder::Temp(self.alloc_holder_id());
                let desc = format!("`{method}`");
                for (idx, arg) in args.iter().enumerate() {
                    let allow_once = idx
                        .checked_sub(*ntypeargs)
                        .and_then(|pi| sig.as_ref()?.is_non_escaping_once_param.get(pi))
                        .copied()
                        .unwrap_or(false);
                    if let Some((path, is_mut)) =
                        self.check_operand(state, arg, loc, &desc, None, allow_once)
                    {
                        state.add_loan(Loan {
                            path,
                            is_mut,
                            holder: call_holder,
                            what: desc.clone(),
                        });
                    }
                }
                state.release_holder(call_holder);
                self.check_write_destination(state, destination, loc);
            }
            Terminator::CallDynamic {
                callee,
                kind,
                destination,
                ..
            } => {
                self.check_operand(state, callee, loc, "", None, true);
                if callee.mode() == Some(AccessMode::Own)
                    && let Some(p) = callee.place()
                    && let Some(rp) = resolve_place(self.body, self.ctx, p)
                    && matches!(state.status.get(rp.root.0), Some(VarStatus::Moved(_)))
                {
                    state.status[rp.root.0] =
                        VarStatus::Moved("was used up by its first call".to_string());
                }
                match kind {
                    DynamicCallKind::Named {
                        args_map,
                        allow_coercion,
                        ret_ty,
                    } => {
                        self.check_operand(state, args_map, loc, "", None, false);
                        self.check_operand(state, allow_coercion, loc, "", None, false);
                        if let Some(rt) = ret_ty {
                            self.check_operand(state, rt, loc, "", None, false);
                        }
                    }
                    DynamicCallKind::Positional {
                        args_array,
                        marks_array,
                    } => {
                        self.check_operand(state, args_array, loc, "", None, false);
                        self.check_operand(state, marks_array, loc, "", None, false);
                    }
                }
                self.check_write_destination(state, destination, loc);
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                ..
            } => {
                for ta in type_args {
                    self.check_operand(state, ta, loc, "", None, false);
                }
                let call_holder = LoanHolder::Temp(self.alloc_holder_id());
                // `SlotRefLoad` only dereferences the `SlotRef` wrapper pointer; every
                // semantic read/write of the underlying value or its projected fields is
                // checked by the accompanying `BeginBorrow` (with the exact projected
                // place and `Borrow`/`BorrowMut` mode) or `SlotRefStore`. Checking the
                // whole `SlotRef` local here would falsely lock unrelated sibling fields.
                let is_slot_ref_load = matches!(
                    op,
                    baml_bcu::mir::CallHeapOp::Fallible(baml_bcu::mir::FallibleHeapOp::SlotRefLoad)
                );
                for (idx, arg) in args.iter().enumerate() {
                    let consumes = self.ctx.heap_op_consumes_arg(op, idx);
                    if !is_slot_ref_load
                        && let Some((path, is_mut)) =
                            self.check_operand(state, arg, loc, op.name(), None, false)
                    {
                        state.add_loan(Loan {
                            path,
                            is_mut,
                            holder: call_holder,
                            what: op.name().to_string(),
                        });
                    }
                    if self.ctx.is_inline_mir()
                        && consumes
                        && let PreOperand::Place {
                            mode,
                            place: Place::Local(l),
                        } = arg
                        && *mode != AccessMode::Own
                        && !self.body.locals.get(l.0).is_some_and(|d| d.meta.is_copy)
                    {
                        let synthetic_own = PreOperand::own(Place::Local(*l));
                        self.check_operand(state, &synthetic_own, loc, op.name(), None, false);
                    }
                }
                state.release_holder(call_holder);
                self.check_write_destination(state, destination, loc);
                if self.ctx.is_inline_mir()
                    && let Place::Local(dl) = destination
                    && let Some(slot) = state.inline_origins.get_mut(dl.0)
                {
                    *slot = call_heap_return_origin(*op);
                }
            }
            Terminator::Spawn { plan, future, .. } => {
                self.check_operand(state, plan, loc, "", None, false);
                self.check_write_destination(state, future, loc);
            }
            Terminator::Await {
                future,
                destination,
                ..
            } => {
                if !self.ctx.is_inline_mir() {
                    let fut_op = PreOperand::own(future.clone());
                    self.check_operand(state, &fut_op, loc, "`await`", None, false);
                }
                self.check_write_destination(state, destination, loc);
            }
            Terminator::Throw { value } => {
                self.check_operand(state, value, loc, "", None, false);
                // Do NOT emit `DropLocal` before `Throw`: `elaborate.rs:wire_unwind_cleanup_pads`
                // wires an unwind pad onto `Throw` that runs `defer`s and `_scope_abandon` FIRST
                // and drops live locals AFTERWARDS (so defers can still access live locals!).
                self.check_active_defers_at_state(state);
            }
            Terminator::Rethrow { value, context } => {
                self.check_operand(state, value, loc, "", None, false);
                self.check_operand(state, context, loc, "", None, false);
                self.check_active_defers_at_state(state);
            }
            Terminator::Return => {
                if self.ctx.is_inline_mir() {
                    if self.ctx.fn_ret_is_lends() {
                        self.emit(
                            DiagnosticId::ReturnBorrowWithoutLend,
                            loc,
                            format!(
                                "`{}`: `{LENDS}` inline MIR function must exit via `{LEND}` instead of `return;`",
                                self.ctx.fn_name()
                            ),
                        );
                    } else if !self.ctx.fn_ret_is_copy() {
                        match state.inline_origins.first().copied() {
                            Some(InlineOrigin::UnmarkedBorrow { from_field_copy }) => {
                                if from_field_copy {
                                    self.emit(
                                        DiagnosticId::ReturnBorrowWithoutLend,
                                        loc,
                                        format!(
                                            "`{}`: returning copied non-Copy field from borrowed parameter in owned return `_0` without `{LENDS}`",
                                            self.ctx.fn_name()
                                        ),
                                    );
                                } else {
                                    self.emit(
                                        DiagnosticId::ReturnBorrowWithoutLend,
                                        loc,
                                        format!(
                                            "`{}`: returning borrowed parameter/element in owned return `_0` without `{LENDS}`",
                                            self.ctx.fn_name()
                                        ),
                                    );
                                }
                            }
                            Some(InlineOrigin::MarkedBorrowed) => {
                                self.emit(
                                    DiagnosticId::ReturnBorrowWithoutLend,
                                    loc,
                                    format!(
                                        "`{}`: returning `heap.mark_borrowed` value in `_0` from non-`{LENDS}` function",
                                        self.ctx.fn_name()
                                    ),
                                );
                            }
                            _ => {}
                        }
                    }
                }
                self.record_exit_lexical_drops(state, bb_id);
            }
            Terminator::Phase(PreTerm::Lend { kind, value }) => {
                self.check_lend_terminator(state, bb_id, kind, value, loc, true);
            }
        }
    }

    fn lend_cleanup_suffix_start(bb: &baml_bcu::mir::BasicBlock<PreMir>) -> usize {
        if !matches!(bb.terminator, Some(Terminator::Phase(PreTerm::Lend { .. }))) {
            return bb.statements.len();
        }
        let mut idx = bb.statements.len();
        while idx > 0
            && matches!(
                bb.statements[idx - 1].kind,
                StatementKind::Phase(
                    PreStmt::DeferExit { .. }
                        | PreStmt::ScopeExit { .. }
                        | PreStmt::StorageDead { .. }
                )
            )
        {
            idx -= 1;
        }
        idx
    }

    fn check_lend_terminator(
        &mut self,
        state: &mut BlockState,
        bb_id: BlockId,
        kind: &LendKind,
        value: &PreOperand,
        loc: BorrowLocation,
        record_drops: bool,
    ) {
        let Some(clause) = self.ctx.fn_lends() else {
            self.emit(
                DiagnosticId::LendWithoutLendsClause,
                loc,
                format!("no `{LENDS}` clause in the function signature"),
            );
            self.check_operand(state, value, loc, "", None, false);
            if record_drops {
                self.record_exit_lexical_drops(state, bb_id);
            }
            return;
        };

        if self.ctx.is_inline_mir() {
            self.check_operand(state, value, loc, "", None, true);
            if !self.ctx.fn_ret_is_copy()
                && let Some(Place::Local(l)) = value.place()
                && matches!(
                    state.inline_origins.get(l.0),
                    Some(InlineOrigin::UnmarkedBorrow { .. })
                )
            {
                self.emit(
                    DiagnosticId::ReturnBorrowWithoutLend,
                    loc,
                    format!(
                        "`{}`: lending borrowed/parameter value from `{LENDS}` function without `heap.mark_borrowed`",
                        self.ctx.fn_name()
                    ),
                );
            }
            if record_drops {
                self.record_exit_lexical_drops(state, bb_id);
            }
            return;
        }

        let need_mut = clause.ret_mut;
        let clause_paths: Vec<(bool, PlacePath)> = clause
            .places
            .iter()
            .map(|lp| {
                let mut path = PlacePath::root(lp.param_local);
                let mut place = Place::Local(lp.param_local);
                for &f in &lp.fields {
                    place = Place::Field {
                        base: Box::new(place),
                        field: f,
                    };
                    let fm = self.ctx.field_meta(&place);
                    path = path.push_field(fm.name);
                }
                (lp.is_mut, path)
            })
            .collect();

        let mut raw_sources: Vec<(PlacePath, bool)> = Vec::new();
        match kind {
            LendKind::MoveExclusive(local) => {
                self.check_live(state, *local, loc);
                if let Some(decl) = self.body.locals.get(local.0) {
                    if decl.meta.kind == LocalKind::Own && !decl.meta.is_param {
                        let name = local_display_name(self.body, *local);
                        self.emit(
                            DiagnosticId::BorrowEscapesScope,
                            loc,
                            format!(
                                "`{name}` is local `{OWN}` and ends when this function exits — `return` it instead"
                            ),
                        );
                    }
                    self.check_loan_conflicts(
                        state,
                        &PlacePath::root(*local),
                        true,
                        false,
                        loc,
                        Some(LoanHolder::Binding(*local)),
                    );
                    let held: Vec<(PlacePath, bool)> = state
                        .loans
                        .iter()
                        .filter(|l| l.holder == LoanHolder::Binding(*local))
                        .map(|l| (l.path.clone(), l.is_mut))
                        .collect();
                    if need_mut
                        && (decl.meta.kind == LocalKind::Borrow
                            || (decl.meta.kind == LocalKind::Exclusive
                                && !decl.meta.is_mut_binding))
                    {
                        let name = local_display_name(self.body, *local);
                        self.emit(
                            DiagnosticId::LendMutFromShared,
                            loc,
                            format!("`{name}` is only a look, the result says `{MUT}`"),
                        );
                    }
                    raw_sources.extend(held);
                    // Ownership of the exclusive view transfers to the caller.
                    state.status[local.0] = VarStatus::Moved(format!("was lent via `{LEND}`"));
                }
            }
            LendKind::Borrow(place) => {
                if let Some(rp) = resolve_place(self.body, self.ctx, place) {
                    self.check_live(state, rp.root, loc);
                    if need_mut {
                        let decl = &self.body.locals[rp.root.0];
                        let writable = !decl.meta.is_global
                            && decl.meta.kind != LocalKind::Borrow
                            && !rp.is_frozen
                            && !decl.meta.is_frozen_own;
                        if !writable {
                            let rname = local_display_name(self.body, rp.root);
                            let nm = rp.path.display_name(&rname);
                            self.emit(
                                DiagnosticId::LendMutFromShared,
                                loc,
                                format!("`{nm}` is only a look, the result says `{MUT}`"),
                            );
                        }
                        if !self.ctx.place_exact_type_matches_local(Local(0), place) {
                            self.emit(
                                DiagnosticId::MutBorrowTypeMismatch,
                                loc,
                                format!("`{LENDS} {MUT}` return requires an exact type match"),
                            );
                        }
                        self.check_loan_conflicts(state, &rp.path, true, false, loc, None);
                    } else {
                        self.check_loan_conflicts(state, &rp.path, false, false, loc, None);
                    }
                    raw_sources.push((rp.path, need_mut));
                }
            }
        }

        // Resolve all sources transitively back to non-`Own` parameters and verify `lends` coverage.
        let mut resolved_lent_loans: Vec<(PlacePath, bool)> = Vec::new();
        for (spath, smut) in &raw_sources {
            let mut visited = FxHashSet::default();
            let resolved = self.resolve_lend_sources(state, spath, *smut, loc, &mut visited);
            for (q, qm) in resolved {
                let covered = clause_paths
                    .iter()
                    .any(|(cm, cp)| cp.is_prefix_of(&q) && (*cm || !qm));
                if !covered {
                    let rname = local_display_name(self.body, q.root);
                    self.emit(
                        DiagnosticId::LendNotInClause,
                        loc,
                        format!("`{rname}` is not covered by `{LENDS}`"),
                    );
                }
                resolved_lent_loans.push((q, qm));
            }
        }

        // Dry-run all active `defer` bodies under the active lent loans!
        self.dry_run_defers_under_lend(state, &resolved_lent_loans, loc);

        if record_drops {
            self.record_exit_lexical_drops(state, bb_id);
        }
    }

    fn run(self) -> CheckOutput {
        self.run_with_initial_status(None)
    }

    fn run_as_defer(mut self, initial_status: Option<&[VarStatus]>) -> CheckOutput {
        self.is_defer = true;
        self.run_with_initial_status(initial_status)
    }

    fn run_with_initial_status(mut self, initial_status: Option<&[VarStatus]>) -> CheckOutput {
        let n_blocks = self.body.blocks.len();
        if n_blocks == 0 {
            return CheckOutput {
                diagnostics: self.diagnostics,
                binding_lifetimes: self.binding_lifetimes,
                drop_plan: DropPlan {
                    drop_before_stmt: self.drop_before_stmt,
                    drop_before_term: self.drop_before_term,
                    nested: self.nested_drops,
                },
            };
        }

        let succs = cfg::successors(self.body);
        let rpo = cfg::reverse_postorder(self.body.entry.0, &succs);

        let mut block_in: Vec<Option<BlockState>> = vec![None; n_blocks];
        let mut entry_state = BlockState::entry(self.body, self.ctx);
        if let Some(inherited) = initial_status {
            for (slot, st) in entry_state.status.iter_mut().zip(inherited.iter()) {
                *slot = st.clone();
            }
        }
        if self.is_defer {
            entry_state.maybe_init.fill(false);
        }
        block_in[self.body.entry.0] = Some(entry_state);

        // Track which locals were `Live` upon entering each `try`/`catch` region
        // (keyed by handler `BlockId`) so moves anywhere inside the `try` region
        // report `"may have been given away before the error"` in the handler.
        let mut try_entry_live: FxHashMap<BlockId, Vec<bool>> = FxHashMap::default();
        if let Some(handler) = self.body.blocks[self.body.entry.0].unwind {
            let live: Vec<bool> = block_in[self.body.entry.0]
                .as_ref()
                .map(|s| s.status.iter().map(|st| *st == VarStatus::Live).collect())
                .unwrap_or_default();
            try_entry_live.insert(handler, live);
        }

        // Phase 1: Forward worklist fixpoint (no diagnostics emitted during convergence).
        self.emit_diags = false;
        let mut changed = true;
        while changed {
            changed = false;
            for &bi in &rpo {
                let Some(mut state) = block_in[bi].clone() else {
                    continue;
                };
                let bb = &self.body.blocks[bi];
                if let Some(landing) = bb.landing {
                    state.mark_live(landing.error_local);
                    state.mark_live(landing.context_local);
                }
                let entry_status = state.status.clone();
                let cleanup_start = Self::lend_cleanup_suffix_start(bb);
                for stmt_idx in 0..cleanup_start {
                    self.step_stmt(&mut state, bb.id, stmt_idx, &bb.statements);
                }
                let state_before_term = if cleanup_start < bb.statements.len() {
                    if let Some(Terminator::Phase(PreTerm::Lend { kind, value })) = &bb.terminator {
                        let loc = Self::loc_or_header(bb.terminator_span);
                        self.check_lend_terminator(&mut state, bb.id, kind, value, loc, false);
                    }
                    for stmt_idx in cleanup_start..bb.statements.len() {
                        self.step_stmt(&mut state, bb.id, stmt_idx, &bb.statements);
                    }
                    let sbt = state.clone();
                    self.record_exit_lexical_drops(&state, bb.id);
                    sbt
                } else {
                    let sbt = state.clone();
                    self.step_terminator(&mut state, bb.id);
                    sbt
                };

                for &si in &succs[bi] {
                    let is_unwind_edge = bb.unwind == Some(BlockId(si));
                    if is_unwind_edge && !crate::close_borrows::block_can_unwind(bb) {
                        continue;
                    }
                    let mut edge_state = if is_unwind_edge {
                        let mut u = state.clone();
                        // If the terminator threw before writing its destination, the
                        // destination retains its pre-terminator status, loans, and origin.
                        if let Some(term) = &bb.terminator
                            && let Some(dest_l) = term_destination_local(term)
                        {
                            if let Some(prev_st) = state_before_term.status.get(dest_l.0)
                                && let Some(slot) = u.status.get_mut(dest_l.0)
                            {
                                *slot = prev_st.clone();
                            }
                            if let Some(prev_orig) = state_before_term.inline_origins.get(dest_l.0)
                                && let Some(slot) = u.inline_origins.get_mut(dest_l.0)
                            {
                                *slot = *prev_orig;
                            }
                            u.release_holder(LoanHolder::Binding(dest_l));
                            for loan in &state_before_term.loans {
                                if loan.holder == LoanHolder::Binding(dest_l) {
                                    u.add_loan(loan.clone());
                                }
                            }
                        }
                        let handler_live = try_entry_live.get(&BlockId(si));
                        for (idx, st) in u.status.iter_mut().enumerate() {
                            let was_live = entry_status.get(idx) == Some(&VarStatus::Live)
                                || handler_live
                                    .is_some_and(|v| v.get(idx).copied().unwrap_or(false));
                            if was_live && matches!(st, VarStatus::Moved(_)) {
                                *st = VarStatus::Moved(
                                    "may have been given away before the error".to_string(),
                                );
                            }
                        }
                        // Unwinding into `BlockId(si)` runs `_scope_abandon` for every scope
                        // entered inside this `try` region (releasing all its task loans) and
                        // runs every `defer` registered inside this `try` region!
                        let unwound_scopes: Vec<u32> = u
                            .active_scopes
                            .iter()
                            .filter(|(_, _, def_u)| *def_u == Some(BlockId(si)))
                            .map(|(sid, _, _)| *sid)
                            .collect();
                        if !unwound_scopes.is_empty() {
                            u.active_scopes
                                .retain(|(_, _, def_u)| *def_u != Some(BlockId(si)));
                            for sid in unwound_scopes {
                                u.release_holder(LoanHolder::Scope(sid));
                            }
                        }
                        let unwound_defers: Vec<u32> = u
                            .active_defers
                            .iter()
                            .filter(|(_, _, _, def_u)| *def_u == Some(BlockId(si)))
                            .map(|(did, _, _, _)| *did)
                            .collect();
                        if !unwound_defers.is_empty() {
                            u.active_defers
                                .retain(|(_, _, _, def_u)| *def_u != Some(BlockId(si)));
                            u.pinned_defers
                                .retain(|(did, _)| !unwound_defers.contains(did));
                        }
                        u
                    } else {
                        state.clone()
                    };
                    if !is_unwind_edge
                        && let Some(succ_handler) = self.body.blocks[si].unwind
                        && bb.unwind != Some(succ_handler)
                    {
                        let entry = try_entry_live
                            .entry(succ_handler)
                            .or_insert_with(|| vec![false; edge_state.status.len()]);
                        for (slot, st) in entry.iter_mut().zip(edge_state.status.iter()) {
                            if *st == VarStatus::Live {
                                *slot = true;
                            }
                        }
                    }
                    if let Some(Terminator::NarrowBind {
                        source,
                        destination,
                        then_block,
                        ..
                    }) = &bb.terminator
                        && BlockId(si) == *then_block
                        && let Some(src_p) = source.place()
                        && let Some(rp) = resolve_place(self.body, self.ctx, src_p)
                        && let Some(dest_decl) = self.body.locals.get(destination.0)
                        && matches!(
                            dest_decl.meta.kind,
                            LocalKind::Borrow | LocalKind::BorrowMut | LocalKind::Exclusive
                        )
                        && destination != &rp.root
                    {
                        edge_state.release_holder(LoanHolder::Binding(*destination));
                        let d_name = local_display_name(self.body, *destination);
                        edge_state.add_loan(Loan {
                            path: rp.path,
                            is_mut: dest_decl.meta.kind == LocalKind::BorrowMut
                                || dest_decl.meta.is_mut_binding,
                            holder: LoanHolder::Binding(*destination),
                            what: format!("`{d_name}`"),
                        });
                    }
                    match &mut block_in[si] {
                        None => {
                            block_in[si] = Some(edge_state);
                            changed = true;
                        }
                        Some(existing) => {
                            if existing.join_from(&edge_state) {
                                changed = true;
                            }
                        }
                    }
                }
            }
        }

        // Phase 2: Single final verification pass in RPO order to emit exact diagnostics,
        // compute `binding_lifetimes`, and record lexical `DropLocal` insertions.
        self.emit_diags = true;
        for &bi in &rpo {
            let Some(mut state) = block_in[bi].clone() else {
                continue;
            };
            let bb = &self.body.blocks[bi];
            if let Some(landing) = bb.landing {
                if let Some(slot) = state.status.get_mut(landing.error_local.0) {
                    *slot = VarStatus::Live;
                }
                if let Some(slot) = state.status.get_mut(landing.context_local.0) {
                    *slot = VarStatus::Live;
                }
            }
            let cleanup_start = Self::lend_cleanup_suffix_start(bb);
            for stmt_idx in 0..cleanup_start {
                self.step_stmt(&mut state, bb.id, stmt_idx, &bb.statements);
            }
            if cleanup_start < bb.statements.len() {
                if let Some(Terminator::Phase(PreTerm::Lend { kind, value })) = &bb.terminator {
                    let loc = Self::loc_or_header(bb.terminator_span);
                    self.check_lend_terminator(&mut state, bb.id, kind, value, loc, false);
                }
                for stmt_idx in cleanup_start..bb.statements.len() {
                    self.step_stmt(&mut state, bb.id, stmt_idx, &bb.statements);
                }
                self.record_exit_lexical_drops(&state, bb.id);
            } else {
                self.step_terminator(&mut state, bb.id);
            }
        }

        // Ensure any reachable `DeferRegister` that never reached a normal exit or `Throw`
        // (e.g. followed only by a `-> never` call that unwinds) still gets a lexical drop plan.
        for &bi in &rpo {
            for (stmt_idx, stmt) in self.body.blocks[bi].statements.iter().enumerate() {
                if let StatementKind::Phase(PreStmt::DeferRegister {
                    body: defer_body, ..
                }) = &stmt.kind
                    && !self.nested_drops.contains_key(&(bi, stmt_idx))
                {
                    let sub = Checker::new(defer_body, self.ctx).run_as_defer(None);
                    self.nested_drops.insert((bi, stmt_idx), sub.drop_plan);
                }
            }
        }

        CheckOutput {
            diagnostics: self.diagnostics,
            binding_lifetimes: self.binding_lifetimes,
            drop_plan: DropPlan {
                drop_before_stmt: self.drop_before_stmt,
                drop_before_term: self.drop_before_term,
                nested: self.nested_drops,
            },
        }
    }
}

fn materialize_drop_plan(body: &mut MirBody<PreMir>, plan: DropPlan) {
    // Materialize nested sub-bodies first while `(bi, stmt_idx)` indices are still exact.
    for ((bi, stmt_idx), child_plan) in plan.nested {
        if let Some(stmt) = body
            .blocks
            .get_mut(bi)
            .and_then(|bb| bb.statements.get_mut(stmt_idx))
            && let StatementKind::Phase(
                PreStmt::ClosureBody { body: nested, .. }
                | PreStmt::DeferRegister { body: nested, .. },
            ) = &mut stmt.kind
        {
            materialize_drop_plan(nested, child_plan);
        }
    }
    materialize_lexical_drops(body, plan.drop_before_stmt, &plan.drop_before_term);
}

fn materialize_lexical_drops(
    body: &mut MirBody<PreMir>,
    mut drop_before_stmt: Vec<FxHashMap<usize, Vec<Local>>>,
    drop_before_term: &[Vec<Local>],
) {
    for (bi, bb) in body.blocks.iter_mut().enumerate() {
        let has_stmt_drops = !drop_before_stmt[bi].is_empty();
        let has_term_drops = !drop_before_term[bi].is_empty();
        if !has_stmt_drops && !has_term_drops {
            continue;
        }
        let old = std::mem::take(&mut bb.statements);
        let mut new_stmts = Vec::with_capacity(old.len() + drop_before_term[bi].len() + 4);
        for (idx, stmt) in old.into_iter().enumerate() {
            if let Some(locals) = drop_before_stmt[bi].remove(&idx) {
                for l in locals {
                    new_stmts.push(Statement {
                        kind: StatementKind::Phase(PreStmt::DropLocal { local: l }),
                        span: None,
                    });
                }
            }
            new_stmts.push(stmt);
        }
        for &l in &drop_before_term[bi] {
            new_stmts.push(Statement {
                kind: StatementKind::Phase(PreStmt::DropLocal { local: l }),
                span: None,
            });
        }
        bb.statements = new_stmts;
    }
}

/// Run Hylo-style CFG [`close_borrows`] followed by pure-CFG ownership and borrow
/// checking + lexical [`PreStmt::DropLocal`] elaboration on `body`.
///
/// Returns `(`[`CheckedPreMir`]`, Vec<`[`BorrowDiagnostic`]`>)`.
pub fn check_and_close_borrows(
    mut body: MirBody<PreMir>,
    ctx: &dyn BorrowCheckCtx,
) -> (CheckedPreMir, Vec<BorrowDiagnostic>) {
    let mut pre_diags = Vec::new();
    if ctx.is_inline_mir()
        && let Err(bad_blocks) = cfg::check(&body)
    {
        pre_diags.push(BorrowDiagnostic::new(
            DiagnosticId::LoweringError,
            BorrowLocation::FunctionHeader,
            format!(
                "`{}`: irreducible CFG in inline MIR (blocks {bad_blocks:?})",
                ctx.fn_name()
            ),
        ));
    }

    close_borrows(&mut body);

    let mut out = Checker::new(&body, ctx).run();

    materialize_drop_plan(&mut body, out.drop_plan);

    pre_diags.append(&mut out.diagnostics);
    (CheckedPreMir::new(body, out.binding_lifetimes), pre_diags)
}

#[cfg(test)]
mod tests {
    use baml_base::Name;
    use baml_bcu::mir::{
        BasicBlock, BlockId, CallHeapOp, ClosureKind, Constant, FallibleHeapOp,
        InPlaceMutAllocHeapOp, IndexKind, InlineHeapOp, Landing, Local, LocalDecl, LocalKind,
        MirBody, Place, PureHeapOp, RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
    };
    use baml_compiler_diagnostics::DiagnosticId;
    use baml_compiler2_ast::CaptureMode;
    use rustc_hash::FxHashMap;

    use super::*;
    use crate::{
        ctx::{ElemMeta, FieldMeta, LendsClauseInfo, LendsPlaceInfo},
        pre_mir::{
            ConstructKind, LendKind, PreCapture, PreLocalMeta, PreMir, PreOperand, PreStmt, PreTerm,
        },
    };

    struct MockCtx {
        name: String,
        lends: Option<LendsClauseInfo>,
        inline_mir: bool,
        ret_is_copy: bool,
        fields: FxHashMap<(Local, Vec<usize>), FieldMeta>,
        elems: FxHashMap<(Local, Vec<usize>), ElemMeta>,
    }

    impl MockCtx {
        fn new(name: &str) -> Self {
            Self {
                name: name.to_string(),
                lends: None,
                inline_mir: false,
                ret_is_copy: true,
                fields: FxHashMap::default(),
                elems: FxHashMap::default(),
            }
        }

        fn with_lends(mut self, lends: LendsClauseInfo) -> Self {
            self.lends = Some(lends);
            self.ret_is_copy = false;
            self
        }

        fn with_inline_mir(mut self, ret_is_copy: bool) -> Self {
            self.inline_mir = true;
            self.ret_is_copy = ret_is_copy;
            self
        }

        fn with_field(
            mut self,
            root: Local,
            chain: Vec<usize>,
            name: &str,
            is_mut: bool,
            is_copy: bool,
        ) -> Self {
            self.fields.insert(
                (root, chain),
                FieldMeta {
                    name: Name::new(name),
                    is_mut,
                    is_copy,
                    may_drop: !is_copy,
                    is_drop_class: false,
                },
            );
            self
        }

        fn with_elem(mut self, root: Local, chain: Vec<usize>, is_copy: bool) -> Self {
            self.elems.insert(
                (root, chain),
                ElemMeta {
                    is_copy,
                    may_drop: !is_copy,
                },
            );
            self
        }
    }

    impl BorrowCheckCtx for MockCtx {
        fn fn_lends(&self) -> Option<&LendsClauseInfo> {
            self.lends.as_ref()
        }

        fn is_inline_mir(&self) -> bool {
            self.inline_mir
        }

        fn field_meta(&self, place: &Place) -> FieldMeta {
            fn extract(place: &Place, chain: &mut Vec<usize>) -> Local {
                match place {
                    Place::Local(l) | Place::Deref(baml_bcu::mir::CellId::Local(l)) => *l,
                    Place::Field { base, field } => {
                        let r = extract(base, chain);
                        chain.push(*field);
                        r
                    }
                    Place::Index { base, .. } => extract(base, chain),
                    Place::Deref(baml_bcu::mir::CellId::Capture(_)) | Place::Capture(_) => Local(0),
                }
            }
            let mut field_chain = Vec::new();
            let root_local = extract(place, &mut field_chain);
            self.fields
                .get(&(root_local, field_chain.clone()))
                .cloned()
                .unwrap_or_else(|| FieldMeta {
                    name: Name::new(format!("f{}", field_chain.last().copied().unwrap_or(0))),
                    is_mut: true,
                    is_copy: false,
                    may_drop: true,
                    is_drop_class: false,
                })
        }

        fn elem_meta(&self, place: &Place) -> ElemMeta {
            fn extract(place: &Place, chain: &mut Vec<usize>) -> Local {
                match place {
                    Place::Local(l) | Place::Deref(baml_bcu::mir::CellId::Local(l)) => *l,
                    Place::Field { base, field } => {
                        let r = extract(base, chain);
                        chain.push(*field);
                        r
                    }
                    Place::Index { base, .. } => extract(base, chain),
                    Place::Deref(baml_bcu::mir::CellId::Capture(_)) | Place::Capture(_) => Local(0),
                }
            }
            let mut field_chain = Vec::new();
            let root_local = extract(place, &mut field_chain);
            self.elems
                .get(&(root_local, field_chain))
                .copied()
                .unwrap_or(ElemMeta {
                    is_copy: false,
                    may_drop: true,
                })
        }

        fn fn_ret_is_copy(&self) -> bool {
            self.ret_is_copy
        }

        fn fn_name(&self) -> &str {
            &self.name
        }
    }

    fn decl(name: Option<&str>, meta: PreLocalMeta) -> LocalDecl<PreMir> {
        LocalDecl {
            name: name.map(Name::new),
            ty: RuntimeTy::Unknown,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta,
        }
    }

    fn stmt(kind: StatementKind<PreMir>) -> Statement<PreMir> {
        Statement { kind, span: None }
    }

    fn phase(pre: PreStmt) -> Statement<PreMir> {
        stmt(StatementKind::Phase(pre))
    }

    fn make_body(
        locals: Vec<LocalDecl<PreMir>>,
        blocks: Vec<BasicBlock<PreMir>>,
    ) -> MirBody<PreMir> {
        MirBody {
            blocks,
            entry: BlockId(0),
            locals,
            captures: Vec::new(),
        }
    }

    #[test]
    fn use_after_move_and_use_after_drop_and_partial_move() {
        // _0: ret, _1: own param x (non-copy), _2: temp
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 2, false, true)),
        ];

        // 1. Use-after-move
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::own(Place::Local(Local(1)))),
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(1)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) =
            check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &MockCtx::new("f"));
        assert!(
            diags.iter().any(|d| d.id == DiagnosticId::UseAfterMove),
            "expected UseAfterMove, got {diags:?}"
        );

        // 2. Use-after-drop
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::DropLocal { local: Local(1) }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(1)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) =
            check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &MockCtx::new("f"));
        assert!(
            diags.iter().any(|d| d.id == DiagnosticId::UseAfterDrop),
            "expected UseAfterDrop, got {diags:?}"
        );

        // 3. Partial move (`own x.a`)
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(2)),
            value: Rvalue::Use(PreOperand::own(Place::Field {
                base: Box::new(Place::Local(Local(1))),
                field: 0,
            })),
        })];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("f"));
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::MoveOfPartialValue),
            "expected MoveOfPartialValue, got {diags:?}"
        );
    }

    #[test]
    fn move_of_exclusive_rejected_but_lend_move_exclusive_allowed_and_lend_local_own_rejected() {
        // _0: ret, _1: borrow param p, _2: exclusive view v, _3: local own loc_x, _4: temp
        let locals = vec![
            decl(
                None,
                PreLocalMeta::temp(LocalKind::Exclusive, 0, false, true),
            ),
            decl(
                Some("p"),
                PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
            ),
            decl(
                Some("v"),
                PreLocalMeta::binding(LocalKind::Exclusive, 2, false, true, 0),
            ),
            decl(
                Some("loc_x"),
                PreLocalMeta::binding(LocalKind::Own, 3, false, true, 0),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 4, false, true)),
        ];
        let ctx = MockCtx::new("f").with_lends(LendsClauseInfo {
            ret_mut: false,
            places: vec![LendsPlaceInfo {
                param_local: Local(1),
                fields: vec![],
                is_mut: false,
            }],
        });

        // A. Moving `Exclusive` via `AccessMode::Own` is rejected with `MoveOfBorrowedValue`.
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::Construct {
                dest: Place::Local(Local(2)),
                kind: ConstructKind::Exclusive,
                rvalue: Rvalue::Use(PreOperand::borrow(Place::Local(Local(1)))),
                has_mut_struct_field: false,
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::own(Place::Local(Local(2)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);
        let (_, diags) = check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::MoveOfBorrowedValue),
            "expected MoveOfBorrowedValue when moving LocalKind::Exclusive, got {diags:?}"
        );

        // B. `PreTerm::Lend(LendKind::MoveExclusive(v))` is ALLOWED!
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::Construct {
            dest: Place::Local(Local(2)),
            kind: ConstructKind::Exclusive,
            rvalue: Rvalue::Use(PreOperand::borrow(Place::Local(Local(1)))),
            has_mut_struct_field: false,
        })];
        bb0.terminator = Some(Terminator::Phase(PreTerm::Lend {
            kind: LendKind::MoveExclusive(Local(2)),
            value: PreOperand::borrow(Place::Local(Local(2))),
        }));
        let (_, diags) = check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &ctx);
        assert!(
            diags.is_empty(),
            "expected Lend(MoveExclusive) to succeed, got {diags:?}"
        );

        // C. `PreTerm::Lend(LendKind::Borrow(Place::Local(loc_x)))` on local `Own` is REJECTED!
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(3)),
            value: Rvalue::Use(PreOperand::constant(Constant::Int(42))),
        })];
        bb0.terminator = Some(Terminator::Phase(PreTerm::Lend {
            kind: LendKind::Borrow(Place::Local(Local(3))),
            value: PreOperand::borrow(Place::Local(Local(3))),
        }));
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::BorrowEscapesScope),
            "expected BorrowEscapesScope when lending local own, got {diags:?}"
        );
    }

    #[test]
    fn field_disjoint_mut_borrows_allowed_overlapping_rejected() {
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("s"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("ra"),
                PreLocalMeta::binding(LocalKind::BorrowMut, 2, false, false, 0),
            ),
            decl(
                Some("rb"),
                PreLocalMeta::binding(LocalKind::BorrowMut, 3, false, false, 0),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 4, true, false)),
        ];
        let ctx = MockCtx::new("f")
            .with_field(Local(1), vec![0], "a", true, false)
            .with_field(Local(1), vec![1], "b", true, false);

        // Disjoint fields `s.a` and `s.b` both borrowed mutably simultaneously -> OK!
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow_mut(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })],
                is_mut: true,
                is_lends_result: false,
            }),
            phase(PreStmt::BeginBorrow {
                dest: Local(3),
                sources: vec![PreOperand::borrow_mut(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 1,
                })],
                is_mut: true,
                is_lends_result: false,
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(2)))),
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(3)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &ctx);
        assert!(
            diags.is_empty(),
            "disjoint mut borrows should succeed, got {diags:?}"
        );

        // Overlapping borrows on same field `s.a` -> WriteOfBorrowedValue!
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow_mut(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })],
                is_mut: true,
                is_lends_result: false,
            }),
            phase(PreStmt::BeginBorrow {
                dest: Local(3),
                sources: vec![PreOperand::borrow_mut(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })],
                is_mut: true,
                is_lends_result: false,
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(2)))),
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(3)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::WriteOfBorrowedValue),
            "expected WriteOfBorrowedValue on overlapping mut borrows, got {diags:?}"
        );
    }

    #[test]
    fn close_borrows_if_else_loop_catch_unwind_chained_lends_and_binding_lifetime() {
        // Test 1: `catch` unwind edge (Item #14):
        // bb0: r = BeginBorrow(x); Call(may_throw, [r], target: bb1, unwind: Some(bb2))
        // bb1: return (r dies at start of bb1)
        // bb2 (catch handler): x = new_val (r MUST be closed at start of bb2!)
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("r"),
                PreLocalMeta::binding(LocalKind::BorrowMut, 2, false, false, 0),
            ),
            decl(
                Some("err"),
                PreLocalMeta::temp(LocalKind::Own, 3, true, false),
            ),
            decl(
                Some("ctx"),
                PreLocalMeta::temp(LocalKind::Own, 4, true, false),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 5, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.unwind = Some(BlockId(2));
        bb0.statements = vec![phase(PreStmt::BeginBorrow {
            dest: Local(2),
            sources: vec![PreOperand::borrow_mut(Place::Local(Local(1)))],
            is_mut: true,
            is_lends_result: false,
        })];
        bb0.terminator = Some(Terminator::Call {
            has_trace: false,
            callee: PreOperand::constant(Constant::Int(0)),
            args: vec![PreOperand::borrow(Place::Local(Local(2)))],
            ntypeargs: 0,
            destination: Place::Local(Local(5)),
            target: BlockId(1),
            unwind: Some(BlockId(2)),
        });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Return);

        let mut bb2 = BasicBlock::new(BlockId(2));
        bb2.landing = Some(Landing {
            error_local: Local(3),
            context_local: Local(4),
        });
        bb2.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(1)),
            value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
        })];
        bb2.terminator = Some(Terminator::Return);

        let (checked, diags) = check_and_close_borrows(
            make_body(locals, vec![bb0, bb1, bb2]),
            &MockCtx::new("catch_test"),
        );
        assert!(
            diags.is_empty(),
            "catch unwind should close r before mutating x: {diags:?}"
        );
        assert!(
            matches!(
                checked.body().blocks[2].statements.first().map(|s| &s.kind),
                Some(StatementKind::Phase(PreStmt::EndBorrow { local })) if *local == Local(2)
            ),
            "expected EndBorrow(_2) at start of catch handler bb2"
        );

        // Test 2: Chained `BeginBorrow` (`LendsTemp`, Item #5):
        // x -> t1 (is_lends_result) -> t2 (is_lends_result);
        // mutating `x` while `t2` is still live MUST fail because `t1` is extended by `t2`!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(Some("t1"), {
                let mut m = PreLocalMeta::temp(LocalKind::Borrow, 2, false, true);
                m.is_lends_temp = true;
                m
            }),
            decl(Some("t2"), {
                let mut m = PreLocalMeta::temp(LocalKind::Borrow, 3, false, true);
                m.is_lends_temp = true;
                m
            }),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 4, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow(Place::Local(Local(1)))],
                is_mut: false,
                is_lends_result: true,
            }),
            phase(PreStmt::BeginBorrow {
                dest: Local(3),
                sources: vec![PreOperand::borrow(Place::Local(Local(2)))],
                is_mut: false,
                is_lends_result: true,
            }),
            // Attempt to mutate `x` while `t2` is still live!
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(PreOperand::constant(Constant::Int(9))),
            }),
            // Last use of `t2` AFTER mutating `x`!
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(3)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (checked, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("chained_lends"));
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::WriteOfBorrowedValue),
            "expected WriteOfBorrowedValue on chained lends temp, got {diags:?}"
        );
        // Verify both `DropIfOwned` and `EndBorrow` were emitted in reverse decl_seq (t2 before t1).
        let closes: Vec<(bool, Local)> = checked.body().blocks[0]
            .statements
            .iter()
            .filter_map(|s| match &s.kind {
                StatementKind::Phase(PreStmt::DropIfOwned { local }) => Some((true, *local)),
                StatementKind::Phase(PreStmt::EndBorrow { local }) => Some((false, *local)),
                _ => None,
            })
            .collect();
        assert_eq!(
            closes,
            vec![
                (true, Local(3)),
                (false, Local(3)),
                (true, Local(2)),
                (false, Local(2)),
            ]
        );

        // Test 3: `BindingLifetime` MUST NOT count as a use!
        // r = BeginBorrow(x); x = 1 (allowed because r is dead!); BindingLifetime(r) -> DoesNotExist!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("r"),
                PreLocalMeta::binding(LocalKind::Borrow, 2, false, false, 0),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, true, false)),
        ];
        let dummy_expr: ExprId = la_arena::Idx::from_raw(la_arena::RawIdx::from_u32(0));
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow(Place::Local(Local(1)))],
                is_mut: false,
                is_lends_result: false,
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
            }),
            phase(PreStmt::BindingLifetime {
                dest: Place::Local(Local(3)),
                expr: dummy_expr,
                target: Some(Place::Local(Local(2))),
                is_global: false,
                global_name: None,
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (checked, diags) = check_and_close_borrows(
            make_body(locals, vec![bb0]),
            &MockCtx::new("binding_lifetime_no_use"),
        );
        assert!(
            diags.is_empty(),
            "BindingLifetime must not extend borrow: {diags:?}"
        );
        assert_eq!(
            checked.binding_lifetimes.get(&dummy_expr).map(|i| i.level),
            Some(BindingLevel::DoesNotExist)
        );
    }

    #[test]
    fn loop_back_edge_and_if_else_short_circuit_close_borrows() {
        // Loop back-edge: moving outer `x` inside loop body must report UseAfterMove!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("cond"),
                PreLocalMeta::param(LocalKind::Own, 2, true, false),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, false, true)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Branch {
            condition: PreOperand::copy(Place::Local(Local(2))),
            then_block: BlockId(2),
            else_block: BlockId(3),
        });

        let mut bb2 = BasicBlock::new(BlockId(2));
        bb2.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(3)),
            value: Rvalue::Use(PreOperand::own(Place::Local(Local(1)))),
        })];
        bb2.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb3 = BasicBlock::new(BlockId(3));
        bb3.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(
            make_body(locals, vec![bb0, bb1, bb2, bb3]),
            &MockCtx::new("loop_move"),
        );
        assert!(
            diags.iter().any(|d| d.id == DiagnosticId::UseAfterMove),
            "moving outer local inside loop must trigger UseAfterMove: {diags:?}"
        );

        // Short-circuit / if-else branch: borrow `r` live in `then` (bb1) and dead in `else` (bb2),
        // so `bb2` must close `r` at start and allow mutating `x`!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("c"),
                PreLocalMeta::param(LocalKind::Own, 2, true, false),
            ),
            decl(
                Some("r"),
                PreLocalMeta::binding(LocalKind::Borrow, 3, false, false, 0),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 4, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::BeginBorrow {
            dest: Local(3),
            sources: vec![PreOperand::borrow(Place::Local(Local(1)))],
            is_mut: false,
            is_lends_result: false,
        })];
        bb0.terminator = Some(Terminator::Branch {
            condition: PreOperand::copy(Place::Local(Local(2))),
            then_block: BlockId(1),
            else_block: BlockId(2),
        });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(4)),
            value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(3)))),
        })];
        bb1.terminator = Some(Terminator::Return);

        let mut bb2 = BasicBlock::new(BlockId(2));
        bb2.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(1)),
            value: Rvalue::Use(PreOperand::constant(Constant::Int(7))),
        })];
        bb2.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(
            make_body(locals, vec![bb0, bb1, bb2]),
            &MockCtx::new("if_else_nll"),
        );
        assert!(
            diags.is_empty(),
            "else branch should close r before mutating x: {diags:?}"
        );
    }

    #[test]
    fn defer_in_lend_conflict_and_lexical_drop_and_global_spawn() {
        // 1. Defer modifying a lent parameter conflicts with `lend`!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Borrow, 0, false, false)),
            decl(
                Some("p"),
                PreLocalMeta::param(LocalKind::BorrowMut, 1, false, false),
            ),
        ];
        let mut defer_bb = BasicBlock::new(BlockId(0));
        defer_bb.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(1)),
            value: Rvalue::Use(PreOperand::constant(Constant::Int(0))),
        })];
        defer_bb.terminator = Some(Terminator::Return);
        let defer_body = make_body(locals.clone(), vec![defer_bb]);

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::DeferRegister {
            defer_id: 1,
            pinned_locals: vec![Local(1)],
            body: Box::new(defer_body),
        })];
        bb0.terminator = Some(Terminator::Phase(PreTerm::Lend {
            kind: LendKind::Borrow(Place::Local(Local(1))),
            value: PreOperand::borrow(Place::Local(Local(1))),
        }));
        let ctx = MockCtx::new("defer_lend").with_lends(LendsClauseInfo {
            ret_mut: false,
            places: vec![LendsPlaceInfo {
                param_local: Local(1),
                fields: vec![],
                is_mut: false,
            }],
        });
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::DeferInLendConflict),
            "expected DeferInLendConflict on lend, got {diags:?}"
        );

        // 2. Lexical drop insertion at StorageDead for live `Own` with `may_drop: true`.
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("a"),
                PreLocalMeta::binding(LocalKind::Own, 1, false, true, 1),
            ),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
            }),
            phase(PreStmt::StorageDead { local: Local(1) }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (checked, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("lex_drop"));
        assert!(diags.is_empty(), "got unexpected diags: {diags:?}");
        assert!(
            checked.body().blocks[0].statements.iter().any(|s| matches!(
                s.kind,
                StatementKind::Phase(PreStmt::DropLocal { local }) if local == Local(1)
            )),
            "expected lexical DropLocal(_1) to be inserted before StorageDead"
        );

        // 3. `global_spawn` borrowing outer local -> GlobalSpawnBorrows!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 2, false, false)),
        ];
        let mut closure_bb = BasicBlock::new(BlockId(0));
        closure_bb.terminator = Some(Terminator::Return);
        let closure_body = make_body(
            vec![decl(
                None,
                PreLocalMeta::temp(LocalKind::Own, 0, true, false),
            )],
            vec![closure_bb],
        );

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::ClosureBody {
            lambda_idx: 0,
            dest: Place::Local(Local(2)),
            captures: vec![PreCapture {
                mode: CaptureMode::Look,
                operand: PreOperand::borrow(Place::Local(Local(1))),
                path_segments: vec![],
                loc: None,
            }],
            declared_kind: None,
            is_non_escaping: false,
            is_spawn: false,
            is_global_spawn: true,
            body: Box::new(closure_body),
        })];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("gspawn"));
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::GlobalSpawnBorrows),
            "expected GlobalSpawnBorrows, got {diags:?}"
        );
    }

    #[test]
    fn inline_mir_rejects_raw_non_copy_index_and_double_move_and_accepts_valid_leaf_ops() {
        // 1. Raw `Copy(Place::Index)` on non-Copy element type -> rejected!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, false, true)),
            decl(
                Some("arr"),
                PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
            ),
            decl(
                Some("idx"),
                PreLocalMeta::param(LocalKind::Own, 2, true, false),
            ),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![stmt(StatementKind::Assign {
            destination: Place::Local(Local(0)),
            value: Rvalue::Use(PreOperand::copy(Place::Index {
                base: Box::new(Place::Local(Local(1))),
                index: Local(2),
                kind: IndexKind::Array,
            })),
        })];
        bb0.terminator = Some(Terminator::Return);
        let ctx =
            MockCtx::new("bad_index")
                .with_inline_mir(false)
                .with_elem(Local(1), vec![], false);
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::MoveOfPartialValue),
            "expected MoveOfPartialValue for raw Copy(Place::Index) on non-Copy elem, got {diags:?}"
        );

        // 2. Double-move via consuming `Rvalue::Heap(ArrayPush)` -> rejected!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("arr"),
                PreLocalMeta::param(LocalKind::BorrowMut, 1, false, false),
            ),
            decl(
                Some("item"),
                PreLocalMeta::param(LocalKind::Own, 2, false, true),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                    args: vec![
                        PreOperand::borrow_mut(Place::Local(Local(1))),
                        PreOperand::own(Place::Local(Local(2))),
                    ],
                },
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::InPlaceMutAlloc(InPlaceMutAllocHeapOp::ArrayPush),
                    args: vec![
                        PreOperand::borrow_mut(Place::Local(Local(1))),
                        PreOperand::own(Place::Local(Local(2))),
                    ],
                },
            }),
        ];
        bb0.terminator = Some(Terminator::Return);
        let ctx = MockCtx::new("double_push").with_inline_mir(true);
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags.iter().any(|d| d.id == DiagnosticId::UseAfterMove),
            "expected UseAfterMove on double ArrayPush, got {diags:?}"
        );

        // 3. Valid leaf `heap.array_at` + `heap.mark_borrowed` in a `lends` inline MIR fn -> ACCEPTED!
        let locals = vec![
            decl(
                None,
                PreLocalMeta::temp(LocalKind::Exclusive, 0, false, true),
            ),
            decl(
                Some("arr"),
                PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
            ),
            decl(
                Some("idx"),
                PreLocalMeta::param(LocalKind::Own, 2, true, false),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, false, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::ArrayAt),
                    args: vec![
                        PreOperand::borrow(Place::Local(Local(1))),
                        PreOperand::copy(Place::Local(Local(2))),
                    ],
                },
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
                    args: vec![PreOperand::borrow(Place::Local(Local(3)))],
                },
            }),
        ];
        bb0.terminator = Some(Terminator::Phase(PreTerm::Lend {
            kind: LendKind::Borrow(Place::Local(Local(0))),
            value: PreOperand::borrow(Place::Local(Local(0))),
        }));
        let ctx = MockCtx::new("valid_array_at")
            .with_inline_mir(false)
            .with_lends(LendsClauseInfo {
                ret_mut: false,
                places: vec![LendsPlaceInfo {
                    param_local: Local(1),
                    fields: vec![],
                    is_mut: false,
                }],
            });
        let (_, diags) = check_and_close_borrows(make_body(locals.clone(), vec![bb0]), &ctx);
        assert!(
            diags.is_empty(),
            "valid array_at + mark_borrowed + lend should pass, got {diags:?}"
        );

        // 4. Missing `mark_borrowed` on `MapGet` return in `lends` inline MIR -> rejected!
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.terminator = Some(Terminator::HeapCall {
            op: CallHeapOp::Fallible(FallibleHeapOp::MapGet),
            type_args: vec![],
            args: vec![
                PreOperand::borrow(Place::Local(Local(1))),
                PreOperand::copy(Place::Local(Local(2))),
            ],
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        });
        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.terminator = Some(Terminator::Phase(PreTerm::Lend {
            kind: LendKind::Borrow(Place::Local(Local(0))),
            value: PreOperand::borrow(Place::Local(Local(0))),
        }));
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0, bb1]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::ReturnBorrowWithoutLend),
            "expected ReturnBorrowWithoutLend on unmarked MapGet return, got {diags:?}"
        );
    }

    #[test]
    fn destructure_lifetime_extension_and_drop_class_rejection() {
        // 1. Destructure extends scrutinee borrow lifetime (Item #13):
        // x -> scrut (Borrow) -> Destructure -> b (Borrow). Mutating x before b's last use fails!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("scrut"),
                PreLocalMeta::temp(LocalKind::Borrow, 2, false, false),
            ),
            decl(
                Some("b"),
                PreLocalMeta::binding(LocalKind::Borrow, 3, false, false, 0),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 4, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow(Place::Local(Local(1)))],
                is_mut: false,
                is_lends_result: false,
            }),
            phase(PreStmt::Destructure {
                scrutinee: PreOperand::borrow(Place::Local(Local(2))),
                bindings: vec![Local(3)],
                discarded_places: vec![],
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(4)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(3)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(
            make_body(locals, vec![bb0]),
            &MockCtx::new("destructure_ext"),
        );
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::WriteOfBorrowedValue),
            "expected WriteOfBorrowedValue while destructured binding b extends scrutinee: {diags:?}"
        );

        // 2. Destructuring move of a `baml.Drop` class is rejected!
        #[allow(clippy::items_after_statements)]
        struct DropClassCtx;
        #[allow(clippy::items_after_statements)]
        impl BorrowCheckCtx for DropClassCtx {
            fn fn_lends(&self) -> Option<&LendsClauseInfo> {
                None
            }
            fn field_meta(&self, _: &Place) -> FieldMeta {
                FieldMeta {
                    name: Name::new("f"),
                    is_mut: true,
                    is_copy: true,
                    may_drop: false,
                    is_drop_class: false,
                }
            }
            fn elem_meta(&self, _: &Place) -> ElemMeta {
                ElemMeta {
                    is_copy: true,
                    may_drop: false,
                }
            }
            fn local_is_drop_class(&self, l: Local) -> bool {
                l == Local(1)
            }
            fn fn_ret_is_copy(&self) -> bool {
                true
            }
            fn fn_name(&self) -> &'static str {
                "drop_destructure"
            }
        }
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("d"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("f"),
                PreLocalMeta::binding(LocalKind::Own, 2, true, false, 0),
            ),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::Destructure {
            scrutinee: PreOperand::own(Place::Local(Local(1))),
            bindings: vec![Local(2)],
            discarded_places: vec![],
        })];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &DropClassCtx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::DestructureDropClass),
            "expected DestructureDropClass, got {diags:?}"
        );
    }

    #[test]
    fn construct_aliasing_and_scope_spawn_and_closure_restrictions() {
        // 1. Construct intra-literal aliasing: `[mut x, x]` -> ReadOfMutablyBorrowedValue!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(
                Some("v"),
                PreLocalMeta::binding(LocalKind::Exclusive, 2, false, true, 0),
            ),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![phase(PreStmt::Construct {
            dest: Place::Local(Local(2)),
            kind: ConstructKind::Exclusive,
            rvalue: Rvalue::Array(
                baml_bcu::mir::TyTemplate::Unknown,
                vec![
                    PreOperand::borrow_mut(Place::Local(Local(1))),
                    PreOperand::borrow(Place::Local(Local(1))),
                ],
            ),
            has_mut_struct_field: false,
        })];
        bb0.terminator = Some(Terminator::Return);
        let (_, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("alias"));
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::ReadOfMutablyBorrowedValue),
            "expected ReadOfMutablyBorrowedValue for intra-literal [mut x, x], got {diags:?}"
        );

        // 2. Scope + spawn borrowing scope-local -> SpawnBorrowsScopeLocal;
        //    spawning outside scope -> SpawnOutsideScope;
        //    shared closure capturing mut -> ClosureKindMismatch!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("tasks"),
                PreLocalMeta::binding(LocalKind::Own, 1, false, true, 1),
            ),
            decl(
                Some("inner"),
                PreLocalMeta::binding(LocalKind::Own, 2, false, true, 1),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, false, false)),
        ];
        let mut empty_bb = BasicBlock::new(BlockId(0));
        empty_bb.terminator = Some(Terminator::Return);
        let empty_body = make_body(
            vec![decl(
                None,
                PreLocalMeta::temp(LocalKind::Own, 0, true, false),
            )],
            vec![empty_bb],
        );

        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::ScopeEnter {
                scope_id: 1,
                tasks_local: Local(1),
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
            }),
            phase(PreStmt::ClosureBody {
                lambda_idx: 0,
                dest: Place::Local(Local(3)),
                captures: vec![PreCapture {
                    mode: CaptureMode::Mut,
                    operand: PreOperand::borrow_mut(Place::Local(Local(2))),
                    path_segments: vec![],
                    loc: None,
                }],
                declared_kind: Some(ClosureKind::Shared),
                is_non_escaping: false,
                is_spawn: true,
                is_global_spawn: false,
                body: Box::new(empty_body),
            }),
            phase(PreStmt::ScopeExit { scope_id: 1 }),
        ];
        bb0.terminator = Some(Terminator::Return);

        let (_, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("scope_spawn"));
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::SpawnBorrowsScopeLocal),
            "expected SpawnBorrowsScopeLocal, got {diags:?}"
        );
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::ClosureKindMismatch),
            "expected ClosureKindMismatch, got {diags:?}"
        );
    }

    #[test]
    fn strict_access_mode_copy_rejects_non_copy_local_field_and_index() {
        for inline_mir in [false, true] {
            // 1. Non-Copy `Place::Local` with `AccessMode::Copy` -> rejected!
            let locals = vec![
                decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
                decl(
                    Some("arr"),
                    PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
                ),
                decl(None, PreLocalMeta::temp(LocalKind::Own, 2, false, false)),
            ];
            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.statements = vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::copy(Place::Local(Local(1)))),
            })];
            bb0.terminator = Some(Terminator::Return);
            let ctx = if inline_mir {
                MockCtx::new("copy_local").with_inline_mir(true)
            } else {
                MockCtx::new("copy_local")
            };
            let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
            assert!(
                diags
                    .iter()
                    .any(|d| d.id == DiagnosticId::MoveOfPartialValue),
                "inline_mir={inline_mir}: expected MoveOfPartialValue for Copy(non-Copy Local), got {diags:?}"
            );

            // 2. Non-Copy `Place::Field` with `AccessMode::Copy` -> rejected!
            let locals = vec![
                decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
                decl(
                    Some("box_val"),
                    PreLocalMeta::param(LocalKind::Own, 1, false, true),
                ),
                decl(None, PreLocalMeta::temp(LocalKind::Own, 2, false, false)),
            ];
            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.statements = vec![stmt(StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::Use(PreOperand::copy(Place::Field {
                    base: Box::new(Place::Local(Local(1))),
                    field: 0,
                })),
            })];
            bb0.terminator = Some(Terminator::Return);
            let ctx = (if inline_mir {
                MockCtx::new("copy_field").with_inline_mir(true)
            } else {
                MockCtx::new("copy_field")
            })
            .with_field(Local(1), vec![0], "inner", true, false);
            let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
            assert!(
                diags
                    .iter()
                    .any(|d| d.id == DiagnosticId::MoveOfPartialValue),
                "inline_mir={inline_mir}: expected MoveOfPartialValue for Copy(non-Copy Field), got {diags:?}"
            );

            // 3. Non-Copy `Place::Index` with `AccessMode::Copy` -> rejected (even in `lends` inline MIR)!
            let locals = vec![
                decl(None, PreLocalMeta::temp(LocalKind::Own, 0, false, false)),
                decl(
                    Some("arr"),
                    PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
                ),
                decl(
                    Some("idx"),
                    PreLocalMeta::param(LocalKind::Own, 2, true, false),
                ),
                decl(None, PreLocalMeta::temp(LocalKind::Own, 3, false, false)),
            ];
            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.statements = vec![
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(3)),
                    value: Rvalue::Use(PreOperand::copy(Place::Index {
                        base: Box::new(Place::Local(Local(1))),
                        index: Local(2),
                        kind: IndexKind::Array,
                    })),
                }),
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Heap {
                        op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
                        args: vec![PreOperand::borrow(Place::Local(Local(3)))],
                    },
                }),
            ];
            bb0.terminator = Some(Terminator::Phase(PreTerm::Lend {
                kind: LendKind::Borrow(Place::Local(Local(0))),
                value: PreOperand::borrow(Place::Local(Local(0))),
            }));
            let ctx = (if inline_mir {
                MockCtx::new("copy_index").with_inline_mir(false)
            } else {
                MockCtx::new("copy_index")
            })
            .with_lends(LendsClauseInfo {
                ret_mut: false,
                places: vec![LendsPlaceInfo {
                    param_local: Local(1),
                    fields: vec![],
                    is_mut: false,
                }],
            })
            .with_elem(Local(1), vec![], false);
            let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
            assert!(
                diags
                    .iter()
                    .any(|d| d.id == DiagnosticId::MoveOfPartialValue),
                "inline_mir={inline_mir}: expected MoveOfPartialValue for Copy(non-Copy Index), got {diags:?}"
            );
        }
    }

    #[test]
    fn strict_lends_inline_mir_rejects_return_terminator_and_dead_synthetic_temp_fails_loudly() {
        // 1. `return;` in a `lends` `//baml:trust_me_bro` body must be REJECTED!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, false, false)),
            decl(
                Some("arr"),
                PreLocalMeta::param(LocalKind::Borrow, 1, false, false),
            ),
            decl(
                Some("idx"),
                PreLocalMeta::param(LocalKind::Own, 2, true, false),
            ),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::ArrayAt),
                    args: vec![
                        PreOperand::borrow(Place::Local(Local(1))),
                        PreOperand::copy(Place::Local(Local(2))),
                    ],
                },
            }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Heap {
                    op: InlineHeapOp::Pure(PureHeapOp::MarkBorrowed),
                    args: vec![PreOperand::borrow(Place::Local(Local(0)))],
                },
            }),
        ];
        bb0.terminator = Some(Terminator::Return);
        let ctx = MockCtx::new("lends_with_return")
            .with_inline_mir(false)
            .with_lends(LendsClauseInfo {
                ret_mut: false,
                places: vec![LendsPlaceInfo {
                    param_local: Local(1),
                    fields: vec![],
                    is_mut: false,
                }],
            });
        let (_, diags) = check_and_close_borrows(make_body(locals, vec![bb0]), &ctx);
        assert!(
            diags
                .iter()
                .any(|d| d.id == DiagnosticId::ReturnBorrowWithoutLend),
            "expected ReturnBorrowWithoutLend when `lends` inline MIR exits via `return;`, got {diags:?}"
        );

        // 2. Use-after-`StorageDead` / `EndBorrow` on a synthetic temp must FAIL loudly!
        let locals = vec![
            decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
            decl(
                Some("x"),
                PreLocalMeta::param(LocalKind::Own, 1, false, true),
            ),
            decl(None, PreLocalMeta::temp(LocalKind::Borrow, 2, false, false)),
            decl(None, PreLocalMeta::temp(LocalKind::Own, 3, true, false)),
        ];
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements = vec![
            phase(PreStmt::BeginBorrow {
                dest: Local(2),
                sources: vec![PreOperand::borrow(Place::Local(Local(1)))],
                is_mut: false,
                is_lends_result: false,
            }),
            phase(PreStmt::EndBorrow { local: Local(2) }),
            stmt(StatementKind::Assign {
                destination: Place::Local(Local(3)),
                value: Rvalue::Use(PreOperand::borrow(Place::Local(Local(2)))),
            }),
        ];
        bb0.terminator = Some(Terminator::Return);
        let (_, diags) =
            check_and_close_borrows(make_body(locals, vec![bb0]), &MockCtx::new("dead_temp"));
        assert!(
            diags.iter().any(|d| d.id == DiagnosticId::UseAfterMove),
            "use-after-EndBorrow on a synthetic temp must emit UseAfterMove, got {diags:?}"
        );
    }

    #[test]
    fn deeply_nested_closures_are_checked_linearly_with_drops_materialized() {
        // Depth 24 would take 2^24 (~16M) checker invocations under exponential re-checking,
        // but finishes in O(N) (25 invocations total) when nested drop plans are collected
        // during the single check pass.
        const DEPTH: usize = 24;

        let mut inner = {
            let locals = vec![
                decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
                decl(
                    Some("leaf"),
                    PreLocalMeta::binding(LocalKind::Own, 1, false, true, 1),
                ),
            ];
            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.statements = vec![
                stmt(StatementKind::Assign {
                    destination: Place::Local(Local(1)),
                    value: Rvalue::Use(PreOperand::constant(Constant::Int(1))),
                }),
                phase(PreStmt::StorageDead { local: Local(1) }),
            ];
            bb0.terminator = Some(Terminator::Return);
            make_body(locals, vec![bb0])
        };

        for _ in 0..DEPTH {
            let locals = vec![
                decl(None, PreLocalMeta::temp(LocalKind::Own, 0, true, false)),
                decl(None, PreLocalMeta::temp(LocalKind::Own, 1, false, false)),
            ];
            let mut bb0 = BasicBlock::new(BlockId(0));
            bb0.statements = vec![phase(PreStmt::ClosureBody {
                lambda_idx: 0,
                dest: Place::Local(Local(1)),
                captures: Vec::new(),
                declared_kind: Some(ClosureKind::Shared),
                is_non_escaping: false,
                is_spawn: false,
                is_global_spawn: false,
                body: Box::new(inner),
            })];
            bb0.terminator = Some(Terminator::Return);
            inner = make_body(locals, vec![bb0]);
        }

        let (checked, diags) = check_and_close_borrows(inner, &MockCtx::new("deep_nest"));
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");

        let mut cur = checked.body();
        for _ in 0..DEPTH {
            let next = cur.blocks[0]
                .statements
                .iter()
                .find_map(|s| match &s.kind {
                    StatementKind::Phase(PreStmt::ClosureBody { body, .. }) => Some(body.as_ref()),
                    _ => None,
                })
                .expect("nested ClosureBody");
            cur = next;
        }
        assert!(
            cur.blocks[0].statements.iter().any(|s| matches!(
                s.kind,
                StatementKind::Phase(PreStmt::DropLocal { local: Local(1) })
            )),
            "innermost closure must have DropLocal materialized for `leaf`"
        );
    }
}
