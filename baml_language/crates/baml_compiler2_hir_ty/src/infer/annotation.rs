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
        lowered: &Ty,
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
        lowered: &Ty,
        reported: &[crate::lower::LoweringDiag],
    ) -> Vec<TirTypeError> {
        crate::lower::unreported_bound_errors(self.db, self.facts.bounds(), lowered, reported)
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
    ) -> (Ty, Vec<crate::lower::LoweringDiag>) {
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
    ) -> Ty {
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
        let instantiated = if lowered.has_infer() {
            self.queue_body_lowering_diagnostics(diagnostics.clone());
            let instantiated = self.instantiate_holes(&lowered, IngestHoles::Anchored(type_ref));
            self.deferred_annotation_wf.push(DeferredAnnotationWf {
                type_ref,
                ty: instantiated.clone(),
                reported: diagnostics,
            });
            instantiated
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

    /// `ty`, an annotation written with a `_` in it, with the defaulted
    /// associated types of every interface existential in it filled in and the
    /// missing required ones reported, innermost first. Lowering leaves these
    /// out, because a default may mention an argument that is still a hole;
    /// here a parameter of its own stands for each hole.
    fn complete_interface_existentials(&mut self, ty: &Ty, type_ref: BodyTypeRefId) -> Ty {
        let ty = ty.map_children(|child| self.complete_interface_existentials(child, type_ref));
        let InferTy::Interface(name, args, pins) = ty.kind() else {
            return ty;
        };
        let mut holes = Vec::new();
        collect_infer_vars(&ty, &mut holes);
        let filled: FxHashMap<baml_type::ParamTy, Ty> = holes
            .into_iter()
            .map(|hole| (hole_placeholder(&Ty::infer_var(hole)), Ty::infer_var(hole)))
            .collect();
        let interface = ClosedTy::try_from(skolemize_infer(&ty))
            .unwrap_or_else(|_| unreachable!("skolemize_infer replaced every variable"))
            .to_plain()
            .as_interface()
            .unwrap_or_else(|| unreachable!("the node is an interface"));
        let mut errors = Vec::new();
        let unwritten = crate::lower::unwritten_existential_pins(self.db, &interface, &mut errors);
        for error in errors {
            self.report_error(type_ref, error);
        }
        let mut pins = pins.to_vec();
        pins.extend(
            unwritten
                .into_iter()
                .map(|(name, ty)| (name, Ty::from_plain(&ty).substitute_bindings(&filled))),
        );
        pins.sort_by(|(a, _), (b, _)| a.cmp(b));
        Ty::intern(InferTy::Interface(name.clone(), args.clone(), pins.into()))
    }

    /// Re-checks generic-argument bounds for hole-carrying body annotations
    /// once the fulfillment fixpoint has solved their holes.
    pub(super) fn check_deferred_annotation_wf(&mut self) {
        for DeferredAnnotationWf {
            type_ref,
            ty,
            reported,
        } in std::mem::take(&mut self.deferred_annotation_wf)
        {
            // An argument still open was reported as `CannotInferType`, and
            // the check skips it.
            let written = self.table.resolve_completely(&ty);
            let errors = self.body_bound_errors(&written, &reported);
            for error in errors {
                self.report_error(type_ref, error);
            }
        }
    }

    /// Bring a written type into inference: lowering is pure and numbers each
    /// `_` on its own, and this turns each one into a fresh table variable, in
    /// written order. `policy` decides whether the hole is legal there or a
    /// report of its own.
    fn instantiate_holes(&mut self, lowered: &Ty, policy: IngestHoles) -> Ty {
        let mut holes = Vec::new();
        collect_infer_vars(lowered, &mut holes);
        let mut vars = FxHashMap::default();
        for hole in holes {
            vars.entry(hole)
                .or_insert_with(|| self.new_hole_var(policy));
        }
        if vars.is_empty() {
            return lowered.clone();
        }
        let completed = match policy {
            IngestHoles::Anchored(at) => self.complete_interface_existentials(lowered, at),
            // Lowering already completed a type whose holes are errors.
            IngestHoles::ExprPosition(_) => lowered.clone(),
        };
        replace_infer_vars(&completed, &|hole| vars[&hole].clone())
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
    pub(super) fn reject_expr_position_holes(&mut self, lowered: &Ty, at: ExprId) -> Ty {
        self.instantiate_holes(lowered, IngestHoles::ExprPosition(at))
    }
}

/// The parameter that stands for the inference variable `var` where a type is
/// needed that has none.
fn hole_placeholder(var: &Ty) -> baml_type::ParamTy {
    match skolemize_infer(var).kind() {
        InferTy::TypeVar(placeholder) => placeholder.clone(),
        _ => unreachable!("an inference variable skolemizes to a type variable"),
    }
}
