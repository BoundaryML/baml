//! Written types inside a body: lowering, holes and well-formedness.

use super::*;

impl<'db> InferenceContext<'db> {
    fn scoped_type_params(&self) -> Vec<baml_type::ParamTy> {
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

    pub(super) fn queue_body_lowering_diagnostics(
        &mut self,
        diagnostics: Vec<crate::lower::LoweringDiag>,
    ) {
        self.journals
            .pending_diags
            .extend(
                diagnostics
                    .into_iter()
                    .map(|diagnostic| PendingDiag::BodyAnnot {
                        type_ref: self.type_refs.diagnostic_id(diagnostic.type_ref),
                        kind: diagnostic.kind,
                    }),
            );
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
            if self.silent_probe_depth == 0 && !cached.diags_emitted {
                cached.diags_emitted = true;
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
        self.queue_body_lowering_diagnostics(diagnostics);
        let mut instantiated = self.instantiate_holes(
            &lowered,
            IngestHoles::Anchored(HoleAnchor::TypeRef(type_ref)),
        );
        // Written-type well-formedness (rustc's wfcheck at body
        // annotations): generic arguments must satisfy their heads'
        // declared bounds. Hole-carrying annotations defer to `finish`
        // so their holes solve first and then every head (generic aliases,
        // classes, interfaces) has its declared bounds checked.
        if lowered.contains_hole() {
            let mut extra_alias_checks = Vec::new();
            instantiated = self.complete_preserved_hole_interface_aliases(
                &instantiated,
                type_ref,
                &mut extra_alias_checks,
            );
            self.deferred_annotation_wf.push(DeferredAnnotationWf {
                type_ref,
                ty: instantiated.clone(),
                extra_alias_checks,
                scoped_bounds: self.active_scoped_bounds(),
            });
        } else {
            self.check_body_type_ref_wf(type_ref, &lowered);
        }
        let in_probe = self.silent_probe_depth > 0;
        let cached = CachedAnnotation {
            ty: instantiated.clone(),
            diags: if in_probe {
                self.journals.pending_diags.split_off(diags_start)
            } else {
                Vec::new()
            },
            diags_emitted: !in_probe,
        };
        self.annotation_cache.insert(type_ref, cached);
        instantiated
    }

    pub(super) fn check_body_type_ref_wf(
        &mut self,
        type_ref: BodyTypeRefId,
        lowered: &baml_type::LoweringTy,
    ) {
        let env = self.wf_env(self.active_scoped_bounds());
        for error in crate::interfaces::type_generic_bound_errors(self.db, &env, lowered) {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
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

    /// Existential completion for bounded generic interface aliases preserved
    /// through lowering because they carried `_` holes — both unpinned
    /// (`let x: A<_> = v`) and pinned (`let x: A<_, Item = string> = v`) where
    /// `type A<T extends Marker> = I<T>`. Every unfolded alias application is
    /// recorded in `extra_alias_checks` (sharing the exact same `InferVar`s) so
    /// `deferred_annotation_wf` enforces `A`'s declared bounds once holes
    /// solve, while the binding receives the completed existential interface
    /// (written pins validated, defaulted pins filled, missing required pins
    /// reported).
    ///
    /// Children complete before their head, so checks and reports come out
    /// arguments first, then pins, then the head itself.
    fn complete_preserved_hole_interface_aliases(
        &mut self,
        ty: &Ty,
        type_ref: BodyTypeRefId,
        extra_alias_checks: &mut Vec<Ty>,
    ) -> Ty {
        let ty = ty.map_children(|child| {
            self.complete_preserved_hole_interface_aliases(child, type_ref, extra_alias_checks)
        });
        let (alias, written_pins) = match ty.kind() {
            InferTy::GenericTypeAlias(..) => (ty.clone(), None),
            // Lowering keeps an alias written with pins as an interface
            // headed by the alias's own name.
            InferTy::Interface(name, args, pins)
                if crate::lower::is_type_alias_qtn(self.db, name) =>
            {
                let alias = Ty::intern(InferTy::GenericTypeAlias(name.clone(), args.clone()));
                extra_alias_checks.push(alias.clone());
                (alias, Some(pins.clone()))
            }
            InferTy::Interface(..) => {
                return self
                    .complete_interface_existential_pins(&ty, None, type_ref)
                    .unwrap_or(ty);
            }
            _ => return ty,
        };
        let mut expanded = self.expand_alias_ty(&alias);
        if matches!(expanded.kind(), InferTy::Interface(..)) {
            expanded = expanded.map_children(|child| {
                self.complete_preserved_hole_interface_aliases(child, type_ref, extra_alias_checks)
            });
        }
        let completed =
            self.complete_interface_existential_pins(&expanded, written_pins.as_deref(), type_ref);
        if written_pins.is_some() {
            return completed.unwrap_or(expanded);
        }
        match completed {
            Some(completed) => {
                extra_alias_checks.push(alias);
                completed
            }
            None => alias,
        }
    }

    /// `ty` with its defaulted associated types filled in and its missing
    /// required ones reported, or `None` when there is nothing to complete: it
    /// is not an interface, or it declares no associated types.
    ///
    /// `written_pins` are pins written on an alias of `ty` that lowering could
    /// not check against the interface behind the alias; they are validated
    /// here, together with the ones the alias body wrote.
    fn complete_interface_existential_pins(
        &mut self,
        ty: &Ty,
        written_pins: Option<&[(Name, Ty)]>,
        type_ref: BodyTypeRefId,
    ) -> Option<Ty> {
        let InferTy::Interface(name, args, pins) = ty.kind() else {
            return None;
        };
        let meta = crate::lower::interface_assoc_meta(self.db, name)?;
        if written_pins.is_none() && meta.associated_types.is_empty() {
            return None;
        }
        let mut errors = Vec::new();
        let mut pins = pins.to_vec();
        if let Some(written_pins) = written_pins {
            pins.extend_from_slice(written_pins);
            let declared: Vec<Name> = meta
                .associated_types
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            pins = crate::lower::validate_interface_pins(name, &declared, pins, &mut errors);
            // Only a pin without an open hole can be judged against its bound.
            let closed_args = args
                .iter()
                .map(|arg| ClosedTy::try_from(arg).map_or(baml_type::Ty::Error, |c| c.to_plain()))
                .collect();
            let closed_pins = pins
                .iter()
                .filter_map(|(name, ty)| {
                    let closed = ClosedTy::try_from(ty).ok()?;
                    Some((name.clone(), closed.to_plain()))
                })
                .collect();
            errors.extend(crate::lower::bound_binding_violations(
                self.db,
                &baml_type::Ty::Interface(name.clone(), closed_args, closed_pins),
            ));
        }
        crate::lower::complete_existential_pins(
            name,
            &meta.associated_types,
            &mut pins,
            Ty::error,
            |default, so_far| {
                let self_ty = Ty::intern(InferTy::Interface(
                    name.clone(),
                    args.clone(),
                    so_far.into(),
                ));
                let mut bindings: FxHashMap<baml_type::ParamTy, Ty> = meta
                    .generic_params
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
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
        Some(Ty::intern(InferTy::Interface(
            name.clone(),
            args.clone(),
            pins.into(),
        )))
    }

    /// Re-checks generic-argument bounds for hole-carrying body annotations
    /// once the fulfillment fixpoint has solved their holes.
    pub(super) fn check_deferred_annotation_wf(&mut self) {
        for DeferredAnnotationWf {
            type_ref,
            ty,
            extra_alias_checks,
            scoped_bounds,
        } in std::mem::take(&mut self.deferred_annotation_wf)
        {
            let written = unsolved_as_holes(&self.table.resolve_completely(&ty));
            let aliases: Vec<_> = extra_alias_checks
                .iter()
                .map(|alias| unsolved_as_holes(&self.table.resolve_completely(alias)))
                .collect();
            let env = self.wf_env(scoped_bounds);
            let mut errors = crate::interfaces::type_generic_bound_errors(self.db, &env, &written);
            // An alias and the interface it completed to can break the same
            // bound: that is one report.
            for alias in &aliases {
                for error in crate::interfaces::type_generic_bound_errors(self.db, &env, alias) {
                    if !errors.contains(&error) {
                        errors.push(error);
                    }
                }
            }
            for error in errors {
                self.report(PendingDiag::AnnotWf { type_ref, error });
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
                self.report(PendingDiag::ExprPositionHole { expr });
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
