//! Flow-sensitive single-ownership, move, and borrow checker for BAML.
//!
//! Runs after type inference finalizes an `ExprBody`'s types, call plans, and
//! member resolutions, enforcing the Phase 1 language model:
//! - Mutable data structures (`class`, `T[]`, `map<K, V>`, `set<T>`) have one
//!   owner at a time; primitives, `string`, `uint8array`, enums, `ReadOnly<T>`,
//!   `Mutex<T>` (and other implicitly shared handles), functions, and futures
//!   are O(1) copyable.
//! - Parameter & receiver modes (`x` / `mut x` / `move x` and `self` /
//!   `mut self` / `move self` / `self: ReadOnly<Self>`).
//! - Explicit `mut` / `move` at call sites (bare method receivers; bare
//!   copyable values and fresh rvalues for `move` params; explicit `move` for
//!   owned non-copyable places).
//! - Same-call aliasing exclusivity (law of exclusivity with disjoint-field
//!   support).
//! - Prohibition of mutations through `ReadOnly<T>`, read-borrowed parameters,
//!   or non-`Mutex` globals.

use baml_base::{Name, PassMode};
use baml_compiler2_ast::{
    ArrayExprElement, CallArg, Expr, ExprBody, ExprId, MapExprMember, PatId, Pattern, Stmt, StmtId,
    TemplateSegment, TemplateTag,
};
use baml_compiler2_hir::loc::{DeclRef, FunctionLoc};
use baml_type::Ty;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    callable::callable_signature,
    diagnostics::{DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError},
    facts::{Facts, is_implicitly_shared_class},
    infer::{InferenceResult, MemberResolution, ParamBinding, Receiver},
};

/// Whether a finalized plain `Ty` is O(1) copyable (never moved).
pub(crate) fn is_copy_ty(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> bool {
    is_copy_ty_inner(db, ty, 8)
}

fn is_copy_ty_inner(db: &dyn baml_compiler2_hir::Db, ty: &Ty, fuel: u32) -> bool {
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Enum(..)
        | Ty::EnumVariant(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::ReadOnly(..)
        | Ty::Never
        | Ty::Error => true,
        Ty::Class(qn, _) => is_implicitly_shared_class(db, qn),
        Ty::Tuple(elems) => elems.iter().all(|e| is_copy_ty_inner(db, e, fuel)),
        Ty::Union(members) => members.iter().all(|m| is_copy_ty_inner(db, m, fuel)),
        Ty::TypeAlias(_) | Ty::GenericTypeAlias(..) if fuel > 0 => {
            let facts = Facts::judging(db, FxHashMap::default());
            let unfolded = facts.unfold_alias(ty.clone(), 4);
            if unfolded == *ty {
                false
            } else {
                is_copy_ty_inner(db, &unfolded, fuel - 1)
            }
        }
        Ty::List(..)
        | Ty::Map { .. }
        | Ty::Interface(..)
        | Ty::TypeVar(..)
        | Ty::AssociatedTypeProjection { .. }
        | Ty::TypeAlias(..)
        | Ty::GenericTypeAlias(..)
        | Ty::Unknown => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BindingCap {
    /// Owned local (`let x`, `move x`, `move self`, pattern binding).
    Owned,
    /// Read-only borrow (`x: T`, `self`, `self: ReadOnly<Self>`).
    ReadBorrow,
    /// Exclusive mutable borrow (`mut x: T`, `mut self`).
    MutBorrow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MoveState {
    Alive,
    Moved,
    PartiallyMoved(FxHashSet<Name>),
}

impl MoveState {
    fn join(&self, other: &Self) -> Self {
        match (self, other) {
            (MoveState::Moved, _) | (_, MoveState::Moved) => MoveState::Moved,
            (MoveState::Alive, MoveState::Alive) => MoveState::Alive,
            (MoveState::PartiallyMoved(a), MoveState::Alive) => {
                MoveState::PartiallyMoved(a.clone())
            }
            (MoveState::Alive, MoveState::PartiallyMoved(b)) => {
                MoveState::PartiallyMoved(b.clone())
            }
            (MoveState::PartiallyMoved(a), MoveState::PartiallyMoved(b)) => {
                let mut u = a.clone();
                u.extend(b.iter().cloned());
                MoveState::PartiallyMoved(u)
            }
        }
    }
}

#[derive(Debug, Clone)]
struct BindingInfo {
    cap: BindingCap,
    ty: Ty,
    state: MoveState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UseMode {
    Read,
    Mut,
    Move,
}

impl From<PassMode> for UseMode {
    fn from(mode: PassMode) -> Self {
        match mode {
            PassMode::Read => UseMode::Read,
            PassMode::Mut => UseMode::Mut,
            PassMode::Move => UseMode::Move,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PlaceRoot {
    Local(Name),
    Global(Name),
    Temp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Projection {
    Field { name: Name, base_is_readonly: bool },
    Index { base_is_readonly: bool },
}

#[derive(Debug, Clone)]
struct Place {
    root: PlaceRoot,
    projections: Vec<Projection>,
}

impl Place {
    fn temp() -> Self {
        Self {
            root: PlaceRoot::Temp,
            projections: Vec::new(),
        }
    }

    fn is_named(&self) -> bool {
        !matches!(self.root, PlaceRoot::Temp)
    }

    fn has_readonly_projection(&self) -> bool {
        self.projections.iter().any(|p| match p {
            Projection::Field {
                base_is_readonly, ..
            }
            | Projection::Index { base_is_readonly } => *base_is_readonly,
        })
    }

    fn has_index(&self) -> bool {
        self.projections
            .iter()
            .any(|p| matches!(p, Projection::Index { .. }))
    }

    fn display_name(&self) -> String {
        let mut s = match &self.root {
            PlaceRoot::Local(n) | PlaceRoot::Global(n) => n.as_str().to_string(),
            PlaceRoot::Temp => "<value>".to_string(),
        };
        for p in &self.projections {
            match p {
                Projection::Field { name, .. } => {
                    s.push('.');
                    s.push_str(name.as_str());
                }
                Projection::Index { .. } => s.push_str("[..]"),
            }
        }
        s
    }
}

/// Whether two named places may alias the same memory location.
/// Disjoint fields of the same root struct (`a.x` vs `a.y`) do NOT overlap.
fn places_overlap(a: &Place, b: &Place) -> bool {
    let (PlaceRoot::Local(na), PlaceRoot::Local(nb)) = (&a.root, &b.root) else {
        return false;
    };
    if na != nb {
        return false;
    }
    for (pa, pb) in a.projections.iter().zip(b.projections.iter()) {
        match (pa, pb) {
            (Projection::Field { name: fa, .. }, Projection::Field { name: fb, .. }) => {
                if fa != fb {
                    return false;
                }
            }
            // Two indices on the same container (`xs[i]` and `xs[j]`) conservatively overlap.
            (Projection::Index { .. }, Projection::Index { .. }) => return true,
            _ => return true,
        }
    }
    // One is a prefix of (or equal to) the other: `a` and `a.x` overlap.
    true
}

#[derive(Debug, Clone)]
struct Env {
    bindings: FxHashMap<Name, BindingInfo>,
    diverged: bool,
}

impl Env {
    fn new() -> Self {
        Self {
            bindings: FxHashMap::default(),
            diverged: false,
        }
    }

    fn join(&self, other: &Self) -> Self {
        if self.diverged && other.diverged {
            let mut out = self.clone();
            out.diverged = true;
            return out;
        }
        if self.diverged {
            return other.clone();
        }
        if other.diverged {
            return self.clone();
        }
        let mut bindings = self.bindings.clone();
        for (name, info) in &mut bindings {
            if let Some(other_info) = other.bindings.get(name) {
                info.state = info.state.join(&other_info.state);
            }
        }
        Self {
            bindings,
            diverged: false,
        }
    }
}

struct OwnershipChecker<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    body: &'a ExprBody,
    result: &'a InferenceResult<'db>,
    diags: &'a mut Vec<TirDiagnostic<'db>>,
    /// Suppress diagnostics during speculative loop-fixpoint first pass? No,
    /// deduplicate by `(expr, kind)` so reporting on pass 1 or pass 2 never
    /// emits duplicate diagnostics for the same expression.
    reported: FxHashSet<(ExprId, u8)>,
    env: Env,
    /// True when checking a compiler-synthesized companion function (e.g.
    /// `<Fn>@spec`), whose `ai.FunctionSpec.args` map records read-borrowed
    /// inputs for tracing/inspection without consuming them.
    is_companion: bool,
}

impl<'a, 'db> OwnershipChecker<'a, 'db> {
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        body: &'a ExprBody,
        result: &'a InferenceResult<'db>,
        diags: &'a mut Vec<TirDiagnostic<'db>>,
        is_companion: bool,
    ) -> Self {
        Self {
            db,
            body,
            result,
            diags,
            reported: FxHashSet::default(),
            env: Env::new(),
            is_companion,
        }
    }

    fn expr_ty(&self, expr: ExprId) -> Ty {
        self.result
            .type_of_expr
            .get(&expr)
            .cloned()
            .unwrap_or(Ty::Error)
    }

    fn pat_ty(&self, pat: PatId) -> Ty {
        self.result
            .type_of_pat
            .get(&pat)
            .cloned()
            .unwrap_or(Ty::Error)
    }

    fn emit(&mut self, expr: ExprId, tag: u8, error: TirTypeError) {
        if self.reported.insert((expr, tag)) {
            self.diags.push(TirDiagnostic {
                error,
                severity: DiagnosticSeverity::Error,
                primary: DiagnosticLocation::Expr(expr),
                related: Vec::new(),
            });
        }
    }

    fn bind_pattern(&mut self, pat: PatId, cap: BindingCap) {
        match &self.body.patterns[pat] {
            Pattern::Wildcard | Pattern::Type(_) => {}
            Pattern::Bind { name, subpat } => {
                let ty = self.pat_ty(pat);
                self.env.bindings.insert(
                    name.clone(),
                    BindingInfo {
                        cap,
                        ty,
                        state: MoveState::Alive,
                    },
                );
                if let Some(sub) = subpat {
                    self.bind_pattern(*sub, cap);
                }
            }
            Pattern::Class { fields, .. } => {
                for f in fields {
                    self.bind_pattern(f.pat, cap);
                }
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                for &p in prefix {
                    self.bind_pattern(p, cap);
                }
                if let Some(r) = rest
                    && let Some(rp) = r.pat
                {
                    self.bind_pattern(rp, cap);
                }
                for &p in suffix {
                    self.bind_pattern(p, cap);
                }
            }
            Pattern::Tuple(elems) | Pattern::Or(elems) => {
                for &p in elems {
                    self.bind_pattern(p, cap);
                }
            }
        }
    }

    /// Extract a structured place from an expression (evaluating any index
    /// subexpressions is handled separately by callers).
    fn extract_place(&self, expr: ExprId) -> Place {
        match &self.body.exprs[expr] {
            Expr::Path(path) => {
                if self.result.global_roots.contains_key(&expr) {
                    let root_name = path
                        .first()
                        .cloned()
                        .unwrap_or_else(|| Name::new("<global>"));
                    let mut projections = Vec::new();
                    if let Some(resolved) = self.result.path_resolutions.get(&expr) {
                        for seg in resolved.segments.iter().skip(1) {
                            if let Some(MemberResolution::Field { field, .. }) = &seg.resolution {
                                projections.push(Projection::Field {
                                    name: field.clone(),
                                    base_is_readonly: matches!(seg.ty, Ty::ReadOnly(_)),
                                });
                            }
                        }
                    }
                    return Place {
                        root: PlaceRoot::Global(root_name),
                        projections,
                    };
                }
                // Check if this path is rooted at a local binding in scope.
                let Some(first) = path.first() else {
                    return Place::temp();
                };
                if !self.env.bindings.contains_key(first) {
                    return Place::temp();
                }
                // Ensure the path isn't a resolved free function / enum variant / static.
                if let Some(res) = self.result.member_resolutions.get(&expr) {
                    match res {
                        MemberResolution::Free { .. }
                        | MemberResolution::Variant { .. }
                        | MemberResolution::Method { .. } => return Place::temp(),
                        MemberResolution::Field { .. }
                        | MemberResolution::InterfaceVirtualField { .. } => {}
                    }
                }
                let mut projections = Vec::new();
                if path.len() > 1 {
                    if let Some(resolved) = self.result.path_resolutions.get(&expr) {
                        let mut prev_ty = self
                            .env
                            .bindings
                            .get(first)
                            .map(|b| b.ty.clone())
                            .unwrap_or(Ty::Error);
                        for (idx, seg) in resolved.segments.iter().enumerate() {
                            if idx == 0 {
                                prev_ty = seg.ty.clone();
                                continue;
                            }
                            match &seg.resolution {
                                Some(MemberResolution::Field { field, .. })
                                | Some(MemberResolution::InterfaceVirtualField { field, .. }) => {
                                    projections.push(Projection::Field {
                                        name: field.clone(),
                                        base_is_readonly: matches!(prev_ty, Ty::ReadOnly(_)),
                                    });
                                    prev_ty = seg.ty.clone();
                                }
                                _ => return Place::temp(),
                            }
                        }
                    } else {
                        let mut prev_readonly = self
                            .env
                            .bindings
                            .get(first)
                            .is_some_and(|b| matches!(b.ty, Ty::ReadOnly(_)));
                        for seg in path.iter().skip(1) {
                            projections.push(Projection::Field {
                                name: seg.clone(),
                                base_is_readonly: prev_readonly,
                            });
                            prev_readonly = false;
                        }
                    }
                }
                Place {
                    root: PlaceRoot::Local(first.clone()),
                    projections,
                }
            }
            Expr::MemberAccess { base, member } => {
                // Only treat field accesses (not methods/variants) as places.
                if let Some(res) = self.result.member_resolutions.get(&expr)
                    && !matches!(
                        res,
                        MemberResolution::Field { .. }
                            | MemberResolution::InterfaceVirtualField { .. }
                    )
                {
                    return Place::temp();
                }
                let mut p = self.extract_place(*base);
                if !p.is_named() {
                    return Place::temp();
                }
                let base_ty = self.expr_ty(*base);
                p.projections.push(Projection::Field {
                    name: member.clone(),
                    base_is_readonly: matches!(base_ty, Ty::ReadOnly(_)),
                });
                p
            }
            Expr::Index { base, .. } => {
                let mut p = self.extract_place(*base);
                if !p.is_named() {
                    return Place::temp();
                }
                let base_ty = self.expr_ty(*base);
                p.projections.push(Projection::Index {
                    base_is_readonly: matches!(base_ty, Ty::ReadOnly(_)),
                });
                p
            }
            _ => Place::temp(),
        }
    }

    /// Check liveness of `place` (not moved / partially moved on the accessed field).
    fn check_alive(&mut self, expr: ExprId, place: &Place) {
        let PlaceRoot::Local(name) = &place.root else {
            return;
        };
        let Some(info) = self.env.bindings.get(name) else {
            return;
        };
        match &info.state {
            MoveState::Alive => {}
            MoveState::Moved => {
                self.emit(
                    expr,
                    1,
                    TirTypeError::UseOfMovedValue {
                        name: name.clone(),
                        field: None,
                    },
                );
            }
            MoveState::PartiallyMoved(moved_fields) => match place.projections.first() {
                Some(Projection::Field { name: f, .. }) => {
                    if moved_fields.contains(f) {
                        self.emit(
                            expr,
                            1,
                            TirTypeError::UseOfMovedValue {
                                name: name.clone(),
                                field: Some(f.clone()),
                            },
                        );
                    }
                }
                _ => {
                    let first_moved = moved_fields.iter().next().cloned();
                    self.emit(
                        expr,
                        1,
                        TirTypeError::UseOfMovedValue {
                            name: name.clone(),
                            field: first_moved,
                        },
                    );
                }
            },
        }
    }

    /// Apply a `UseMode` check to a resolved `place` at `expr`.
    fn use_place(&mut self, expr: ExprId, place: &Place, mode: UseMode) {
        let ty = self.expr_ty(expr);
        if matches!(ty, Ty::Error) {
            return;
        }
        self.check_alive(expr, place);
        match mode {
            UseMode::Read => {}
            UseMode::Mut => {
                if matches!(ty, Ty::ReadOnly(_)) || place.has_readonly_projection() {
                    self.emit(
                        expr,
                        2,
                        TirTypeError::CannotMutateReadOnly {
                            reason: format!("`{}` is `ReadOnly`", place.display_name()),
                        },
                    );
                    return;
                }
                match &place.root {
                    PlaceRoot::Temp => {}
                    PlaceRoot::Global(name) => {
                        self.emit(
                            expr,
                            2,
                            TirTypeError::CannotMutateReadOnly {
                                reason: format!(
                                    "global `{name}` is shared across calls; wrap mutable state in `Mutex<T>`"
                                ),
                            },
                        );
                    }
                    PlaceRoot::Local(name) => {
                        let Some(info) = self.env.bindings.get(name) else {
                            return;
                        };
                        if matches!(info.ty, Ty::ReadOnly(_)) {
                            self.emit(
                                expr,
                                2,
                                TirTypeError::CannotMutateReadOnly {
                                    reason: format!("`{name}` has type `ReadOnly<...>`"),
                                },
                            );
                            return;
                        }
                        if info.cap == BindingCap::ReadBorrow {
                            // Direct rebinding of a copyable parameter (`n = n + 1`) is
                            // allowed under Blood-style mutable locals; mutating through
                            // a projection or taking `mut` of a read-borrowed parameter
                            // is forbidden.
                            let is_direct_copy_rebind =
                                place.projections.is_empty() && is_copy_ty(self.db, &info.ty);
                            if !is_direct_copy_rebind {
                                self.emit(
                                    expr,
                                    2,
                                    TirTypeError::CannotMutateReadOnly {
                                        reason: format!(
                                            "`{name}` is a read-only parameter (declare `mut {name}` to mutate)"
                                        ),
                                    },
                                );
                            }
                        }
                    }
                }
            }
            UseMode::Move => {
                if is_copy_ty(self.db, &ty) {
                    return;
                }
                match &place.root {
                    PlaceRoot::Temp => {}
                    PlaceRoot::Global(name) => {
                        self.emit(
                            expr,
                            3,
                            TirTypeError::CannotMoveOutOfBorrow {
                                name: place.display_name(),
                                reason: format!("global `{name}` is shared across calls"),
                            },
                        );
                    }
                    PlaceRoot::Local(name) => {
                        if place.has_index() {
                            self.emit(
                                expr,
                                3,
                                TirTypeError::CannotMoveOutOfBorrow {
                                    name: place.display_name(),
                                    reason: "cannot move an element out of an indexed container"
                                        .to_string(),
                                },
                            );
                            return;
                        }
                        let Some(info) = self.env.bindings.get_mut(name) else {
                            return;
                        };
                        match info.cap {
                            BindingCap::ReadBorrow => {
                                self.emit(
                                    expr,
                                    3,
                                    TirTypeError::CannotMoveOutOfBorrow {
                                        name: place.display_name(),
                                        reason: format!("`{name}` is a read-borrowed parameter"),
                                    },
                                );
                            }
                            BindingCap::MutBorrow => {
                                self.emit(
                                    expr,
                                    3,
                                    TirTypeError::CannotMoveOutOfBorrow {
                                        name: place.display_name(),
                                        reason: format!("`{name}` is a `mut`-borrowed parameter"),
                                    },
                                );
                            }
                            BindingCap::Owned => {
                                if place.projections.is_empty() {
                                    info.state = MoveState::Moved;
                                } else if let Some(Projection::Field { name: field, .. }) =
                                    place.projections.first()
                                {
                                    match &mut info.state {
                                        MoveState::Alive => {
                                            let mut set = FxHashSet::default();
                                            set.insert(field.clone());
                                            info.state = MoveState::PartiallyMoved(set);
                                        }
                                        MoveState::PartiallyMoved(set) => {
                                            set.insert(field.clone());
                                        }
                                        MoveState::Moved => {}
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn check_stmt(&mut self, stmt_id: StmtId, defers: &mut Vec<ExprId>) {
        if self.env.diverged {
            return;
        }
        match &self.body.stmts[stmt_id] {
            Stmt::Expr(expr) => {
                // Discarded expression statement: read-borrow if it's a bare place,
                // otherwise evaluate normally (calls/blocks handle their own moves).
                self.check_expr(*expr, UseMode::Read);
            }
            Stmt::TypeBinding {
                operand,
                else_branch,
                ..
            } => {
                self.check_expr(*operand, UseMode::Read);
                if let Some(el) = else_branch {
                    let saved = self.env.clone();
                    self.check_expr(*el, UseMode::Read);
                    self.env = saved;
                }
            }
            Stmt::Let {
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                let is_discard = match &self.body.patterns[*pattern] {
                    Pattern::Wildcard => true,
                    Pattern::Bind { name, subpat: None } => name.as_str() == "_",
                    _ => false,
                };
                if let Some(init) = initializer {
                    self.check_expr(
                        *init,
                        if is_discard {
                            UseMode::Read
                        } else {
                            UseMode::Move
                        },
                    );
                }
                if let Some(el) = else_branch {
                    let saved = self.env.clone();
                    self.check_expr(*el, UseMode::Read);
                    self.env = saved;
                }
                if !is_discard {
                    self.bind_pattern(*pattern, BindingCap::Owned);
                }
            }
            Stmt::Assign { target, value } => {
                // Evaluate RHS first so `x = f(move x)` works cleanly!
                self.check_expr(*value, UseMode::Move);
                // Evaluate any index expressions inside `target`.
                self.check_place_subexprs(*target);
                let place = self.extract_place(*target);
                if place.is_named() {
                    if let PlaceRoot::Local(name) = &place.root {
                        if place.projections.is_empty() {
                            // Whole-local reassignment restores `Moved` -> `Alive`!
                            if let Some(info) = self.env.bindings.get_mut(name) {
                                let can_reassign = match info.cap {
                                    BindingCap::Owned | BindingCap::MutBorrow => true,
                                    BindingCap::ReadBorrow => is_copy_ty(self.db, &info.ty),
                                };
                                if can_reassign {
                                    info.state = MoveState::Alive;
                                } else {
                                    self.emit(
                                        *target,
                                        2,
                                        TirTypeError::CannotMutateReadOnly {
                                            reason: format!(
                                                "`{name}` is a read-only parameter (declare `mut {name}` to mutate)"
                                            ),
                                        },
                                    );
                                }
                            }
                            return;
                        }
                        // Direct field reassignment restores that field if partially moved!
                        if place.projections.len() == 1
                            && let Some(Projection::Field {
                                name: field,
                                base_is_readonly: false,
                            }) = place.projections.first()
                            && let Some(info) = self.env.bindings.get_mut(name)
                            && info.cap != BindingCap::ReadBorrow
                            && !matches!(info.ty, Ty::ReadOnly(_))
                            && let MoveState::PartiallyMoved(moved) = &mut info.state
                        {
                            moved.remove(field);
                            if moved.is_empty() {
                                info.state = MoveState::Alive;
                            }
                            return;
                        }
                    }
                    self.use_place(*target, &place, UseMode::Mut);
                }
            }
            Stmt::AssignOp { target, value, .. } => {
                self.check_expr(*value, UseMode::Read);
                self.check_place_subexprs(*target);
                let place = self.extract_place(*target);
                if place.is_named() {
                    self.use_place(*target, &place, UseMode::Mut);
                }
            }
            Stmt::While {
                condition,
                body,
                after,
                ..
            } => {
                // Two-pass loop check to catch moving an outer variable inside a loop.
                self.check_expr(*condition, UseMode::Read);
                let pre = self.env.clone();
                self.check_expr(*body, UseMode::Read);
                if let Some(after_stmt) = after {
                    let mut inner_defers = Vec::new();
                    self.check_stmt(*after_stmt, &mut inner_defers);
                }
                let joined = pre.join(&self.env);
                if joined
                    .bindings
                    .iter()
                    .any(|(k, v)| pre.bindings.get(k).is_some_and(|pv| pv.state != v.state))
                {
                    self.env = joined.clone();
                    self.check_expr(*condition, UseMode::Read);
                    self.check_expr(*body, UseMode::Read);
                    if let Some(after_stmt) = after {
                        let mut inner_defers = Vec::new();
                        self.check_stmt(*after_stmt, &mut inner_defers);
                    }
                    self.env = joined.join(&self.env);
                } else {
                    self.env = joined;
                }
                self.env.diverged = false;
            }
            Stmt::WhileLet {
                pattern,
                scrutinee,
                body,
            } => {
                self.check_expr(*scrutinee, UseMode::Read);
                let pre = self.env.clone();
                self.bind_pattern(*pattern, BindingCap::Owned);
                self.check_expr(*body, UseMode::Read);
                let joined = pre.join(&self.env);
                if joined
                    .bindings
                    .iter()
                    .any(|(k, v)| pre.bindings.get(k).is_some_and(|pv| pv.state != v.state))
                {
                    self.env = joined.clone();
                    self.check_expr(*scrutinee, UseMode::Read);
                    self.bind_pattern(*pattern, BindingCap::Owned);
                    self.check_expr(*body, UseMode::Read);
                    self.env = joined.join(&self.env);
                } else {
                    self.env = joined;
                }
                self.env.diverged = false;
            }
            Stmt::For {
                binding,
                collection,
                body,
            } => {
                self.check_expr(*collection, UseMode::Read);
                let pre = self.env.clone();
                // In Phase 1 (before `ForEach`/`ForEachMut`/`ForEachMove`),
                // `for (let x in expr)` pulls owned items from `Iterator.next()`.
                // Collections typed `ReadOnly<T[]>` already project `Item = ReadOnly<T>`,
                // which still rejects mutations via `Ty::ReadOnly`.
                let elem_cap = BindingCap::Owned;
                self.bind_pattern(*binding, elem_cap);
                self.check_expr(*body, UseMode::Read);
                let joined = pre.join(&self.env);
                if joined
                    .bindings
                    .iter()
                    .any(|(k, v)| pre.bindings.get(k).is_some_and(|pv| pv.state != v.state))
                {
                    self.env = joined.clone();
                    self.bind_pattern(*binding, elem_cap);
                    self.check_expr(*body, UseMode::Read);
                    self.env = joined.join(&self.env);
                } else {
                    self.env = joined;
                }
                self.env.diverged = false;
            }
            Stmt::Return(val) => {
                if let Some(v) = val {
                    self.check_expr(*v, UseMode::Move);
                }
                // Run enclosing block's defers on early return!
                for &d in defers.iter().rev() {
                    self.check_expr(d, UseMode::Read);
                }
                self.env.diverged = true;
            }
            Stmt::Throw { value } => {
                self.check_expr(*value, UseMode::Move);
                for &d in defers.iter().rev() {
                    self.check_expr(d, UseMode::Read);
                }
                self.env.diverged = true;
            }
            Stmt::Break | Stmt::Continue => {
                for &d in defers.iter().rev() {
                    self.check_expr(d, UseMode::Read);
                }
                self.env.diverged = true;
            }
            Stmt::Defer { body } => {
                defers.push(*body);
            }
            Stmt::Missing | Stmt::HeaderComment { .. } => {}
        }
    }

    fn check_place_subexprs(&mut self, expr: ExprId) {
        match &self.body.exprs[expr] {
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                self.check_place_subexprs(*base);
            }
            Expr::Index { base, index } | Expr::OptionalIndex { base, index } => {
                self.check_place_subexprs(*base);
                self.check_expr(*index, UseMode::Read);
            }
            _ => {}
        }
    }

    fn check_expr(&mut self, expr: ExprId, mode: UseMode) {
        if self.env.diverged {
            return;
        }
        match &self.body.exprs[expr] {
            Expr::Literal(_)
            | Expr::ByteStringLiteral(_)
            | Expr::Null
            | Expr::QualifiedPath { .. }
            | Expr::Missing => {}
            Expr::Path(_) => {
                let place = self.extract_place(expr);
                if place.is_named() {
                    self.use_place(expr, &place, mode);
                }
            }
            Expr::MemberAccess { base, .. } => {
                let place = self.extract_place(expr);
                if place.is_named() {
                    self.check_place_subexprs(*base);
                    self.use_place(expr, &place, mode);
                } else {
                    self.check_expr(*base, UseMode::Read);
                }
            }
            Expr::OptionalMemberAccess { base, .. } => {
                self.check_expr(*base, UseMode::Read);
            }
            Expr::Index { base, index } => {
                let place = self.extract_place(expr);
                if place.is_named() {
                    self.check_place_subexprs(*base);
                    self.check_expr(*index, UseMode::Read);
                    self.use_place(expr, &place, mode);
                } else {
                    self.check_expr(*base, UseMode::Read);
                    self.check_expr(*index, UseMode::Read);
                }
            }
            Expr::OptionalIndex { base, index } => {
                self.check_expr(*base, UseMode::Read);
                self.check_expr(*index, UseMode::Read);
            }
            Expr::GenericApply { base, .. } => {
                self.check_expr(*base, UseMode::Read);
            }
            Expr::Upcast { base, .. } => {
                self.check_expr(*base, mode);
            }
            Expr::OptionalChain { expr: inner } => {
                self.check_expr(*inner, mode);
            }
            Expr::Unary { expr: inner, .. } => {
                self.check_expr(*inner, UseMode::Read);
            }
            Expr::Binary { lhs, rhs, .. } => {
                self.check_expr(*lhs, UseMode::Read);
                self.check_expr(*rhs, UseMode::Read);
            }
            Expr::Is { scrutinee, .. } => {
                self.check_expr(*scrutinee, UseMode::Read);
            }
            Expr::Await { future } => {
                self.check_expr(*future, UseMode::Read);
            }
            Expr::Return { value } => {
                if let Some(v) = value {
                    self.check_expr(*v, UseMode::Move);
                }
                self.env.diverged = true;
            }
            Expr::Throw { value } => {
                self.check_expr(*value, UseMode::Move);
                self.env.diverged = true;
            }
            Expr::Object {
                type_name,
                fields,
                spreads,
                ..
            } => {
                let is_spec_args_owner = self.is_companion
                    && type_name
                        .segments()
                        .last()
                        .is_some_and(|n| n.as_str() == "FunctionSpec");
                for f in fields {
                    if is_spec_args_owner && matches!(f.name.as_str(), "default_client" | "toolbox")
                    {
                        self.check_expr(f.value, UseMode::Read);
                        continue;
                    }
                    if is_spec_args_owner
                        && f.name.as_str() == "args"
                        && let Expr::Map { members } = &self.body.exprs[f.value]
                    {
                        for m in members {
                            match m {
                                MapExprMember::Entry(entry) => {
                                    self.check_expr(entry.key, UseMode::Read);
                                    self.check_expr(entry.value, UseMode::Read);
                                }
                                MapExprMember::Spread(e) => self.check_expr(*e, UseMode::Read),
                            }
                        }
                        continue;
                    }
                    self.check_expr(f.value, UseMode::Move);
                }
                for s in spreads {
                    self.check_expr(s.expr, UseMode::Move);
                }
            }
            Expr::Array { elements } => {
                for elem in elements {
                    match elem {
                        ArrayExprElement::Item(e) => self.check_expr(*e, UseMode::Move),
                        ArrayExprElement::Spread(e) => {
                            let spread_ty = self.expr_ty(*e);
                            let unfolded =
                                if matches!(spread_ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..))
                                {
                                    Facts::judging(self.db, FxHashMap::default())
                                        .unfold_alias(spread_ty, 8)
                                } else {
                                    spread_ty
                                };
                            let mode = match &unfolded {
                                Ty::List(inner) if !is_copy_ty(self.db, inner) => UseMode::Move,
                                _ => UseMode::Read,
                            };
                            self.check_expr(*e, mode);
                        }
                    }
                }
            }
            Expr::Tuple { elements } => {
                for &e in elements {
                    self.check_expr(e, UseMode::Move);
                }
            }
            Expr::Map { members } => {
                for m in members {
                    match m {
                        MapExprMember::Entry(entry) => {
                            self.check_expr(entry.key, UseMode::Move);
                            self.check_expr(entry.value, UseMode::Move);
                        }
                        MapExprMember::Spread(e) => {
                            let spread_ty = self.expr_ty(*e);
                            let unfolded =
                                if matches!(spread_ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..))
                                {
                                    Facts::judging(self.db, FxHashMap::default())
                                        .unfold_alias(spread_ty, 8)
                                } else {
                                    spread_ty
                                };
                            let mode = match &unfolded {
                                Ty::Map { key, value }
                                    if !(is_copy_ty(self.db, key)
                                        && is_copy_ty(self.db, value)) =>
                                {
                                    UseMode::Move
                                }
                                _ => UseMode::Read,
                            };
                            self.check_expr(*e, mode);
                        }
                    }
                }
            }
            Expr::Block { stmts, tail_expr } => {
                let outer_keys: FxHashSet<Name> = self.env.bindings.keys().cloned().collect();
                let mut shadowed: Vec<(Name, BindingInfo)> = Vec::new();
                let mut defers = Vec::new();
                for &stmt_id in stmts {
                    if let Stmt::Let { pattern, .. } = &self.body.stmts[stmt_id] {
                        let mut pat_names = Vec::new();
                        collect_pat_names(self.body, *pattern, &mut pat_names);
                        for n in pat_names {
                            if outer_keys.contains(&n)
                                && !shadowed.iter().any(|(sn, _)| sn == &n)
                                && let Some(prev) = self.env.bindings.get(&n).cloned()
                            {
                                shadowed.push((n, prev));
                            }
                        }
                    }
                    self.check_stmt(stmt_id, &mut defers);
                }
                if let Some(tail) = tail_expr {
                    self.check_expr(*tail, mode);
                }
                if !self.env.diverged {
                    for &d in defers.iter().rev() {
                        self.check_expr(d, UseMode::Read);
                    }
                }
                // Drop block-local bindings and restore any shadowed outer bindings.
                self.env.bindings.retain(|k, _| outer_keys.contains(k));
                for (name, prev) in shadowed {
                    self.env.bindings.insert(name, prev);
                }
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.check_expr(*condition, UseMode::Read);
                let base_env = self.env.clone();
                self.check_expr(*then_branch, mode);
                let then_env = self.env.clone();
                self.env = base_env;
                if let Some(el) = else_branch {
                    self.check_expr(*el, mode);
                }
                self.env = then_env.join(&self.env);
            }
            Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.check_expr(*scrutinee, UseMode::Read);
                let base_env = self.env.clone();
                let scrut_ty = self.expr_ty(*scrutinee);
                let scrut_is_rvalue = !self.extract_place(*scrutinee).is_named();
                let cap = if scrut_is_rvalue || is_copy_ty(self.db, &scrut_ty) {
                    BindingCap::Owned
                } else {
                    BindingCap::ReadBorrow
                };
                self.bind_pattern(*pattern, cap);
                self.check_expr(*then_branch, mode);
                let then_env = self.env.clone();
                self.env = base_env;
                if let Some(el) = else_branch {
                    self.check_expr(*el, mode);
                }
                self.env = then_env.join(&self.env);
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                self.check_expr(*scrutinee, UseMode::Read);
                let base_env = self.env.clone();
                let scrut_ty = self.expr_ty(*scrutinee);
                let scrut_is_rvalue = !self.extract_place(*scrutinee).is_named();
                let pat_cap = if scrut_is_rvalue || is_copy_ty(self.db, &scrut_ty) {
                    BindingCap::Owned
                } else {
                    BindingCap::ReadBorrow
                };
                let mut joined: Option<Env> = None;
                for &arm_id in arms {
                    let arm = &self.body.match_arms[arm_id];
                    self.env = base_env.clone();
                    self.bind_pattern(arm.pattern, pat_cap);
                    if let Some(guard) = arm.guard {
                        self.check_expr(guard, UseMode::Read);
                    }
                    self.check_expr(arm.body, mode);
                    joined = Some(match joined {
                        None => self.env.clone(),
                        Some(prev) => prev.join(&self.env),
                    });
                }
                if let Some(j) = joined {
                    self.env = j;
                }
            }
            Expr::Catch { base, clause } => {
                let pre = self.env.clone();
                self.check_expr(*base, mode);
                let ok_env = self.env.clone();
                let mut joined = ok_env;
                for &arm_id in &clause.arms {
                    let arm = &self.body.catch_arms[arm_id];
                    self.env = pre.clone();
                    self.bind_pattern(clause.binding, BindingCap::Owned);
                    if let Some(st) = clause.stack_trace_binding {
                        self.bind_pattern(st, BindingCap::Owned);
                    }
                    self.bind_pattern(arm.pattern, BindingCap::Owned);
                    self.check_expr(arm.body, mode);
                    joined = joined.join(&self.env);
                }
                self.env = joined;
            }
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                self.check_call(expr, *callee, args);
            }
            Expr::Lambda(def) => {
                // Check the lambda body with its own parameters' PassModes.
                // (Full closure capture modes `mut (A) -> B` are deferred from
                // Phase 1 vertical slice, so captured outer bindings remain
                // accessible in the lambda without mutating outer move state.)
                let saved = self.env.clone();
                let fn_ty = self.expr_ty(expr);
                let param_tys: Vec<Ty> = match &fn_ty {
                    Ty::Function { params, .. } => params.iter().map(|p| p.ty.clone()).collect(),
                    _ => Vec::new(),
                };
                self.env.diverged = false;
                for (i, param) in def.params.iter().enumerate() {
                    let ty = param_tys.get(i).cloned().unwrap_or(Ty::Error);
                    let cap = match param.pass_mode {
                        PassMode::Read => BindingCap::ReadBorrow,
                        PassMode::Mut => BindingCap::MutBorrow,
                        PassMode::Move => BindingCap::Owned,
                    };
                    self.env.bindings.insert(
                        param.name.clone(),
                        BindingInfo {
                            cap,
                            ty,
                            state: MoveState::Alive,
                        },
                    );
                }
                if let Some(body_expr) = def.body {
                    self.check_expr(body_expr, UseMode::Move);
                }
                self.env = saved;
            }
            Expr::Template { tag, segments } => {
                if let TemplateTag::Custom { tag: tag_expr, .. } = tag {
                    self.check_expr(*tag_expr, UseMode::Read);
                }
                for seg in segments {
                    self.check_template_segment(seg);
                }
            }
        }
    }

    fn check_template_segment(&mut self, seg: &TemplateSegment) {
        match seg {
            TemplateSegment::Text(_) => {}
            TemplateSegment::Interp(e) => self.check_expr(*e, UseMode::Read),
            TemplateSegment::Effect { stmts, .. } => {
                let mut defers = Vec::new();
                for &s in stmts {
                    self.check_stmt(s, &mut defers);
                }
            }
            TemplateSegment::For {
                binding,
                collection,
                body,
                ..
            } => {
                self.check_expr(*collection, UseMode::Read);
                let saved = self.env.clone();
                self.bind_pattern(*binding, BindingCap::ReadBorrow);
                for s in body {
                    self.check_template_segment(s);
                }
                self.env = saved;
            }
            TemplateSegment::CStyleFor {
                init,
                cond,
                step,
                body,
            } => {
                let saved = self.env.clone();
                let mut defers = Vec::new();
                self.check_stmt(*init, &mut defers);
                self.check_expr(*cond, UseMode::Read);
                for s in body {
                    self.check_template_segment(s);
                }
                if let Some(st) = step {
                    self.check_stmt(*st, &mut defers);
                }
                self.env = saved;
            }
            TemplateSegment::If {
                branches,
                else_body,
                ..
            } => {
                for b in branches {
                    self.check_expr(b.condition, UseMode::Read);
                    let saved = self.env.clone();
                    for s in &b.body {
                        self.check_template_segment(s);
                    }
                    self.env = saved;
                }
                if let Some(eb) = else_body {
                    let saved = self.env.clone();
                    for s in eb {
                        self.check_template_segment(s);
                    }
                    self.env = saved;
                }
            }
        }
    }

    fn callee_function_params(&self, ty: &Ty) -> Vec<(Option<Name>, PassMode, Ty)> {
        let unfolded = if matches!(ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) {
            Facts::judging(self.db, FxHashMap::default()).unfold_alias(ty.clone(), 16)
        } else {
            ty.clone()
        };
        match unfolded {
            Ty::Function { params, .. } => params
                .iter()
                .map(|p| (p.name.clone(), p.pass_mode, p.ty.clone()))
                .collect(),
            Ty::ReadOnly(inner) => self.callee_function_params(&inner),
            Ty::Union(members) => members
                .iter()
                .filter(|m| !matches!(m, Ty::Null))
                .find_map(|m| {
                    let params = self.callee_function_params(m);
                    (!params.is_empty()).then_some(params)
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    fn check_call(&mut self, call_expr: ExprId, callee: ExprId, args: &[CallArg]) {
        // Resolve whether this is a bound method call (`recv.m(args)`), and get
        // the callee's parameter list (`PassMode` + optional name).
        let member_res = self.result.callee_resolution(callee);
        let is_bound_method = matches!(
            member_res,
            Some(MemberResolution::Method {
                receiver: Receiver::Bound,
                ..
            })
        );

        let full_params: Vec<(Option<Name>, PassMode, Ty)> =
            if let Some(func_ref) = member_res.and_then(|r| r.callable(self.db)) {
                match func_ref {
                    DeclRef::Source(func_loc) => {
                        let sig = crate::lower::function_signature(self.db, func_loc);
                        sig.params
                            .iter()
                            .map(|p| (Some(p.name.clone()), p.pass_mode, p.ty.clone()))
                            .collect()
                    }
                    DeclRef::External(_) => {
                        let sig = callable_signature(self.db, func_ref);
                        sig.params
                            .iter()
                            .map(|p| (p.name.clone(), p.pass_mode, p.ty.clone()))
                            .collect()
                    }
                }
            } else {
                self.callee_function_params(&self.expr_ty(callee))
            };

        // Track `(place, pass_mode, expr_id, arg_ty)` for same-call aliasing check.
        let mut call_places: Vec<(Place, PassMode, ExprId, Ty)> = Vec::new();

        // 1. Check receiver (if bound method) or callee expression (if free/indirect).
        let mut is_synthetic_tt_values_push = false;
        if is_bound_method {
            let self_mode = full_params
                .first()
                .map(|(_, mode, _)| *mode)
                .unwrap_or(PassMode::Read);
            if let Some((recv_expr, recv_place)) = self.extract_method_receiver(callee) {
                if matches!(&recv_place.root, PlaceRoot::Local(n) if n.as_str() == " __tt_values")
                    && recv_place.projections.is_empty()
                {
                    is_synthetic_tt_values_push = true;
                }
                if recv_place.is_named() {
                    let recv_ty = self.receiver_ty(callee, recv_expr);
                    call_places.push((recv_place.clone(), self_mode, recv_expr, recv_ty));
                }
                // Check receiver with its mode (bare at receiver site — no `mut`/`move` keyword).
                self.check_receiver(callee, recv_expr, &recv_place, self_mode);
            }
        } else {
            self.check_expr(callee, UseMode::Read);
        }

        if is_synthetic_tt_values_push {
            for arg in args {
                self.check_expr(arg.expr, UseMode::Read);
            }
            return;
        }

        // 2. Map written arguments to parameter slots via `call_plans`.
        let non_self_params = if is_bound_method && !full_params.is_empty() {
            &full_params[1..]
        } else {
            &full_params[..]
        };

        // Build `arg_expr -> param_index` lookup from `call_plans`.
        let mut arg_to_param: FxHashMap<ExprId, usize> = FxHashMap::default();
        if let Some(plan) = self.result.call_plans.get(&call_expr) {
            for binding in &plan.bindings {
                if let ParamBinding::Provided { param_index, arg } = binding {
                    arg_to_param.insert(*arg, *param_index);
                }
            }
        }

        // 3. Check each argument's call-site PassMode and evaluate it.
        for (idx, arg) in args.iter().enumerate() {
            if arg.label.as_ref().is_some_and(|l| l.as_str() == "$trace") {
                self.check_expr(arg.expr, UseMode::Read);
                continue;
            }
            let param_idx = arg_to_param.get(&arg.expr).copied().unwrap_or(idx);
            let (param_name, expected_mode) = non_self_params
                .get(param_idx)
                .map(|(n, m, _)| (n.clone(), *m))
                .unwrap_or((None, PassMode::Read));

            let arg_ty = self.expr_ty(arg.expr);
            let arg_place = self.extract_place(arg.expr);

            // Enforce explicit `mut` / `move` call-site rules:
            // - `Read`: must NOT pass `mut` or `move`.
            // - `Mut`: MUST pass explicit `mut` (`f(mut x)`).
            // - `Move`: MUST pass explicit `move` when moving an existing
            //   non-copyable named place (`f(move x)`); copyable values and
            //   fresh rvalues may be bare (or `move`).
            match expected_mode {
                PassMode::Read => {
                    if arg.pass_mode != PassMode::Read {
                        self.emit(
                            arg.expr,
                            4,
                            TirTypeError::PassModeMismatch {
                                expected: PassMode::Read,
                                got: arg.pass_mode,
                                param_name,
                            },
                        );
                    }
                }
                PassMode::Mut => {
                    if arg.pass_mode != PassMode::Mut {
                        self.emit(
                            arg.expr,
                            4,
                            TirTypeError::PassModeMismatch {
                                expected: PassMode::Mut,
                                got: arg.pass_mode,
                                param_name,
                            },
                        );
                    }
                }
                PassMode::Move => {
                    if arg.pass_mode == PassMode::Mut {
                        self.emit(
                            arg.expr,
                            4,
                            TirTypeError::PassModeMismatch {
                                expected: PassMode::Move,
                                got: PassMode::Mut,
                                param_name,
                            },
                        );
                    } else if arg_place.is_named()
                        && !is_copy_ty(self.db, &arg_ty)
                        && !matches!(arg_ty, Ty::Error)
                        && arg.pass_mode != PassMode::Move
                    {
                        self.emit(
                            arg.expr,
                            4,
                            TirTypeError::PassModeMismatch {
                                expected: PassMode::Move,
                                got: arg.pass_mode,
                                param_name,
                            },
                        );
                    }
                }
            }

            if arg_place.is_named() {
                call_places.push((arg_place, expected_mode, arg.expr, arg_ty));
            }
            self.check_expr(arg.expr, UseMode::from(expected_mode));
        }

        // 4. Same-call aliasing exclusivity check.
        for i in 0..call_places.len() {
            for j in (i + 1)..call_places.len() {
                let (ref pi, mi, ei, ref ti) = call_places[i];
                let (ref pj, mj, ej, ref tj) = call_places[j];
                if !places_overlap(pi, pj) {
                    continue;
                }
                let conflict = match (mi, mj) {
                    // Two exclusive (`mut`/`move`) uses of overlapping places always conflict.
                    (PassMode::Mut | PassMode::Move, PassMode::Mut | PassMode::Move) => true,
                    // Exclusive + read borrow conflicts when the read-borrowed value is non-copyable.
                    (PassMode::Mut | PassMode::Move, PassMode::Read) => !is_copy_ty(self.db, tj),
                    (PassMode::Read, PassMode::Mut | PassMode::Move) => !is_copy_ty(self.db, ti),
                    (PassMode::Read, PassMode::Read) => false,
                };
                if conflict {
                    let report_expr = if matches!(mj, PassMode::Mut | PassMode::Move) {
                        ej
                    } else {
                        ei
                    };
                    self.emit(
                        report_expr,
                        5,
                        TirTypeError::AliasingConflict {
                            name: pj.display_name(),
                        },
                    );
                }
            }
        }
    }

    /// Extract the receiver `(ExprId, Place)` of a bound method call `callee`.
    fn extract_method_receiver(&self, callee: ExprId) -> Option<(ExprId, Place)> {
        match &self.body.exprs[callee] {
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                Some((*base, self.extract_place(*base)))
            }
            Expr::Path(path) if path.len() >= 2 => {
                // Multi-segment path like `a.push` or `a.items.push`: receiver is
                // all segments before the final method name!
                let first = path.first()?;
                if self.result.global_roots.contains_key(&callee) {
                    let mut projections = Vec::new();
                    if let Some(resolved) = self.result.path_resolutions.get(&callee) {
                        let recv_segs =
                            &resolved.segments[..resolved.segments.len().saturating_sub(1)];
                        for seg in recv_segs.iter().skip(1) {
                            if let Some(MemberResolution::Field { field, .. }) = &seg.resolution {
                                projections.push(Projection::Field {
                                    name: field.clone(),
                                    base_is_readonly: matches!(seg.ty, Ty::ReadOnly(_)),
                                });
                            }
                        }
                    }
                    return Some((
                        callee,
                        Place {
                            root: PlaceRoot::Global(first.clone()),
                            projections,
                        },
                    ));
                }
                if !self.env.bindings.contains_key(first) {
                    return Some((callee, Place::temp()));
                }
                let mut projections = Vec::new();
                if let Some(resolved) = self.result.path_resolutions.get(&callee) {
                    let recv_len = resolved.segments.len().saturating_sub(1);
                    let mut prev_ty = self
                        .env
                        .bindings
                        .get(first)
                        .map(|b| b.ty.clone())
                        .unwrap_or(Ty::Error);
                    for (idx, seg) in resolved.segments.iter().take(recv_len).enumerate() {
                        if idx == 0 {
                            prev_ty = seg.ty.clone();
                            continue;
                        }
                        if let Some(
                            MemberResolution::Field { field, .. }
                            | MemberResolution::InterfaceVirtualField { field, .. },
                        ) = &seg.resolution
                        {
                            projections.push(Projection::Field {
                                name: field.clone(),
                                base_is_readonly: matches!(prev_ty, Ty::ReadOnly(_)),
                            });
                            prev_ty = seg.ty.clone();
                        }
                    }
                }
                Some((
                    callee,
                    Place {
                        root: PlaceRoot::Local(first.clone()),
                        projections,
                    },
                ))
            }
            _ => None,
        }
    }

    fn receiver_ty(&self, callee: ExprId, recv_expr: ExprId) -> Ty {
        if recv_expr != callee {
            return self.expr_ty(recv_expr);
        }
        if let Some(resolved) = self.result.path_resolutions.get(&callee)
            && resolved.segments.len() >= 2
        {
            return resolved.segments[resolved.segments.len() - 2].ty.clone();
        }
        Ty::Error
    }

    fn check_receiver(
        &mut self,
        callee: ExprId,
        recv_expr: ExprId,
        recv_place: &Place,
        self_mode: PassMode,
    ) {
        if recv_expr != callee {
            self.check_expr(recv_expr, UseMode::from(self_mode));
        } else if recv_place.is_named() {
            // Multi-segment `Expr::Path` receiver (`a.push` / `a.items.push`).
            let recv_ty = self.receiver_ty(callee, recv_expr);
            self.check_alive(callee, recv_place);
            match self_mode {
                PassMode::Read => {}
                PassMode::Mut => {
                    if matches!(recv_ty, Ty::ReadOnly(_)) || recv_place.has_readonly_projection() {
                        self.emit(
                            callee,
                            2,
                            TirTypeError::CannotMutateReadOnly {
                                reason: format!("`{}` is `ReadOnly`", recv_place.display_name()),
                            },
                        );
                        return;
                    }
                    match &recv_place.root {
                        PlaceRoot::Temp => {}
                        PlaceRoot::Global(name) => {
                            self.emit(
                                callee,
                                2,
                                TirTypeError::CannotMutateReadOnly {
                                    reason: format!(
                                        "global `{name}` is shared across calls; wrap mutable state in `Mutex<T>`"
                                    ),
                                },
                            );
                        }
                        PlaceRoot::Local(name) => {
                            if let Some(info) = self.env.bindings.get(name) {
                                if matches!(info.ty, Ty::ReadOnly(_)) {
                                    self.emit(
                                        callee,
                                        2,
                                        TirTypeError::CannotMutateReadOnly {
                                            reason: format!("`{name}` has type `ReadOnly<...>`"),
                                        },
                                    );
                                } else if info.cap == BindingCap::ReadBorrow {
                                    self.emit(
                                        callee,
                                        2,
                                        TirTypeError::CannotMutateReadOnly {
                                            reason: format!(
                                                "`{name}` is a read-only parameter (declare `mut {name}` to mutate)"
                                            ),
                                        },
                                    );
                                }
                            }
                        }
                    }
                }
                PassMode::Move => {
                    if is_copy_ty(self.db, &recv_ty) || matches!(recv_ty, Ty::Error) {
                        return;
                    }
                    match &recv_place.root {
                        PlaceRoot::Temp => {}
                        PlaceRoot::Global(name) => {
                            self.emit(
                                callee,
                                3,
                                TirTypeError::CannotMoveOutOfBorrow {
                                    name: recv_place.display_name(),
                                    reason: format!("global `{name}` is shared across calls"),
                                },
                            );
                        }
                        PlaceRoot::Local(name) => {
                            if recv_place.has_index() {
                                self.emit(
                                    callee,
                                    3,
                                    TirTypeError::CannotMoveOutOfBorrow {
                                        name: recv_place.display_name(),
                                        reason:
                                            "cannot move an element out of an indexed container"
                                                .to_string(),
                                    },
                                );
                                return;
                            }
                            if let Some(info) = self.env.bindings.get_mut(name) {
                                match info.cap {
                                    BindingCap::ReadBorrow => {
                                        self.emit(
                                            callee,
                                            3,
                                            TirTypeError::CannotMoveOutOfBorrow {
                                                name: recv_place.display_name(),
                                                reason: format!(
                                                    "`{name}` is a read-borrowed parameter"
                                                ),
                                            },
                                        );
                                    }
                                    BindingCap::MutBorrow => {
                                        self.emit(
                                            callee,
                                            3,
                                            TirTypeError::CannotMoveOutOfBorrow {
                                                name: recv_place.display_name(),
                                                reason: format!(
                                                    "`{name}` is a `mut`-borrowed parameter"
                                                ),
                                            },
                                        );
                                    }
                                    BindingCap::Owned => {
                                        if recv_place.projections.is_empty() {
                                            info.state = MoveState::Moved;
                                        } else if let Some(Projection::Field {
                                            name: field, ..
                                        }) = recv_place.projections.first()
                                        {
                                            match &mut info.state {
                                                MoveState::Alive => {
                                                    let mut set = FxHashSet::default();
                                                    set.insert(field.clone());
                                                    info.state = MoveState::PartiallyMoved(set);
                                                }
                                                MoveState::PartiallyMoved(set) => {
                                                    set.insert(field.clone());
                                                }
                                                MoveState::Moved => {}
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

fn collect_pat_names(body: &ExprBody, pat: PatId, out: &mut Vec<Name>) {
    match &body.patterns[pat] {
        Pattern::Wildcard | Pattern::Type(_) => {}
        Pattern::Bind { name, subpat } => {
            out.push(name.clone());
            if let Some(sub) = subpat {
                collect_pat_names(body, *sub, out);
            }
        }
        Pattern::Class { fields, .. } => {
            for f in fields {
                collect_pat_names(body, f.pat, out);
            }
        }
        Pattern::Array {
            prefix,
            rest,
            suffix,
            ..
        } => {
            for &p in prefix {
                collect_pat_names(body, p, out);
            }
            if let Some(r) = rest
                && let Some(rp) = r.pat
            {
                collect_pat_names(body, rp, out);
            }
            for &p in suffix {
                collect_pat_names(body, p, out);
            }
        }
        Pattern::Tuple(elems) | Pattern::Or(elems) => {
            for &p in elems {
                collect_pat_names(body, p, out);
            }
        }
    }
}

/// Entry point called at the end of type inference for every `ExprBody`.
pub(crate) fn check_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: Option<FunctionLoc<'db>>,
    body: &ExprBody,
    result: &InferenceResult<'db>,
    diags: &mut Vec<TirDiagnostic<'db>>,
) {
    // Skip `//baml:trust_me_bro` bodies (raw MIR text string literals).
    let mut is_companion = false;
    if let Some(func) = owner {
        let fn_data = baml_compiler2_hir::item_data::function_data(db, func);
        if fn_data.trust_me_bro.is_some() {
            return;
        }
        is_companion = fn_data.metadata.origin == baml_compiler2_ast::FunctionOrigin::Companion;
    }

    let Some(root_expr) = body.root_expr else {
        return;
    };

    let mut checker = OwnershipChecker::new(db, body, result, diags, is_companion);

    // Seed initial parameter bindings from the owning function's syntactic signature
    // (avoiding `callable_signature` which queries `callable_throws` -> `infer_body`
    // and would create a Salsa cycle for functions without an explicit `throws` clause).
    if let Some(func) = owner {
        let sig = crate::lower::function_signature(db, func);
        for param in &sig.params {
            let cap = match param.pass_mode {
                PassMode::Read => BindingCap::ReadBorrow,
                PassMode::Mut => BindingCap::MutBorrow,
                PassMode::Move => BindingCap::Owned,
            };
            checker.env.bindings.insert(
                param.name.clone(),
                BindingInfo {
                    cap,
                    ty: param.ty.clone(),
                    state: MoveState::Alive,
                },
            );
        }
    }

    checker.check_expr(root_expr, UseMode::Move);
}
