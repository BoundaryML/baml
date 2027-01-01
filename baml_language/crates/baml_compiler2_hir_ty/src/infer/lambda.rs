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
                let lends_mut = def.lends.as_ref().is_some_and(|lends| lends.mutable);
                self.infer_lambda_body(body, lambda_body, lambda_scope, ret_expectation, lends_mut)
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
            .zip(&param_tys)
            .map(|(param, ty)| baml_type::interned::InferFunctionParamTy {
                // A label in quoted code has no mark.
                name: Some(baml_base::without_variable_marks(param.name.as_str()).into()),
                ty: ty.clone(),
                mode: if param.default.is_some() {
                    baml_type::FunctionParamMode::Optional
                } else {
                    baml_type::FunctionParamMode::Required
                },
                hold: param.hold,
            })
            .collect();
        Ty::intern(InferTy::Function {
            call: self.closure_kind(body, expr, def, &ret_ty),
            params,
            ret: ret_ty,
            lends: crate::lower::lower_lends(def.lends.as_ref(), |root| {
                def.params.iter().position(|param| param.name == *root)
            }),
            throws: throws_ty,
        })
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
        lends_mut: bool,
    ) -> Ty {
        self.enter_frame(FrameKind::Callable {
            returns: ReturnFrame {
                expected: expected.clone(),
                lends_mut,
                candidates: Vec::new(),
                scoped_bindings_floor: self.scoped_type_bindings.len(),
            },
            scope,
        });
        let loans = self.loans.len();
        let ty = self.check_against(body, lambda_body, expected.as_ref());
        self.leave_loans(body, None, loans);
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
