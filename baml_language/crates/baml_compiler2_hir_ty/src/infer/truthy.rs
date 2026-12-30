//! Truthiness: a condition accepts a value of any type and tests whether it
//! is truthy.
//!
//! The falsy values are `false`, `null`, `0`, `0n`, `0.0`/`-0.0`, `""`,
//! `[]`, `{}` and an empty byte array. Everything else is truthy, `NaN`
//! included.
//!
//! The checker records an [`Adjust::Truthy`] adjustment on a condition that
//! is not already a `bool`, and MIR lowers the coercion from it. A condition
//! whose static type decides the branch is a warning, unless it is a written
//! literal; the code that such a condition leaves dead is reported by
//! [`super::reachability`].

use baml_compiler2_ast::{Expr, ExprBody, ExprId};
use baml_type::{
    Literal,
    interned::{InferTy, Ty},
};

use super::{
    Adjust, Adjustment, InferenceContext, PendingDiag, WorkingResult,
    flow::{CondFacts, TestPosition},
};
use crate::diagnostics::{DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError};

/// What a value's static type says about its runtime truthiness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Truthiness {
    /// Every value of the type is truthy.
    AlwaysTruthy,
    /// Every value of the type is falsy.
    AlwaysFalsy,
    /// Decided per value at runtime.
    Runtime,
}

impl Truthiness {
    /// The truthiness that every value of the type has, if there is one.
    pub(super) fn decided(self) -> Option<bool> {
        match self {
            Truthiness::AlwaysTruthy => Some(true),
            Truthiness::AlwaysFalsy => Some(false),
            Truthiness::Runtime => None,
        }
    }
}

/// Truthiness of a resolved type.
pub(crate) fn truthiness(ty: &Ty) -> Truthiness {
    match ty.kind() {
        InferTy::Null => Truthiness::AlwaysFalsy,
        InferTy::Literal(literal, _) if literal.is_truthy() => Truthiness::AlwaysTruthy,
        InferTy::Literal(..) => Truthiness::AlwaysFalsy,
        InferTy::Class(..)
        | InferTy::Enum(..)
        | InferTy::EnumVariant(..)
        | InferTy::FreshEnumVariant(..)
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst
        | InferTy::Tuple(..) => Truthiness::AlwaysTruthy,
        // What all members agree on.
        InferTy::Union(members) => {
            let mut verdicts = members.iter().map(truthiness);
            match verdicts.next() {
                Some(first) if verdicts.all(|verdict| verdict == first) => first,
                _ => Truthiness::Runtime,
            }
        }
        // Types with both truthy and falsy values. An interface is one: a
        // primitive can implement it.
        InferTy::Bool
        | InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Uint8Array
        | InferTy::List(..)
        | InferTy::Map { .. }
        | InferTy::Interface(..)
        // Types that say nothing about the value.
        | InferTy::Unknown
        | InferTy::TypeVar(..)
        | InferTy::AssociatedTypeProjection { .. }
        | InferTy::TypeAlias(..)
        | InferTy::GenericTypeAlias(..)
        | InferTy::Never
        | InferTy::Error
        | InferTy::InferVar { .. } => Truthiness::Runtime,
    }
}

impl<'db> InferenceContext<'db> {
    pub(super) fn uncalled_function_diagnostic(
        body: &ExprBody,
        expr: ExprId,
        accepts_no_args: bool,
    ) -> TirDiagnostic<'db> {
        let name = body.display_expr(expr);
        // Only propose an exact replacement for expressions we can render as
        // a callee, and functions that need no arguments.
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

    /// Types a branch condition (`if`, `while`, a match guard) and returns
    /// what each outcome proves.
    pub(super) fn check_condition(
        &mut self,
        body: &ExprBody,
        condition: ExprId,
    ) -> (Ty, CondFacts) {
        self.check_truthy_operand(body, condition, true, TestPosition::Condition)
    }

    /// Types an expression tested for truthiness: a branch condition, an
    /// operand of `&&`/`||`, or the operand of `!`. The first two `coerce`:
    /// they record [`Adjust::Truthy`]. `!` does not, since `OpCode::Not`
    /// takes a value of any type.
    ///
    /// It is inferred with no expectation: expecting `bool` would wrongly
    /// pin type variables that a condition may leave open.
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
        let condition = PendingCondition {
            expr: operand,
            coerce,
        };
        if resolved.has_infer() {
            self.pending_truthy_conditions.push(condition);
        } else {
            let is_literal = matches!(body.exprs[operand], Expr::Literal(_) | Expr::Null);
            let adjustment = self.decide_condition(&condition, resolved, is_literal);
            self.result.expr_adjustments.extend(adjustment);
        }
        (ty, facts)
    }

    /// Decides the conditions whose type was still open when they were
    /// checked, on their final types. `finish` has moved `self.result` into
    /// `result` by then.
    pub(super) fn decide_deferred_conditions(&mut self, result: &mut WorkingResult<'db>) {
        for condition in std::mem::take(&mut self.pending_truthy_conditions) {
            let Some(ty) = result.type_of_expr.get(&condition.expr).cloned() else {
                continue;
            };
            if !ty.has_error() {
                // The type of a literal is never open.
                let adjustment = self.decide_condition(&condition, ty, false);
                result.expr_adjustments.extend(adjustment);
            }
        }
    }

    /// Judges a condition of the closed type `ty`: warns if the type decides
    /// it, and returns the coercion to record for it. A `bool` needs none,
    /// and neither does `never`, which has no value to coerce. A written
    /// literal is a deliberate constant, so it is no warning.
    fn decide_condition(
        &mut self,
        condition: &PendingCondition,
        ty: Ty,
        is_literal: bool,
    ) -> Option<(ExprId, Box<[Adjustment<Ty>]>)> {
        if matches!(
            ty.kind(),
            InferTy::Bool | InferTy::Literal(Literal::Bool(_), _) | InferTy::Never
        ) {
            return None;
        }
        if !is_literal && let Some(always_true) = truthiness(&ty).decided() {
            self.report(PendingDiag::ConditionAlwaysConst {
                expr: condition.expr,
                ty,
                always_true,
            });
        }
        condition.coerce.then(|| {
            let truthy = Adjustment {
                kind: Adjust::Truthy,
                target: Ty::bool(),
            };
            (condition.expr, Box::from([truthy]))
        })
    }
}

/// An expression tested for truthiness whose type is still open.
pub(crate) struct PendingCondition {
    expr: ExprId,
    /// Whether to record [`Adjust::Truthy`]: see
    /// [`InferenceContext::check_truthy_operand`].
    coerce: bool,
}
