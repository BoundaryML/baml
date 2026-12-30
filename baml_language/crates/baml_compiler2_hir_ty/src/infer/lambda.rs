//! Lambda typing.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Lambda typing (rust-analyzer's `deduce_closure_signature` shape).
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
        let expected_fn = expected
            .only_has_type()
            .cloned()
            .map(|ty| self.structurally_resolve(&ty))
            .and_then(|ty| self.callback_root_fn(&ty))
            // A union with one concrete callback arm expects that function
            // here just as much as an immediate callback does: the other arms
            // provide no lambda signature. Without this the lambda's params
            // remain unconstrained and its throws cannot flow through the
            // callback slot's synthetic effect.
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

        let param_tys: Vec<Ty> = def
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let annotated = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten());
                match annotated {
                    Some(type_ref) => self.lower_body_annotation(type_ref),
                    None => match expected_fn
                        .as_ref()
                        .and_then(|(params, _, _)| params.get(index))
                    {
                        Some(expected) => expected.ty.clone(),
                        None if expected_fn.is_some() => Ty::error(),
                        None => self.untyped_lambda_parameter_ty(expr, index, param.name.clone()),
                    },
                }
            })
            .collect();

        let annotated_ret = signature
            .as_ref()
            .and_then(|sig| sig.return_type)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        // Signature deduction from expectation (rustc's
        // `check_supplied_sig_against_expectation`, which eq-unifies the
        // supplied closure signature against the expected one and ignores
        // failures; rust-analyzer's closure-sig deduction is the same): a WRITTEN
        // annotation commits into the expected function type's corresponding
        // slot while that slot is still an unsolved inference variable. This
        // is what keeps a generic call's type argument "known unambiguously
        // at the call site" (TYPE_SYSTEM.md) when the lambda spells it out —
        // without the commit, the callee's own param (e.g. `Array.map`'s `U`)
        // waits for the finish fixpoint while the walk continues, and a later
        // member access on a receiver derived from it inspects a still
        // unsolved var and silently finalizes `Error`, miscompiling
        // downstream. A slot that already resolved structurally is left to
        // the ordinary argument check (and unify mismatches are ignored here
        // for the same reason: the arg check re-judges and reports them).
        // `throws` is deliberately excluded — the effect channel owns it.
        if let Some((exp_params, exp_ret, _)) = &expected_fn {
            for (index, ty) in param_tys.iter().enumerate() {
                let written = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten())
                    .is_some();
                if !written || ty.has_error() {
                    continue;
                }
                let Some(expected_param) = exp_params.get(index) else {
                    continue;
                };
                let expected = self.structurally_resolve(&expected_param.ty);
                if expected.has_infer() {
                    let _ = self.table.unify(ty, &expected);
                }
            }
            if let Some(ret) = &annotated_ret
                && !ret.has_error()
            {
                let expected = self.structurally_resolve(exp_ret);
                if expected.has_infer() {
                    let _ = self.table.unify(ret, &expected);
                }
            }
        }
        let ret_expectation =
            annotated_ret.or_else(|| expected_fn.as_ref().map(|(_, ret, _)| ret.clone()));

        let written_throws = signature
            .as_ref()
            .and_then(|sig| sig.throws)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        // Capture openness before inference solves a written effect hole.
        let coverage_clause = written_throws.clone().filter(|ty| !ty.has_infer());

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

        // The body types in the owner's run and table, but under the
        // lambda's metadata scope (the semantic index keys its expressions
        // there), and its divergence is the lambda's, not the owner's.
        // The lambda's OWN effect channel: contributions inside the body
        // belong to the lambda, not the enclosing function - defining a
        // throwing lambda throws nothing; calling it does.
        // Only a closed contextual effect supplies value context. An open
        // effect is inferred from the body, not imposed on it.
        let contextual_throws = if written_throws.is_none() {
            expected_fn
                .as_ref()
                .map(|(_, _, throws)| self.structurally_resolve(throws))
                .filter(|throws| {
                    !throws.has_infer()
                        && !throws.has_error()
                        && !throws.has_typevar()
                        && !matches!(throws.kind(), InferTy::Unknown)
                })
        } else {
            None
        };
        let written_throws = written_throws.or(contextual_throws);
        self.throws_channels.push(ThrowsChannel {
            clause: written_throws
                .clone()
                .filter(|ty| !ty.has_infer())
                .map_or(ThrowsClause::Inferred, ThrowsClause::Closed),
            contributions: Vec::new(),
        });
        let ret_ty = match def.body {
            Some(lambda_body) => {
                self.enter_frame(FrameKind::Callable {
                    returns: ReturnFrame {
                        expected: ret_expectation.clone(),
                        candidates: Vec::new(),
                        scoped_bindings_floor: self.scoped_type_bindings.len(),
                    },
                    scope: lambda_scope,
                });
                let body_ty = match &ret_expectation {
                    Some(ret) if !ret.has_error() => self.check_expr(body, lambda_body, ret),
                    Some(_) => self.infer_expr(body, lambda_body, &Expectation::Erroneous),
                    None => self.infer_expr(body, lambda_body, &Expectation::None),
                };
                let FrameKind::Callable { returns, .. } = &mut self.control_frame_mut().kind else {
                    unreachable!("the lambda's frame is the innermost until `leave_frame`")
                };
                let mut return_frame = std::mem::take(returns);
                return_frame.candidates.push(Returned {
                    ty: body_ty,
                    units: self.take_units(lambda_body),
                });
                let candidates: Vec<Ty> = return_frame
                    .candidates
                    .iter()
                    .map(|returned| returned.ty.clone())
                    .collect();
                let joined = self.join_return_candidates(&candidates);
                // With no expected return type, every value the lambda
                // returns joins the others.
                if ret_expectation.is_none() {
                    let parts = return_frame
                        .candidates
                        .into_iter()
                        .map(|returned| (returned.ty, returned.units))
                        .collect();
                    self.join_units(parts, &Expectation::None);
                }
                let inferred_ret = self.widen_fresh(&joined);
                let ret_ty = match ret_expectation {
                    Some(ret) if !ret.has_error() => {
                        if ret.has_infer() {
                            self.sub(&inferred_ret, &ret);
                        }
                        ret
                    }
                    _ => inferred_ret,
                };
                self.leave_frame();
                ret_ty
            }
            None => ret_expectation.unwrap_or_else(Ty::error),
        };
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        if let Some(declared) = &written_throws {
            for (at, contribution) in &channel {
                self.check_throws_contribution(*at, contribution, declared);
            }
        }
        let throws_ty = match written_throws {
            Some(declared) => {
                if let Some(coverage_clause) = coverage_clause {
                    self.throws_contracts.push(ThrowsContract {
                        declared: coverage_clause,
                        contributions: channel,
                        at: def.body.unwrap_or(expr),
                    });
                }
                declared
            }
            None => {
                // An INFERRED clause publishes every contribution as part
                // of the lambda's type, so one typed by a binding the
                // body's own blocks closed cannot stay.
                let channel = self.drop_escaping_effects(channel, None);
                if channel.is_empty() {
                    Ty::never()
                } else {
                    // The INFERRED surface keeps literal grain (spec rule;
                    // TIR diverged by widening thrown literals here) - a
                    // body-inferred `throw "neg"` surfaces as `throws
                    // "neg"`, and the grain flows into effect params.
                    let tys: Vec<Ty> = channel
                        .iter()
                        .map(|(_, ty)| self.table.resolve_completely(ty))
                        .collect();
                    self.union_of(&tys)
                }
            }
        };

        let params: Box<[baml_type::interned::InferFunctionParamTy]> = def
            .params
            .iter()
            .zip(&param_tys)
            .map(|(param, ty)| baml_type::interned::InferFunctionParamTy {
                name: Some(param.name.clone()),
                ty: ty.clone(),
                mode: if param.default.is_some() {
                    baml_type::FunctionParamMode::Optional
                } else {
                    baml_type::FunctionParamMode::Required
                },
            })
            .collect();
        let ty = Ty::intern(InferTy::Function {
            params,
            ret: ret_ty,
            throws: throws_ty,
        });
        if expected_arity.is_some() {
            Ty::error()
        } else {
            ty
        }
    }
}
