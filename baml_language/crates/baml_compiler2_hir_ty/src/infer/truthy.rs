use baml_compiler2_ast::{Expr, ExprBody, ExprId};
use baml_type::{
    Literal,
    interned::{InferTy, Ty},
};

use super::{
    Adjust, Adjustment, InferenceContext, WorkingResult,
    flow::{CondFacts, TestPosition},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Truthiness {
    AlwaysTruthy,
    AlwaysFalsy,
    Runtime,
}

pub(crate) fn truthiness(ty: &Ty) -> Truthiness {
    match ty.kind() {
        InferTy::Null => Truthiness::AlwaysFalsy,
        InferTy::Literal(lit, _) => literal_truthiness(lit),
        InferTy::Bool
        | InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Uint8Array
        | InferTy::List(..)
        | InferTy::Map { .. } => Truthiness::Runtime,
        InferTy::Interface(..) => Truthiness::Runtime,
        InferTy::Class(..)
        | InferTy::Enum(..)
        | InferTy::EnumVariant(..)
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst
        | InferTy::Tuple(..) => Truthiness::AlwaysTruthy,
        InferTy::Union(members) => {
            let mut all_truthy = true;
            let mut all_falsy = true;
            for member in members {
                match truthiness(member) {
                    Truthiness::AlwaysTruthy => all_falsy = false,
                    Truthiness::AlwaysFalsy => all_truthy = false,
                    Truthiness::Runtime => return Truthiness::Runtime,
                }
            }
            match (all_truthy, all_falsy) {
                (true, false) => Truthiness::AlwaysTruthy,
                (false, true) => Truthiness::AlwaysFalsy,
                _ => Truthiness::Runtime,
            }
        }
        InferTy::Unknown
        | InferTy::TypeVar(..)
        | InferTy::AssociatedTypeProjection { .. }
        | InferTy::TypeAlias(..)
        | InferTy::GenericTypeAlias(..)
        | InferTy::Never
        | InferTy::Error
        | InferTy::InferVar { .. } => Truthiness::Runtime,
    }
}

fn literal_truthiness(lit: &Literal) -> Truthiness {
    let falsy = match lit {
        Literal::Bool(b) => !b,
        Literal::Int(v) => *v == 0,
        Literal::Bigint(v) => *v == num_bigint::BigInt::ZERO,
        Literal::Float(text) => text.parse::<f64>().is_ok_and(|v| v == 0.0),
        Literal::String(s) => s.is_empty(),
    };
    if falsy {
        Truthiness::AlwaysFalsy
    } else {
        Truthiness::AlwaysTruthy
    }
}

impl<'db> InferenceContext<'db> {
    pub(super) fn uncalled_function_diagnostic(
        body: &ExprBody,
        expr: ExprId,
        accepts_no_args: bool,
    ) -> crate::diagnostics::TirDiagnostic<'db> {
        use crate::diagnostics::{
            DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError,
        };

        let name = body.display_expr(expr);
        let suggestion = (accepts_no_args
            && matches!(
                body.exprs[expr],
                Expr::Path(_)
                    | Expr::MemberAccess { .. }
                    | Expr::GenericApply { .. }
                    | Expr::QualifiedPath { .. }
                    | Expr::Index { .. }
                    | Expr::Call { .. }
            ))
        .then(|| format!("{name}()"));
        TirDiagnostic {
            error: TirTypeError::UncalledFunctionInCondition { name, suggestion },
            severity: DiagnosticSeverity::Warning,
            primary: DiagnosticLocation::Expr(expr),
            related: Vec::new(),
        }
    }

    pub(super) fn check_condition(
        &mut self,
        body: &ExprBody,
        condition: ExprId,
    ) -> (Ty, CondFacts) {
        self.check_truthy_operand(body, condition, true, TestPosition::Condition)
    }

    pub(super) fn check_truthy_operand(
        &mut self,
        body: &ExprBody,
        operand: ExprId,
        coerce: bool,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let (ty, facts) = self.infer_test(body, operand, position);
        let resolved = self.table.resolve_completely(&ty);
        if resolved.has_error() {
            return (ty, facts);
        }
        let is_literal = matches!(body.exprs[operand], Expr::Literal(_) | Expr::Null);
        if resolved.has_infer() {
            self.pending_truthy_conditions.push(PendingCondition {
                expr: operand,
                is_literal,
                coerce,
            });
            return (ty, facts);
        }
        if Self::needs_truthy_coercion(&resolved) {
            if coerce {
                self.result.expr_adjustments.insert(
                    operand,
                    Box::new([Adjustment {
                        kind: Adjust::Truthy,
                        target: Ty::bool(),
                    }]),
                );
            }
            self.push_always_const_warning(operand, resolved, is_literal);
        }
        (ty, facts)
    }

    pub(super) fn decide_deferred_conditions(&mut self, result: &mut WorkingResult<'db>) {
        for pending in std::mem::take(&mut self.pending_truthy_conditions) {
            let PendingCondition {
                expr: condition,
                is_literal,
                coerce,
            } = pending;
            let Some(resolved) = result.type_of_expr.get(&condition).cloned() else {
                continue;
            };
            if resolved.has_error() || resolved.has_infer() {
                continue;
            }
            if Self::needs_truthy_coercion(&resolved) {
                if coerce {
                    result.expr_adjustments.insert(
                        condition,
                        Box::new([Adjustment {
                            kind: Adjust::Truthy,
                            target: Ty::bool(),
                        }]),
                    );
                }
                self.push_always_const_warning(condition, resolved, is_literal);
            }
        }
    }

    fn needs_truthy_coercion(resolved: &Ty) -> bool {
        !matches!(
            resolved.kind(),
            InferTy::Bool | InferTy::Literal(Literal::Bool(_), _) | InferTy::Never
        )
    }

    fn push_always_const_warning(&mut self, condition: ExprId, resolved: Ty, is_literal: bool) {
        if is_literal {
            return;
        }
        let always_true = match truthiness(&resolved) {
            Truthiness::AlwaysTruthy => true,
            Truthiness::AlwaysFalsy => false,
            Truthiness::Runtime => return,
        };
        self.report(super::PendingDiag::ConditionAlwaysConst {
            expr: condition,
            ty: resolved,
            always_true,
        });
    }
}

pub(crate) struct PendingCondition {
    pub(crate) expr: ExprId,
    pub(crate) is_literal: bool,
    pub(crate) coerce: bool,
}
