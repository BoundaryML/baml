//! Lambda typing.

use super::{
    Expectation, ExprBody, ExprId, FileScopeId, FrameKind, InferTy, InferenceContext, ReturnFrame,
    Returned, ScopedTypeEscapeKind, ThrowsChannel, ThrowsClause, ThrowsContract, TirTypeError, Ty,
};

impl InferenceContext<'_> {
    /// Written signature slots win; unannotated slots fill from the expected
    /// function type flowing down, or become fresh inference variables that
    /// later uses can constrain. An omitted `throws` is inferred from the
    /// lambda's body.
    pub(super) fn infer_lambda(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        def: &baml_compiler2_ast::LambdaDef,
        expected: &Expectation,
    ) -> Ty {
        let signature = self.type_refs.lambda_signatures.get(&expr).cloned();
        // The expected function type, which a union's one callback arm gives
        // just as much as an immediate callback does.
        let expected_fn = self
            .expectation_shape(expected)
            .and_then(|ty| self.callback_root_fn(&ty))
            .and_then(|ty| match ty.kind() {
                InferTy::Function {
                    params,
                    ret,
                    throws,
                    ..
                } => Some((params.clone(), ret.clone(), throws.clone())),
                _ => None,
            });

        let expected_arity = expected_fn.as_ref().and_then(|(expected_params, _, _)| {
            (expected_params.len() != def.params.len()).then_some(expected_params.len())
        });
        if let Some(expected) = expected_arity {
            self.report_error(
                expr,
                TirTypeError::ArgumentCountMismatch {
                    expected,
                    got: def.params.len(),
                },
            );
        }

        // Each written annotation with the expected slot it fills.
        let mut written: Vec<(Ty, Ty)> = Vec::new();
        let param_tys: Vec<Ty> = def
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let annotated = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten());
                let slot = expected_fn
                    .as_ref()
                    .and_then(|(params, _, _)| params.get(index))
                    .map(|param| param.ty.clone());
                match (annotated, slot) {
                    (Some(type_ref), slot) => {
                        let ty = self.lower_body_annotation(type_ref);
                        written.extend(slot.map(|slot| (ty.clone(), slot)));
                        ty
                    }
                    (None, Some(slot)) => slot,
                    (None, None) if expected_fn.is_some() => Ty::error(),
                    (None, None) => {
                        self.untyped_lambda_parameter_ty(expr, index, param.name.clone())
                    }
                }
            })
            .collect();
        let expected_ret = expected_fn.as_ref().map(|(_, ret, _)| ret.clone());
        let ret_expectation = match signature.as_ref().and_then(|sig| sig.return_type) {
            Some(type_ref) => {
                let ty = self.lower_body_annotation(type_ref);
                written.extend(expected_ret.map(|slot| (ty.clone(), slot)));
                Some(ty)
            }
            None => expected_ret,
        };
        // A WRITTEN annotation commits into its expected slot while that slot
        // is still an unsolved inference variable. This is what keeps a
        // generic call's type argument "known unambiguously at the call site"
        // (TYPE_SYSTEM.md) when the lambda spells it out: otherwise the
        // callee's own param (`Array.map`'s `U`) would stay open while the
        // walk goes on, and a member access on a receiver derived from it
        // would find no structure. A mismatch is ignored here: the ordinary
        // argument check judges and reports it. `throws` is excluded: the
        // effect channel owns it.
        for (ty, slot) in &written {
            if ty.has_error() {
                continue;
            }
            let slot = self.structurally_resolve(slot);
            if slot.has_infer() {
                let _ = self.table.unify(ty, &slot);
            }
        }

        let written_throws = signature
            .as_ref()
            .and_then(|sig| sig.throws)
            .map(|type_ref| self.lower_body_annotation(type_ref));

        // The scope the lambda opened, via the semantic index's SPAN-FREE
        // lambda join (keyed by the lambda expression itself). Registering
        // the deduced params there is what makes the body's parameter
        // references resolve.
        let lambda_scope = self
            .metadata_key(expr)
            .and_then(|key| self.index.lambda_scope(key));
        if let Some(scope) = lambda_scope {
            self.lambda_params.insert(scope, param_tys.clone());
        }

        // Only a closed contextual effect supplies value context. An open
        // effect is inferred from the body, not imposed on it.
        let throws_is_written = written_throws.is_some();
        let declared_throws = written_throws.or_else(|| {
            let (_, _, throws) = expected_fn.as_ref()?;
            let throws = self.structurally_resolve(throws);
            (!throws.has_infer()
                && !throws.has_error()
                && !throws.has_typevar()
                && !matches!(throws.kind(), InferTy::Unknown))
            .then_some(throws)
        });
        // The lambda's OWN effect channel: contributions inside the body
        // belong to the lambda, not the enclosing function - defining a
        // throwing lambda throws nothing; calling it does.
        self.throws_channels.push(ThrowsChannel {
            clause: match &declared_throws {
                Some(declared) if !declared.has_infer() => ThrowsClause::Closed(declared.clone()),
                _ => ThrowsClause::Inferred,
            },
            contributions: Vec::new(),
        });
        let ret_ty = match def.body {
            Some(lambda_body) => {
                self.infer_lambda_body(body, lambda_body, lambda_scope, ret_expectation)
            }
            None => ret_expectation.unwrap_or_else(Ty::error),
        };
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        let throws_ty = match declared_throws {
            Some(declared) => {
                for (at, contribution) in &channel {
                    self.check_throws_contribution(*at, contribution, &declared);
                }
                if throws_is_written && !declared.has_infer() {
                    let aliases = signature.as_ref().and_then(|sig| sig.throws).map_or_else(
                        Default::default,
                        |type_ref| {
                            self.lower.throws_aliases(
                                &self.type_refs.store,
                                self.type_refs.raw_id(type_ref),
                                &self.scoped_type_params(),
                            )
                        },
                    );
                    self.throws_contracts.push(ThrowsContract {
                        declared: declared.clone(),
                        aliases,
                        contributions: channel,
                        at: def.body.unwrap_or(expr),
                    });
                }
                declared
            }
            None => {
                // An INFERRED clause publishes every contribution as part
                // of the lambda's type, so one typed by a binding the
                // body's own blocks closed cannot stay. It keeps literal
                // grain: `throw "neg"` surfaces as `throws "neg"`.
                let tys: Vec<Ty> = self
                    .drop_escaping_effects(channel, None)
                    .iter()
                    .map(|(_, ty)| self.table.resolve_completely(ty))
                    .collect();
                self.union_of(&tys)
            }
        };
        if expected_arity.is_some() {
            return Ty::error();
        }

        let params: Box<[baml_type::interned::InferFunctionParamTy]> = def
            .params
            .iter()
            .enumerate()
            .zip(&param_tys)
            .map(|((index, param), ty)| {
                let annotated = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten());
                let mut ownership = crate::lower::lower_param_ownership(param.ownership);
                if ownership == baml_type::ParamOwnership::Last {
                    self.report_error(
                        crate::diagnostics::DiagnosticLocation::LambdaParameter(expr, index),
                        TirTypeError::InvalidLastModifier,
                    );
                } else if ownership == baml_type::ParamOwnership::Look
                    && annotated.is_none()
                    && let Some(expected_param) = expected_fn
                        .as_ref()
                        .and_then(|(params, _, _)| params.get(index))
                    && expected_param.ownership != baml_type::ParamOwnership::Last
                {
                    ownership = expected_param.ownership;
                }
                baml_type::interned::InferFunctionParamTy {
                    // A label in quoted code has no mark.
                    name: Some(baml_base::without_variable_marks(param.name.as_str()).into()),
                    ty: ty.clone(),
                    mode: if param.default.is_some() {
                        baml_type::FunctionParamMode::Optional
                    } else {
                        baml_type::FunctionParamMode::Required
                    },
                    ownership,
                }
            })
            .collect();
        let kind = self.infer_closure_kind(body, def, lambda_scope);
        Ty::intern(InferTy::Function {
            kind,
            params,
            ret: ret_ty,
            lends: None,
            throws: throws_ty,
        })
    }

    /// Computes a lambda's natural [`baml_type::ClosureKind`] per §6.1:
    /// - `Once` if an `own` capture is moved/dropped or a captured `once` callable is called;
    /// - else `Mut` if any capture is `mut`;
    /// - else `Shared` (including `own` captures that are only read).
    fn infer_closure_kind(
        &mut self,
        body: &ExprBody,
        def: &baml_compiler2_ast::LambdaDef,
        lambda_scope: Option<FileScopeId>,
    ) -> baml_type::ClosureKind {
        use baml_compiler2_ast::CaptureMode;
        use rustc_hash::FxHashSet;

        let mut own_roots: FxHashSet<baml_type::Name> = FxHashSet::default();
        let mut has_mut_capture = false;
        for cap in &def.captures {
            match cap.mode {
                CaptureMode::Own => {
                    if let Some(root) = cap.path.first() {
                        own_roots.insert(root.clone());
                    }
                }
                CaptureMode::Mut => has_mut_capture = true,
                CaptureMode::Look => {}
            }
        }
        let captured_roots: FxHashSet<baml_type::Name> = lambda_scope
            .map(|scope| {
                self.index.scope_bindings[scope.index() as usize]
                    .captures
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect()
            })
            .unwrap_or_default();

        if (!own_roots.is_empty() || !captured_roots.is_empty())
            && let Some(lambda_body) = def.body
        {
            let shadowed = def
                .params
                .iter()
                .map(|p| baml_type::Name::new(baml_base::without_variable_marks(p.name.as_str())))
                .collect();
            let mut scanner = ClosureKindScanner {
                ctx: self,
                body,
                own_roots,
                captured_roots,
                shadowed,
            };
            if scanner.expr(lambda_body, true) {
                return baml_type::ClosureKind::Once;
            }
        }
        if has_mut_capture {
            baml_type::ClosureKind::Mut
        } else {
            baml_type::ClosureKind::Shared
        }
    }

    /// Types a lambda's body and answers the lambda's return type. The body
    /// types in the owner's run and table, but under the lambda's metadata
    /// scope (the semantic index keys its expressions there), and its
    /// divergence is the lambda's, not the owner's.
    fn infer_lambda_body(
        &mut self,
        body: &ExprBody,
        lambda_body: ExprId,
        scope: Option<FileScopeId>,
        expected: Option<Ty>,
    ) -> Ty {
        self.enter_frame(FrameKind::Callable {
            returns: ReturnFrame {
                expected: expected.clone(),
                lends: None,
                candidates: Vec::new(),
                scoped_bindings_floor: self.scoped_type_bindings.len(),
            },
            scope,
        });
        let ty = self.check_against(body, lambda_body, expected.as_ref());
        let units = self.take_units(lambda_body);
        let mut candidates = std::mem::take(&mut self.return_frame_mut().candidates);
        candidates.push(Returned {
            value: Some(lambda_body),
            ty,
            units,
        });
        // An inferred return type publishes every value. One that was still
        // open at its `return` may have solved since to a type its block
        // closed.
        if expected.is_none() {
            for returned in &mut candidates {
                if let Some(value) = returned.value
                    && let Some(escaped) = self.escaping_scoped_param(&returned.ty)
                {
                    returned.ty = self.report_scoped_type_escape(
                        value,
                        &escaped,
                        &returned.ty,
                        ScopedTypeEscapeKind::Value,
                    );
                }
            }
        }
        let (tys, parts): (Vec<Ty>, Vec<_>) = candidates
            .into_iter()
            .map(|Returned { ty, units, .. }| (ty.clone(), (ty, units)))
            .unzip();
        // With no expected return type, every value the lambda returns joins
        // the others.
        if expected.is_none() {
            self.join_units(parts, &Expectation::None);
        }
        let joined = self.join_return_candidates(&tys);
        let inferred = self.widen_fresh(&joined);
        let ret_ty = match expected {
            Some(expected) if !expected.has_error() => {
                if expected.has_infer() {
                    self.sub(&inferred, &expected);
                }
                expected
            }
            _ => inferred,
        };
        self.leave_frame();
        ret_ty
    }
}

struct ClosureKindScanner<'a, 'b, 'db> {
    ctx: &'a mut InferenceContext<'db>,
    body: &'b ExprBody,
    own_roots: rustc_hash::FxHashSet<baml_type::Name>,
    captured_roots: rustc_hash::FxHashSet<baml_type::Name>,
    shadowed: Vec<baml_type::Name>,
}

impl<'b> ClosureKindScanner<'_, 'b, '_> {
    fn is_unshadowed(&self, expr: ExprId, roots: &rustc_hash::FxHashSet<baml_type::Name>) -> bool {
        place_root_name(self.body, expr)
            .is_some_and(|r| roots.contains(r) && !self.shadowed.iter().any(|s| s == r))
    }

    fn is_own(&self, expr: ExprId) -> bool {
        self.is_unshadowed(expr, &self.own_roots)
    }

    fn moves_own(&mut self, expr: ExprId) -> bool {
        self.is_own(expr) && self.is_non_copy(expr)
    }

    fn is_non_copy(&mut self, expr: ExprId) -> bool {
        let Some(ty) = self.ctx.result.type_of_expr.get(&expr).cloned() else {
            return true;
        };
        !self.is_copy_ty(&ty, &mut rustc_hash::FxHashSet::default())
    }

    fn is_copy_ty(
        &mut self,
        ty: &Ty,
        visited: &mut rustc_hash::FxHashSet<baml_type::DeclName>,
    ) -> bool {
        use baml_type::normalize::{WellKnownHead, well_known_decl};
        let resolved = self.ctx.table.shallow_resolve(ty);
        match resolved.kind() {
            InferTy::Int
            | InferTy::Bigint
            | InferTy::Float
            | InferTy::String
            | InferTy::Bool
            | InferTy::Null
            | InferTy::Literal(..)
            | InferTy::Enum(..)
            | InferTy::EnumVariant(..)
            | InferTy::FreshEnumVariant(..)
            | InferTy::Never
            | InferTy::Error => true,
            InferTy::Class(decl, _) => {
                well_known_decl(self.ctx.lang(), WellKnownHead::BindingLifetime).as_ref()
                    == Some(decl)
            }
            InferTy::Tuple(elems) => elems.iter().all(|e| self.is_copy_ty(e, visited)),
            InferTy::Union(members) => members.iter().all(|m| self.is_copy_ty(m, visited)),
            InferTy::TypeAlias(decl) => {
                if !visited.insert(decl.clone()) {
                    return false;
                }
                let expanded = self.ctx.expand_alias_ty(&resolved);
                expanded != resolved && self.is_copy_ty(&expanded, visited)
            }
            _ => false,
        }
    }

    fn resolved_expr_ty(&mut self, expr: ExprId) -> Option<Ty> {
        let ty = self.ctx.result.type_of_expr.get(&expr).cloned()?;
        let shallow = self.ctx.table.shallow_resolve(&ty);
        Some(self.ctx.expand_alias_ty(&shallow))
    }

    fn is_once_callee(&mut self, callee: ExprId) -> bool {
        let Some(resolved) = self.resolved_expr_ty(callee) else {
            return false;
        };
        match resolved.kind() {
            InferTy::Function { kind, .. } => *kind == baml_type::ClosureKind::Once,
            InferTy::Interface(head, ..) => {
                baml_type::normalize::function_interface_kind_decl(self.ctx.lang(), head)
                    == Some(baml_type::normalize::FunctionInterfaceKind::Exact(
                        baml_type::ClosureKind::Once,
                    ))
            }
            _ => false,
        }
    }

    /// Returns `(is_bound, receiver_place_root)` when `callee` is a
    /// `Receiver::Bound` method call.
    fn bound_method_receiver_root(&self, callee: ExprId) -> (bool, Option<&'b baml_type::Name>) {
        use baml_compiler2_ast::Expr;

        use super::{MemberResolution, Receiver};

        let mut inner = callee;
        while let Expr::GenericApply { base, .. } = &self.body.exprs[inner] {
            inner = *base;
        }
        let is_bound = matches!(
            self.ctx.result.member_resolutions.get(&inner),
            Some(MemberResolution::Method {
                receiver: Receiver::Bound,
                ..
            })
        ) || (matches!(self.body.exprs[inner], Expr::Path(_))
            && self
                .ctx
                .result
                .path_resolutions
                .get(&inner)
                .and_then(|rp| rp.members.last())
                .is_some_and(|seg| {
                    matches!(
                        seg.resolution,
                        Some(MemberResolution::Method {
                            receiver: Receiver::Bound,
                            ..
                        })
                    )
                }));
        if !is_bound {
            return (false, None);
        }
        let root = match &self.body.exprs[inner] {
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                place_root_name(self.body, *base)
            }
            Expr::Path(path) => path.segments().first(),
            _ => None,
        };
        (true, root)
    }

    fn push_pat(&mut self, pat: baml_compiler2_ast::PatId) {
        self.shadowed.extend(
            self.body.patterns[pat]
                .bound_names(&self.body.patterns)
                .into_iter()
                .cloned(),
        );
    }

    fn with_pat(
        &mut self,
        pat: baml_compiler2_ast::PatId,
        f: impl FnOnce(&mut Self) -> bool,
    ) -> bool {
        let floor = self.shadowed.len();
        self.push_pat(pat);
        let hit = f(self);
        self.shadowed.truncate(floor);
        hit
    }

    fn walk_nodes(&mut self, nodes: &[baml_compiler2_ast::traverse::BodyNode]) -> bool {
        use baml_compiler2_ast::traverse::BodyNode;
        nodes.iter().any(|&node| match node {
            BodyNode::Expr(e) => self.expr(e, false),
            BodyNode::Stmt(s) => self.stmt(s),
        })
    }

    fn expr(&mut self, expr: ExprId, ret: bool) -> bool {
        use baml_compiler2_ast::{
            ArrayExprElement, BindingOwnership, CaptureMode, Expr, MapExprMember, ObjectExprMember,
            PassMode,
        };
        use baml_type::ParamOwnership;

        if ret && self.moves_own(expr) {
            return true;
        }
        match &self.body.exprs[expr] {
            Expr::Block { stmts, tail_expr } => {
                let floor = self.shadowed.len();
                let hit = stmts.iter().any(|&s| self.stmt(s))
                    || tail_expr.is_some_and(|t| self.expr(t, ret));
                self.shadowed.truncate(floor);
                hit
            }
            Expr::Scope { body: inner, .. } => self.expr(*inner, ret),
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                self.expr(*condition, false)
                    || self.expr(*then_branch, ret)
                    || else_branch.is_some_and(|e| self.expr(e, ret))
            }
            Expr::IfLet {
                ownership,
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                ((*ownership == BindingOwnership::Own
                    || pattern_has_own_binding(self.body, *pattern))
                    && self.moves_own(*scrutinee))
                    || self.expr(*scrutinee, false)
                    || self.with_pat(*pattern, |s| s.expr(*then_branch, ret))
                    || else_branch.is_some_and(|e| self.expr(e, ret))
            }
            Expr::Match {
                scrutinee,
                scrutinee_ownership,
                arms,
                ..
            } => {
                if (*scrutinee_ownership == BindingOwnership::Own && self.moves_own(*scrutinee))
                    || self.expr(*scrutinee, false)
                {
                    return true;
                }
                let scrut_own = self.moves_own(*scrutinee);
                arms.iter().any(|&arm_id| {
                    let arm = &self.body.match_arms[arm_id];
                    (scrut_own && pattern_has_own_binding(self.body, arm.pattern))
                        || self.with_pat(arm.pattern, |s| {
                            arm.guard.is_some_and(|g| s.expr(g, false)) || s.expr(arm.body, ret)
                        })
                })
            }
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                if (self.is_own(*callee) || self.is_unshadowed(*callee, &self.captured_roots))
                    && self.is_once_callee(*callee)
                {
                    return true;
                }
                let callee_params = self
                    .resolved_expr_ty(*callee)
                    .and_then(|ty| match ty.kind() {
                        InferTy::Function { params, .. } => Some(params.clone()),
                        _ => None,
                    });
                let is_consuming = |p: &baml_type::interned::InferFunctionParamTy| {
                    matches!(p.ownership, ParamOwnership::Own | ParamOwnership::Last)
                };
                let (has_bound_recv, recv_root) = self.bound_method_receiver_root(*callee);
                let param_offset = usize::from(has_bound_recv);
                if let Some(recv) = recv_root
                    && self.own_roots.contains(recv)
                    && !self.shadowed.iter().any(|s| s == recv)
                    && callee_params
                        .as_ref()
                        .and_then(|ps| ps.first())
                        .is_some_and(is_consuming)
                {
                    return true;
                }
                if let (Some(plan), Some(ps)) = (
                    self.ctx.result.call_plans.get(&expr).cloned(),
                    &callee_params,
                ) && plan.bindings.iter().any(|b| {
                    matches!(
                        b,
                        super::ParamBinding::Provided { param_index, arg }
                            if ps.get(param_offset + *param_index).is_some_and(is_consuming)
                                && self.moves_own(*arg)
                    )
                }) {
                    return true;
                }
                args.iter()
                    .any(|a| a.mode == PassMode::Own && self.moves_own(a.expr))
                    || self.expr(*callee, false)
                    || args.iter().any(|a| self.expr(a.expr, false))
            }
            Expr::Await { future } => self.is_own(*future) || self.expr(*future, false),
            Expr::Return { value } => value.is_some_and(|v| self.expr(v, true)),
            Expr::Throw { value } => self.expr(*value, true),
            Expr::Object { members, .. } => members.iter().any(|m| match m {
                ObjectExprMember::Field(f) => {
                    (f.mode == PassMode::Own && self.moves_own(f.value))
                        || self.expr(f.value, false)
                }
                ObjectExprMember::Spread(e) => self.expr(*e, false),
            }),
            Expr::Array { elements } => elements.iter().any(|el| match el {
                ArrayExprElement::Item { expr: e, mode } => {
                    (*mode == PassMode::Own && self.moves_own(*e)) || self.expr(*e, false)
                }
                ArrayExprElement::Spread(e) => self.expr(*e, false),
            }),
            Expr::Map { members } => members.iter().any(|m| match m {
                MapExprMember::Entry(entry) => {
                    (entry.mode == PassMode::Own && self.moves_own(entry.value))
                        || self.expr(entry.key, false)
                        || self.expr(entry.value, false)
                }
                MapExprMember::Spread(e) => self.expr(*e, false),
            }),
            Expr::Lambda(inner) => inner.captures.iter().any(|c| {
                c.mode == CaptureMode::Own
                    && c.path.first().is_some_and(|r| {
                        self.own_roots.contains(r) && !self.shadowed.iter().any(|s| s == r)
                    })
            }),
            Expr::Catch { base, clause } => {
                if self.expr(*base, ret) {
                    return true;
                }
                let floor = self.shadowed.len();
                self.push_pat(clause.binding);
                if let Some(trace) = clause.stack_trace_binding {
                    self.push_pat(trace);
                }
                let hit = clause.arms.iter().any(|&arm_id| {
                    let arm = &self.body.catch_arms[arm_id];
                    self.with_pat(arm.pattern, |s| s.expr(arm.body, ret))
                });
                self.shadowed.truncate(floor);
                hit
            }
            Expr::BindingLifetime { .. } => false,
            _ => {
                let mut children = Vec::new();
                self.body.expr_children(expr, &mut children);
                self.walk_nodes(&children)
            }
        }
    }

    fn stmt(&mut self, stmt: baml_compiler2_ast::StmtId) -> bool {
        use baml_compiler2_ast::{BindingOwnership, Stmt};
        match &self.body.stmts[stmt] {
            Stmt::Drop { target } => self.is_own(*target) || self.expr(*target, false),
            Stmt::Return(v) => v.is_some_and(|e| self.expr(e, true)),
            Stmt::Throw { value } => self.expr(*value, true),
            Stmt::Let {
                ownership,
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                let own_pat = *ownership == BindingOwnership::Own
                    || pattern_has_own_binding(self.body, *pattern);
                let hit = initializer
                    .is_some_and(|i| (own_pat && self.moves_own(i)) || self.expr(i, false))
                    || else_branch.is_some_and(|e| self.expr(e, false));
                self.push_pat(*pattern);
                hit
            }
            Stmt::Assign { target, value } => {
                self.moves_own(*value) || self.expr(*target, false) || self.expr(*value, false)
            }
            Stmt::For {
                ownership,
                binding,
                collection,
                body: loop_body,
            } => {
                ((*ownership == BindingOwnership::Own
                    || pattern_has_own_binding(self.body, *binding))
                    && self.is_own(*collection))
                    || self.expr(*collection, false)
                    || self.with_pat(*binding, |s| s.expr(*loop_body, false))
            }
            Stmt::WhileLet {
                ownership,
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                ((*ownership == BindingOwnership::Own
                    || pattern_has_own_binding(self.body, *pattern))
                    && self.moves_own(*scrutinee))
                    || self.expr(*scrutinee, false)
                    || self.with_pat(*pattern, |s| s.expr(*loop_body, false))
            }
            _ => {
                let mut children = Vec::new();
                self.body.stmt_children(stmt, &mut children);
                self.walk_nodes(&children)
            }
        }
    }
}

fn place_root_name(body: &ExprBody, expr: ExprId) -> Option<&baml_type::Name> {
    use baml_compiler2_ast::Expr;
    match &body.exprs[expr] {
        Expr::Path(path) => path.segments().first(),
        Expr::MemberAccess { base, .. }
        | Expr::OptionalMemberAccess { base, .. }
        | Expr::Index { base, .. }
        | Expr::OptionalIndex { base, .. } => place_root_name(body, *base),
        _ => None,
    }
}

fn pattern_has_own_binding(body: &ExprBody, pat: baml_compiler2_ast::PatId) -> bool {
    use baml_compiler2_ast::{BindingOwnership, Pattern};
    match &body.patterns[pat] {
        Pattern::Wildcard {
            ownership, subpat, ..
        }
        | Pattern::Bind {
            ownership, subpat, ..
        } => {
            *ownership == Some(BindingOwnership::Own)
                || subpat.is_some_and(|s| pattern_has_own_binding(body, s))
        }
        Pattern::Class {
            ownership, fields, ..
        } => {
            *ownership == Some(BindingOwnership::Own)
                || fields.iter().any(|f| pattern_has_own_binding(body, f.pat))
        }
        Pattern::Array {
            ownership,
            prefix,
            rest,
            suffix,
            ..
        } => {
            *ownership == Some(BindingOwnership::Own)
                || prefix.iter().any(|p| pattern_has_own_binding(body, *p))
                || rest
                    .as_ref()
                    .and_then(|r| r.pat)
                    .is_some_and(|p| pattern_has_own_binding(body, p))
                || suffix.iter().any(|p| pattern_has_own_binding(body, *p))
        }
        Pattern::Tuple {
            ownership,
            elements,
        } => {
            *ownership == Some(BindingOwnership::Own)
                || elements.iter().any(|p| pattern_has_own_binding(body, *p))
        }
        Pattern::Or(alts) => alts.iter().any(|p| pattern_has_own_binding(body, *p)),
        Pattern::Type(_) => false,
    }
}
