//! Flow-sensitive narrowing (S10b) - the settled eager-forward design
//! from the pyright/TS + Kotlin/Roslyn/Sorbet survey, carried directly on
//! the structured AST walk (BAML has no unstructured control flow, so no
//! CFG layer is needed):
//!
//! - The environment is the `flow` overlay on `InferenceContext`
//!   (`BindingId -> Ty`), cloned at branch points, consulted before the
//!   declared/widened binding type.
//! - [`CondFacts`] carries a condition's `when_true`/`when_false` fact
//!   maps, combined with walk-time De Morgan over `&&`/`||`/`!` (B-688) -
//!   the AST still has the boolean structure, so no bind-time target
//!   threading is required. The walk that types a tested expression
//!   returns them ([`InferenceContext::infer_test`]): a test is judged
//!   once, in the flow that holds where it is evaluated.
//! - `&&` / `||` short-circuit, so their RIGHT operand is typed under the
//!   left operand's facts (true facts for `&&`, false facts for `||`). Only
//!   a bare local that no closure captures carries a fact: BAML tasks
//!   interleave between statements, so a field path or an index path, which
//!   is read a second time, can change between the test and the read.
//! - An operand that may be skipped - the right operand of `&&`/`||`, a
//!   `??` fallback, the links of a `?.` chain after the first `?.` - is
//!   typed from a [`SkipPoint`] and rejoined there: its divergence is not
//!   the expression's, and a binding it assigns keeps a refinement only
//!   where the taken and the skipped path agree.
//! - Branch merges are divergence-aware: a diverged branch contributes
//!   nothing, so guard-with-early-return narrowing is the ordinary merge
//!   rule, not a special case.
//! - A loop drops the facts about every binding its condition, body or
//!   update slot assigns before typing each of them once (a `for let`
//!   collection runs once, before the loop, so it is typed in the entry
//!   flow and not dropped), and the post-loop environment is the merge of
//!   its exit edges, each with the flow where it is taken: every `break`,
//!   plus the header's miss edge (a `while` condition's false edge, a
//!   `while let` pattern's failure), which leaves that havoced flow
//!   (zero-iteration soundness, B-735 - the TS/pyright structural rule). A
//!   `for let` ends at its header too, so its exits are loop entry, the
//!   body's end and every `continue`, plus its `break`s. A jump written
//!   where the flow has already diverged is no edge. A loop with no exit
//!   edge diverges.
//! - Assignments check against the DECLARED binding type, never the
//!   overlay (B-618), then re-narrow the overlay to the assigned value.
//! - Else-side subtraction is gated on [`super::pat::PatternOutcome::
//!   consumes_matched`]: only a pattern refutable by type alone may be
//!   subtracted (B-1069).

use baml_compiler2_ast::{Expr, ExprBody, ExprId, Stmt, StmtId, traverse::BodyNode};
use baml_compiler2_hir::semantic_index::BindingId;
use baml_type::{
    interned::{InferTy, Ty},
    normalize::TypeContext as _,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Diverges, Expectation, InferenceContext};
use crate::diagnostics::LoopHeaderSlot;

/// The narrowing overlay: a binding's flow type where a fact about it is in
/// force. A binding with no entry has its declared type.
pub(super) type Flow = FxHashMap<BindingId, Ty>;

/// One enclosing loop while its header, body and update slot are typed: the
/// flows at the `break`s and `continue`s that bind to it, all written in
/// its body.
pub(super) struct LoopFrame {
    /// The flow at each `break`: an exit edge of the loop.
    pub breaks: Vec<Flow>,
    /// The flow at each `continue`: an edge into a C-style loop's update
    /// slot, and an exit edge of a `for let`, whose header may end the
    /// loop. A `while` and a `while let` re-test their header in the
    /// havoced flow, which covers these edges, so theirs go unread.
    pub continues: Vec<Flow>,
    /// The header slot being typed, if any: a `break`/`continue` written
    /// there is rejected (rustc's E0590 rule for `while` conditions), since
    /// a loop is left from its body only.
    pub header: Option<LoopHeaderSlot>,
    /// Whether a `break`/`continue` that would have bound to this loop was
    /// rejected (in its header, or behind a lambda or template inside it).
    /// The author meant an exit: a loop left with no edge then completes
    /// rather than reporting the code after it unreachable as well.
    pub has_rejected_jump: bool,
    /// `block_defer_writes.len()` at loop entry. The defers armed in the
    /// blocks opened inside the loop run on every `break`/`continue` edge.
    defer_floor: usize,
}

/// The edge a `break` or `continue` takes.
#[derive(Clone, Copy)]
pub(super) enum LoopEdge {
    Break,
    Continue,
}

impl LoopEdge {
    pub(super) fn keyword(self) -> &'static str {
        match self {
            LoopEdge::Break => "break",
            LoopEdge::Continue => "continue",
        }
    }
}

/// The verdicts about a body's loops and jumps that the reachability pass
/// reads from inference instead of re-deriving from syntax.
#[derive(Default)]
pub(super) struct LoopVerdicts {
    /// The `while` and `while let` statements with no exit edge: a header
    /// that never misses (a statically true condition, a header that always
    /// returns or `continue`s) and no live `break` that binds to the loop.
    /// The code after one is unreachable.
    pub diverging_loops: FxHashSet<StmtId>,
    /// The `break`/`continue` statements that were rejected (E0141, E0187,
    /// E0188). A rejected jump still ends the flow as written, but the code
    /// after it is not reported unreachable on top of the rejection.
    pub rejected_jumps: FxHashSet<StmtId>,
}

/// The state where an operand that may be skipped begins - the right
/// operand of `&&`/`||`, a `??` fallback, the links of a `?.` chain after
/// the first `?.` - for [`InferenceContext::rejoin_skipped`] to resume.
pub(super) struct SkipPoint {
    flow: Flow,
    diverges: Diverges,
}

/// A condition's narrowing consequences for each polarity.
#[derive(Default)]
pub(super) struct CondFacts {
    pub when_true: FxHashMap<BindingId, Ty>,
    pub when_false: FxHashMap<BindingId, Ty>,
}

impl CondFacts {
    pub(super) fn swapped(self) -> CondFacts {
        CondFacts {
            when_true: self.when_false,
            when_false: self.when_true,
        }
    }
}

/// Where a test is written. A test that can never hold is reported only in
/// a branch condition (`if`, `while`, a match guard): as a value it is a
/// legal test that answers `false`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TestPosition {
    Condition,
    Value,
}

/// The operators that evaluate their right operand for one outcome of the
/// left operand only.
#[derive(Clone, Copy)]
pub(super) enum ShortCircuit {
    And,
    Or,
}

impl From<ShortCircuit> for baml_compiler2_ast::BinaryOp {
    fn from(op: ShortCircuit) -> Self {
        match op {
            ShortCircuit::And => Self::And,
            ShortCircuit::Or => Self::Or,
        }
    }
}

impl InferenceContext<'_> {
    /// Infers an expression that is tested for truthiness and returns, with
    /// its type, what each outcome proves about bare locals. Leaves:
    /// `x == S` / `x != S` for a single value `S`, `x is <pattern>` and a
    /// bare `x`;
    /// combinators: `&&`/`||`/`!` with De Morgan.
    ///
    /// The facts come from the same walk that types the expression, so each
    /// test is judged in the flow that holds where it is evaluated: after
    /// the assignments of the operands before it, and under the facts of a
    /// left operand that had to hold for it to run.
    pub(super) fn infer_test(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        use baml_compiler2_ast::{BinaryOp, UnaryOp};
        let (ty, facts) = match &body.exprs[expr] {
            Expr::Unary {
                op: UnaryOp::Not,
                expr: operand,
            } => self.infer_not(body, *operand, position),
            Expr::Binary {
                op: BinaryOp::And,
                lhs,
                rhs,
            } => self.infer_short_circuit(body, ShortCircuit::And, *lhs, *rhs, position),
            Expr::Binary {
                op: BinaryOp::Or,
                lhs,
                rhs,
            } => self.infer_short_circuit(body, ShortCircuit::Or, *lhs, *rhs, position),
            Expr::Is { scrutinee, pattern } => self.infer_is(body, *scrutinee, *pattern, position),
            Expr::Binary {
                op: op @ (BinaryOp::Eq | BinaryOp::Ne),
                lhs,
                rhs,
            } => {
                let ty = self.infer_expr(body, expr, &Expectation::None);
                let facts = self.equality_facts(body, expr, *lhs, *rhs);
                let facts = if matches!(op, BinaryOp::Eq) {
                    facts
                } else {
                    facts.swapped()
                };
                return (ty, facts);
            }
            _ => {
                let ty = self.infer_expr(body, expr, &Expectation::None);
                return (ty, self.truthiness_facts(body, expr));
            }
        };
        self.result.type_of_expr.insert(expr, ty.clone());
        (ty, facts)
    }

    /// `lhs && rhs` / `lhs || rhs`.
    ///
    /// The operators short-circuit: the right operand runs only after the
    /// left one was true (`&&`) or false (`||`), so it is typed under the
    /// left operand's facts for that outcome. The facts are about bare
    /// local bindings that no closure captures ([`Self::narrowable_binding`]):
    /// such a binding belongs to this call, so nothing can change it between
    /// the test on the left and the read on the right. A field path is read a
    /// second time on the right, and another task or an alias can change it
    /// between the two reads, so it is never narrowed.
    ///
    /// The right operand may be skipped ([`Self::rejoin_skipped`]), and a
    /// binding it assigns no longer has the type that the left operand
    /// found, so the left operand's facts about it are dropped:
    /// `x is A && { x = b; true }` proves nothing about `x`.
    pub(super) fn infer_short_circuit(
        &mut self,
        body: &ExprBody,
        op: ShortCircuit,
        lhs: ExprId,
        rhs: ExprId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let (lhs_ty, mut left) = self.check_truthy_operand(body, lhs, true, position);
        let skip = self.skip_point();
        self.apply_facts(match op {
            ShortCircuit::And => &left.when_true,
            ShortCircuit::Or => &left.when_false,
        });
        let (rhs_ty, right) = self.check_truthy_operand(body, rhs, true, position);
        let reassigned = self.assigned_bindings(body, rhs);
        self.rejoin_skipped(skip, &reassigned);
        left.when_true
            .retain(|binding, _| !reassigned.contains(binding));
        left.when_false
            .retain(|binding, _| !reassigned.contains(binding));
        let facts = match op {
            ShortCircuit::And => CondFacts {
                when_true: self.all_facts(left.when_true, right.when_true),
                when_false: self.any_facts(&left.when_false, &right.when_false),
            },
            ShortCircuit::Or => CondFacts {
                when_true: self.any_facts(&left.when_true, &right.when_true),
                when_false: self.all_facts(left.when_false, right.when_false),
            },
        };
        let lhs_ty = self.table.resolve_completely(&lhs_ty);
        let rhs_ty = self.table.resolve_completely(&rhs_ty);
        let ty = super::const_fold_binary(op.into(), &lhs_ty, &rhs_ty).unwrap_or_else(Ty::bool);
        (ty, facts)
    }

    /// Truthiness (B-1563): a bare narrowable value as a whole test narrows
    /// by POLARITY - the true branch drops the always-falsy values (`null`,
    /// `false`, zero/empty literals), the false branch the always-truthy ones
    /// (instances, functions, non-falsy literals). Runtime-decided members
    /// (`string`, `int`, containers) survive both sides - the language has no
    /// "non-empty string" type to narrow to.
    fn truthiness_facts(&mut self, body: &ExprBody, expr: ExprId) -> CondFacts {
        use crate::infer::truthy::{Truthiness, truthiness};
        let Some((binding, scrut)) = self.narrowable_value(body, expr) else {
            return CondFacts::default();
        };
        if scrut.has_error() || scrut.has_infer() {
            return CondFacts::default();
        }
        let mut keep = |polarity: Truthiness| {
            self.refine_values(&scrut, |_, value| {
                (truthiness(value) != polarity).then(|| value.clone())
            })
        };
        let when_true = keep(Truthiness::AlwaysFalsy);
        let when_false = keep(Truthiness::AlwaysTruthy);
        CondFacts {
            when_true: FxHashMap::from_iter([(binding, when_true)]),
            when_false: FxHashMap::from_iter([(binding, when_false)]),
        }
    }

    /// The narrowable binding `expr` reads, with the type it holds here.
    fn narrowable_value(&mut self, body: &ExprBody, expr: ExprId) -> Option<(BindingId, Ty)> {
        let binding = self.narrowable_binding(body, expr)?;
        Some((binding, self.held_ty(binding)))
    }

    /// The type a binding holds here, solved as far as it is known.
    pub(super) fn held_ty(&mut self, binding: BindingId) -> Ty {
        let ty = self.binding_flow_ty(binding);
        self.table.resolve_completely(&ty)
    }

    /// The facts of an `==` that tests a narrowable `x` for a single value
    /// `S`: those of `x is S`. None about an `x` the other operand assigns.
    fn equality_facts(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        lhs: ExprId,
        rhs: ExprId,
    ) -> CondFacts {
        let Some(&tested) = self.result.equality_tests.get(&expr) else {
            return CondFacts::default();
        };
        let value = if tested == lhs { rhs } else { lhs };
        match self.narrowable_value(body, tested) {
            Some((binding, scrut)) if !self.assigned_bindings(body, value).contains(&binding) => {
                let value = self.result.type_of_expr[&value].clone();
                self.type_test_facts(binding, &scrut, &value, true)
            }
            _ => CondFacts::default(),
        }
    }

    /// Whether `value` is the type of a single value that only itself equals,
    /// so that `x == value` is the test `x is value`. An enum's own `Equals`
    /// may equate its variants.
    pub(super) fn equals_only_itself(&self, value: &Ty) -> bool {
        use baml_type::Literal;
        match value.kind() {
            InferTy::Null => true,
            InferTy::Literal(literal, _) => !matches!(literal, Literal::Float(_)),
            InferTy::EnumVariant(..) | InferTy::FreshEnumVariant(..) => {
                !crate::ops::has_own_equality(self.db, &value.widen_literal())
            }
            _ => false,
        }
    }

    /// What `x is value` answers for every `x` of type `scrut`, if it is the
    /// same for each.
    pub(super) fn decided_test(&mut self, scrut: &Ty, value: &Ty) -> Option<bool> {
        let none = |ty: &Ty| matches!(ty.kind(), InferTy::Never);
        if none(scrut) {
            None
        } else if none(&self.narrow_meet(scrut, value)) {
            Some(false)
        } else {
            none(&self.narrow_minus(scrut, value)).then_some(true)
        }
    }

    /// What a test proves that passes for exactly the values of `matched`
    /// among those of `scrut`: `binding` holds their meet when it passes and,
    /// when a failure rules out all of `matched` (`exhaustive`), the rest of
    /// `scrut` when it fails.
    pub(super) fn type_test_facts(
        &mut self,
        binding: BindingId,
        scrut: &Ty,
        matched: &Ty,
        exhaustive: bool,
    ) -> CondFacts {
        let mut facts = CondFacts::default();
        if exhaustive {
            facts
                .when_false
                .insert(binding, self.narrow_minus(scrut, matched));
        }
        facts
            .when_true
            .insert(binding, self.narrow_meet(scrut, matched));
        facts
    }

    /// Conjunction of fact maps: both hold, so entries merge and a shared
    /// binding takes their meet.
    fn all_facts(
        &mut self,
        mut left: FxHashMap<BindingId, Ty>,
        right: FxHashMap<BindingId, Ty>,
    ) -> FxHashMap<BindingId, Ty> {
        for (binding, ty) in right {
            let entry = match left.remove(&binding) {
                Some(existing) => self.narrow_meet(&existing, &ty),
                None => ty,
            };
            left.insert(binding, entry);
        }
        left
    }

    /// Disjunction of fact maps: only facts BOTH sides establish survive,
    /// joined.
    fn any_facts(
        &mut self,
        left: &FxHashMap<BindingId, Ty>,
        right: &FxHashMap<BindingId, Ty>,
    ) -> FxHashMap<BindingId, Ty> {
        let mut out = FxHashMap::default();
        for (binding, left_ty) in left {
            if let Some(right_ty) = right.get(binding) {
                out.insert(*binding, self.join(&[left_ty.clone(), right_ty.clone()]));
            }
        }
        out
    }

    // -- The narrowing algebra ------------------------------------------------
    //
    // Every narrowing keeps or drops the VALUES of a type one member at a
    // time: a union's members, with `bool` and an enum each split into its
    // values (`true | false`, its variants), which a test can tell apart.
    // A member every value of which survives stays as written (identity and
    // literal freshness included), so a narrowing that removes nothing is
    // its input; one that removes everything is `never`. Aliases are
    // expanded first, so a test sees through them.

    /// The members of `ty` as a union, through the aliases that spell it.
    fn union_members(&self, ty: &Ty) -> Vec<Ty> {
        fn go(this: &InferenceContext<'_>, ty: &Ty, fuel: u8, out: &mut Vec<Ty>) {
            let expanded = crate::impls::expand_alias_head(ty, &this.facts);
            match expanded.kind() {
                InferTy::Union(members) if fuel > 0 => {
                    for member in members {
                        go(this, member, fuel - 1, out);
                    }
                }
                _ if fuel > 0 && expanded != *ty => go(this, &expanded, fuel - 1, out),
                _ => out.push(ty.clone()),
            }
        }
        let mut out = Vec::new();
        go(self, ty, 16, &mut out);
        out
    }

    /// The values of one union member that a narrowing decides separately.
    /// They are fresh, so a binding of one still widens to the whole.
    fn member_values(&self, member: &Ty) -> Vec<Ty> {
        match member.kind() {
            InferTy::Bool => [true, false]
                .map(|value| {
                    Ty::intern(InferTy::Literal(
                        baml_type::Literal::Bool(value),
                        baml_type::Freshness::Fresh,
                    ))
                })
                .to_vec(),
            InferTy::Enum(qtn) => self
                .facts
                .enum_variants(qtn)
                .unwrap_or_default()
                .into_iter()
                .map(|variant| Ty::intern(InferTy::FreshEnumVariant(qtn.clone(), variant)))
                .collect(),
            _ => vec![member.clone()],
        }
    }

    /// `ty` with each of its values replaced by what `refine` keeps of it
    /// (`None`: nothing).
    pub(super) fn refine_values(
        &mut self,
        ty: &Ty,
        mut refine: impl FnMut(&mut Self, &Ty) -> Option<Ty>,
    ) -> Ty {
        let mut kept = Vec::new();
        let mut changed = false;
        for member in &self.union_members(ty) {
            let values = self.member_values(member);
            let refined: Vec<Ty> = values
                .iter()
                .filter_map(|value| refine(self, value))
                .collect();
            if refined == values {
                kept.push(member.clone());
            } else {
                changed = true;
                kept.extend(refined);
            }
        }
        if changed {
            crate::infer::syntactic_union(&kept)
        } else {
            ty.clone()
        }
    }

    /// The values of `scrut` not provably inside `matched`.
    pub(super) fn narrow_minus(&mut self, scrut: &Ty, matched: &Ty) -> Ty {
        self.refine_values(scrut, |this, value| {
            (!this.provable_subtype(value, matched)).then(|| value.clone())
        })
    }

    /// The values `a` and `b` share: each value of `a` inside `b` stays, one
    /// that holds values of `b` gives way to them (fresh, as the values it
    /// splits into are), and one provably disjoint
    /// from `b` goes. Where neither is provable (a type parameter against a
    /// concrete type, two interfaces) the meet falls back to whichever side
    /// is provably the smaller, else to `b`: a test of `b` proves at least
    /// that.
    pub(super) fn narrow_meet(&mut self, a: &Ty, b: &Ty) -> Ty {
        let b_values: Vec<Ty> = self
            .union_members(b)
            .iter()
            .flat_map(|member| self.member_values(member))
            .collect();
        let mut undecided = false;
        let meet = self.refine_values(a, |this, value| {
            if this.provable_subtype(value, b) {
                return Some(value.clone());
            }
            let mut inside = Vec::new();
            for b_value in &b_values {
                if this.provable_subtype(b_value, value) {
                    inside.push(b_value.with_freshness(baml_type::Freshness::Fresh));
                } else if !this.provably_disjoint(value, b_value) {
                    undecided = true;
                }
            }
            (!inside.is_empty()).then(|| crate::infer::syntactic_union(&inside))
        });
        match undecided {
            false => meet,
            true if self.provable_subtype(a, b) => a.clone(),
            true => b.clone(),
        }
    }

    /// A binding's current flow type: the overlay, else the declared type
    /// (the recorded binding type for locals, the signature/deduced type
    /// for parameters - mirroring `infer_path`).
    pub(super) fn binding_flow_ty(&self, binding: BindingId) -> Ty {
        if let Some(narrowed) = self.flow.get(&binding) {
            return narrowed.clone();
        }
        self.binding_declared_ty(binding)
    }

    /// The un-narrowed type a binding declares.
    pub(super) fn binding_declared_ty(&self, binding: BindingId) -> Ty {
        use baml_compiler2_hir::semantic_index::BindingKind;
        match binding.kind {
            BindingKind::Local(_) => self
                .index
                .local_binding(binding)
                .and_then(|local| self.result.type_of_pat.get(&local.bind_pattern))
                .cloned()
                .unwrap_or_else(Ty::error),
            BindingKind::Parameter(param_index) => {
                let params = if Some(binding.scope) == self.owner_scope {
                    Some(&self.param_tys)
                } else {
                    self.lambda_params.get(&binding.scope)
                };
                params
                    .and_then(|params| params.get(param_index))
                    .cloned()
                    .unwrap_or_else(Ty::error)
            }
        }
    }

    /// Applies one polarity's facts onto the flow overlay.
    pub(super) fn apply_facts(&mut self, facts: &FxHashMap<BindingId, Ty>) {
        for (binding, ty) in facts {
            self.flow.insert(*binding, ty.clone());
        }
    }

    /// The state at the point from which an operand may be skipped; the
    /// operand is typed from here and [`Self::rejoin_skipped`] resumes here.
    pub(super) fn skip_point(&self) -> SkipPoint {
        SkipPoint {
            flow: self.flow.clone(),
            diverges: self.diverges(),
        }
    }

    /// Ends an operand that may not have run (`&&`/`||` right operands,
    /// `??` fallbacks, the links of a `?.` chain after the first `?.`):
    /// its divergence is not the expression's, since after `a || { return; }`
    /// execution can proceed, and the overlay is the one from the skip
    /// point. A binding the operand assigns - `reassigned`, its assigned
    /// set - keeps a refinement only where the taken and the skipped path
    /// agree, joined; an operand that diverged is not a path that reaches
    /// here, and the facts a test in the operand established do not outlive
    /// it.
    pub(super) fn rejoin_skipped(&mut self, skip: SkipPoint, reassigned: &FxHashSet<BindingId>) {
        let taken_diverged = self.diverges() == Diverges::Always;
        self.set_diverges(skip.diverges);
        let taken_flow = std::mem::replace(&mut self.flow, skip.flow);
        if taken_diverged {
            return;
        }
        for binding in reassigned {
            match (taken_flow.get(binding), self.flow.get(binding)) {
                (Some(taken), Some(skipped)) if taken == skipped => {}
                (Some(taken), Some(skipped)) => {
                    let joined = self.join(&[taken.clone(), skipped.clone()]);
                    self.flow.insert(*binding, joined);
                }
                (_, None) | (None, Some(_)) => {
                    self.flow.remove(binding);
                }
            }
        }
    }

    /// The divergence-aware merge of the live paths into one point. A path
    /// that diverged is not among them and contributes nothing, which is
    /// why early-return narrowing is the ordinary merge rule and not a
    /// special case. A binding keeps an overlay only when EVERY path
    /// narrowed it, joined: narrowed on one path only, the other path keeps
    /// the wider type, so the join is the declared type - no overlay.
    pub(super) fn merge_flows(
        &mut self,
        first: Flow,
        rest: impl IntoIterator<Item = Flow>,
    ) -> Flow {
        let mut merged = first;
        for flow in rest {
            let mut next = Flow::default();
            for (binding, ty) in merged {
                let Some(other) = flow.get(&binding) else {
                    continue;
                };
                let joined = if ty == *other {
                    ty
                } else {
                    self.join(&[ty, other.clone()])
                };
                next.insert(binding, joined);
            }
            merged = next;
        }
        merged
    }

    /// [`Self::merge_flows`] over paths that may all have diverged: `None`
    /// when nothing reaches the point, which is then unreachable.
    pub(super) fn merge_reaching(&mut self, mut flows: Vec<Flow>) -> Option<Flow> {
        let first = flows.pop()?;
        Some(self.merge_flows(first, flows))
    }

    /// Ends a branch: puts `restore` back as the flow and returns the
    /// branch's own, if the branch completes.
    pub(super) fn end_branch(&mut self, restore: Flow) -> Option<Flow> {
        let flow = std::mem::replace(&mut self.flow, restore);
        (self.diverges() == Diverges::Maybe).then_some(flow)
    }

    /// Goes on from where the paths of `flows` meet: with their merge or,
    /// where none reaches it, as dead code. Returns whether one did.
    pub(super) fn continue_from(&mut self, flows: Vec<Flow>) -> bool {
        match self.merge_reaching(flows) {
            Some(flow) => {
                self.flow = flow;
                self.set_diverges(Diverges::Maybe);
                true
            }
            None => {
                self.set_diverges(Diverges::Always);
                false
            }
        }
    }

    /// Opens the frame of a loop whose header is about to be typed.
    pub(super) fn enter_loop(&mut self) {
        let defer_floor = self.block_defer_writes.len();
        self.control_frame_mut().loops.push(LoopFrame {
            breaks: Vec::new(),
            continues: Vec::new(),
            header: None,
            has_rejected_jump: false,
            defer_floor,
        });
    }

    /// Records a rejected `break`/`continue` against the loop it would have
    /// bound to: the innermost loop open in any frame, if there is one.
    pub(super) fn mark_rejected_jump(&mut self) {
        if let Some(frame) = self
            .frames
            .iter_mut()
            .rev()
            .find_map(|frame| frame.loops.last_mut())
        {
            frame.has_rejected_jump = true;
        }
    }

    /// The innermost loop of the frame, between `enter_loop` and
    /// `leave_loop`.
    fn innermost_loop_mut(&mut self) -> &mut LoopFrame {
        self.control_frame_mut()
            .loops
            .last_mut()
            .unwrap_or_else(|| unreachable!("called between `enter_loop` and `leave_loop`"))
    }

    /// Marks which header slot of the innermost loop is being typed, or
    /// that its body is.
    pub(super) fn set_loop_header(&mut self, slot: Option<LoopHeaderSlot>) {
        self.innermost_loop_mut().header = slot;
    }

    /// The header slot of the innermost loop being typed, where a
    /// `break`/`continue` has no place.
    pub(super) fn loop_header(&self) -> Option<LoopHeaderSlot> {
        self.control_frame()
            .loops
            .last()
            .and_then(|frame| frame.header)
    }

    /// Closes the innermost loop's frame and hands back its edges.
    pub(super) fn leave_loop(&mut self) -> LoopFrame {
        self.control_frame_mut()
            .loops
            .pop()
            .unwrap_or_else(|| unreachable!("`leave_loop` pairs with `enter_loop`"))
    }

    /// Takes the innermost loop's `continue` edges, for its update slot.
    pub(super) fn take_continues(&mut self) -> Vec<Flow> {
        std::mem::take(&mut self.innermost_loop_mut().continues)
    }

    /// Records the flow at a `break`/`continue` as an edge of the innermost
    /// loop, which the caller has checked is open
    /// ([`Self::loop_control_escape`]). The defers armed inside the loop so
    /// far run before the jump, and their writes end the facts about the
    /// bindings they assign. A jump the flow cannot reach - after a
    /// `return`, in the body of a header that never completes - is no edge:
    /// recording it would keep the code after the loop alive.
    pub(super) fn record_loop_edge(&mut self, edge: LoopEdge) {
        if self.diverges() == Diverges::Always {
            return;
        }
        let defer_floor = self
            .control_frame()
            .loops
            .last()
            .unwrap_or_else(|| unreachable!("the caller checked that a loop is open"))
            .defer_floor;
        let mut flow = self.flow.clone();
        for writes in &self.block_defer_writes[defer_floor..] {
            for binding in writes {
                flow.remove(binding);
            }
        }
        let frame = self.innermost_loop_mut();
        match edge {
            LoopEdge::Break => frame.breaks.push(flow),
            LoopEdge::Continue => frame.continues.push(flow),
        }
    }

    /// Every narrowable binding the subtree assigns: the havoc set of a
    /// construct that may not run, may run again or runs at another time -
    /// a skipped operand, a match arm, a `catch`, a `defer`, a `for let`
    /// body.
    pub(super) fn assigned_bindings(&self, body: &ExprBody, root: ExprId) -> FxHashSet<BindingId> {
        self.assigned_bindings_in(body, [BodyNode::Expr(root)])
    }

    /// [`Self::assigned_bindings`] over several roots - a loop's havoc set,
    /// which spans its condition, body and update slot.
    pub(super) fn assigned_bindings_in(
        &self,
        body: &ExprBody,
        roots: impl IntoIterator<Item = BodyNode>,
    ) -> FxHashSet<BindingId> {
        let mut out = FxHashSet::default();
        // The arena is a DAG (templates share `ExprId`s between their
        // segments and desugared payload), so the walk dedupes.
        let mut seen: FxHashSet<BodyNode> = FxHashSet::default();
        let mut stack: Vec<BodyNode> = roots.into_iter().collect();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            let mut children = Vec::new();
            match node {
                BodyNode::Expr(expr) => body.expr_children(expr, &mut children),
                BodyNode::Stmt(stmt) => {
                    if let Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. } =
                        &body.stmts[stmt]
                        && let Some(binding) = self.narrowable_binding(body, *target)
                    {
                        out.insert(binding);
                    }
                    body.stmt_children(stmt, &mut children);
                }
            }
            stack.extend(children);
        }
        out
    }
}
