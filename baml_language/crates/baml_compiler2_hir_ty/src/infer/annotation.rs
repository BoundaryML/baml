//! Written types inside a body: lowering, holes and well-formedness.

use super::*;

impl InferenceContext<'_> {
    pub(super) fn scoped_type_params(&self) -> Vec<baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect()
    }

    /// Whether a lexical name claims the head of a path — a body `type`
    /// binding or a generic parameter in scope — and so shadows every item
    /// and package of that spelling, as in Rust. The one answer every path
    /// form reads: type paths, value paths, constructors, patterns. Nothing
    /// shadows a package the compiler named by identity.
    pub(super) fn scoped_type_param_heads(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments.first().is_some_and(|name| {
                self.scoped_type_param(name).is_some() || self.lower.lexical_generic(name).is_some()
            }),
        }
    }

    pub(super) fn scoped_type_param(&self, name: &baml_type::Name) -> Option<&baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .rev()
            .find(|binding| &binding.name == name)
            .map(|binding| &binding.parameter)
    }

    /// Queues what lowering the type written at `type_ref` reported, and then
    /// its bound errors.
    pub(super) fn queue_judged_body_type(
        &mut self,
        type_ref: BodyTypeRefId,
        lowered: &baml_type::LoweringTy,
        diagnostics: Vec<crate::lower::LoweringDiag>,
    ) {
        let errors = self.body_bound_errors(lowered, &diagnostics);
        self.queue_body_lowering_diagnostics(diagnostics);
        for error in errors {
            self.report_error(type_ref, error);
        }
    }

    /// The bound errors of a type written in this body that lowering it did
    /// not already report.
    pub(super) fn body_bound_errors(
        &self,
        lowered: &baml_type::LoweringTy,
        reported: &[crate::lower::LoweringDiag],
    ) -> Vec<TirTypeError> {
        let env = self.wf_env(self.active_scoped_bounds());
        crate::lower::unreported_bound_errors(self.db, &env, lowered, reported)
    }

    pub(super) fn queue_body_lowering_diagnostics(
        &mut self,
        diagnostics: Vec<crate::lower::LoweringDiag>,
    ) {
        self.journals
            .pending_diags
            .extend(diagnostics.into_iter().map(|diagnostic| {
                PendingDiag::Final(TirDiagnostic::error(
                    self.type_refs.diagnostic_id(diagnostic.type_ref),
                    diagnostic.error,
                ))
            }));
    }

    /// Lower a body type reference at `position`, through the lexical
    /// `let type T = …` overlay so that a scoped name resolves to its rigid
    /// parameter. `holes` says whether the position has something to infer a
    /// `_` from (a `let` annotation does, a `let type T extends I = …` bound
    /// does not).
    pub(super) fn lower_body_type_ref_at(
        &self,
        type_ref: BodyTypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        self.lower.lower_type_ref_with_overlay_and_diagnostics(
            &self.type_refs.store,
            self.type_refs.raw_id(type_ref),
            position,
            &self.scoped_type_params(),
            holes,
        )
    }

    pub(super) fn lower_scoped_type_path(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> baml_type::LoweringTy {
        self.lower
            .lower_type_path_with_overlay(head, segments, &self.scoped_type_params())
    }

    /// One body-position annotation (a `let` ascription, a lambda signature
    /// slot, a pattern), lowered and hole-instantiated. Turbofish goes through
    /// `instantiation_args` instead.
    pub(super) fn lower_body_annotation(&mut self, type_ref: BodyTypeRefId) -> Ty {
        if let Some(cached) = self.annotation_cache.get_mut(&type_ref) {
            if self.silent_probe_depth == 0 {
                self.journals
                    .pending_diags
                    .extend(std::mem::take(&mut cached.diags));
            }
            return cached.ty.clone();
        }
        let diags_start = self.journals.pending_diags.len();
        let (lowered, diagnostics) = self.lower.lower_body_annotation_type_ref(
            &self.type_refs.store,
            self.type_refs.raw_id(type_ref),
            &self.scoped_type_params(),
        );
        // Written-type well-formedness (rustc's wfcheck at body
        // annotations): generic arguments must satisfy their heads'
        // declared bounds. Hole-carrying annotations defer to `finish`
        // so their holes solve first and then every head (classes,
        // interfaces) has its declared bounds checked.
        let instantiated = if lowered.contains_hole() {
            self.queue_body_lowering_diagnostics(diagnostics.clone());
            let instantiated = self.instantiate_holes(&lowered, IngestHoles::Anchored(type_ref));
            let completed = self.complete_interface_existentials(&instantiated, type_ref);
            self.deferred_annotation_wf.push(DeferredAnnotationWf {
                type_ref,
                ty: completed.clone(),
                scoped_bounds: self.active_scoped_bounds(),
                reported: diagnostics,
            });
            completed
        } else {
            self.queue_judged_body_type(type_ref, &lowered, diagnostics);
            self.instantiate_holes(&lowered, IngestHoles::Anchored(type_ref))
        };
        let cached = CachedAnnotation {
            ty: instantiated.clone(),
            diags: if self.silent_probe_depth > 0 {
                self.journals.pending_diags.split_off(diags_start)
            } else {
                Vec::new()
            },
        };
        self.annotation_cache.insert(type_ref, cached);
        instantiated
    }

    /// The declared bounds of every bounded `let type` binding in scope here.
    fn active_scoped_bounds(&self) -> Vec<(baml_type::ParamTy, Vec<baml_type::Interface>)> {
        self.scoped_type_bindings
            .iter()
            .filter(|binding| !binding.bounds.is_empty())
            .map(|binding| (binding.parameter.clone(), binding.bounds.clone()))
            .collect()
    }

    /// The parameter bounds a written type is judged under: the enclosing
    /// function's, plus `scoped_bounds` from the `let type` bindings that were
    /// in scope where it was written.
    fn wf_env(
        &self,
        scoped_bounds: Vec<(baml_type::ParamTy, Vec<baml_type::Interface>)>,
    ) -> std::borrow::Cow<'_, FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>> {
        let owner_env = self
            .wf_scope_env
            .get_or_init(|| match self.owner_function() {
                Some(function) => crate::lower::function_generic_bounds(self.db, function)
                    .into_iter()
                    .collect(),
                None => FxHashMap::default(),
            });
        if scoped_bounds.is_empty() {
            return std::borrow::Cow::Borrowed(owner_env);
        }
        let mut env = owner_env.clone();
        env.extend(scoped_bounds);
        std::borrow::Cow::Owned(env)
    }

    /// `ty`, an annotation written with a `_` in it, with the defaulted
    /// associated types of every interface existential in it filled in and the
    /// missing required ones reported, innermost first. Lowering leaves these
    /// out, because a default may mention an argument that is still a hole;
    /// here each hole is a variable.
    fn complete_interface_existentials(&mut self, ty: &Ty, type_ref: BodyTypeRefId) -> Ty {
        let ty = ty.map_children(|child| self.complete_interface_existentials(child, type_ref));
        let InferTy::Interface(name, args, pins) = ty.kind() else {
            return ty;
        };
        let Some(meta) = crate::lower::interface_assoc_meta(self.db, name) else {
            return ty;
        };
        let mut errors = Vec::new();
        let mut pins = pins.to_vec();
        crate::lower::complete_existential_pins(
            name,
            &meta.members,
            &mut pins,
            Ty::error,
            |default, so_far| {
                let self_ty = Ty::intern(InferTy::Interface(
                    name.clone(),
                    args.clone(),
                    so_far.into(),
                ));
                let mut bindings: FxHashMap<baml_type::ParamTy, Ty> = meta
                    .params
                    .iter()
                    .cloned()
                    .zip(args.iter().cloned())
                    .collect();
                bindings.insert(meta.self_param.clone(), self_ty);
                Ty::from_plain(default).substitute_bindings(&bindings)
            },
            &mut errors,
        );
        for error in errors {
            self.report_error(type_ref, error);
        }
        Ty::intern(InferTy::Interface(name.clone(), args.clone(), pins.into()))
    }

    /// Re-checks generic-argument bounds for hole-carrying body annotations
    /// once the fulfillment fixpoint has solved their holes.
    pub(super) fn check_deferred_annotation_wf(&mut self) {
        for DeferredAnnotationWf {
            type_ref,
            ty,
            scoped_bounds,
            reported,
        } in std::mem::take(&mut self.deferred_annotation_wf)
        {
            let written = unsolved_as_holes(&self.table.resolve_completely(&ty));
            let env = self.wf_env(scoped_bounds);
            let errors =
                crate::lower::unreported_bound_errors(self.db, &env, &written, &reported);
            for error in errors {
                self.report_error(type_ref, error);
            }
        }
    }

    /// Bring a lowered type into inference: lowering is pure and leaves a
    /// variable-less hole node for each `_`, and this turns each one into a
    /// fresh table variable, in written order. `policy` decides whether the
    /// hole is legal there or a report of its own.
    fn instantiate_holes(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        if let Ok(closed) = <&baml_type::Ty>::try_from(ty) {
            return Ty::from_plain(closed);
        }
        let mut vars: FxHashMap<baml_type::ParamTy, Ty> = FxHashMap::default();
        let filled = replace_nodes(ty, &mut |node| {
            if !matches!(node, baml_type::LoweringTy::Infer) {
                return None;
            }
            let var = self.new_hole_var(policy);
            let placeholder = hole_placeholder(&var);
            vars.insert(placeholder.clone(), var);
            Some(baml_type::LoweringTy::TypeVar(placeholder))
        });
        let closed = <&baml_type::Ty>::try_from(&filled)
            .unwrap_or_else(|_| unreachable!("every hole was replaced by a placeholder"));
        Ty::from_plain(closed).substitute_bindings(&vars)
    }

    fn new_hole_var(&mut self, policy: IngestHoles) -> Ty {
        match policy {
            IngestHoles::Anchored(at) => {
                let var = self.table.new_var();
                self.hole_vars.push((var, at));
                Ty::infer_var(var)
            }
            IngestHoles::ExprPosition(expr) => {
                self.report_error(expr, TirTypeError::CannotInferType);
                // The report above owns the class, whatever it merges
                // into: nothing it leaves undetermined reports again.
                let var = self.table.new_var_ty();
                self.table.taint_vars_in(&var);
                var
            }
        }
    }

    /// [`Self::instantiate_holes`] for EXPRESSION-position type arguments
    /// (turbofish, generic-apply values, upcast targets), where a written `_`
    /// is a hard E0147: these positions have no annotation slot for inference
    /// to fill (`.upcast<Show<_>>()` is an ascription with no local source).
    /// The hole still becomes a fresh variable so inference can recover, but
    /// the report never depends on whether that variable happens to solve.
    pub(super) fn reject_expr_position_holes(
        &mut self,
        ty: &baml_type::LoweringTy,
        at: ExprId,
    ) -> Ty {
        self.instantiate_holes(ty, IngestHoles::ExprPosition(at))
    }
}

/// `ty` with each node `replace` answers for swapped for the answer.
fn replace_nodes(
    ty: &baml_type::LoweringTy,
    replace: &mut impl FnMut(&baml_type::LoweringTy) -> Option<baml_type::LoweringTy>,
) -> baml_type::LoweringTy {
    match replace(ty) {
        Some(replaced) => replaced,
        None => ty.map_children(&mut |child| replace_nodes(child, replace)),
    }
}

/// The rigid parameter that stands for the inference variable `var` while a
/// type crosses between the lowered and the interned vocabulary, which share
/// every node but the hole. No written parameter can equal it.
fn hole_placeholder(var: &Ty) -> baml_type::ParamTy {
    match skolemize_infer(var).kind() {
        InferTy::TypeVar(placeholder) => placeholder.clone(),
        _ => unreachable!("an inference variable skolemizes to a type variable"),
    }
}

/// The reverse of [`InferenceContext::instantiate_holes`]: `ty` with each
/// variable that stayed unsolved back as a `_`. The bound check skips an
/// argument holding one, already reported as `CannotInferType`.
fn unsolved_as_holes(ty: &Ty) -> baml_type::LoweringTy {
    let mut unsolved = Vec::new();
    collect_infer_vars(ty, &mut unsolved);
    let placeholders: FxHashSet<baml_type::ParamTy> = unsolved
        .into_iter()
        .map(|var| hole_placeholder(&Ty::infer_var(var)))
        .collect();
    let closed = ClosedTy::try_from(skolemize_infer(ty))
        .unwrap_or_else(|_| unreachable!("skolemize_infer replaced every variable"))
        .to_plain();
    replace_nodes(closed.as_lowering_ty(), &mut |node| match node {
        baml_type::LoweringTy::TypeVar(param) if placeholders.contains(param) => {
            Some(baml_type::LoweringTy::Infer)
        }
        _ => None,
    })
}
