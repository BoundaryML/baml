//! Fresh instantiation of generic callables and classes.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Registers one Implements obligation per declared bound of a
    /// callee's generic frame, with the call-site instantiation
    /// substituted through bound args (bounds may reference sibling
    /// params). Discharge stalls until the argument grounds -
    /// rust-analyzer's where-clause obligations.
    /// One Implements obligation per declared bound of the callable's
    /// generic frame at `instantiation` — the same registration for a source
    /// item and an exported row — and the effect policy for every own
    /// parameter that occurs only in `throws` positions
    /// ([`effect_only_params`]): unconstrained, such a slot is the empty
    /// effect `never`, exactly as an elaborated callback effect is.
    pub(super) fn register_callable_instantiation(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        self.register_callable_instantiation_with_self_pins(callable, instantiation, at, None);
    }

    pub(super) fn register_callable_instantiation_with_self_pins(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
        self_pins: Option<(&baml_type::DeclName, &[(baml_type::Name, Ty)])>,
    ) {
        for param in effect_only_params(self.db, callable) {
            if let Some(arg) = instantiation.get(param.index() as usize)
                && let InferTy::InferVar { var, .. } = arg.kind()
            {
                self.table.promote_to_effect(*var);
                if let Some(InferVarOrigin::TypeParameter { effect, .. }) =
                    self.journals.infer_var_origins.get_mut(var)
                {
                    *effect = true;
                }
            }
        }
        // The concreteness rule covers the callable's OWN declared params
        // (turbofish or inferred - the user's type arguments). The frame
        // PREFIX is the receiver's business: `Self` legitimately binds an
        // existential for virtual dispatch, and class/interface args were
        // judged at the receiver's own annotation.
        let frame = callable_generic_frame(self.db, callable);
        for (param, param_bounds) in frame.params.iter().zip(frame.bounds.iter()) {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                // Declared bounds are plain; the obligation machinery's
                // vocabulary is interned — ingest once per bound.
                let bound = InferInterface::from_constraint(bound);
                let mut interface = substitute_interface_params(&bound, instantiation);
                if param.index() == 0
                    && let Some((iface_name, pins)) = self_pins
                    && !pins.is_empty()
                    && interface.name == *iface_name
                    && interface.associated_types.is_empty()
                {
                    interface = InferInterface::new(
                        interface.name.clone(),
                        interface.generics.clone(),
                        pins.iter().cloned().collect(),
                    );
                }
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    call_bound_purpose(param, frame.own_start),
                ));
            }
        }
    }

    /// [`Self::register_callable_instantiation`] for a class instantiation: one
    /// Implements obligation per declared bound of the class's generic
    /// frame (`class Holder<T extends Named & Sized>` registers BOTH
    /// conjuncts for `Holder<X> { .. }`) - rustc's ADT well-formedness
    /// obligations at the constructor site.
    pub(super) fn register_class_bounds(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        let bounds = crate::lower::class_generic_bounds(self.db, class);
        self.register_param_bounds(&bounds, instantiation, at);
    }

    pub(super) fn register_param_bounds(
        &mut self,
        bounds: &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        for (param, param_bounds) in bounds {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                let bound = InferInterface::from_constraint(bound);
                let interface = substitute_interface_params(&bound, instantiation);
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
    }

    /// The instantiation vector for a generic item at a use site: explicit
    /// turbofish args (with `_` holes as fresh vars) where written, fresh
    /// variables everywhere else.
    /// [`Self::instantiation_args_at`] at the ordinary type position.
    pub(super) fn instantiation_args(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
    ) -> Vec<Ty> {
        self.instantiation_args_at(
            site,
            generic_params,
            callee,
            crate::lower::TypePosition::Existential,
        )
    }

    /// The call-site instantiation road, with the one context-sensitive type
    /// position supplied explicitly. Written slots align only with
    /// user-writable params; synthetic effect params always receive fresh
    /// effect variables.
    pub(super) fn instantiation_args_at(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        self.instantiation_args_at_offset(site, 0, generic_params, callee, position)
    }

    pub(super) fn instantiation_args_at_offset(
        &mut self,
        site: ExprId,
        skip: usize,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        let written: Vec<_> = self
            .type_refs
            .expr_type_args
            .get(&site)
            .map(|args| args.get(skip..).unwrap_or(&[]).to_vec())
            .unwrap_or_default();
        // Explicit turbofish counts against the WRITABLE params (synthetic
        // effect params are elaboration's, never spelled).
        let mut arity_reported = false;
        if let Some(callee) = callee
            && !written.is_empty()
        {
            let expected = generic_params
                .iter()
                .filter(|param| !baml_type::is_synthetic_effect_param(param.name()))
                .count();
            if written.len() != expected {
                self.report_error(
                    site,
                    TirTypeError::WrongTypeArgArity {
                        callee_name: callee.clone(),
                        expected,
                        got: written.len(),
                    },
                );
                arity_reported = true;
            }
        }
        let mut written = written.iter();
        let mut slots = Vec::new();
        let mut instantiation = Vec::with_capacity(generic_params.len());
        for param in generic_params {
            if baml_type::is_synthetic_effect_param(param.name()) {
                instantiation.push(self.fresh_generic_arg(param));
                continue;
            }
            let Some(type_ref) = written.next() else {
                // A slot the miscounted argument list left unwritten is the
                // arity report's: the sentinel, never a second "cannot infer".
                instantiation.push(if arity_reported {
                    Ty::error()
                } else {
                    self.fresh_required_arg(param, site)
                });
                continue;
            };
            let computed = self.computed_generic_argument_name(*type_ref, site);
            let (lowered, diagnostics) =
                self.lower_body_type_ref_at(*type_ref, position, crate::lower::HolePolicy::Allowed);
            if let Some(name) = computed {
                self.specialize_computed_generic_diagnostic(diagnostics, *type_ref, site, &name);
            } else {
                self.queue_body_lowering_diagnostics(diagnostics);
            }
            self.check_body_type_ref_wf(*type_ref, &lowered);
            let ty = self.reject_expr_position_holes(&lowered, site);
            slots.push(CallTypeArgPlan {
                ty: ty.clone(),
                emission_ty: ty.clone(),
            });
            instantiation.push(ty);
        }
        if !slots.is_empty() {
            self.result.call_plans.entry(site).or_default().slots = slots;
        }
        instantiation
    }

    pub(super) fn is_reflect_package_function_lookup(&self, function: FunctionRef<'db>) -> bool {
        let Some(qtn) = callable_owner_type(self.db, function) else {
            return false;
        };
        self.lang().is(baml_base::LangPackage::Reflect, qtn.root())
            && qtn.namespace().is_empty()
            && qtn.name().as_str() == "Package"
            && matches!(
                callable_display_name(self.db, function).as_str(),
                "get_function" | "find_function"
            )
    }

    pub(super) fn computed_generic_argument_name(
        &self,
        type_ref: BodyTypeRefId,
        site: ExprId,
    ) -> Option<baml_type::Name> {
        use baml_compiler2_hir::type_ref::TypeRefKind;
        let written = &self.type_refs.store[self.type_refs.raw_id(type_ref)];
        let TypeRefKind::Path {
            path,
            generic_args,
            associated_type_bindings,
            ..
        } = &written.kind
        else {
            return None;
        };
        if path.len() != 1 || !generic_args.is_empty() || !associated_type_bindings.is_empty() {
            return None;
        }
        let name = &path[0];
        let is_value = self.local_binding_names_at(site).contains(name)
            || self.lower.resolve_value(PathHead::Plain, path).is_some();
        let is_type = self
            .lower
            .resolve_type_definition(PathHead::Plain, path)
            .is_some()
            || self.scoped_type_param(name).is_some()
            || self
                .lower
                .generic_params()
                .iter()
                .any(|param| param.name() == name);
        (is_value && !is_type).then(|| name.clone())
    }

    /// Replace a generic unresolved-type finding for a value-shaped slot with
    /// M-1's targeted whole-slot diagnostic. Any other findings from the same
    /// lowering operation retain their original anchors.
    pub(super) fn specialize_computed_generic_diagnostic(
        &mut self,
        diagnostics: Vec<crate::lower::LoweringDiag>,
        type_ref: BodyTypeRefId,
        site: ExprId,
        name: &baml_type::Name,
    ) {
        let mut replaced = false;
        for lowering in diagnostics {
            if lowering.type_ref == self.type_refs.raw_id(type_ref)
                && matches!(
                    &lowering.kind,
                    crate::lower::LoweringDiagKind::Unresolved { name: unresolved, .. }
                        if unresolved == name
                )
            {
                replaced = true;
            } else {
                self.report_error(
                    self.type_refs.diagnostic_id(lowering.type_ref),
                    crate::lower::lowering_diag_error(&lowering.kind),
                );
            }
        }
        if replaced {
            self.report_error(
                site,
                TirTypeError::ComputedGenericArgumentRequiresLetType { name: name.clone() },
            );
        }
    }

    /// A fresh variable for one generic param at a use site: synthetic
    /// effect params get EFFECT variables (unconstrained defaults to
    /// `never`, not Error - S12's defaulting rule).
    pub(super) fn fresh_generic_arg(&mut self, param: &baml_type::ParamTy) -> Ty {
        if baml_type::is_synthetic_effect_param(param.name()) {
            self.table.new_var_ty_of(unify::VarPolicy::Effect)
        } else {
            self.table.new_var_ty()
        }
    }

    /// [`Self::fresh_generic_arg`] for a slot the program must determine:
    /// the variable is registered with its site, and one still unsolved at
    /// finalize reports E0002 there (`take_unresolved_infer_diagnostics`).
    /// A synthetic effect param is never required - unconstrained, it
    /// defaults to `never` before the judgement runs.
    pub(super) fn fresh_required_arg(&mut self, param: &baml_type::ParamTy, site: ExprId) -> Ty {
        let ty = self.fresh_generic_arg(param);
        if baml_type::is_synthetic_effect_param(param.name()) {
            return ty;
        }
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh generic argument is an inference variable");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeParameter {
                site,
                param: param.clone(),
                effect: false,
            },
        );
        ty
    }
}
