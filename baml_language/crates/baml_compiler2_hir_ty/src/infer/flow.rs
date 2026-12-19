use baml_compiler2_ast::{Expr, ExprBody, ExprId, Stmt, StmtId, traverse::BodyNode};
use baml_compiler2_hir::semantic_index::BindingId;
use baml_type::interned::{InferTy, Ty};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Diverges, Expectation, InferenceContext};
use crate::diagnostics::LoopHeaderSlot;

pub(super) type Flow = FxHashMap<BindingId, Ty>;

pub(super) struct LoopFrame {
    pub breaks: Vec<Flow>,
    pub continues: Vec<Flow>,
    pub header: Option<LoopHeaderSlot>,
    pub has_rejected_jump: bool,
    defer_floor: usize,
}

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

#[derive(Default)]
pub(super) struct LoopVerdicts {
    pub diverging_loops: FxHashSet<StmtId>,
    pub rejected_jumps: FxHashSet<StmtId>,
}

pub(super) struct SkipPoint {
    flow: Flow,
    diverges: Diverges,
}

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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum TestPosition {
    Condition,
    Value,
}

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
                let facts = self.null_test_facts(body, *lhs, *rhs).unwrap_or_default();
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

    fn truthiness_facts(&mut self, body: &ExprBody, expr: ExprId) -> CondFacts {
        let Some(binding) = self.narrowable_binding(body, expr) else {
            return CondFacts::default();
        };
        let scrut = self.binding_flow_ty(binding);
        let resolved = self.table.resolve_completely(&scrut);
        if resolved.has_error() || resolved.has_infer() {
            return CondFacts::default();
        }
        let mut facts = CondFacts::default();
        facts
            .when_true
            .insert(binding, Self::drop_members_by_truthiness(&resolved, false));
        facts
            .when_false
            .insert(binding, Self::drop_members_by_truthiness(&resolved, true));
        facts
    }

    fn drop_members_by_truthiness(scrut: &Ty, drop_truthy: bool) -> Ty {
        use crate::infer::truthy::{Truthiness, truthiness};
        let members: Vec<Ty> = match scrut.kind() {
            InferTy::Union(members) => members.to_vec(),
            _ => vec![scrut.clone()],
        };
        let dropped = if drop_truthy {
            Truthiness::AlwaysTruthy
        } else {
            Truthiness::AlwaysFalsy
        };
        let kept: Vec<Ty> = members
            .iter()
            .filter(|member| truthiness(member) != dropped)
            .cloned()
            .collect();
        if kept.len() == members.len() {
            return scrut.clone();
        }
        crate::infer::syntactic_union(&kept)
    }

    fn null_test_facts(&mut self, body: &ExprBody, lhs: ExprId, rhs: ExprId) -> Option<CondFacts> {
        let (null_side, other) = match (&body.exprs[lhs], &body.exprs[rhs]) {
            (Expr::Null, _) => (lhs, rhs),
            (_, Expr::Null) => (rhs, lhs),
            _ => return None,
        };
        let _ = null_side;
        let binding = self.narrowable_binding(body, other)?;
        let ty = self.binding_flow_ty(binding);
        let resolved = self.table.resolve_completely(&ty);
        let mut facts = CondFacts::default();
        facts.when_true.insert(binding, Ty::null());
        facts
            .when_false
            .insert(binding, self.remove_null(&resolved));
        Some(facts)
    }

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

    fn narrow_meet(&self, a: &Ty, b: &Ty) -> Ty {
        if self.provable_subtype(a, b) {
            a.clone()
        } else {
            b.clone()
        }
    }

    pub(super) fn binding_flow_ty(&self, binding: BindingId) -> Ty {
        if let Some(narrowed) = self.flow.get(&binding) {
            return narrowed.clone();
        }
        self.binding_declared_ty(binding)
    }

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

    pub(super) fn subtract_narrow(&mut self, scrut: &Ty, matched: &Ty) -> Ty {
        let members: Vec<Ty> = match scrut.kind() {
            InferTy::Union(members) => members.to_vec(),
            _ => vec![scrut.clone()],
        };
        let kept: Vec<Ty> = members
            .iter()
            .filter(|member| !self.provable_subtype(member, matched))
            .cloned()
            .collect();
        if kept.len() == members.len() {
            return scrut.clone();
        }
        crate::infer::syntactic_union(&kept)
    }

    pub(super) fn apply_facts(&mut self, facts: &FxHashMap<BindingId, Ty>) {
        for (binding, ty) in facts {
            self.flow.insert(*binding, ty.clone());
        }
    }

    pub(super) fn skip_point(&self) -> SkipPoint {
        SkipPoint {
            flow: self.flow.clone(),
            diverges: self.diverges(),
        }
    }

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

    pub(super) fn merge_reaching(&mut self, mut flows: Vec<Flow>) -> Option<Flow> {
        let first = flows.pop()?;
        Some(self.merge_flows(first, flows))
    }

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

    fn innermost_loop_mut(&mut self) -> &mut LoopFrame {
        self.control_frame_mut()
            .loops
            .last_mut()
            .unwrap_or_else(|| unreachable!("called between `enter_loop` and `leave_loop`"))
    }

    pub(super) fn set_loop_header(&mut self, slot: Option<LoopHeaderSlot>) {
        self.innermost_loop_mut().header = slot;
    }

    pub(super) fn loop_header(&self) -> Option<LoopHeaderSlot> {
        self.control_frame()
            .loops
            .last()
            .and_then(|frame| frame.header)
    }

    pub(super) fn leave_loop(&mut self) -> LoopFrame {
        self.control_frame_mut()
            .loops
            .pop()
            .unwrap_or_else(|| unreachable!("`leave_loop` pairs with `enter_loop`"))
    }

    pub(super) fn take_continues(&mut self) -> Vec<Flow> {
        std::mem::take(&mut self.innermost_loop_mut().continues)
    }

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

    pub(super) fn assigned_bindings(&self, body: &ExprBody, root: ExprId) -> FxHashSet<BindingId> {
        self.assigned_bindings_in(body, [BodyNode::Expr(root)])
    }

    pub(super) fn assigned_bindings_in(
        &self,
        body: &ExprBody,
        roots: impl IntoIterator<Item = BodyNode>,
    ) -> FxHashSet<BindingId> {
        let mut out = FxHashSet::default();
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
