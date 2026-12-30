//! Written types inside a body: lowering, holes and well-formedness.

use super::*;

impl<'db> InferenceContext<'db> {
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

    /// Lower a body-owned type reference through the lexical `let type T = …`
    /// overlay, so a scoped name resolves to its rigid parameter.
    pub(super) fn lower_scoped_type_ref_at(
        &mut self,
        store: &baml_compiler2_hir::type_ref::TypeRefStore,
        type_ref: baml_compiler2_hir::type_ref::TypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        self.lower.lower_type_ref_with_overlay_and_diagnostics(
            store,
            type_ref,
            position,
            &self.scoped_type_params(),
            holes,
        )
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

    /// Lower a body type reference at `position`; `holes` says whether the
    /// position has something to infer a `_` from (a `let` annotation does,
    /// a `let type T extends I = …` bound does not).
    pub(super) fn lower_body_type_ref_at(
        &mut self,
        type_ref: BodyTypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower_scoped_type_ref_at(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            position,
            holes,
        )
    }

    /// Lower a body-position annotation (`let`, pattern, lambda slot) with
    /// pinned hole-carrying interface aliases preserved for deferred bound
    /// checking and existential completion.
    pub(super) fn lower_body_annotation_type_ref(
        &mut self,
        type_ref: BodyTypeRefId,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower.lower_body_annotation_type_ref(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            &self.scoped_type_params(),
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

    /// One body-position annotation, lowered and hole-instantiated - the
    /// single entry for every type written inside a body (let ascriptions,
    /// lambda signature slots, turbofish go through `instantiation_args`).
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
        let (lowered, diagnostics) = self.lower_body_annotation_type_ref(type_ref);
        self.queue_body_lowering_diagnostics(diagnostics);
        // Written-type well-formedness (rustc's wfcheck at body
        // annotations): generic arguments must satisfy their heads'
        // declared bounds. Hole-carrying annotations defer to `finish`
        // so their holes solve first and then every head (generic aliases,
        // classes, interfaces) has its declared bounds checked.
        let mut instantiated = self.instantiate_holes(&lowered, type_ref);
        if lowered.contains_hole() {
            let scoped_bounds = self
                .scoped_type_bindings
                .iter()
                .filter(|binding| !binding.bounds.is_empty())
                .map(|binding| (binding.parameter.clone(), binding.bounds.clone()))
                .collect();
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
                scoped_bounds,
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
        let owner_env = self.owner_wf_scope_env();
        // A bounded `let type` binding in scope carries its own bounds.
        let mut scoped_bounds = self
            .scoped_type_bindings
            .iter()
            .filter(|binding| !binding.bounds.is_empty())
            .peekable();
        let env = if scoped_bounds.peek().is_none() {
            std::borrow::Cow::Borrowed(owner_env)
        } else {
            let mut env = owner_env.clone();
            env.extend(
                scoped_bounds.map(|binding| (binding.parameter.clone(), binding.bounds.clone())),
            );
            std::borrow::Cow::Owned(env)
        };
        for error in crate::interfaces::type_generic_bound_errors(self.db, &env, lowered) {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
    }

    pub(super) fn owner_wf_scope_env(
        &self,
    ) -> &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
        self.wf_scope_env
            .get_or_init(|| match self.owner_function() {
                Some(function) => crate::lower::function_generic_bounds(self.db, function)
                    .into_iter()
                    .collect(),
                None => FxHashMap::default(),
            })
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
    pub(super) fn complete_preserved_hole_interface_aliases(
        &mut self,
        ty: &Ty,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
        extra_alias_checks: &mut Vec<Ty>,
    ) -> Ty {
        let (alias_qtn, alias_args, written_pins) = match ty.kind() {
            InferTy::GenericTypeAlias(qtn, args) => (qtn.clone(), args.clone(), None),
            InferTy::Interface(qtn, args, pins)
                if crate::lower::is_type_alias_qtn(self.db, qtn) =>
            {
                (qtn.clone(), args.clone(), Some(pins.clone()))
            }
            InferTy::Interface(iface_qtn, iface_args, existing_pins) => {
                let iface_qtn = iface_qtn.clone();
                let iface_args: Vec<Ty> = iface_args
                    .iter()
                    .map(|a| {
                        self.complete_preserved_hole_interface_aliases(
                            a,
                            type_ref,
                            extra_alias_checks,
                        )
                    })
                    .collect();
                let pins: Vec<(Name, Ty)> = existing_pins
                    .iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect();
                return self
                    .complete_interface_existential_pins(
                        iface_qtn.clone(),
                        iface_args.clone(),
                        pins.clone(),
                        false,
                        type_ref,
                    )
                    .unwrap_or_else(|| {
                        Ty::intern(InferTy::Interface(
                            iface_qtn,
                            iface_args.into(),
                            pins.into(),
                        ))
                    });
            }
            _ => {
                return ty.map_children(|child| {
                    self.complete_preserved_hole_interface_aliases(
                        child,
                        type_ref,
                        extra_alias_checks,
                    )
                });
            }
        };
        let completed_args: Vec<Ty> = alias_args
            .iter()
            .map(|a| {
                self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
            })
            .collect();
        let has_written_pins = written_pins.is_some();
        let completed_written: Vec<(Name, Ty)> = written_pins
            .map(|pins| {
                pins.iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let alias_ty = Ty::intern(InferTy::GenericTypeAlias(alias_qtn, completed_args.into()));
        if has_written_pins {
            extra_alias_checks.push(alias_ty.clone());
        }
        let expanded = self.expand_alias_ty(&alias_ty);
        if let InferTy::Interface(iface_qtn, iface_args, existing_pins) = expanded.kind() {
            let iface_qtn = iface_qtn.clone();
            let iface_args: Vec<Ty> = iface_args
                .iter()
                .map(|a| {
                    self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
                })
                .collect();
            let mut pins: Vec<(Name, Ty)> = existing_pins
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        self.complete_preserved_hole_interface_aliases(
                            t,
                            type_ref,
                            extra_alias_checks,
                        ),
                    )
                })
                .collect();
            pins.extend(completed_written);
            if let Some(completed) = self.complete_interface_existential_pins(
                iface_qtn.clone(),
                iface_args.clone(),
                pins.clone(),
                has_written_pins,
                type_ref,
            ) {
                if !has_written_pins {
                    extra_alias_checks.push(alias_ty);
                }
                return completed;
            }
            if has_written_pins {
                pins.sort_by(|(a, _), (b, _)| a.cmp(b));
                return Ty::intern(InferTy::Interface(
                    iface_qtn,
                    iface_args.into(),
                    pins.into(),
                ));
            }
        } else if has_written_pins {
            return expanded;
        }
        alias_ty
    }

    pub(super) fn complete_interface_existential_pins(
        &mut self,
        iface_qtn: baml_type::DeclName,
        iface_args: Vec<Ty>,
        raw_pins: Vec<(Name, Ty)>,
        validate_written_pins: bool,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
    ) -> Option<Ty> {
        let meta = crate::lower::interface_assoc_meta(self.db, &iface_qtn)?;
        if !validate_written_pins && meta.associated_types.is_empty() {
            return None;
        }
        let mut errors = Vec::new();
        let mut pins = if validate_written_pins {
            let declared: Vec<Name> = meta
                .associated_types
                .iter()
                .map(|(n, _)| n.clone())
                .collect();
            let validated =
                crate::lower::validate_interface_pins(&iface_qtn, &declared, raw_pins, &mut errors);
            if !validated.is_empty() {
                let plain_args: Vec<baml_type::Ty> = iface_args
                    .iter()
                    .map(|arg| {
                        ClosedTy::try_from(arg).map_or(baml_type::Ty::Error, |c| c.to_plain())
                    })
                    .collect();
                let plain_pins: Vec<(Name, baml_type::Ty)> = validated
                    .iter()
                    .filter_map(|(name, ty)| {
                        ClosedTy::try_from(ty)
                            .ok()
                            .map(|c| (name.clone(), c.to_plain()))
                    })
                    .collect();
                if !plain_pins.is_empty() {
                    let lowered = baml_type::Ty::Interface(
                        iface_qtn.clone(),
                        plain_args.into(),
                        plain_pins.into(),
                    );
                    errors.extend(crate::lower::bound_binding_violations(self.db, &lowered));
                }
            }
            validated
        } else {
            raw_pins
        };
        crate::lower::complete_existential_pins(
            &iface_qtn,
            &meta.associated_types,
            &mut pins,
            Ty::error,
            |default, so_far| {
                let self_ty = Ty::intern(InferTy::Interface(
                    iface_qtn.clone(),
                    iface_args.clone().into(),
                    so_far.to_vec().into(),
                ));
                let mut bindings: FxHashMap<baml_type::ParamTy, Ty> = meta
                    .generic_params
                    .iter()
                    .cloned()
                    .zip(iface_args.iter().cloned())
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
            iface_qtn,
            iface_args.into(),
            pins.into(),
        )))
    }

    /// Re-checks generic-argument bounds for hole-carrying body annotations
    /// once the fulfillment fixpoint has solved their holes. Any hole that
    /// stayed unsolved maps back to `LoweringTy::Infer` (skipped by
    /// `type_generic_bound_errors`, already diagnosed as `CannotInferType`).
    pub(super) fn check_deferred_annotation_wf(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_annotation_wf);
        if deferred.is_empty() {
            return;
        }
        let owner_env = self.owner_wf_scope_env().clone();
        for DeferredAnnotationWf {
            type_ref,
            ty,
            extra_alias_checks,
            scoped_bounds,
        } in deferred
        {
            let env = if scoped_bounds.is_empty() {
                std::borrow::Cow::Borrowed(&owner_env)
            } else {
                let mut env = owner_env.clone();
                env.extend(scoped_bounds);
                std::borrow::Cow::Owned(env)
            };
            let mut reported = Vec::new();
            for (idx, check_ty) in std::iter::once(ty).chain(extra_alias_checks).enumerate() {
                let lowering_ty = ty_to_lowering_ty(&self.table.resolve_completely(&check_ty));
                for error in
                    crate::interfaces::type_generic_bound_errors(self.db, &env, &lowering_ty)
                {
                    if idx == 0 || !reported.contains(&error) {
                        reported.push(error.clone());
                        self.report(PendingDiag::AnnotWf { type_ref, error });
                    }
                }
            }
        }
    }

    /// The `process_user_written_ty` funnel (rust-analyzer's discipline):
    /// lowering is pure and emits var-less hole nodes for `_`; the inference
    /// side instantiates each hole as a fresh table variable, filled from
    /// context.
    pub(super) fn instantiate_holes(
        &mut self,
        ty: &baml_type::LoweringTy,
        at: BodyTypeRefId,
    ) -> Ty {
        self.ingest_lowered(ty, IngestHoles::Anchored(at))
    }

    /// The lowering→inference ingestion: intern the closed structure, and
    /// let the policy decide what each `_` hole becomes. Both policies mint
    /// a fresh table variable — they differ in whether the hole is legal
    /// (annotation positions record it in `hole_vars` for unsolved-hole
    /// reporting) or immediately diagnosed (expression positions, an
    /// unconditional E0147).
    pub(super) fn ingest_lowered(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        if let baml_type::LoweringTy::Infer = ty {
            return match policy {
                IngestHoles::Anchored(at) => {
                    let var_ty = self.table.new_var_ty();
                    if let InferTy::InferVar { var, .. } = var_ty.kind() {
                        self.hole_vars.push((*var, at));
                    }
                    var_ty
                }
                IngestHoles::ExprPosition(expr) => {
                    self.report(PendingDiag::ExprPositionHole { expr });
                    // The report above owns the class, whatever it merges
                    // into: nothing it leaves undetermined reports again.
                    let var_ty = self.table.new_var_ty();
                    self.table.taint_vars_in(&var_ty);
                    var_ty
                }
            };
        }
        match baml_type::Ty::try_from(ty) {
            // No holes below: the interned ingestion is total.
            Ok(closed) => Ty::from_plain(&closed),
            Err(_) => self.ingest_lowered_slow(ty, policy),
        }
    }

    /// The hole-carrying slow path of [`Self::ingest_lowered`]: rebuild the
    /// recursive shapes interned with each child re-ingested. Leaves never
    /// reach here (a leaf is closed, so the fast path takes it).
    pub(super) fn ingest_lowered_slow(
        &mut self,
        ty: &baml_type::LoweringTy,
        policy: IngestHoles,
    ) -> Ty {
        use baml_type::LoweringTy as LoweringTyShape;
        let kind = match ty {
            LoweringTyShape::List(inner) => InferTy::List(self.ingest_lowered(inner, policy)),
            LoweringTyShape::Map { key, value } => InferTy::Map {
                key: self.ingest_lowered(key, policy),
                value: self.ingest_lowered(value, policy),
            },
            LoweringTyShape::Union(members) => InferTy::Union(
                members
                    .iter()
                    .map(|member| self.ingest_lowered(member, policy))
                    .collect(),
            ),
            LoweringTyShape::Tuple(elements) => InferTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.ingest_lowered(element, policy))
                    .collect(),
            ),
            LoweringTyShape::Class(name, args) => InferTy::Class(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::GenericTypeAlias(name, args) => InferTy::GenericTypeAlias(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::Interface(name, args, pins) => InferTy::Interface(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
                pins.iter()
                    .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                    .collect(),
            ),
            LoweringTyShape::Function {
                params,
                ret,
                throws,
            } => InferTy::Function {
                params: params
                    .iter()
                    .map(|param| baml_type::interned::InferFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.ingest_lowered(&param.ty, policy),
                        mode: param.mode,
                    })
                    .collect(),
                ret: self.ingest_lowered(ret, policy),
                throws: self.ingest_lowered(throws, policy),
            },
            LoweringTyShape::Future(value, error) => InferTy::Future(
                self.ingest_lowered(value, policy),
                self.ingest_lowered(error, policy),
            ),
            LoweringTyShape::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => InferTy::AssociatedTypeProjection {
                base: self.ingest_lowered(base, policy),
                interface: baml_type::interned::InferInterface::new(
                    interface.name.clone(),
                    interface
                        .generics
                        .iter()
                        .map(|arg| self.ingest_lowered(arg, policy))
                        .collect(),
                    interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                        .collect(),
                ),
                member: member.clone(),
            },
            _ => unreachable!("closed leaves take the ingest fast path"),
        };
        Ty::intern(kind)
    }

    /// [`Self::instantiate_holes`] for EXPRESSION-position type arguments
    /// (turbofish, generic-apply values, upcast targets): a written `_`
    /// there is a hard E0147 outright - TIR's rule; expression positions
    /// have no annotation slot for inference to fill (`is Show<_>` /
    /// `.upcast<Show<_>>()` are ascriptions with no local source). The hole
    /// still instantiates as a fresh var so inference proceeds for
    /// RECOVERY, but the diagnostic is unconditional and immediate,
    /// never dependent on whether the var happens to solve.
    pub(super) fn reject_expr_position_holes(
        &mut self,
        ty: &baml_type::LoweringTy,
        at: ExprId,
    ) -> Ty {
        self.ingest_lowered(ty, IngestHoles::ExprPosition(at))
    }
}
