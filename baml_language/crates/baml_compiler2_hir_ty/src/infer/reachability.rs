//! Reachability diagnostics over finalized expression types. This pass does
//! not propagate values through storage or change typing: in particular, a
//! previous read or write of a shared field cannot prove its next value.

use baml_compiler2_ast::{BinaryOp, Expr, ExprBody, ExprId, Stmt, StmtId, UnaryOp};
use baml_type::interned::{ClosedTy, InferTy};

use super::{InferenceContext, WorkingResult};
use crate::diagnostics::{
    DiagnosticLocation, DiagnosticSeverity, RelatedLocation, RelatedNote, TirDiagnostic,
    TirTypeError,
};

pub(super) fn add_diagnostics<'db>(
    cx: &InferenceContext<'db>,
    body: &ExprBody,
    result: &WorkingResult<'db>,
    diagnostics: &mut Vec<TirDiagnostic<'db>>,
) {
    let mut reachability = Reachability {
        cx,
        body,
        result,
        diagnostics,
    };
    for (_, expr) in body.exprs.iter() {
        match expr {
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                if let Some(value) = reachability.condition(*condition) {
                    let dead = if value {
                        *else_branch
                    } else {
                        Some(*then_branch)
                    };
                    reachability.warn(*condition, value, dead, "this branch is unreachable");
                }
            }
            Expr::Binary {
                op: op @ (BinaryOp::And | BinaryOp::Or),
                lhs,
                rhs,
            } => {
                let skips_rhs = *op == BinaryOp::Or;
                if reachability.condition(*lhs) == Some(skips_rhs) {
                    let note = "this expression is unreachable";
                    reachability.warn(*lhs, skips_rhs, Some(*rhs), note);
                }
            }
            Expr::Block { stmts, tail_expr } => reachability.block(stmts, *tail_expr),
            _ => {}
        }
    }
    // An always truthy `while` condition makes nothing dead by itself: the
    // loop is left through its body's `break`s, or not at all, and then the
    // code after it is reported above with the condition as the reason.
    for (_, stmt) in body.stmts.iter() {
        if let Stmt::While {
            condition,
            body: loop_body,
            ..
        } = stmt
            && reachability.condition(*condition) == Some(false)
        {
            let note = "this loop body is unreachable";
            reachability.warn(*condition, false, Some(*loop_body), note);
        }
    }
    for (_, arm) in body.match_arms.iter() {
        if let Some(guard) = arm.guard
            && let Some(value) = reachability.condition(guard)
        {
            let dead = (!value).then_some(arm.body);
            reachability.warn(guard, value, dead, "this match arm is unreachable");
        }
    }
}

struct Reachability<'a, 'db> {
    cx: &'a InferenceContext<'db>,
    body: &'a ExprBody,
    result: &'a WorkingResult<'db>,
    diagnostics: &'a mut Vec<TirDiagnostic<'db>>,
}

impl<'db> Reachability<'_, 'db> {
    /// Reports what follows the first statement of a block that exits.
    fn block(&mut self, stmts: &[StmtId], tail_expr: Option<ExprId>) {
        let Some(index) = stmts.iter().position(|stmt| self.stmt_exits(*stmt)) else {
            return;
        };
        let remaining = &stmts[index + 1..];
        let first = remaining.first().copied().map(DiagnosticLocation::Stmt);
        let Some(primary) = first.or(tail_expr.map(DiagnosticLocation::Expr)) else {
            return;
        };
        let related = self.never_ending_loop_note(stmts[index]);
        self.diagnostics.push(TirDiagnostic {
            error: TirTypeError::DeadCode {
                unreachable_count: remaining.len() + usize::from(tail_expr.is_some()),
            },
            severity: DiagnosticSeverity::Warning,
            primary,
            related: related.into_iter().collect(),
        });
    }

    /// Why the code after `stmt` is dead, when `stmt` is a loop that never
    /// ends because its condition is always truthy and its body never
    /// `break`s: the condition is the note.
    fn never_ending_loop_note(&self, stmt: StmtId) -> Option<RelatedNote<'db>> {
        let Stmt::While { condition, .. } = &self.body.stmts[stmt] else {
            return None;
        };
        (self.cx.loop_verdicts.diverging_loops.contains(&stmt)
            && self.condition(*condition) == Some(true))
        .then(|| {
            RelatedNote::new(
                RelatedLocation::Expr(*condition),
                "this loop never ends: its condition is always truthy and its body never breaks",
            )
        })
    }

    fn condition(&self, expr: ExprId) -> Option<bool> {
        static_condition(
            self.body,
            &mut |expr| self.cx.truthiness(self.result.type_of_expr.get(&expr)?),
            expr,
        )
    }

    /// Warns that `condition` is always `value`, with `message` at the code
    /// that is `dead` for it.
    fn warn(&mut self, condition: ExprId, value: bool, dead: Option<ExprId>, message: &str) {
        let note = dead.map(|dead| RelatedNote::new(RelatedLocation::Expr(dead), message));
        // Reuse a warning on the condition's cause, including through `!`,
        // `&&`, and `||`, instead of reporting the same cause twice.
        if let Some(index) = self.condition_warning(condition) {
            self.diagnostics[index].related.extend(note);
            return;
        }
        let Some(ty) = self.result.type_of_expr.get(&condition) else {
            return;
        };
        // The type is the reason only where it decides the value by itself.
        let ty = ClosedTy::try_from(ty)
            .ok()
            .filter(|_| self.cx.truthiness(ty) == Some(value))
            .map(|ty| ty.to_plain());
        self.diagnostics.push(TirDiagnostic {
            error: TirTypeError::ConditionAlwaysConstant {
                ty,
                always_true: value,
            },
            severity: DiagnosticSeverity::Warning,
            primary: DiagnosticLocation::Expr(condition),
            related: note.into_iter().collect(),
        });
    }

    fn condition_warning(&self, condition: ExprId) -> Option<usize> {
        self.diagnostics
            .iter()
            .position(|diagnostic| {
                diagnostic.primary == DiagnosticLocation::Expr(condition)
                    && matches!(
                        diagnostic.error,
                        TirTypeError::ConditionAlwaysConstant { .. }
                            | TirTypeError::UncalledFunctionInCondition { .. }
                            | TirTypeError::ComparisonAlwaysDisjoint { .. }
                    )
            })
            .or_else(|| match self.body.exprs[condition] {
                Expr::Unary {
                    op: UnaryOp::Not,
                    expr,
                } => self.condition_warning(expr),
                Expr::Binary {
                    op: BinaryOp::And | BinaryOp::Or,
                    lhs,
                    rhs,
                } => self
                    .condition_warning(lhs)
                    .or_else(|| self.condition_warning(rhs)),
                _ => None,
            })
    }

    fn expr_exits(&self, expr: ExprId) -> bool {
        match &self.body.exprs[expr] {
            Expr::Return { .. } | Expr::Throw { .. } => true,
            Expr::Block { stmts, tail_expr } => {
                stmts.iter().any(|stmt| self.stmt_exits(*stmt))
                    || tail_expr.is_some_and(|tail| self.expr_exits(tail))
            }
            Expr::Scope { body, .. } => self.expr_exits(*body),
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                // Each branch that can run must exit.
                self.expr_exits(*condition) || {
                    let value = self.condition(*condition);
                    (value == Some(false) || self.expr_exits(*then_branch))
                        && (value == Some(true)
                            || else_branch.is_some_and(|branch| self.expr_exits(branch)))
                }
            }
            Expr::Binary {
                op: op @ (BinaryOp::And | BinaryOp::Or),
                lhs,
                rhs,
            } => {
                let runs_rhs = *op == BinaryOp::And;
                self.expr_exits(*lhs)
                    || (self.condition(*lhs) == Some(runs_rhs) && self.expr_exits(*rhs))
            }
            _ => self
                .result
                .type_of_expr
                .get(&expr)
                .is_some_and(|ty| matches!(ty.kind(), InferTy::Never)),
        }
    }

    fn stmt_exits(&self, stmt: StmtId) -> bool {
        match &self.body.stmts[stmt] {
            Stmt::Return(_) | Stmt::Throw { .. } => true,
            // A jump inference rejected (no loop takes it) is not a jump.
            Stmt::Break | Stmt::Continue => !self.cx.loop_verdicts.rejected_jumps.contains(&stmt),
            Stmt::Let { initializer, .. } => initializer.is_some_and(|expr| self.expr_exits(expr)),
            Stmt::While { .. } | Stmt::WhileLet { .. } => {
                self.cx.loop_verdicts.diverging_loops.contains(&stmt)
            }
            // The value of a `?.` target is skipped with the store.
            Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. }
                if matches!(self.body.exprs[*target], Expr::OptionalChain { .. }) =>
            {
                false
            }
            // A `for let` collection runs before the loop opens: its exits
            // leave the enclosing code.
            Stmt::Expr(expr)
            | Stmt::Assign { value: expr, .. }
            | Stmt::AssignOp { value: expr, .. }
            | Stmt::For {
                collection: expr, ..
            } => self.expr_exits(*expr),
            _ => false,
        }
    }
}

/// A condition's static value, when the types decide it: through `!`, `&&`
/// and `||`, down to the truthiness of each operand's type, which
/// `truthiness` reports (`None` for an operand not typed yet). Inference asks this
/// while it types a loop, to decide whether a `while` condition has a false
/// edge; reachability asks it on the final types.
pub(super) fn static_condition(
    body: &ExprBody,
    truthiness: &mut dyn FnMut(ExprId) -> Option<bool>,
    expr: ExprId,
) -> Option<bool> {
    match &body.exprs[expr] {
        Expr::Unary {
            op: UnaryOp::Not,
            expr,
        } => static_condition(body, truthiness, *expr).map(|value| !value),
        Expr::Binary {
            op: op @ (BinaryOp::And | BinaryOp::Or),
            lhs,
            rhs,
        } => {
            let lhs = static_condition(body, truthiness, *lhs);
            let rhs = static_condition(body, truthiness, *rhs);
            // The operand value that decides the whole, whatever the other
            // operand is.
            let decisive = Some(*op == BinaryOp::Or);
            if lhs == decisive || rhs == decisive {
                decisive
            } else {
                lhs.and(rhs)
            }
        }
        _ => truthiness(expr),
    }
}
