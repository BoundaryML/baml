//! `finish`: settling the table and writing the result.

use super::*;

impl<'db> InferenceContext<'db> {
    /// The endgame (S13 finalize): resolve bounded variables to fixpoint,
    /// drain the deferred residue, then FINALIZE every recorded type -
    /// substitute solutions, replace each surviving variable or hole with
    /// the Error sentinel LOCALLY (rust-analyzer's replace-with-error
    /// discipline, never poison-to-top; rulings 2/3 - the diagnostics land
    /// with S17), and re-canonicalize the unions that `union_of` left
    /// syntactic while variables were live. The invariant afterward: no
    /// `Infer` reaches the result.
    /// Records one member access's resolution (r-a's
    /// `write_method_resolution` family). A call's entry sits on the
    /// CALLEE expression; value reads sit on the accessing expression.
    pub(super) fn write_member_resolution(
        &mut self,
        expr: ExprId,
        resolution: MemberResolution<'db, Ty>,
    ) {
        self.result.member_resolutions.insert(expr, resolution);
    }

    /// Records a call's solved instantiation vector (raw; ground after
    /// writeback) with the owner-prefix split. The plan's two halves have
    /// two writers keyed by the same call id - type args at the
    /// instantiation site, bindings in `check_call_args` - the r-a shape
    /// of separate tables written where each decision is made, co-located
    /// in one struct.
    pub(super) fn write_call_type_args(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
    ) -> Vec<Ty> {
        self.write_call_type_args_with_skip(call, type_args, own_offset, 0)
    }

    pub(super) fn write_call_type_args_with_skip(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
        skip: usize,
    ) -> Vec<Ty> {
        let explicit = self
            .type_refs
            .expr_type_args
            .get(&call)
            .is_some_and(|args| args.len() > skip);
        let type_args = type_args.to_vec();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.type_args.clone_from(&type_args);
        plan.own_offset = own_offset;
        plan.explicit = explicit;
        type_args
    }

    /// Walks the MEMBER segments of a value-rooted path (everything after
    /// the base), returning the final type and one entry per member.
    /// Shared by the value road and the callee road; callers append their
    /// final segment when they resolve it differently (a callee's last
    /// member goes through `member_callee`) and then write the tables.
    pub(super) fn walk_path_members(
        &mut self,
        expr: ExprId,
        base_ty: Ty,
        members: &[baml_type::Name],
    ) -> (Ty, Vec<ResolvedPathSegment<'db, Ty>>) {
        let mut steps = Vec::with_capacity(members.len());
        let mut ty = base_ty;
        for member in members {
            let (next, resolution) = self.field_access_resolved(expr, &ty, member);
            steps.push(ResolvedPathSegment {
                ty: next.clone(),
                resolution,
            });
            ty = next;
        }
        (ty, steps)
    }

    /// Records the path `expr` as `members` accessed on `base`. A bare local
    /// records nothing: name resolution already says all there is.
    pub(super) fn write_resolved_path(
        &mut self,
        expr: ExprId,
        base: PathBase<'db>,
        base_ty: Ty,
        members: Vec<ResolvedPathSegment<'db, Ty>>,
    ) {
        match &base {
            PathBase::Local if members.is_empty() => return,
            PathBase::Local => {}
            PathBase::Global { segments, .. } => {
                debug_assert!(*segments >= 1, "a global is named by at least one segment");
            }
            PathBase::Variant { segments, .. } => {
                debug_assert!(
                    *segments >= 2,
                    "a variant is named by its enum and its own name"
                );
                debug_assert!(
                    !members.is_empty(),
                    "a path that ends at a variant resolves as a whole"
                );
            }
        }
        if let Some(last) = members.last().and_then(|step| step.resolution.clone()) {
            self.write_member_resolution(expr, last);
        }
        self.result.path_resolutions.insert(
            expr,
            ResolvedPath {
                base,
                base_ty,
                members,
            },
        );
    }

    pub(super) fn untyped_empty_container_ty(
        &mut self,
        expr: ExprId,
        make_container: impl FnOnce(Ty) -> Ty,
    ) -> Ty {
        let slot = self.table.new_var_ty_of(unify::VarPolicy::ContainerSlot);
        let InferTy::InferVar { var, .. } = slot.kind() else {
            unreachable!("a fresh establishment variable must be an inference type");
        };
        let var = *var;
        let containing_type = make_container(slot);
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeMustBeKnown {
                location: crate::diagnostics::DiagnosticLocation::Expr(expr),
                containing_type: containing_type.clone(),
            },
        );
        containing_type
    }

    pub(super) fn untyped_lambda_parameter_ty(
        &mut self,
        lambda: ExprId,
        parameter_index: usize,
        name: baml_type::Name,
    ) -> Ty {
        let ty = self.table.new_var_ty_of(unify::VarPolicy::LambdaParam);
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh lambda parameter variable must be an inference type");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            },
        );
        ty
    }

    /// Reports every registered variable still unsolved at finalize, once
    /// per class. A class the `Error` sentinel related to is a cascade of
    /// that error's own report and is skipped (`InferenceTable::is_tainted`).
    ///
    /// Origins are judged by rank, a lambda parameter first and a type
    /// parameter last, so a class with several origins gets the report that
    /// names what the user can annotate. (A lambda checked against an
    /// expected parameter type takes that type's class and has no origin of
    /// its own: `apply((x) -> { x })` reports the call's `T`.)
    pub(super) fn take_unresolved_infer_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let origins: Vec<(baml_type::interned::InferVar, InferVarOrigin)> =
            std::mem::take(&mut self.journals.infer_var_origins)
                .into_iter()
                .collect();
        let mut diagnostics = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                crate::diagnostics::DiagnosticLocation::LambdaParameter(*lambda, *parameter_index),
                crate::diagnostics::TirTypeError::CannotInferLambdaParamType {
                    param_name: name.clone(),
                },
            ));
        }
        for (var, origin) in &origins {
            let InferVarOrigin::TypeMustBeKnown {
                location,
                containing_type,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            let full_type = self.table.resolve_completely(containing_type);
            if full_type.has_error() {
                continue;
            }
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                location.clone(),
                crate::diagnostics::TirTypeError::TypeMustBeKnown {
                    full_type: self.plain_finalized(&full_type),
                },
            ));
        }
        // One site may instantiate a parameter more than once (the typing
        // drive and a re-check both read the signature), so the slot is
        // determined iff ANY instantiation of that parameter at the site
        // solved, and one report covers the `(site, parameter)` pair. The
        // key is the parameter's identity, never its spelling.
        let mut by_site: Vec<(
            ExprId,
            baml_type::ParamTy,
            Option<Vec<baml_type::interned::InferVar>>,
        )> = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::TypeParameter { site, param, .. } = origin else {
                continue;
            };
            let root = self.unsolved_undiagnosed_root(*var);
            match by_site
                .iter_mut()
                .find(|(seen_site, seen_param, _)| seen_site == site && seen_param == param)
            {
                Some((_, _, roots)) => match (roots.as_mut(), root) {
                    (Some(roots), Some(root)) => roots.push(root),
                    (_, None) => *roots = None,
                    (None, Some(_)) => {}
                },
                None => by_site.push((*site, param.clone(), root.map(|root| vec![root]))),
            }
        }
        for (site, param, roots) in by_site {
            let name = param.name().clone();
            let Some(roots) = roots else {
                continue;
            };
            let conflict = roots
                .first()
                .and_then(|root| self.conflicting_lower_bounds(*root));
            if roots
                .iter()
                .all(|root| self.diagnosed_infer_vars.contains(root))
            {
                continue;
            }
            self.diagnosed_infer_vars.extend(roots);
            let error = match conflict {
                Some((first, second)) => {
                    crate::diagnostics::TirTypeError::ConflictingTypeArguments {
                        name,
                        first: self.plain_finalized(&first),
                        second: self.plain_finalized(&second),
                    }
                }
                None => crate::diagnostics::TirTypeError::CannotInferTypeParameter { name },
            };
            diagnostics.push((crate::diagnostics::DiagnosticLocation::Expr(site), error));
        }
        diagnostics
    }

    /// Every type mismatch that will report owns the open classes of its two
    /// sides: a slot whose only evidence was the failed relation is that
    /// report's cascade, not a "cannot infer" of its own (`unbox(1)` for
    /// `unbox<T>(b: Box<T>)` is one mismatch). Judged on the same predicate
    /// the finalize filter applies - solving is complete here, so the
    /// finalized types are the ones the filter will see - and a mismatch the
    /// filter drops owns nothing.
    pub(super) fn taint_classes_owned_by_mismatches(&mut self) {
        let direct: Vec<(Ty, Ty)> = self.result.type_mismatches.values().cloned().collect();
        let provisional: Vec<(Ty, Ty)> = self
            .journals
            .provisional_checks
            .iter()
            .map(|(_, expected, actual)| (expected.clone(), actual.clone()))
            .collect();
        for (expected, actual) in direct {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if !self.direct_mismatch_holds(&finalized_expected, &finalized_actual) {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
        for (expected, actual) in provisional {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if finalized_expected.has_error()
                || finalized_actual.has_error()
                || self.cached_subtype(&finalized_actual, &finalized_expected)
            {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
    }

    /// Whether a recorded mismatch, judged on its finalized sides, is a
    /// report of its own: neither side IS the error sentinel (that is a
    /// cascade of a reported failure - rustc's `tainted_by_errors`; an
    /// `Error` leaf inside a structural head is still a real head
    /// mismatch), and the relation fails in the finalized world (a check
    /// can fail mid-inference on variables later resolution satisfies).
    pub(super) fn direct_mismatch_holds(&self, expected: &Ty, actual: &Ty) -> bool {
        !matches!(expected.kind(), InferTy::Error)
            && !matches!(actual.kind(), InferTy::Error)
            && !self.cached_subtype(actual, expected)
    }

    /// A generic function VALUE whose own arguments stay open is reported
    /// as the unspecialized value (`GenericFunctionValueNotSpecialized`,
    /// which names the fix): it reports exactly when its evidence still
    /// names an open class, so it owns those classes, and neither an origin
    /// nor the backstop reports them a second time.
    pub(super) fn taint_classes_owned_by_value_reports(&mut self) {
        let evidence: Vec<Ty> = self
            .journals
            .pending_diags
            .iter()
            .filter_map(|pending| match pending {
                PendingDiag::GenericFunctionValueNotSpecialized {
                    inference_evidence, ..
                } => Some(inference_evidence.iter().cloned()),
                _ => None,
            })
            .flatten()
            .collect();
        for ty in evidence {
            self.table.taint_vars_in(&ty);
        }
    }

    /// The quiescence fallback for a value class whose evidence CONFLICTS -
    /// ground lower bounds with no common candidate (BAML builds no union
    /// join from evidence) - but whose demands admit every one of them: the
    /// minimum upper is the solution the expectation pins (`let r: int |
    /// string = pick(1, "s")`). A tier of the fulfillment loop that runs
    /// only at quiescence, so it decides nothing inference could still
    /// decide; the loop then re-runs every goal against the decision (an
    /// operator on the class, a bound on it), which is what checks it.
    /// Returns whether any class was decided. In variable order: the order
    /// classes are decided in must not depend on the bound ledger's hash
    /// order.
    pub(super) fn solve_conflicting_classes_from_their_demand(&mut self) -> bool {
        let mut classes = self.table.unsolved_bounded_vars();
        classes.sort_by_key(|(var, _)| var.index());
        let mut progressed = false;
        for (var, bounds) in classes {
            if self.solve_conflicting_class_from_its_demand(var, &bounds) {
                progressed = true;
            }
        }
        progressed
    }

    /// The open classes the effect default must leave open: those holding
    /// a slot the program must determine (a value-position type parameter,
    /// `InferVarOrigin::TypeParameter` with `effect: false`). Invariance can
    /// tie such a slot to an effect class (`takebox(mkbox(), null)` unifies
    /// `mkbox`'s `E` with `takebox`'s `V` through `Box<() -> int throws _>`),
    /// and the class then takes the effect policy; it is still the value
    /// slot's class, and with no evidence it reports rather than defaults.
    pub(super) fn effect_default_keep_open(&mut self) -> Vec<baml_type::interned::InferVar> {
        let value_slots: Vec<baml_type::interned::InferVar> = self
            .journals
            .infer_var_origins
            .iter()
            .filter_map(|(var, origin)| match origin {
                InferVarOrigin::TypeParameter { effect: false, .. } => Some(*var),
                InferVarOrigin::TypeParameter { effect: true, .. }
                | InferVarOrigin::TypeMustBeKnown { .. }
                | InferVarOrigin::LambdaParameter { .. } => None,
            })
            .collect();
        let mut roots = Vec::new();
        for var in value_slots {
            if let Some(root) = self.table.unsolved_root_var(var)
                && !roots.contains(&root)
            {
                roots.push(root);
            }
        }
        roots
    }

    /// One class of [`Self::solve_conflicting_classes_from_their_demand`];
    /// whether it was solved.
    pub(super) fn solve_conflicting_class_from_its_demand(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        if self.table.is_solved(var)
            || self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value)
        {
            return false;
        }
        let ground = |this: &mut Self, bounds: &[unify::Bound]| -> Option<Vec<Ty>> {
            bounds
                .iter()
                .map(|bound| this.table.resolve_completely(&bound.ty))
                .map(|ty| (!ty.has_infer() && !ty.has_error()).then_some(ty))
                .collect()
        };
        let Some(lowers) = ground(self, &bounds.lowers) else {
            return false;
        };
        let Some(uppers) = ground(self, &bounds.uppers) else {
            return false;
        };
        let uppers: Vec<Ty> = uppers
            .into_iter()
            .filter(|upper| !matches!(upper.kind(), InferTy::Unknown))
            .collect();
        if lowers.len() < 2 || uppers.is_empty() || self.lowers_join(&lowers, &[]).is_some() {
            return false;
        }
        let Some(minimum) = uppers
            .iter()
            .find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            })
            .cloned()
        else {
            return false;
        };
        if !lowers
            .iter()
            .all(|lower| self.cached_subtype(lower, &minimum))
        {
            return false;
        }
        self.table.solve(var, minimum);
        true
    }

    /// Two ground lower bounds of `root`'s class with no common candidate,
    /// when its evidence conflicts rather than being absent.
    pub(super) fn conflicting_lower_bounds(
        &mut self,
        root: baml_type::interned::InferVar,
    ) -> Option<(Ty, Ty)> {
        let bounds = self.table.var_bounds(root);
        let mut lowers: Vec<Ty> = Vec::new();
        for bound in &bounds.lowers {
            let ty = self.table.resolve_completely(&bound.ty);
            if ty.has_infer() || ty.has_error() {
                continue;
            }
            let ty = self.widen_fresh(&ty);
            if !lowers.contains(&ty) {
                lowers.push(ty);
            }
        }
        if lowers.len() < 2 || self.lowers_join(&lowers, &[]).is_some() {
            return None;
        }
        Some((lowers[0].clone(), lowers[1].clone()))
    }

    /// rustc's writeback E0282, as the backstop behind the registered
    /// origins: a class no origin spoke for that is still open where the
    /// body's types are recorded owes "type annotations needed" at the
    /// first expression (or pattern) whose type carries it. Nothing may
    /// reach `erase_infer` undiagnosed - that erasure fills `Error`, which
    /// promises a report was made.
    /// A `_` hole that never solved reports E0147 at the hole (rustc's
    /// E0282), judged before every other "cannot infer" report so they see
    /// its classes as owned. One WRITTEN hole may instantiate several times
    /// (the typing drive and the pattern walk both lower the same
    /// ascription), so instantiations group by their source anchor: the hole
    /// is solved iff ANY of its instantiations solved (whichever one the
    /// checking demand flowed through carries the answer), and one report
    /// covers the anchor. Every class an instantiation leaves open is owned
    /// by its anchor's verdict - the report, or the instantiation that
    /// solved - so none of them reports again.
    pub(super) fn take_unsolved_hole_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let mut by_anchor: Vec<(HoleAnchor, bool)> = Vec::new();
        for (var, at) in std::mem::take(&mut self.hole_vars) {
            let resolved = self.table.resolve_completely(&Ty::infer_var(var));
            let open_roots = self.table.open_roots_in(&resolved);
            let solved = open_roots.is_empty();
            self.diagnosed_infer_vars.extend(open_roots);
            match by_anchor.iter_mut().find(|(seen, _)| *seen == at) {
                Some((_, any_solved)) => *any_solved |= solved,
                None => by_anchor.push((at, solved)),
            }
        }
        by_anchor
            .into_iter()
            .filter(|&(_, any_solved)| !any_solved)
            .map(|(at, _)| {
                let location = match at {
                    HoleAnchor::TypeRef(type_ref) => {
                        crate::diagnostics::DiagnosticLocation::BodyTypeRef(type_ref)
                    }
                };
                (location, crate::diagnostics::TirTypeError::CannotInferType)
            })
            .collect()
    }

    pub(super) fn take_writeback_backstop_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let sites: Vec<(crate::diagnostics::DiagnosticLocation, Ty)> = self
            .result
            .recorded_types()
            .into_iter()
            .filter(|(_, ty)| ty.has_infer())
            .filter_map(|(site, ty)| {
                // The owner's thrown type is assembled after this, from the
                // contributions the recorded expressions carry.
                debug_assert!(
                    site.location().is_some(),
                    "only a site with a location carries an open class here: {site:?}"
                );
                Some((site.location()?, ty.clone()))
            })
            .collect();
        let mut diagnostics = Vec::new();
        for (location, ty) in sites {
            let resolved = self.table.resolve_completely(&ty);
            let mut owed = false;
            for root in self.table.open_roots_in(&resolved) {
                if let Some(root) = self.unsolved_undiagnosed_root(root) {
                    self.diagnosed_infer_vars.insert(root);
                    owed = true;
                }
            }
            if owed {
                diagnostics.push((
                    location,
                    crate::diagnostics::TirTypeError::TypeMustBeKnown {
                        full_type: self.plain_finalized(&resolved),
                    },
                ));
            }
        }
        diagnostics
    }

    /// Whether `ty` names open classes and another report owns every one
    /// of them (they are tainted): what it leaves undetermined is that
    /// report's cascade.
    pub(super) fn open_classes_owned(&mut self, ty: &Ty) -> bool {
        let roots = self.table.open_roots_in(ty);
        !roots.is_empty() && roots.iter().all(|&root| self.table.is_tainted(root))
    }

    /// The class `var` belongs to when it still owes a report: unsolved,
    /// not tainted by the `Error` sentinel, and not yet reported on.
    pub(super) fn unsolved_undiagnosed_root(
        &mut self,
        var: baml_type::interned::InferVar,
    ) -> Option<baml_type::interned::InferVar> {
        let root = self.table.unsolved_root_var(var)?;
        if self.table.is_tainted(root) || self.diagnosed_infer_vars.contains(&root) {
            return None;
        }
        Some(root)
    }

    pub(super) fn finish(mut self, body: Option<&ExprBody>) -> InferenceResult<'db> {
        // The fulfillment fixpoint: solve what FULL bounds determine,
        // attempt obligations, re-drive the deferred residue, repeat
        // while any side progresses (rustc re-runs stalled obligations
        // until quiescent - the deferred subs are our stalled goals).
        // Only at QUIESCENCE does the ground-subset tier commit classes
        // from partial bounds (rustc's fallback placement): it stays the
        // operator-deadlock breaker without deciding a var whose
        // deferred lowers mention a sibling that was still solvable.
        loop {
            let solved = self.resolve_bounded_vars(SolveTier::Ground);
            let replayed = self.replay_solved_class_bounds();
            let obligations = self.discharge_obligations_once();
            let subs = self.drain_deferred_subs();
            if solved || replayed || obligations || subs {
                continue;
            }
            if self.resolve_bounded_vars(SolveTier::GroundSubset) {
                continue;
            }
            // Preserve the historical string default only when an empty
            // map's key has no evidence from any use.
            let mut defaulted = false;
            if let Some(body) = body {
                for (expr, node) in body.exprs.iter() {
                    if !matches!(node, Expr::Map { members } if members.is_empty()) {
                        continue;
                    }
                    let Some(ty) = self.result.type_of_expr.get(&expr) else {
                        continue;
                    };
                    let ty = self.table.resolve_completely(ty);
                    let InferTy::Map { key, .. } = ty.kind() else {
                        continue;
                    };
                    let InferTy::InferVar { var, .. } = key.kind() else {
                        continue;
                    };
                    let bounds = self.table.var_bounds(*var);
                    if bounds.lowers.is_empty() && bounds.uppers.is_empty() {
                        defaulted |= self.table.unify(key, &Ty::string()).is_ok();
                    }
                }
            }
            if defaulted {
                continue;
            }
            // Quiescence fallbacks, each a tier the loop re-runs fulfillment
            // after (rustc runs fallback, then fulfillment again): a goal
            // stalled on a class one of them decides is attempted against
            // the decision, never dropped. First the expected-type decision
            // for a value class with conflicting evidence; then BAML's only
            // defaulting rule, an unconstrained EFFECT is `never` (a value
            // variable erases to Error instead - ruling 2).
            if self.solve_conflicting_classes_from_their_demand() {
                continue;
            }
            let keep_open = self.effect_default_keep_open();
            if self.table.default_unsolved_effects_to_never(&keep_open) {
                continue;
            }
            break;
        }
        self.report_contradictory_bounds();
        // Quiescence: a residue pair still open on BOTH sides can never
        // be decided by more solving. Skolemize the unsolved vars (rigid
        // placeholders - the leak-check discipline) and judge: a pair no
        // substitution could satisfy is a definite mismatch, reported at
        // the expr that deposited it (`let m = []; m = {}` - the heads
        // clash whatever the elements become). A pair a substitution
        // COULD satisfy passes the skolem judgment too (rigid vars are
        // opaque, so only head-level impossibility fails), keeping this
        // report-only. Projection pairs stay undecidable (their bases
        // never resolved) and drop, as do anchorless VarBounds flushes.
        for (actual, expected, anchor) in std::mem::take(&mut self.journals.deferred_subs) {
            let Some(anchor) = anchor else { continue };
            let actual = self.table.resolve_completely(&actual);
            let expected = self.table.resolve_completely(&expected);
            if actual.has_projection()
                || expected.has_projection()
                || actual.has_error()
                || expected.has_error()
            {
                continue;
            }
            let judged_actual = skolemize_infer(&actual);
            let judged_expected = skolemize_infer(&expected);
            if !self.cached_subtype(&judged_actual, &judged_expected) {
                self.result
                    .type_mismatches
                    .entry(anchor)
                    .or_insert((expected, actual));
            }
        }
        self.settle_stalled_obligations();
        self.check_deferred_annotation_wf();
        // An escape refused on a road with no anchor after its block had
        // closed (a pattern walk's deposit resolved late) has no block
        // tail left to report at; the body is the last enclosing scope.
        if let Some(root) = self.body_root {
            for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
                self.report_scoped_type_escape(
                    root,
                    &param,
                    &value,
                    ScopedTypeEscapeKind::Inferred,
                );
            }
        }
        debug_assert!(
            self.journals.anchorless_escapes.is_empty(),
            "every refused escape is reported: at its block's tail when the \
             binding closes, and at the body root for one refused after that"
        );
        self.taint_classes_owned_by_mismatches();
        self.taint_classes_owned_by_value_reports();
        let mut unresolved_infer_diagnostics = self.take_unsolved_hole_diagnostics();
        unresolved_infer_diagnostics.extend(self.take_unresolved_infer_diagnostics());
        unresolved_infer_diagnostics.extend(self.take_writeback_backstop_diagnostics());
        let owner_clause = self.throws_channels[0].clause.clone();
        let throws = match owner_clause {
            // A closed clause IS the surface (declared wins, rule 1),
            // VERBATIM - the written member order is render fidelity
            // (ruling 3's record-what-the-user-wrote), so no finalize
            // pass here; the sweep proved canonical reordering breaks
            // agreement on the written surface.
            ThrowsClause::Closed(declared) => declared,
            // Open or omitted: the inferred set, with an open clause's
            // named part joining the union (spec rule 3 - callers see
            // declared + inferred).
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => {
                let declared = match owner_clause {
                    ThrowsClause::Open { named } => Some(named),
                    ThrowsClause::Inferred | ThrowsClause::Closed(_) => None,
                };
                let contributions = self.throws_channels[0].contributions.clone();
                // Every block has closed: a contribution still typed by a
                // scoped binding would be published as the owner's surface.
                let contributions = self.drop_escaping_effects(contributions, declared.as_ref());
                // A contribution typed by the sentinel stays in the set: the
                // body's throw set is not determined, and `never` would claim
                // it throws nothing.
                let mut resolved: Vec<Ty> = contributions
                    .iter()
                    .map(|(_, ty)| self.finalize_ty(ty).into_ty())
                    .collect();
                self.result.unknown_throws_param =
                    self.sole_unknown_throws_param(&contributions, &resolved);
                if let Some(named) = declared {
                    resolved.push(named);
                }
                if resolved.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&resolved)
                }
            }
        };
        // Interface default methods declare a throws contract for all overriding
        // implementors (e.g. `throws Self.Error` on a no-op visitor hook). Their
        // default body does not have to exercise every declared error type —
        // only illegal panic types are checked in `lower.rs`.
        let is_interface_default_method = self.owner_function().is_some_and(|function| {
            matches!(
                baml_compiler2_hir::item_data::method_owner(self.db, function),
                Some(baml_compiler2_hir::item_data::MethodOwner::Interface(_))
            )
        });
        if !is_interface_default_method
            && let ThrowsClause::Closed(declared) = self.throws_channels[0].clause.clone()
            && let Some(root) = self.body_root
        {
            self.throws_contracts.push(ThrowsContract {
                declared,
                contributions: std::mem::take(&mut self.throws_channels[0].contributions),
                at: root,
            });
        }
        for contract in std::mem::take(&mut self.throws_contracts) {
            self.judge_throws_contract_coverage(contract);
        }
        let mut result = std::mem::take(&mut self.result);
        result.throws = throws;
        for ty in result
            .type_of_expr
            .values_mut()
            .chain(result.type_of_pat.values_mut())
            .chain(result.present_types.values_mut())
        {
            *ty = self.finalize_ty(ty).into_ty();
        }
        // Truthiness decisions deferred past the fixpoint (B-1563): a
        // condition still carrying an inference variable at check time
        // decides here, on its FINAL type, so `if (identity(0))` records
        // the same coercion `if (0)` does.
        self.decide_deferred_conditions(&mut result);
        // Provisional checks re-judge now that their expectations solved:
        // a definite failure joins the mismatch table (first writer per
        // expr wins - a direct mismatch is the better message).
        for (expr, expected, actual) in std::mem::take(&mut self.journals.provisional_checks) {
            let expected = self.finalize_ty(&expected).into_ty();
            let actual = self.finalize_ty(&actual).into_ty();
            if expected.has_error() || actual.has_error() || self.cached_subtype(&actual, &expected)
            {
                continue;
            }
            result
                .type_mismatches
                .entry(expr)
                .or_insert((expected, actual));
        }
        for (expected, actual) in result.type_mismatches.values_mut() {
            *expected = self.finalize_ty(expected).into_ty();
            *actual = self.finalize_ty(actual).into_ty();
        }
        // S17: materialize the user-facing diagnostics - the finalized
        // mismatch table plus the pendings, in the shared vocabulary with
        // PLAIN payload types. Sorted by anchor for determinism (the
        // check layer re-sorts globally by span).
        {
            use crate::diagnostics::{
                DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError,
            };
            let mut diags: Vec<TirDiagnostic<'db>> = Vec::new();
            for (location, error) in unresolved_infer_diagnostics {
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: location,
                    related: Vec::new(),
                });
            }
            // Expressions with a nominal does-not-implement verdict, keyed
            // by the interface that failed: a mismatch there AGAINST THAT
            // INTERFACE is the same fault restated through subtyping (an
            // argument's provisional check re-judged once its expectation
            // solved), and the verdict is the precise report. Keyed by the
            // anchor alone it also swallows a mismatch against a DIFFERENT
            // interface at the same span - a second fault nothing else
            // reports, which the user would only meet after fixing the first.
            let not_implemented_at: rustc_hash::FxHashSet<(ExprId, baml_type::DeclName)> = self
                .journals
                .pending_diags
                .iter()
                .filter_map(|pending| match pending {
                    PendingDiag::DoesNotImplement {
                        expr, interface, ..
                    } => match interface.kind() {
                        InferTy::Interface(name, ..) => Some((*expr, name.clone())),
                        // Every push site builds this from an interface
                        // existential; nothing else can be the subject of a
                        // does-not-implement verdict.
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            for (&expr, (expected, actual)) in &result.type_mismatches {
                if !self.direct_mismatch_holds(expected, actual) {
                    continue;
                }
                if let InferTy::Interface(name, ..) = expected.kind()
                    && not_implemented_at.contains(&(expr, name.clone()))
                {
                    continue;
                }
                // A value where only the unit type is admitted reports at
                // the expression that produces it, with its remedy.
                if let Some(&(tail, context)) = self.unit_positions.get(&expr)
                    && self.cached_equivalent(expected, &Ty::null())
                {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::UnitExpected {
                            context,
                            found: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(tail),
                        related: Vec::new(),
                    });
                    continue;
                }
                // A spread operand's mismatch compares what the operand
                // contributes (its element, key or value type) with the
                // literal's slot, and says so.
                if let Some(&container) = self.spread_sites.get(&expr) {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::SpreadTypeMismatch {
                            container,
                            expected: self.materialize_ty(expected),
                            got: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(expr),
                        related: Vec::new(),
                    });
                    continue;
                }
                // The for-desugar's iterability failure reads as its own
                // message (TIR's NotIterable), not a raw interface mismatch.
                let error = match expected.kind() {
                    InferTy::Interface(qtn, _, _)
                        if self.lang().is(baml_base::LangPackage::Baml, qtn.root())
                            && qtn.namespace().len() == 1
                            && qtn.namespace()[0].as_str() == "iter"
                            && qtn.name().as_str() == "Iterable" =>
                    {
                        TirTypeError::NotIterable {
                            ty: self.materialize_ty(actual),
                        }
                    }
                    // BEP-044 wf3 #G18: a value that ALMOST implements an
                    // expected interface through a blanket `implements`
                    // rule - the implementor shape matches but a generic
                    // bound fails - names the unsatisfied bound (rustc's
                    // obligation-cause refinement of a fulfillment error)
                    // rather than a bare mismatch.
                    InferTy::Interface(..) => {
                        match self.first_failing_blanket_bound(actual, expected) {
                            Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                value_type: self.materialize_ty(actual),
                                bound,
                            },
                            None => TirTypeError::TypeMismatch {
                                expected: self.materialize_ty(expected),
                                got: self.materialize_ty(actual),
                            },
                        }
                    }
                    _ => TirTypeError::TypeMismatch {
                        expected: self.materialize_ty(expected),
                        got: self.materialize_ty(actual),
                    },
                };
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                });
            }
            // One implicit unit can fail both its join and its expectation;
            // it reports once.
            let mut reported_units: Vec<DiagnosticLocation> = Vec::new();
            for pending in std::mem::take(&mut self.journals.pending_diags) {
                let mut unreachable_is_warning = false;
                let mut related = Vec::new();
                let (error, expr) = match pending {
                    PendingDiag::NonExhaustiveMatch {
                        expr,
                        scrutinee,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveMatch {
                            scrutinee_type: self.plain_finalized(&scrutinee),
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::NonExhaustiveCatchAll {
                        expr,
                        keyword,
                        caught,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveCatchAll {
                            keyword,
                            caught_type: caught,
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::UnreachableArm { expr, warning } => {
                        unreachable_is_warning = warning;
                        (TirTypeError::UnreachableArm, expr)
                    }
                    PendingDiag::MissingNamedArg { expr, name } => {
                        (TirTypeError::MissingRequiredArgument { name }, expr)
                    }
                    PendingDiag::PositionalDefaultedArg { expr, name } => (
                        TirTypeError::DefaultedParamPassedPositionally { name },
                        expr,
                    ),
                    PendingDiag::UnresolvedCtor {
                        expr,
                        name,
                        suggestions,
                    } => (TirTypeError::UnresolvedType { name, suggestions }, expr),
                    PendingDiag::ConstructedTypeParameter { expr, name } => {
                        (TirTypeError::ConstructedTypeParameter { name }, expr)
                    }
                    PendingDiag::AliasNotConstructible {
                        expr,
                        name,
                        denotes,
                    } => (TirTypeError::CannotConstructAlias { name, denotes }, expr),
                    PendingDiag::AliasTakesNoTypeArgs { expr, name, got } => (
                        TirTypeError::WrongNumberOfTypeArgs {
                            type_name: name,
                            expected: 0,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::FunctionFieldNeedsParens { expr } => {
                        (TirTypeError::FunctionFieldNeedsParens, expr)
                    }
                    PendingDiag::ExplicitCleanupCall { expr } => {
                        (TirTypeError::ExplicitCleanupCall, expr)
                    }
                    PendingDiag::TupleElementAssign { expr } => {
                        (TirTypeError::TupleElementNotAssignable, expr)
                    }
                    PendingDiag::TupleIndexOutOfRange {
                        expr,
                        index,
                        tuple,
                        variant,
                    } => (
                        TirTypeError::TupleIndexOutOfRange {
                            index,
                            tuple: self.plain_finalized(&tuple),
                            variant: variant.map(|variant| self.plain_finalized(&variant)),
                        },
                        expr,
                    ),
                    PendingDiag::PositionalAfterNamed { expr } => {
                        (TirTypeError::PositionalArgumentAfterNamed, expr)
                    }
                    PendingDiag::DuplicateNamedArg { expr, name } => {
                        (TirTypeError::DuplicateNamedArgument { name }, expr)
                    }
                    PendingDiag::UnresolvedName {
                        expr,
                        name,
                        suggestions,
                    } => (TirTypeError::UnresolvedName { name, suggestions }, expr),
                    PendingDiag::ItemShadowsPackage { expr, name } => {
                        (TirTypeError::ItemShadowsPackage { name }, expr)
                    }
                    PendingDiag::UnresolvedMember { expr, base, member } => (
                        TirTypeError::UnresolvedMember {
                            base_type: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::ReceiverTypeMustBeKnown { expr, member } => {
                        (TirTypeError::ReceiverTypeMustBeKnown { member }, expr)
                    }
                    PendingDiag::AnnotWf { type_ref, error } => {
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::TaggedTagInvalid {
                        at,
                        name,
                        func,
                        kind,
                    } => {
                        let (error, note) = match kind {
                            TaggedTagIssue::NotAFunction => {
                                (TirTypeError::TaggedTagNotAFunction { name }, None)
                            }
                            TaggedTagIssue::NotMarked => (
                                TirTypeError::TaggedTagNotMarked { name },
                                Some(
                                    "add a `//baml:tagged_string` marker comment above this function",
                                ),
                            ),
                            TaggedTagIssue::BadBodyParam => (
                                TirTypeError::TaggedTagBadBodyParam { name },
                                Some(
                                    "the first parameter must be `body: (...) -> baml.TaggedString`",
                                ),
                            ),
                        };
                        let related = match (func, note) {
                            (Some(func), Some(note)) => vec![crate::diagnostics::RelatedNote::new(
                                crate::diagnostics::RelatedLocation::Item(
                                    baml_compiler2_hir::contributions::Definition::Function(func),
                                ),
                                note,
                            )],
                            _ => Vec::new(),
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related,
                        });
                        continue;
                    }
                    PendingDiag::ExprPositionHole { expr } => (TirTypeError::CannotInferType, expr),
                    PendingDiag::AmbiguousMember {
                        expr,
                        base,
                        member,
                        sources,
                        is_field,
                        includes_inherent,
                    } => {
                        let receiver = baml_type::Name::new(
                            self.plain_finalized(&base).spell(&self.viewpoint()),
                        );
                        let sources: Vec<String> = sources
                            .iter()
                            .map(|iface| self.qualified_interface_display(iface))
                            .collect();
                        let err = if is_field {
                            TirTypeError::AmbiguousInterfaceField {
                                class_name: receiver,
                                field_name: member,
                                sources: sources.iter().map(baml_type::Name::new).collect(),
                            }
                        } else {
                            TirTypeError::AmbiguousInterfaceMethod {
                                class_name: receiver,
                                method_name: member,
                                sources,
                                includes_inherent,
                            }
                        };
                        (err, expr)
                    }
                    PendingDiag::FieldRequiresProjection {
                        expr,
                        base,
                        member,
                        interface,
                    } => (
                        TirTypeError::InterfaceFieldRequiresProjection {
                            class_name: baml_type::Name::new(
                                self.plain_finalized(&base).spell(&self.viewpoint()),
                            ),
                            field_name: member,
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                        },
                        expr,
                    ),
                    PendingDiag::SelfRestrictedMember {
                        expr,
                        interface,
                        member,
                        position,
                    } => (
                        TirTypeError::InvalidSelfCallThroughInterface {
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                            method_name: member,
                            position,
                        },
                        expr,
                    ),
                    PendingDiag::UnionNoCommonInterface { expr, base, member } => (
                        TirTypeError::UnionMemberNoCommonInterface {
                            union: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::UnionAssociatedTypeConflict {
                        expr,
                        base,
                        member,
                        is_method,
                        types,
                    } => (
                        TirTypeError::UnionMemberAssociatedTypeConflict {
                            union: self.plain_finalized(&base),
                            member,
                            is_method,
                            types: types.iter().map(|ty| self.plain_finalized(ty)).collect(),
                        },
                        expr,
                    ),
                    PendingDiag::BoundedArgNotConcrete {
                        expr,
                        arg,
                        bound,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        (
                            TirTypeError::BoundedTypeArgNotConcrete {
                                arg: self.plain_finalized(&arg),
                                bound: Box::new([self.materialize_interface(&bound)]),
                            },
                            expr,
                        )
                    }
                    PendingDiag::InterfaceFieldInConstruction {
                        object,
                        name,
                        class_field,
                    } => (
                        TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                            field_name: name,
                            qualified_name: class_field,
                        },
                        object,
                    ),
                    PendingDiag::QualifierNotInterface { expr, target } => (
                        TirTypeError::InvalidInterfaceUpcastTarget {
                            target: self.plain_finalized(&target),
                        },
                        expr,
                    ),
                    PendingDiag::DoesNotImplement {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        // A value that ALMOST implements the interface
                        // through a blanket `implements` rule - the
                        // implementor shape matches but a generic bound
                        // fails - names the unsatisfied bound (rustc's
                        // obligation-cause refinement of a fulfillment
                        // error) rather than the bare verdict (BEP-044
                        // wf3 #G18).
                        let value = self.finalize_ty(&value);
                        let interface = self.finalize_ty(&interface);
                        // The for-desugar's iterability goal reads as its
                        // own message, keyed on the interface as rustc's
                        // `on_unimplemented` is on the trait.
                        let iterable =
                            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable");
                        let error = if let InferTy::Interface(name, ..) = interface.kind()
                            && iterable.as_ref() == Some(name)
                        {
                            TirTypeError::NotIterable {
                                ty: value.to_plain(),
                            }
                        } else {
                            match self.first_failing_blanket_bound(value.as_ty(), interface.as_ty())
                            {
                                Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                    value_type: value.to_plain(),
                                    bound,
                                },
                                None => TirTypeError::TypeDoesNotImplementInterface {
                                    value_type: value.to_plain(),
                                    interface: interface.to_plain(),
                                },
                            }
                        };
                        (error, expr)
                    }
                    PendingDiag::AmbiguousImplementation {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        (
                            TirTypeError::AmbiguousImplementation {
                                value_type: self.plain_finalized(&value),
                                interface: self.plain_finalized(&interface),
                            },
                            expr,
                        )
                    }
                    PendingDiag::WrongTypeArgArity {
                        expr,
                        callee,
                        expected,
                        got,
                    } => (
                        TirTypeError::WrongTypeArgArity {
                            callee_name: callee,
                            expected,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::GenericFunctionValueNotSpecialized {
                        expr,
                        name,
                        reference,
                        inference_evidence,
                        specialization_args,
                        unconditional,
                        had_expected_type,
                        generic_params,
                        binding_name,
                        function_shape,
                        annotation_ty,
                        specialization_example_is_safe,
                        specialization_syntax_available,
                    } => {
                        let has_unresolved_user_arg = inference_evidence
                            .iter()
                            .any(|arg| self.finalize_ty(arg).has_error());
                        if !unconditional && !has_unresolved_user_arg {
                            continue;
                        }
                        let specialization_example =
                            if specialization_example_is_safe && specialization_syntax_available {
                                let mut args = Vec::with_capacity(generic_params.len());
                                if let Some(specialization_args) = specialization_args {
                                    for arg in &specialization_args {
                                        let finalized = self.finalize_ty(arg);
                                        args.push(
                                            rendered_plain(&diagnostic_example_ty(&finalized))
                                                .spell(&self.viewpoint()),
                                        );
                                    }
                                } else {
                                    args.resize(generic_params.len(), "int".to_string());
                                }
                                Some(args.join(", "))
                            } else {
                                None
                            };
                        // Insertable source: an example naming a package this
                        // package cannot spell is no example.
                        let annotation_example = annotation_ty.and_then(|ty| {
                            let finalized = self.finalize_ty(&ty);
                            self.viewpoint()
                                .source_text(&rendered_plain(&diagnostic_example_ty(&finalized)))
                                .ok()
                        });
                        (
                            TirTypeError::GenericFunctionValueNotSpecialized {
                                name,
                                reference,
                                had_expected_type,
                                generic_params,
                                binding_name,
                                function_shape,
                                annotation_example,
                                specialization_example,
                                specialization_syntax_available,
                            },
                            expr,
                        )
                    }
                    PendingDiag::ComputedGenericArgumentRequiresLetType { expr, name } => (
                        TirTypeError::ComputedGenericArgumentRequiresLetType { name },
                        expr,
                    ),
                    PendingDiag::LetTypePendingOperand { expr } => {
                        (TirTypeError::LetTypePendingOperand, expr)
                    }
                    PendingDiag::MountedPackageCallUnsupported { expr, path } => {
                        (TirTypeError::MountedPackageCallUnsupported { path }, expr)
                    }
                    PendingDiag::InvalidAssignmentTarget { expr, path } => {
                        (TirTypeError::InvalidAssignmentTarget { path }, expr)
                    }
                    PendingDiag::InvalidRegexPattern {
                        expr,
                        kind,
                        message,
                        offset,
                    } => (
                        TirTypeError::InvalidRegexPattern {
                            kind,
                            message,
                            offset,
                        },
                        expr,
                    ),
                    PendingDiag::ScopedTypeEscapesBlock {
                        at,
                        name,
                        value,
                        kind,
                    } => {
                        let value = self.plain_finalized(&value);
                        // The thrown type is final here, so this is where the
                        // remedy the label names can be computed rather than
                        // described.
                        let kind = match kind {
                            ScopedTypeEscapeKind::Thrown { .. } => ScopedTypeEscapeKind::Thrown {
                                relaxation: Some(nearest_scoped_relaxation(
                                    &value,
                                    RelaxationVariance::Covariant,
                                )),
                            },
                            other => other,
                        };
                        (
                            TirTypeError::ScopedTypeEscapesBlock { name, value, kind },
                            at,
                        )
                    }
                    PendingDiag::CannotConstructReflectionKind { expr, class_name } => (
                        TirTypeError::CannotConstructReflectionKind { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructOpaqueClass { expr, class_name } => (
                        TirTypeError::CannotConstructOpaqueClass { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructBuiltinCompanion {
                        expr,
                        class_name,
                        companion,
                    } => (
                        TirTypeError::CannotConstructBuiltinCompanion {
                            class_name,
                            companion,
                        },
                        expr,
                    ),
                    PendingDiag::NotCallable { expr, ty } => (
                        TirTypeError::NotCallable {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InvalidSpreadOperand {
                        expr,
                        ty,
                        container,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        // An operand whose type never resolved finalized as
                        // the error type, which is only ever filled in
                        // beside a diagnostic of its own (the unannotated
                        // lambda parameter, the unknown type).
                        if baml_type::contains_error(&ty) {
                            continue;
                        }
                        (TirTypeError::InvalidSpreadOperand { ty, container }, expr)
                    }
                    PendingDiag::ArgCountMismatch {
                        expr,
                        expected,
                        got,
                    } => (TirTypeError::ArgumentCountMismatch { expected, got }, expr),
                    PendingDiag::UnknownNamedArg { expr, name } => {
                        (TirTypeError::UnknownNamedArgument { name }, expr)
                    }
                    PendingDiag::TraceUnsupportedCall { expr } => {
                        (TirTypeError::TraceUnsupportedCall, expr)
                    }
                    PendingDiag::OperatorNotApplicable {
                        expr,
                        interface,
                        lhs,
                        rhs,
                    } => {
                        use baml_compiler2_ast::{BinaryOp, UnaryOp};
                        let lhs = self.plain_finalized(&lhs);
                        let rhs = rhs.map(|ty| self.plain_finalized(&ty));
                        let error = match (interface, rhs) {
                            ("Index", _) => TirTypeError::NotIndexable { ty: lhs },
                            ("Negate", _) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                            (_, Some(rhs)) => {
                                let op = match interface {
                                    "Add" => BinaryOp::Add,
                                    "Subtract" => BinaryOp::Sub,
                                    "Multiply" => BinaryOp::Mul,
                                    "Divide" => BinaryOp::Div,
                                    "Remainder" => BinaryOp::Mod,
                                    "BitAnd" => BinaryOp::BitAnd,
                                    "BitOr" => BinaryOp::BitOr,
                                    "BitXor" => BinaryOp::BitXor,
                                    "ShiftLeft" => BinaryOp::Shl,
                                    "ShiftRight" => BinaryOp::Shr,
                                    _ => BinaryOp::Add,
                                };
                                TirTypeError::InvalidBinaryOp { op, lhs, rhs }
                            }
                            (_, None) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::InterpolatedMaybeNull { expr, ty } => (
                        TirTypeError::InterpolatedValueMaybeNull {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InterpolatedRoleMarker { expr, ty } => (
                        TirTypeError::RoleMarkerInUntaggedTemplate {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::BareOutputFormatReference { expr } => {
                        (TirTypeError::OutputFormatNotCalled, expr)
                    }
                    PendingDiag::ConditionAlwaysConst {
                        expr,
                        ty,
                        always_true,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        if let (Some(body), baml_type::Ty::Function { params, .. }) = (body, &ty) {
                            diags.push(Self::uncalled_function_diagnostic(
                                body,
                                expr,
                                params.iter().all(baml_type::FunctionParamTy::is_optional),
                            ));
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ConditionAlwaysConstant {
                                ty: Some(ty),
                                always_true,
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnnecessaryOptionalChain {
                        expr,
                        expr_text,
                        base_text,
                    } => (
                        TirTypeError::UnnecessaryOptionalChaining {
                            expr: expr_text,
                            base: base_text,
                        },
                        expr,
                    ),

                    PendingDiag::UnknownPatternField {
                        pat,
                        class_name,
                        field_name,
                        declared,
                    } => {
                        let suggestions = crate::diagnostics::similar_name_suggestions(
                            &field_name,
                            declared.iter(),
                        );
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnknownClassPatternField {
                                class_name,
                                field_name,
                                suggestions,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::SelflessInstanceMember {
                        expr,
                        interface_name,
                        member,
                    } => (
                        TirTypeError::SelflessInstanceMember {
                            interface_name,
                            method_name: member,
                        },
                        expr,
                    ),
                    PendingDiag::ItemProjectionSelfSlot {
                        expr,
                        var,
                        interface,
                        member,
                        dispatch,
                        value_position,
                    } => {
                        let slot = self.finalize_ty(&var);
                        // `never` names no implementor (it satisfies any bound
                        // vacuously by subtyping, which is exactly why it must
                        // be caught here), and a LITERAL type is not an
                        // implementor either — impls attach to its base, so a
                        // `Self`-returning method would produce a base-typed
                        // value inhabiting the literal type.
                        if matches!(slot.kind(), InferTy::Never | InferTy::Literal(..)) {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name: baml_type::Name::new(
                                        self.qualified_interface_display(&interface),
                                    ),
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(expr),
                                related: Vec::new(),
                            });
                            continue;
                        }
                        if !matches!(slot.kind(), InferTy::Interface(..) | InferTy::Union(..)) {
                            continue;
                        }
                        let interface_name =
                            baml_type::Name::new(self.qualified_interface_display(&interface));
                        match dispatch {
                            crate::callable::SelfDispatch::Breaks(position) => (
                                TirTypeError::InvalidSelfCallThroughInterface {
                                    interface_name,
                                    method_name: member,
                                    position,
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::NoSelfParam => (
                                TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            // A CALL dispatches off the `Self`-typed
                            // argument's runtime type; a reified value has
                            // no resolution moment.
                            crate::callable::SelfDispatch::OnParam(_) if value_position => (
                                TirTypeError::ErasedSelfMethodValue {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::OnParam(_) => continue,
                        }
                    }
                    PendingDiag::ScrutineeTypeMustBeKnown { expr, full_type } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMustBeKnown { full_type },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ListPatternNeverMatches { pat, scrutinee } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ListPatternNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternTypeParam { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferTypeParameter { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternAssociatedType { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferAssociatedType { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ExtraneousThrows { at, extra_types } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ExtraneousThrowsDeclaration { extra_types },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ImpreciseUnknownThrows {
                        at,
                        inferred,
                        needs_declaration,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImpreciseUnknownThrows {
                                inferred,
                                needs_declaration,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ReturnOutsideFunctionBody { at, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ReturnOutsideFunctionBody { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::AssignmentToGlobal { target, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::AssignmentToGlobal { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(target),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::BoundedLetTypeRequiresElse { stmt, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::BoundedLetTypeRequiresElse { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::DeferEscape { at, keyword } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::DeferControlFlowEscape { keyword },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlOutsideLoop {
                        stmt,
                        keyword,
                        barrier,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlOutsideLoop { keyword, barrier },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlInLoopHeader {
                        stmt,
                        keyword,
                        slot,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlInLoopHeader { keyword, slot },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ImplicitUnit { site, demand } => {
                        if reported_units.contains(&site.at) {
                            continue;
                        }
                        // An error sentinel is a context already diagnosed.
                        let (context, admitted) = match demand {
                            UnitDemand::Expected(expected) => {
                                // A variable nothing solved is not one: it
                                // finalizes to the sentinel with no report of
                                // its own, and it did not solve to unit.
                                let unsolved = self.table.resolve_completely(&expected).has_infer();
                                let expected = self.finalize_ty(&expected);
                                let admitted = !unsolved
                                    && (matches!(expected.kind(), InferTy::Error)
                                        || self.cached_equivalent(&expected, &Ty::null()));
                                (expected, admitted)
                            }
                            UnitDemand::Joined(others) => {
                                let others = self.finalize_ty(&others);
                                let admitted = self.cached_subtype(&others, &Ty::null());
                                (others, admitted)
                            }
                        };
                        if admitted {
                            continue;
                        }
                        reported_units.push(site.at.clone());
                        // A context with a hole in it (`!error`) is
                        // compatible with anything, so nothing is known of
                        // what would fit it.
                        let whole = !context.has_error();
                        let (form, primary) = match site.form {
                            UnitSiteForm::BlockWithoutTail { last_value } => {
                                // A value of the wanted type right before
                                // the end of the block is the likelier slip
                                // than a missing one, and reports where its
                                // `;` is.
                                let discarded = last_value.filter(|(_, value)| {
                                    whole
                                        && result.type_of_expr.get(value).cloned().is_some_and(
                                            |ty| {
                                                let ty = self.finalize_ty(&ty);
                                                !ty.has_error()
                                                    && !matches!(ty.kind(), InferTy::Never)
                                                    && !self.cached_subtype(&ty, &Ty::null())
                                                    && self.cached_subtype(&ty, &context)
                                            },
                                        )
                                });
                                (
                                    ImplicitUnitForm::BlockWithoutTail {
                                        discards_value: discarded.is_some(),
                                    },
                                    discarded.map_or(site.at, |(stmt, _)| {
                                        DiagnosticLocation::Stmt(stmt)
                                    }),
                                )
                            }
                            UnitSiteForm::IfWithoutElse => {
                                (ImplicitUnitForm::IfWithoutElse, site.at)
                            }
                            UnitSiteForm::BareReturn => (ImplicitUnitForm::BareReturn, site.at),
                        };
                        let admits_unit = whole && self.cached_subtype(&Ty::null(), &context);
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImplicitUnit {
                                form,
                                expected: context.to_plain(),
                                admits_unit,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary,
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedShorthand {
                        expr,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnresolvedPropertyShorthand { name, suggestions },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::ComparisonAlwaysDisjoint { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ComparisonAlwaysDisjoint {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingDifferentTypes { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingDifferentTypes {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingRequiresCompare { at, op, ty } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingRequiresCompare {
                                op,
                                ty: self.plain_finalized(&ty),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnknownObjectField {
                        object,
                        value,
                        class_name,
                        declared,
                        name,
                        shorthand,
                    } => {
                        let suggestions =
                            crate::diagnostics::similar_name_suggestions(&name, declared.iter());
                        let error = if shorthand {
                            TirTypeError::UnknownClassPropertyShorthand {
                                class_name,
                                name,
                                suggestions,
                            }
                        } else {
                            TirTypeError::UnknownClassField {
                                class_name,
                                field_name: name,
                                suggestions,
                            }
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::ObjectFieldName(object, value),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::MissingRequiredObjectFields {
                        object,
                        class_name,
                        field_names,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::MissingRequiredClassFields {
                                class_name,
                                field_names,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(object),
                            related: Vec::new(),
                        });
                        continue;
                    }

                    PendingDiag::ThrowsViolation {
                        at,
                        declared,
                        extra,
                    } => {
                        let declared = self.finalize_ty(&declared);
                        let extra = self.finalize_ty(&extra);
                        // A check can fail MID-INFERENCE on open variables
                        // later resolution satisfies; cascades suppress.
                        if declared.has_error()
                            || extra.has_error()
                            || self.cached_subtype(&extra, &declared)
                        {
                            continue;
                        }
                        // A synthetic-effect-param extra traces to a
                        // CALLBACK parameter: the humanized wording names
                        // it (TIR's CallbackThrowsContractViolation).
                        if let InferTy::TypeVar(param) = extra.kind()
                            && baml_type::is_synthetic_effect_param(param.name())
                            && let Some(callback) = self.callback_param_for_effect(param)
                        {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::CallbackThrowsContractViolation {
                                    callback_name: callback,
                                    declared: declared.to_plain(),
                                    concrete_throws: None,
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(at),
                                related: Vec::new(),
                            });
                            continue;
                        }
                        let Some(extra_union) = throws_clause_union(
                            crate::throw_facts::flatten_declared_ty_to_facts(&extra.to_plain()),
                        ) else {
                            continue;
                        };
                        let declared_plain = declared.to_plain();
                        let unknown_help = match &extra_union {
                            baml_type::Ty::Unknown => true,
                            baml_type::Ty::Union(members) => members
                                .iter()
                                .any(|member| matches!(member, baml_type::Ty::Unknown)),
                            _ => false,
                        }
                        .then(|| self.unknown_throws_help(&declared_plain, at));
                        // The error-CHANNEL pin (B-1082): a surviving
                        // violation also records on the mismatch channel
                        // at the thrown value. This runs AFTER the
                        // mismatch render loop above, so E0096 stays the
                        // one user-facing diagnostic for it.
                        result
                            .type_mismatches
                            .entry(at)
                            .or_insert((declared.into_ty(), extra.clone().into_ty()));
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ThrowsContractViolation {
                                declared: declared_plain,
                                extra: extra_union,
                                unknown_help,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::PatternScrutMismatch {
                        pat,
                        expected,
                        found,
                    } => {
                        let expected = self.plain_finalized(&expected);
                        let got = self.plain_finalized(&found);
                        // A hole in the pattern's type, `[..let r: (_)[]]`,
                        // was filled with what the pattern has to take.
                        if expected == got {
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMismatch { expected, got },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::TupleTypeTestNeverMatches {
                        pat,
                        scrutinee,
                        tested,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TupleTypeTestNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                                tested: self.plain_finalized(&tested),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedPatternName {
                        pat,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnresolvedType { name, suggestions },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::RestNotBinding { pat } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RestSubPatternNotBinding,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::OrBindingConflict {
                        pat,
                        name,
                        first,
                        other,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrPatternBindingTypeMismatch {
                                name,
                                first_type: self.plain_finalized(&first),
                                other_type: self.plain_finalized(&other),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::TagArgNotConstant { expr } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TagArgNotConstant,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::GenericDestructureNoArgs { pat, class_name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::GenericClassDestructureRequiresTypeArgs {
                                class_name,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::BodyAnnot { type_ref, kind } => {
                        diags.push(TirDiagnostic {
                            error: crate::lower::lowering_diag_error(&kind),
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::RefutableLet { pat, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RefutablePatternInLet { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                        });
                        continue;
                    }
                    PendingDiag::LetElseMustDiverge { expr, got } => (
                        TirTypeError::LetElseMustDiverge {
                            got: self.plain_finalized(&got),
                        },
                        expr,
                    ),
                };
                let severity =
                    if matches!(error, TirTypeError::UnreachableArm) && unreachable_is_warning {
                        DiagnosticSeverity::Warning
                    } else {
                        DiagnosticSeverity::Error
                    };
                let primary = if matches!(error, TirTypeError::TupleIndexOutOfRange { .. }) {
                    DiagnosticLocation::ExprMember(expr)
                } else {
                    DiagnosticLocation::Expr(expr)
                };
                diags.push(TirDiagnostic {
                    error,
                    severity,
                    primary,
                    related,
                });
            }
            if let Some(body) = body {
                reachability::add_diagnostics(body, &result, &self.loop_verdicts, &mut diags);
            }
            // Ban explicit user calls and method-value references to
            // `baml.Cleanup.cleanup` across every dispatch form (direct,
            // optional, bound method value, class-static UFCS, interface-
            // qualified, qualified-as, generic bound, dynamic interface, and
            // intermediate path segments). Compiler-generated GC finalizer
            // dispatch does not go through expression member resolution.
            let mut explicit_cleanup_exprs: rustc_hash::FxHashSet<ExprId> =
                rustc_hash::FxHashSet::default();
            for (&expr, resolution) in &result.member_resolutions {
                if is_cleanup_method_resolution(self.db, resolution) {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for (&expr, path) in &result.path_resolutions {
                if path
                    .resolutions()
                    .any(|res| is_cleanup_method_resolution(self.db, res))
                {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for expr in explicit_cleanup_exprs {
                diags.push(TirDiagnostic {
                    error: TirTypeError::ExplicitCleanupCall,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                });
            }
            // The finish fixpoint may re-attempt a failing obligation
            // once per round - identical findings collapse to one.
            diags.sort_by_key(|d| match d.primary {
                DiagnosticLocation::Expr(id)
                | DiagnosticLocation::ExprMember(id)
                | DiagnosticLocation::ExprSegment(id, _)
                | DiagnosticLocation::LambdaParameter(id, _)
                | DiagnosticLocation::ObjectFieldName(_, id) => (0u8, u32::from(id.into_raw())),
                DiagnosticLocation::Stmt(id) => (1, u32::from(id.into_raw())),
                DiagnosticLocation::TypeAnnot(id) => (2, u32::from(id.into_raw())),
                DiagnosticLocation::Pat(id) => (4, u32::from(id.into_raw())),
                DiagnosticLocation::BodyTypeRef(id) => {
                    (5, u32::from(self.type_refs.raw_id(id).into_raw()))
                }
                DiagnosticLocation::Span(range) => (3, u32::from(range.start())),
            });
            diags.dedup();
            result.diagnostics = diags;
        }
        // The writeback pass covers every recorded table (rustc's
        // `resolve_type_vars_in_body`): the virtual-field VIEW and the
        // path ladders' per-segment types carry types.
        for resolution in result.member_resolutions.values_mut() {
            finalize_member_resolution(&mut self, resolution);
        }
        for path in result.path_resolutions.values_mut() {
            path.base_ty = self.finalize_ty(&path.base_ty).into_ty();
            for segment in &mut path.members {
                segment.ty = self.finalize_ty(&segment.ty).into_ty();
                if let Some(resolution) = &mut segment.resolution {
                    finalize_member_resolution(&mut self, resolution);
                }
            }
        }
        for plan in result.call_plans.values_mut() {
            for ty in &mut plan.type_args {
                *ty = self.finalize_ty(ty).into_ty();
            }
            for CallTypeArgPlan { ty, emission_ty } in &mut plan.slots {
                *ty = self.finalize_ty(ty).into_ty();
                *emission_ty = self.finalize_emission_ty(emission_ty).into_ty();
            }
        }
        for adjustments in result.expr_adjustments.values_mut() {
            for adjustment in adjustments.iter_mut() {
                adjustment.target = self.finalize_ty(&adjustment.target).into_ty();
            }
        }
        self.materialize_result(result)
    }

    /// `interface` (an existential) without the pins inference never solved.
    /// A note for each goal whose confirmed impl required a reported goal,
    /// the nearest first (rustc's "required for `X` to implement `I`"), all
    /// at the reported expression: they tie a bound replayed from an impl
    /// header back to the goal the program wrote. A self-satisfying impl
    /// repeats one requirement down its chain, which is noted once.
    pub(super) fn required_for_notes(
        &mut self,
        at: ExprId,
        required_for: &[obligations::RequiredFor],
    ) -> Vec<crate::diagnostics::RelatedNote<'db>> {
        let vp = self.viewpoint();
        let mut notes: Vec<crate::diagnostics::RelatedNote<'db>> = Vec::new();
        for goal in required_for.iter().rev() {
            let interface = self.with_unsolved_pins_elided(&goal.interface.existential());
            let message = format!(
                "required for `{}` to implement `{}`",
                self.plain_finalized(&goal.subject).render_with(&vp),
                self.plain_finalized(&interface).render_with(&vp),
            );
            if notes.iter().all(|note| note.message != message) {
                notes.push(crate::diagnostics::RelatedNote::new(
                    crate::diagnostics::RelatedLocation::Expr(at),
                    message,
                ));
            }
        }
        notes
    }

    /// A failed goal leaves its pins open - only the impl that proved it
    /// would have bound them - so they say nothing about what the user has
    /// to fix, and the interface reads better named by the part that DID
    /// resolve. Not a spelling rule: an unsolved type printing as `!error`
    /// is a true report of an inference failure and is left alone
    /// everywhere else.
    pub(super) fn with_unsolved_pins_elided(&mut self, interface: &Ty) -> Ty {
        let resolved = self.table.resolve_completely(interface);
        let InferTy::Interface(name, args, pins) = resolved.kind() else {
            return resolved;
        };
        let pins: Box<[_]> = pins
            .iter()
            .filter(|(_, pin)| !pin.has_infer() && !pin.has_error())
            .cloned()
            .collect();
        Ty::intern(InferTy::Interface(name.clone(), args.clone(), pins))
    }

    /// [`finalize_ty`](Self::finalize_ty) + the total plain exit: the
    /// one-step form for diagnostic payloads and other plain-vocabulary
    /// consumers inside `finish`.
    pub(super) fn plain_finalized(&mut self, ty: &Ty) -> baml_type::Ty {
        self.finalize_ty(ty).to_plain()
    }

    /// One recorded type, finalized: solved variables substituted,
    /// survivors erased to the local Error sentinel, unions
    /// re-canonicalized (skipped for error-carrying types - the canonical
    /// algebra is Error-tolerant and would collapse them arbitrarily).
    /// The [`ClosedTy`] return IS the finalize guarantee: nothing leaves
    /// this function still carrying a variable.
    pub(super) fn finalize_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        if erased.has_error() {
            // Errors stay LOCAL, but the cleanup pass still runs: the
            // union constructor above is identity-safe on error
            // members, so one erased var no longer leaves the whole
            // tree's unions syntactic.
            return self.canonicalize_unions(&erased);
        }
        let reduced = self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL);
        self.canonicalize_unions(&reduced)
    }

    /// Finalize a written type for runtime emission. This performs the same
    /// substitution, inference cleanup, and mandatory projection reduction as
    /// semantic finalization, but deliberately leaves every union node in its
    /// written order instead of applying union set algebra.
    pub(super) fn finalize_emission_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL)
    }

    /// A type with every union node's SPELLING normalized: members resolved,
    /// flattened, `never` dropped, duplicates removed.
    ///
    /// [`Self::union_of`] leaves a union syntactic while any member still
    /// carries a variable, because the canonical algebra needs var-free input.
    /// Resolution then solves those variables without revisiting the union
    /// node, so a join of two generic calls (`[f(), g()]`) goes on spelling
    /// two members that are by then the same type. Anything that relates or
    /// dispatches on that spelling gets the wrong answer: a union answers only
    /// through an interface every arm shares, and unification against a
    /// non-union has no arm to pick.
    ///
    /// Deliberately dedup only, not the canonical algebra: absorption and
    /// literal-into-base are SEMANTIC steps that erase literal freshness, and
    /// flow narrowing downstream reads that freshness. Removing a member equal
    /// to one already there changes no type.
    /// `Ty` is hash-consed, so a type that reaches the same child twice
    /// (`Pair<P, P>` holds ONE node under two handles) is a DAG whose tree
    /// unfolding is exponentially larger. `map_children` walks the tree, so
    /// the descent is memoized per call on the interned handle: the DAG is
    /// visited once per node instead of once per path. The memo is local to
    /// one call because the walk RESOLVES as it goes, and the table may solve
    /// a variable between calls.
    pub(super) fn deduped_unions(&mut self, ty: &Ty) -> Ty {
        let mut memo = FxHashMap::default();
        self.deduped_unions_memo(ty, &mut memo)
    }

    pub(super) fn deduped_unions_memo(&mut self, ty: &Ty, memo: &mut FxHashMap<Ty, Ty>) -> Ty {
        if let Some(cached) = memo.get(ty) {
            return cached.clone();
        }
        let resolved = self.table.resolve_completely(ty);
        let deduped = if resolved.has_union() {
            let rebuilt = Ty::intern(
                resolved
                    .kind()
                    .map_children(|child| self.deduped_unions_memo(child, memo)),
            );
            match rebuilt.kind() {
                InferTy::Union(members) => syntactic_union(members),
                _ => rebuilt,
            }
        } else {
            resolved
        };
        memo.insert(ty.clone(), deduped.clone());
        deduped
    }

    /// Post-substitution projection normalization (rustc's
    /// instantiate-then-normalize; rust-analyzer normalizes projections at
    /// the result boundary the same way): every projection the oracle can
    /// determine reduces, so results and renders show what the type IS -
    /// `(IntStore as Store).Item` finalizes as `int`. Targeted rather than
    /// full canonicalization, which would also expand nominal aliases;
    /// renders keep those by design.
    pub(super) fn reduce_projections(&self, ty: &ClosedTy, fuel: u32) -> ClosedTy {
        if fuel == 0 || !ty.has_projection() {
            return ty.clone();
        }
        let rebuilt = ty.map_children(|child| self.reduce_projections(child, fuel));
        // Node-local normalization (rustc's lazy normalize): a ground
        // projection reduces through the oracle. The closed descent means
        // the plain image is total; destructuring it hands the oracle its
        // native vocabulary in one step.
        if let InferTy::AssociatedTypeProjection { .. } = rebuilt.kind()
            && let baml_type::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } = rebuilt.to_plain()
            && let baml_type::normalize::ProjectionStep::Reduced(step) =
                baml_type::normalize::TypeContext::project(
                    &self.facts,
                    &base,
                    &interface,
                    &member,
                    fuel,
                )
        {
            return self.reduce_projections(&ClosedTy::from_plain(&step), fuel - 1);
        }
        rebuilt
    }
}
