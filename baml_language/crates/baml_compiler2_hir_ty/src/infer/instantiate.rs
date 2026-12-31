//! Fresh instantiation of generic callables and classes.

use baml_type::interned::InterfaceVocabulary as _;

use super::{
    Arc, BodyTypeRefId, CallTypeArgPlan, ExprId, FunctionRef, FxHashMap, InferInterface, InferTy,
    InferVarOrigin, InferenceContext, PathHead, TirTypeError, Ty, call_bound_purpose,
    callable_display_name, callable_generic_frame, callable_owner_type, effect_only_params,
    obligations, substitute_params, unify,
};

impl<'db> InferenceContext<'db> {
    /// Judges a callable's instantiation at a use site: one Implements
    /// obligation per declared bound of its generic frame, and the effect
    /// policy for every own parameter that occurs only in `throws` positions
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

    /// [`Self::register_callable_instantiation`] for an interface method named
    /// through an alias that pins associated types (`type Ints = I<Item = int>`,
    /// `Ints.item`): `Self`'s bound on that interface carries the pins.
    pub(super) fn register_callable_instantiation_with_self_pins(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
        self_pins: Option<(&baml_type::DeclName, &[(baml_type::Name, Ty)])>,
    ) {
        if instantiation.is_empty() {
            return;
        }
        let frame = callable_generic_frame(self.db, callable);
        for param in effect_only_params(self.db, callable, &frame) {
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
        self.register_frame_bounds(
            frame.params.iter().zip(frame.bounds.iter()),
            frame.own_start,
            instantiation,
            at,
            self_pins,
        );
    }

    /// The bounds of a class's generic frame at a constructor site - rustc's
    /// ADT well-formedness obligations.
    pub(super) fn register_class_bounds(
        &mut self,
        class: super::ClassRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        match class {
            super::DeclRef::Source(class) => {
                let bounds = crate::lower::class_generic_bounds(self.db, class);
                self.register_param_bounds(&bounds, instantiation, at);
            }
            super::DeclRef::External(class) => {
                let row = super::extern_class_row(self.db, class);
                let frame = row.generic_params.iter().zip(row.generic_param_bounds);
                self.register_frame_bounds(frame, 0, instantiation, at, None);
            }
        }
    }

    /// The bounds of a frame whose every parameter is the user's own type
    /// argument (a class's, a type alias's).
    pub(super) fn register_param_bounds(
        &mut self,
        bounds: &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        self.register_frame_bounds(bounds, 0, instantiation, at, None);
    }

    /// One Implements obligation per declared bound (`T extends Named & Sized`
    /// registers both), with the instantiation substituted through the bound's
    /// types, which may name sibling params. Discharge stalls until the
    /// argument grounds - rust-analyzer's where-clause obligations.
    fn register_frame_bounds<'b>(
        &mut self,
        frame: impl IntoIterator<Item = (&'b baml_type::ParamTy, &'b Vec<baml_type::Interface>)>,
        own_start: usize,
        instantiation: &[Ty],
        at: ExprId,
        self_pins: Option<(&baml_type::DeclName, &[(baml_type::Name, Ty)])>,
    ) {
        for (param, bounds) in frame {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in bounds {
                let mut interface = InferInterface::from_constraint(bound)
                    .map_types(|ty| substitute_params(ty, instantiation));
                if param.index() == 0
                    && let Some((iface_name, pins)) = self_pins
                    && interface.name == *iface_name
                    && interface.associated_types.is_empty()
                {
                    interface =
                        InferInterface::new(interface.name, interface.generics, pins.into());
                }
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    call_bound_purpose(param, own_start),
                ));
            }
        }
    }

    /// [`Self::instantiation_args_at_offset`] at the ordinary type position,
    /// with every written argument the item's own.
    pub(super) fn instantiation_args(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
    ) -> Vec<Ty> {
        self.instantiation_args_at_offset(
            site,
            0,
            generic_params,
            callee,
            crate::lower::TypePosition::Existential,
        )
    }

    /// The instantiation vector for a generic item at a use site: the type
    /// arguments written there where there are any, fresh variables everywhere
    /// else. The first `skip` written arguments belong to the qualifier
    /// (`Box<int>.new(1)`). Written arguments align only with the params a
    /// user can write; synthetic effect params always get fresh effect
    /// variables. A miscounted list is reported when `callee` names the item.
    pub(super) fn instantiation_args_at_offset(
        &mut self,
        site: ExprId,
        skip: usize,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        let type_refs = Arc::clone(&self.type_refs);
        let written = type_refs
            .expr_type_args
            .get(&site)
            .and_then(|args| args.get(skip..))
            .unwrap_or_default();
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
            let arg = if baml_type::is_synthetic_effect_param(param.name()) {
                self.fresh_generic_arg(param)
            } else if let Some(&type_ref) = written.next() {
                let ty = self.written_type_arg(type_ref, position, site);
                slots.push(CallTypeArgPlan {
                    ty: ty.clone(),
                    emission_ty: ty.clone(),
                });
                ty
            } else if arity_reported {
                // A slot the miscounted argument list left unwritten is the
                // arity report's: the sentinel, never a second "cannot infer".
                Ty::error()
            } else {
                self.fresh_required_arg(param, site)
            };
            instantiation.push(arg);
        }
        if !slots.is_empty() {
            self.result.call_plans.entry(site).or_default().slots = slots;
        }
        instantiation
    }

    /// Lowers one type argument written at `site`.
    fn written_type_arg(
        &mut self,
        type_ref: BodyTypeRefId,
        position: crate::lower::TypePosition,
        site: ExprId,
    ) -> Ty {
        let (lowered, diagnostics) =
            self.lower_body_type_ref_at(type_ref, position, crate::lower::HolePolicy::Allowed);
        if let Some(name) = self.value_written_as_type_arg(type_ref, &diagnostics, site) {
            self.report_error(
                site,
                TirTypeError::ComputedGenericArgumentRequiresTypeBinding { name },
            );
        } else {
            self.queue_judged_body_type(type_ref, &lowered, diagnostics);
        }
        self.reject_expr_position_holes(&lowered, site)
    }

    /// The name of the value a type argument names where it names no type
    /// (`f<t>()` for a local `t`): that argument needs a `type`, which
    /// says more than "unresolved type". A bare name that resolves to no type
    /// has that one finding and no other.
    fn value_written_as_type_arg(
        &self,
        type_ref: BodyTypeRefId,
        diagnostics: &[crate::lower::LoweringDiag],
        site: ExprId,
    ) -> Option<baml_type::Name> {
        use baml_compiler2_hir::type_ref::TypeRefKind;

        use crate::lower::LoweringDiag;
        let [
            LoweringDiag {
                error: TirTypeError::UnresolvedType { .. },
                ..
            },
        ] = diagnostics
        else {
            return None;
        };
        let TypeRefKind::Path {
            path,
            generic_args,
            associated_type_bindings,
        } = &self.type_refs.store[self.type_refs.raw_id(type_ref)].kind
        else {
            return None;
        };
        let [name] = &path[..] else {
            return None;
        };
        let names_value = generic_args.is_empty()
            && associated_type_bindings.is_empty()
            && (self.local_binding_names_at(site).contains(name)
                || self.lower.resolve_value(PathHead::Plain, path).is_some());
        names_value.then(|| name.clone())
    }

    /// Where a written type argument of `function` stands:
    /// [`crate::lower::TypePosition::ExtractionContract`] for the two `reflect.Package`
    /// methods that take one.
    pub(super) fn type_arg_position(
        &self,
        function: FunctionRef<'db>,
    ) -> crate::lower::TypePosition {
        let takes_contract = callable_owner_type(self.db, function).is_some_and(|qtn| {
            self.lang().is(baml_base::LangPackage::Reflect, qtn.root())
                && qtn.namespace().is_empty()
                && qtn.name().as_str() == "Package"
        }) && matches!(
            callable_display_name(self.db, function).as_str(),
            "get_function" | "find_function"
        );
        if takes_contract {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        }
    }

    /// A fresh variable for one generic param at a use site. A synthetic
    /// effect param gets an EFFECT variable: unconstrained, it defaults to
    /// `never`, not `Error`.
    pub(super) fn fresh_generic_arg(&mut self, param: &baml_type::ParamTy) -> Ty {
        if baml_type::is_synthetic_effect_param(param.name()) {
            self.table.new_var_ty_of(unify::VarPolicy::Effect)
        } else {
            self.table.new_var_ty()
        }
    }

    /// [`Self::fresh_generic_arg`] for a slot the program must determine:
    /// the variable is registered with its site, and one still unsolved at
    /// finalize reports E0002 there (`report_unsolved_origins`).
    /// A synthetic effect param is never required - unconstrained, it
    /// defaults to `never` before the judgement runs.
    pub(super) fn fresh_required_arg(&mut self, param: &baml_type::ParamTy, site: ExprId) -> Ty {
        if baml_type::is_synthetic_effect_param(param.name()) {
            return self.fresh_generic_arg(param);
        }
        let var = self.table.new_var();
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeParameter {
                site,
                param: param.clone(),
                effect: false,
            },
        );
        Ty::infer_var(var)
    }
}
