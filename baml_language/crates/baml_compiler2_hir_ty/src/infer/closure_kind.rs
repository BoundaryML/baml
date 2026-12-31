//! How a closure may be called, which its capture list and body decide.

use baml_base::{CallKind, Hold};
use baml_compiler2_ast::{
    ArrayExprElement, BinaryOp, BodyNode, Expr, ExprBody, ExprId, LambdaDef, LambdaKind,
    MapExprMember, ObjectExprMember, PatId, Pattern, Stmt, StmtId,
};
use baml_compiler2_hir::{
    scope::FileScopeId,
    semantic_index::{BindingId, ExprMetadataKey, ExprMetadataScope, PathResolution},
};
use rustc_hash::FxHashSet;

use super::{InferTy, InferenceContext, MemberResolution, ParamBinding, Receiver, Ty};

impl InferenceContext<'_> {
    /// The kind of the closure at `expr`, whose body is typed already: one
    /// that lists a `mut` changes something, and one that gives away what it
    /// owns can do so one time.
    pub(super) fn closure_kind(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        lambda: &LambdaDef,
        ret: &Ty,
    ) -> CallKind {
        // A task runs once whatever it does, and nobody calls it.
        if lambda.kind == LambdaKind::Spawn {
            return CallKind::Shared;
        }
        let mut owned: FxHashSet<BindingId> = lambda
            .captures
            .iter()
            .filter(|capture| capture.hold == Hold::Own)
            .filter_map(|capture| {
                let scope = self.index.expression_scope(self.metadata_key(expr)?)?;
                self.index
                    .visible_binding_at(scope, capture.span.start(), &capture.name)
            })
            .collect();
        // What is copied is never given away.
        owned.retain(|&binding| {
            let ty = self.binding_flow_ty(binding);
            !crate::layout::is_copied(self.db, &self.plain_finalized(&ty))
        });
        let scope = self
            .metadata_key(expr)
            .and_then(|key| self.index.lambda_scope(key));
        if let (Some(scope), Some(inside)) = (scope, lambda.body)
            && !owned.is_empty()
        {
            let search = Search {
                infer: self,
                body,
                owned,
                scope,
                returns: lambda.lends.is_none()
                    && !matches!(ret.kind(), InferTy::Null | InferTy::Never),
            };
            if search.expr(inside, search.returns) {
                return CallKind::Once;
            }
        }
        if lambda
            .captures
            .iter()
            .any(|capture| capture.hold == Hold::Mut)
        {
            CallKind::Mut
        } else {
            CallKind::Shared
        }
    }
}

/// Looks for a line of a closure that gives away a name the closure owns.
struct Search<'a, 'db> {
    infer: &'a InferenceContext<'db>,
    body: &'a ExprBody,
    owned: FxHashSet<BindingId>,
    scope: FileScopeId,
    /// Whether its caller gets to own a result.
    returns: bool,
}

impl Search<'_, '_> {
    /// Whether running `expr` gives a name away. `kept`: someone owns its
    /// value from here on.
    fn expr(&self, expr: ExprId, kept: bool) -> bool {
        let looks = |part: ExprId| self.expr(part, false);
        let keeps = |part: ExprId| self.expr(part, kept);
        match &self.body.exprs[expr] {
            Expr::Path(segments) => {
                let gives = match segments.len() {
                    1 => kept || self.body.marks.get(&expr) == Some(&Hold::Own),
                    // `x.finish` as a value.
                    2 => self.uses_up_receiver(expr),
                    _ => false,
                };
                gives && self.is_owned(expr)
            }
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                self.expr(*base, self.uses_up_receiver(expr))
            }
            Expr::GenericApply { base, .. }
            | Expr::Upcast { base, .. }
            | Expr::OptionalChain { expr: base } => keeps(*base),
            Expr::Binary {
                op: BinaryOp::NullCoalesce,
                lhs,
                rhs,
            } => keeps(*lhs) || keeps(*rhs),
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => looks(*condition) || keeps(*then_branch) || else_branch.is_some_and(keeps),
            Expr::IfBinding {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                self.expr(*scrutinee, self.pattern_owns(*pattern))
                    || keeps(*then_branch)
                    || else_branch.is_some_and(keeps)
            }
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let arms = || arms.iter().map(|&arm| &self.body.match_arms[arm]);
                self.expr(*scrutinee, arms().any(|arm| self.pattern_owns(arm.pattern)))
                    || arms().any(|arm| arm.guard.is_some_and(looks) || keeps(arm.body))
            }
            Expr::Catch { base, clause } => {
                keeps(*base)
                    || clause
                        .arms
                        .iter()
                        .any(|&arm| keeps(self.body.catch_arms[arm].body))
            }
            Expr::Block { stmts, tail_expr } => {
                stmts.iter().any(|&stmt| self.stmt(stmt)) || tail_expr.is_some_and(keeps)
            }
            Expr::Scope { body, .. } => keeps(*body),
            Expr::Throw { value } | Expr::Await { future: value } => self.expr(*value, true),
            Expr::Return { value } => value.is_some_and(|value| self.expr(value, self.returns)),
            Expr::Object { members, .. } => members.iter().any(|member| match member {
                ObjectExprMember::Field(field) => keeps(field.value),
                ObjectExprMember::Spread(from) => keeps(*from),
            }),
            Expr::Array { elements } => elements.iter().any(|element| match *element {
                ArrayExprElement::Item(part) | ArrayExprElement::Spread(part) => keeps(part),
            }),
            Expr::Tuple { elements } => elements.iter().copied().any(keeps),
            Expr::Map { members } => members.iter().any(|member| match member {
                MapExprMember::Entry(entry) => keeps(entry.key) || keeps(entry.value),
                MapExprMember::Spread(from) => keeps(*from),
            }),
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                self.callee(*callee)
                    || args
                        .iter()
                        .any(|arg| self.expr(arg.expr, self.takes(expr, *callee, arg.expr)))
            }
            Expr::Lambda(inner) => self.closure(expr, inner),
            _ => {
                let mut parts = Vec::new();
                self.body.expr_children(expr, &mut parts);
                self.any(parts)
            }
        }
    }

    fn stmt(&self, stmt: StmtId) -> bool {
        let looks = |part: ExprId| self.expr(part, false);
        match &self.body.stmts[stmt] {
            Stmt::Binding {
                pattern,
                initializer,
                else_branch,
            } => {
                initializer.is_some_and(|value| self.expr(value, self.pattern_owns(*pattern)))
                    || else_branch.is_some_and(looks)
            }
            Stmt::WhileBinding {
                pattern: names,
                scrutinee: value,
                body,
            }
            | Stmt::For {
                binding: names,
                collection: value,
                body,
            } => self.expr(*value, self.pattern_owns(*names)) || looks(*body),
            Stmt::Return(value) => value.is_some_and(|value| self.expr(value, self.returns)),
            Stmt::Drop(value) | Stmt::Throw { value } => self.expr(*value, true),
            Stmt::Assign { target, value } => looks(*target) || self.expr(*value, true),
            _ => {
                let mut parts = Vec::new();
                self.body.stmt_children(stmt, &mut parts);
                self.any(parts)
            }
        }
    }

    fn any(&self, parts: Vec<BodyNode>) -> bool {
        parts.into_iter().any(|part| match part {
            BodyNode::Expr(expr) => self.expr(expr, false),
            BodyNode::Stmt(stmt) => self.stmt(stmt),
        })
    }

    /// Whether `callee` gets to own its argument `arg` in the call `call`.
    fn takes(&self, call: ExprId, callee: ExprId, arg: ExprId) -> bool {
        let plan = self.infer.result.call_plans.get(&call);
        let bindings = plan.into_iter().flat_map(|plan| &plan.bindings);
        let mut given = bindings.filter_map(|binding| match binding {
            ParamBinding::Provided {
                param_index,
                arg: given,
            } if *given == arg => Some(*param_index),
            _ => None,
        });
        let ty = self.infer.result.type_of_expr.get(&callee);
        let Some(InferTy::Function { params, .. }) = ty.map(baml_type::interned::Ty::kind) else {
            return false;
        };
        let named = match self.body.exprs[callee] {
            Expr::GenericApply { base, .. } => base,
            _ => callee,
        };
        let bound = usize::from(self.is_method(named));
        given
            .next()
            .and_then(|index| params.get(index + bound))
            .is_some_and(|param| param.hold == Hold::Own)
    }

    /// Whether `expr` is a method of a value that takes `own self`.
    fn uses_up_receiver(&self, expr: ExprId) -> bool {
        let Some(MemberResolution::Method {
            callee,
            receiver: Receiver::Bound,
        }) = self.infer.result.member_resolutions.get(&expr)
        else {
            return false;
        };
        let db = self.infer.db;
        callee.callable(db).is_some_and(|method| {
            let signature = crate::callable::callable_signature(db, method);
            signature.params.first().map(|param| param.hold) == Some(Hold::Own)
        })
    }

    /// Calling something gives it away when it can be called one time, and
    /// calling a method when that takes `own self`.
    fn callee(&self, callee: ExprId) -> bool {
        let ty = self.infer.result.type_of_expr.get(&callee);
        let Some(InferTy::Function { call, params, .. }) = ty.map(baml_type::interned::Ty::kind)
        else {
            return self.expr(callee, false);
        };
        let takes_receiver = || params.first().is_some_and(|param| param.hold == Hold::Own);
        match &self.body.exprs[callee] {
            // `x.finish()`: the path is the name and the method.
            Expr::Path(segments) if segments.len() == 2 => {
                self.is_method(callee) && takes_receiver() && self.is_owned(callee)
            }
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. }
                if self.is_method(callee) =>
            {
                self.expr(*base, takes_receiver())
            }
            _ => self.expr(callee, *call == CallKind::Once),
        }
    }

    fn is_method(&self, callee: ExprId) -> bool {
        matches!(
            self.infer.result.member_resolutions.get(&callee),
            Some(MemberResolution::Method {
                receiver: Receiver::Bound,
                ..
            })
        )
    }

    /// A closure inside this one gives a name away by taking it.
    fn closure(&self, expr: ExprId, inner: &LambdaDef) -> bool {
        inner
            .captures
            .iter()
            .filter(|capture| capture.hold == Hold::Own)
            .filter_map(|capture| {
                let scope = self.infer.index.expression_scope(self.key(expr))?;
                self.infer
                    .index
                    .visible_binding_at(scope, capture.span.start(), &capture.name)
            })
            .any(|binding| self.owned.contains(&binding))
    }

    fn pattern_owns(&self, pattern: PatId) -> bool {
        self.body.pattern_holds.get(&pattern) == Some(&Hold::Own)
            || match &self.body.patterns[pattern] {
                Pattern::Wildcard | Pattern::Type(_) => false,
                Pattern::Bind { subpat, .. } => subpat.is_some_and(|part| self.pattern_owns(part)),
                Pattern::Class { fields, .. } => {
                    fields.iter().any(|field| self.pattern_owns(field.pat))
                }
                Pattern::Array { prefix, suffix, .. } => prefix
                    .iter()
                    .chain(suffix)
                    .any(|&part| self.pattern_owns(part)),
                Pattern::Tuple(parts) | Pattern::Or(parts) => {
                    parts.iter().any(|&part| self.pattern_owns(part))
                }
            }
    }

    fn key(&self, expr: ExprId) -> ExprMetadataKey {
        ExprMetadataKey::new(ExprMetadataScope::Body(self.scope), expr)
    }

    /// Whether `path` starts with a name the closure owns.
    fn is_owned(&self, path: ExprId) -> bool {
        matches!(
            self.infer.index.path_resolution(self.key(path)),
            Some(PathResolution::Local(binding)) if self.owned.contains(&binding)
        )
    }
}
