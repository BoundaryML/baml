//! `finish`: settling the table and writing the result.

use super::*;
use crate::diagnostics::{
    DiagnosticLocation, RelatedLocation, RelatedNote, TirDiagnostic, TirTypeError,
};

impl<'db> InferenceContext<'db> {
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
    fn report_unsolved_origins(&mut self, diags: &mut Vec<TirDiagnostic<'db>>) {
        let origins = std::mem::take(&mut self.journals.infer_var_origins);
        for (&var, origin) in &origins {
            if let InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            } = origin
                && let Some(root) = self.unsolved_undiagnosed_root(var)
            {
                self.diagnosed_infer_vars.insert(root);
                diags.push(TirDiagnostic::error(
                    DiagnosticLocation::LambdaParameter(*lambda, *parameter_index),
                    TirTypeError::CannotInferLambdaParamType {
                        param_name: name.clone(),
                    },
                ));
            }
        }
        for (&var, origin) in &origins {
            if let InferVarOrigin::TypeMustBeKnown {
                location,
                containing_type,
            } = origin
                && let Some(root) = self.unsolved_undiagnosed_root(var)
            {
                let full_type = self.table.resolve_completely(containing_type);
                if full_type.has_error() {
                    continue;
                }
                self.diagnosed_infer_vars.insert(root);
                diags.push(TirDiagnostic::error(
                    location.clone(),
                    TirTypeError::TypeMustBeKnown {
                        full_type: self.plain_finalized(&full_type),
                    },
                ));
            }
        }
        // One site may instantiate a parameter more than once (the typing
        // drive and a re-check both read the signature), so the slot is
        // determined iff ANY instantiation of that parameter at the site
        // solved, and one report covers the `(site, parameter)` pair. The
        // key is the parameter's identity, never its spelling.
        let mut slots: indexmap::IndexMap<
            (ExprId, &baml_type::ParamTy),
            Option<Vec<baml_type::interned::InferVar>>,
            FxBuildHasher,
        > = indexmap::IndexMap::default();
        for (&var, origin) in &origins {
            if let InferVarOrigin::TypeParameter { site, param, .. } = origin {
                let root = self.unsolved_undiagnosed_root(var);
                let open = slots
                    .entry((*site, param))
                    .or_insert_with(|| Some(Vec::new()));
                match (open.as_mut(), root) {
                    (Some(roots), Some(root)) => roots.push(root),
                    _ => *open = None,
                }
            }
        }
        for ((site, param), roots) in slots {
            let Some(roots) = roots else { continue };
            if roots
                .iter()
                .all(|root| self.diagnosed_infer_vars.contains(root))
            {
                continue;
            }
            let name = param.name().clone();
            let error = match self.conflicting_lower_bounds(roots[0]) {
                Some((first, second)) => TirTypeError::ConflictingTypeArguments {
                    name,
                    first: self.plain_finalized(&first),
                    second: self.plain_finalized(&second),
                },
                None => TirTypeError::CannotInferTypeParameter { name },
            };
            self.diagnosed_infer_vars.extend(roots);
            diags.push(TirDiagnostic::error(site, error));
        }
    }

    /// Every type mismatch that will report owns the open classes of its two
    /// sides: a slot whose only evidence was the failed relation is that
    /// report's cascade, not a "cannot infer" of its own (`unbox(1)` for
    /// `unbox<T>(b: Box<T>)` is one mismatch). Judged on the same predicate
    /// the finalize filter applies - solving is complete here, so the
    /// finalized types are the ones the filter will see - and a mismatch the
    /// filter drops owns nothing.
    fn taint_classes_owned_by_mismatches(&mut self) {
        let mut owners: Vec<(Ty, Ty)> = Vec::new();
        let direct: Vec<(Ty, Ty)> = self.result.type_mismatches.values().cloned().collect();
        for (expected, actual) in direct {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if self.direct_mismatch_holds(&finalized_expected, &finalized_actual) {
                owners.push((expected, actual));
            }
        }
        for (_, expected, actual) in self.journals.provisional_checks.clone() {
            if self.failed_provisional_check(&expected, &actual).is_some() {
                owners.push((expected, actual));
            }
        }
        for (expected, actual) in owners {
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
    }

    /// The finalized sides of a provisional check that definitely fails; one
    /// with an error in it is a cascade.
    fn failed_provisional_check(&mut self, expected: &Ty, actual: &Ty) -> Option<(Ty, Ty)> {
        let expected = self.finalize_ty(expected).into_ty();
        let actual = self.finalize_ty(actual).into_ty();
        let holds =
            expected.has_error() || actual.has_error() || self.cached_subtype(&actual, &expected);
        (!holds).then_some((expected, actual))
    }

    /// Whether a recorded mismatch, judged on its finalized sides, is a
    /// report of its own: neither side IS the error sentinel (that is a
    /// cascade of a reported failure - rustc's `tainted_by_errors`; an
    /// `Error` leaf inside a structural head is still a real head
    /// mismatch), and the relation fails in the finalized world (a check
    /// can fail mid-inference on variables later resolution satisfies).
    fn direct_mismatch_holds(&self, expected: &Ty, actual: &Ty) -> bool {
        !matches!(expected.kind(), InferTy::Error)
            && !matches!(actual.kind(), InferTy::Error)
            && !self.cached_subtype(actual, expected)
    }

    /// A generic function VALUE whose own arguments stay open is reported
    /// as the unspecialized value (`GenericFunctionValueNotSpecialized`,
    /// which names the fix): it reports exactly when its evidence still
    /// names an open class, so it owns those classes, and neither an origin
    /// nor the backstop reports them a second time.
    fn taint_classes_owned_by_value_reports(&mut self) {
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
    fn solve_conflicting_classes_from_their_demand(&mut self) -> bool {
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
    fn effect_default_keep_open(&mut self) -> Vec<baml_type::interned::InferVar> {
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
    fn solve_conflicting_class_from_its_demand(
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
    fn conflicting_lower_bounds(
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
    fn report_unsolved_holes(&mut self, diags: &mut Vec<TirDiagnostic<'db>>) {
        let mut by_anchor: Vec<(HoleAnchor, bool)> = Vec::new();
        for (var, at) in std::mem::take(&mut self.hole_vars) {
            let open_roots = self.table.open_roots_in(&Ty::infer_var(var));
            let solved = open_roots.is_empty();
            self.diagnosed_infer_vars.extend(open_roots);
            match by_anchor.iter_mut().find(|(seen, _)| *seen == at) {
                Some((_, any_solved)) => *any_solved |= solved,
                None => by_anchor.push((at, solved)),
            }
        }
        for (HoleAnchor::TypeRef(type_ref), any_solved) in by_anchor {
            if !any_solved {
                diags.push(TirDiagnostic::error(
                    type_ref,
                    TirTypeError::CannotInferType,
                ));
            }
        }
    }

    /// rustc's writeback E0282, as the backstop behind the registered
    /// origins: a class no origin spoke for that is still open where the
    /// body's types are recorded owes "type annotations needed" at the
    /// first expression (or pattern) whose type carries it. Nothing may
    /// reach `erase_infer` undiagnosed - that erasure fills `Error`, which
    /// promises a report was made.
    fn report_unsolved_recorded_types(&mut self, diags: &mut Vec<TirDiagnostic<'db>>) {
        let sites: Vec<(DiagnosticLocation, Ty)> = self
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
        for (location, ty) in sites {
            let mut owed = false;
            for root in self.table.open_roots_in(&ty) {
                if let Some(root) = self.unsolved_undiagnosed_root(root) {
                    self.diagnosed_infer_vars.insert(root);
                    owed = true;
                }
            }
            if owed {
                let full_type = self.plain_finalized(&ty);
                diags.push(TirDiagnostic::error(
                    location,
                    TirTypeError::TypeMustBeKnown { full_type },
                ));
            }
        }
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

    /// The endgame: resolve bounded variables to fixpoint, drain the
    /// deferred residue, then FINALIZE every recorded type - substitute
    /// solutions, replace each surviving variable or hole with the Error
    /// sentinel LOCALLY (rust-analyzer's replace-with-error discipline,
    /// never poison-to-top), and re-canonicalize the unions that `union_of`
    /// left syntactic while variables were live. The invariant afterward: no
    /// `Infer` reaches the result, and every erased one has been reported.
    pub(super) fn finish(mut self, body: Option<&ExprBody>) -> InferenceResult<'db> {
        self.solve_to_quiescence(body);
        self.report_contradictory_bounds();
        self.judge_undecided_subs();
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
        let mut diags = Vec::new();
        self.report_unsolved_holes(&mut diags);
        self.report_unsolved_origins(&mut diags);
        self.report_unsolved_recorded_types(&mut diags);

        let throws = self.owner_throws();
        self.judge_throws_contracts();
        let mut result = std::mem::take(&mut self.result);
        result.throws = throws;
        for ty in result
            .type_of_expr
            .values_mut()
            .chain(result.type_of_pat.values_mut())
            .chain(result.present_types.values_mut())
        {
            self.finalize_in_place(ty);
        }
        // Truthiness decisions deferred past the fixpoint (B-1563): a
        // condition still carrying an inference variable at check time
        // decides here, on its FINAL type, so `if (identity(0))` records
        // the same coercion `if (0)` does.
        self.decide_deferred_conditions(&mut result);
        // Provisional checks re-judge now that their expectations solved
        // (first writer per expr wins - a direct mismatch is the better
        // message).
        for (expr, expected, actual) in std::mem::take(&mut self.journals.provisional_checks) {
            if let Some(failed) = self.failed_provisional_check(&expected, &actual) {
                result.type_mismatches.entry(expr).or_insert(failed);
            }
        }
        for (expected, actual) in result.type_mismatches.values_mut() {
            self.finalize_in_place(expected);
            self.finalize_in_place(actual);
        }

        self.mismatch_diagnostics(&result, &mut diags);
        // One implicit unit can fail both its join and its expectation; it
        // reports once.
        let mut reported_units: Vec<DiagnosticLocation> = Vec::new();
        for pending in std::mem::take(&mut self.journals.pending_diags) {
            diags.extend(self.finalize_pending(pending, body, &mut result, &mut reported_units));
        }
        if let Some(body) = body {
            reachability::add_diagnostics(body, &result, &self.loop_verdicts, &mut diags);
        }
        self.cleanup_reference_diagnostics(&result, &mut diags);
        // By anchor for determinism; the check layer re-sorts globally by
        // span. The finish fixpoint may re-attempt a failing obligation once
        // per round - identical findings collapse to one.
        diags.sort_by_key(|d| match d.primary {
            DiagnosticLocation::Expr(id)
            | DiagnosticLocation::ExprMember(id)
            | DiagnosticLocation::LambdaParameter(id, _)
            | DiagnosticLocation::ObjectFieldName(_, id) => (0u8, u32::from(id.into_raw())),
            DiagnosticLocation::Stmt(id) => (1, u32::from(id.into_raw())),
            DiagnosticLocation::Span(range) => (3, u32::from(range.start())),
            DiagnosticLocation::Pat(id) => (4, u32::from(id.into_raw())),
            DiagnosticLocation::BodyTypeRef(id) => {
                (5, u32::from(self.type_refs.raw_id(id).into_raw()))
            }
        });
        diags.dedup();
        result.diagnostics = diags;

        for ty in result
            .member_resolutions
            .values_mut()
            .flat_map(MemberResolution::types_mut)
        {
            self.finalize_in_place(ty);
        }
        for path in result.path_resolutions.values_mut() {
            self.finalize_in_place(&mut path.base_ty);
            for segment in &mut path.members {
                self.finalize_in_place(&mut segment.ty);
                for ty in segment
                    .resolution
                    .iter_mut()
                    .flat_map(MemberResolution::types_mut)
                {
                    self.finalize_in_place(ty);
                }
            }
        }
        for plan in result.call_plans.values_mut() {
            for ty in &mut plan.type_args {
                self.finalize_in_place(ty);
            }
            for CallTypeArgPlan { ty, emission_ty } in &mut plan.slots {
                self.finalize_in_place(ty);
                *emission_ty = self.finalize_emission_ty(emission_ty).into_ty();
            }
        }
        for adjustment in result.expr_adjustments.values_mut().flatten() {
            self.finalize_in_place(&mut adjustment.target);
        }
        self.materialize_result(result)
    }

    /// The fulfillment fixpoint: solve what FULL bounds determine, attempt
    /// obligations, re-drive the deferred residue, repeat while any side
    /// progresses (rustc re-runs stalled obligations until quiescent - the
    /// deferred subs are our stalled goals).
    ///
    /// Only at QUIESCENCE do the fallback tiers run, in order, and the loop
    /// re-runs fulfillment after each one that decides anything (rustc runs
    /// fallback, then fulfillment again): a goal stalled on a class a tier
    /// decides is attempted against the decision, never dropped.
    fn solve_to_quiescence(&mut self, body: Option<&ExprBody>) {
        loop {
            let solved = self.resolve_bounded_vars(SolveTier::Ground);
            let replayed = self.replay_solved_class_bounds();
            let obligations = self.discharge_obligations_once();
            let subs = self.drain_deferred_subs();
            let progressed = solved
                || replayed
                || obligations
                || subs
                // Commits classes from partial bounds: the operator-deadlock
                // breaker, without deciding a var whose deferred lowers
                // mention a sibling that was still solvable.
                || self.resolve_bounded_vars(SolveTier::GroundSubset)
                || body.is_some_and(|body| self.default_empty_map_keys(body))
                || self.solve_conflicting_classes_from_their_demand()
                || self.default_unconstrained_effects();
            if !progressed {
                break;
            }
        }
    }

    /// An empty map literal whose key has no evidence from any use keys by
    /// `string`. Returns whether any was decided.
    fn default_empty_map_keys(&mut self, body: &ExprBody) -> bool {
        let mut defaulted = false;
        for (expr, node) in body.exprs.iter() {
            if !matches!(node, Expr::Map { members } if members.is_empty()) {
                continue;
            }
            let Some(ty) = self.result.type_of_expr.get(&expr) else {
                continue;
            };
            let ty = self.table.resolve_completely(ty);
            if let InferTy::Map { key, .. } = ty.kind()
                && let InferTy::InferVar { var, .. } = key.kind()
            {
                let bounds = self.table.var_bounds(*var);
                if bounds.lowers.is_empty() && bounds.uppers.is_empty() {
                    defaulted |= self.table.unify(key, &Ty::string()).is_ok();
                }
            }
        }
        defaulted
    }

    /// BAML's only general defaulting rule: an unconstrained EFFECT is
    /// `never` (a value variable reports and erases to Error instead).
    fn default_unconstrained_effects(&mut self) -> bool {
        let keep_open = self.effect_default_keep_open();
        self.table.default_unsolved_effects_to_never(&keep_open)
    }

    /// Judges the subtype residue still open at quiescence, which no more
    /// solving can decide. The unsolved vars are skolemized (rigid
    /// placeholders - the leak-check discipline), so a pair fails only when
    /// no substitution could satisfy it: a definite mismatch, reported at
    /// the expr that deposited it (`let m = []; m = {}` - the heads clash
    /// whatever the elements become). Projection pairs stay undecidable
    /// (their bases never resolved) and drop, as do anchorless `VarBounds`
    /// flushes.
    fn judge_undecided_subs(&mut self) {
        for (actual, expected, anchor) in std::mem::take(&mut self.journals.deferred_subs) {
            let Some(anchor) = anchor else { continue };
            let actual = self.table.resolve_completely(&actual);
            let expected = self.table.resolve_completely(&expected);
            if [&actual, &expected]
                .iter()
                .any(|ty| ty.has_projection() || ty.has_error())
            {
                continue;
            }
            if !self.cached_subtype(&skolemize_infer(&actual), &skolemize_infer(&expected)) {
                self.result
                    .type_mismatches
                    .entry(anchor)
                    .or_insert((expected, actual));
            }
        }
    }

    /// The owner's thrown type. A closed clause IS the surface, VERBATIM:
    /// the written member order is kept, so it is not finalized. An open or
    /// omitted one is the inferred set, which an open clause's named part
    /// joins (callers see declared + inferred).
    fn owner_throws(&mut self) -> Ty {
        let named = match self.throws_channels[0].clause.clone() {
            ThrowsClause::Closed(declared) => return declared,
            ThrowsClause::Open { named } => Some(named),
            ThrowsClause::Inferred => None,
        };
        // Every block has closed: a contribution still typed by a scoped
        // binding would be published as the owner's surface.
        let contributions = std::mem::take(&mut self.throws_channels[0].contributions);
        let contributions = self.drop_escaping_effects(contributions, named.as_ref());
        // A contribution typed by the sentinel stays in the set: the body's
        // throw set is not determined, and `never` would claim it throws
        // nothing.
        let mut thrown: Vec<Ty> = contributions
            .iter()
            .map(|(_, ty)| self.finalize_ty(ty).into_ty())
            .collect();
        self.result.unknown_throws_param = self.sole_unknown_throws_param(&contributions, &thrown);
        thrown.extend(named);
        if thrown.is_empty() {
            Ty::never()
        } else {
            self.union_of(&thrown)
        }
    }

    /// Judges the coverage of every closed clause in the body, the owner's
    /// last. An interface default method's clause is exempt: it is the
    /// contract of every overriding implementor (`throws Self.Error` on a
    /// no-op visitor hook), which the default body need not exercise.
    fn judge_throws_contracts(&mut self) {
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
    }

    /// Reports the finalized mismatch table.
    fn mismatch_diagnostics(
        &mut self,
        result: &WorkingResult<'db>,
        diags: &mut Vec<TirDiagnostic<'db>>,
    ) {
        // Expressions with a nominal does-not-implement verdict, keyed by
        // the interface that failed: a mismatch there AGAINST THAT INTERFACE
        // is the same fault restated through subtyping (an argument's
        // provisional check re-judged once its expectation solved), and the
        // verdict is the precise report. Keyed by the anchor alone it also
        // swallows a mismatch against a DIFFERENT interface at the same span
        // - a second fault nothing else reports, which the user would only
        // meet after fixing the first.
        let not_implemented_at: FxHashSet<(ExprId, baml_type::DeclName)> = self
            .journals
            .pending_diags
            .iter()
            .filter_map(|pending| match pending {
                PendingDiag::DoesNotImplement {
                    expr, interface, ..
                } => match interface.kind() {
                    InferTy::Interface(name, ..) => Some((*expr, name.clone())),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        for (&expr, (expected, actual)) in &result.type_mismatches {
            if !self.direct_mismatch_holds(expected, actual)
                || matches!(expected.kind(), InferTy::Interface(name, ..)
                    if not_implemented_at.contains(&(expr, name.clone())))
            {
                continue;
            }
            let got = self.materialize_ty(actual);
            // A value where only the unit type is admitted reports at the
            // expression that produces it, with its remedy.
            if let Some(&(tail, context)) = self.unit_positions.get(&expr)
                && self.cached_equivalent(expected, &Ty::null())
            {
                diags.push(TirDiagnostic::error(
                    tail,
                    TirTypeError::UnitExpected {
                        context,
                        found: got,
                    },
                ));
                continue;
            }
            // A spread operand's mismatch compares what the operand
            // contributes (its element, key or value type) with the
            // literal's slot, and says so.
            let error = if let Some(&container) = self.spread_sites.get(&expr) {
                TirTypeError::SpreadTypeMismatch {
                    container,
                    expected: self.materialize_ty(expected),
                    got,
                }
            } else {
                self.interface_failure(actual, expected).unwrap_or_else(|| {
                    TirTypeError::TypeMismatch {
                        expected: self.materialize_ty(expected),
                        got,
                    }
                })
            };
            diags.push(TirDiagnostic::error(expr, error));
        }
    }

    /// The specific report for a finalized `value` that fails to be an
    /// `interface`, when there is one (rustc's `on_unimplemented`): the
    /// for-desugar's iterability demand, or a value that ALMOST implements
    /// the interface through a blanket `implements` rule, whose unsatisfied
    /// bound is named.
    fn interface_failure(&mut self, value: &Ty, interface: &Ty) -> Option<TirTypeError> {
        let InferTy::Interface(name, ..) = interface.kind() else {
            return None;
        };
        let iterable = self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable");
        if iterable.as_ref() == Some(name) {
            return Some(TirTypeError::NotIterable {
                ty: self.materialize_ty(value),
            });
        }
        let bound = self.first_failing_blanket_bound(value, interface)?;
        Some(TirTypeError::BlanketBoundNotSatisfied {
            value_type: self.materialize_ty(value),
            bound,
        })
    }

    /// Bans user calls of and references to `baml.Cleanup.cleanup` in every
    /// dispatch form (direct, optional, bound method value, class-static
    /// UFCS, interface-qualified, generic bound, intermediate path
    /// segments). The garbage collector's own finalizer dispatch goes
    /// through no expression.
    fn cleanup_reference_diagnostics(
        &self,
        result: &WorkingResult<'db>,
        diags: &mut Vec<TirDiagnostic<'db>>,
    ) {
        let members = result
            .member_resolutions
            .iter()
            .map(|(expr, resolution)| (*expr, resolution));
        let segments = result
            .path_resolutions
            .iter()
            .flat_map(|(expr, path)| path.resolutions().map(|resolution| (*expr, resolution)));
        for (expr, resolution) in members.chain(segments) {
            if is_cleanup_method_resolution(self.db, resolution) {
                diags.push(TirDiagnostic::error(
                    expr,
                    TirTypeError::ExplicitCleanupCall,
                ));
            }
        }
    }

    /// `pending` as the user sees it, judged on solved types; `None` when
    /// solving settled it or its fault is another report's cascade.
    fn finalize_pending(
        &mut self,
        pending: PendingDiag<'db>,
        body: Option<&ExprBody>,
        result: &mut WorkingResult<'db>,
        reported_units: &mut Vec<DiagnosticLocation>,
    ) -> Option<TirDiagnostic<'db>> {
        Some(match pending {
            PendingDiag::Final(diagnostic) => diagnostic,
            PendingDiag::NonExhaustiveMatch {
                expr,
                scrutinee,
                missing,
            } => TirDiagnostic::error(
                expr,
                TirTypeError::NonExhaustiveMatch {
                    scrutinee_type: self.plain_finalized(&scrutinee),
                    missing_cases: missing,
                },
            ),
            PendingDiag::TupleIndexOutOfRange {
                expr,
                index,
                tuple,
                variant,
            } => TirDiagnostic::error(
                DiagnosticLocation::ExprMember(expr),
                TirTypeError::TupleIndexOutOfRange {
                    index,
                    tuple: self.plain_finalized(&tuple),
                    variant: variant.map(|variant| self.plain_finalized(&variant)),
                },
            ),
            PendingDiag::UnresolvedMember { expr, base, member } => TirDiagnostic::error(
                expr,
                TirTypeError::UnresolvedMember {
                    base_type: self.plain_finalized(&base),
                    member,
                },
            ),
            PendingDiag::AmbiguousMember {
                expr,
                base,
                member,
                sources,
                is_field,
                includes_inherent,
            } => {
                let class_name = self.finalized_name(&base);
                let sources = sources
                    .iter()
                    .map(|interface| self.qualified_interface_display(interface));
                let error = if is_field {
                    TirTypeError::AmbiguousInterfaceField {
                        class_name,
                        field_name: member,
                        sources: sources.map(baml_type::Name::new).collect(),
                    }
                } else {
                    TirTypeError::AmbiguousInterfaceMethod {
                        class_name,
                        method_name: member,
                        sources: sources.collect(),
                        includes_inherent,
                    }
                };
                TirDiagnostic::error(expr, error)
            }
            PendingDiag::FieldRequiresProjection {
                expr,
                base,
                member,
                interface,
            } => TirDiagnostic::error(
                expr,
                TirTypeError::InterfaceFieldRequiresProjection {
                    class_name: self.finalized_name(&base),
                    field_name: member,
                    interface_name: self.interface_name(&interface),
                },
            ),
            PendingDiag::SelfRestrictedMember {
                expr,
                interface,
                member,
                position,
            } => TirDiagnostic::error(
                expr,
                TirTypeError::InvalidSelfCallThroughInterface {
                    interface_name: self.interface_name(&interface),
                    method_name: member,
                    position,
                },
            ),
            PendingDiag::ItemProjectionSelfSlot {
                expr,
                var,
                interface,
                member,
                dispatch,
                value_position,
            } => {
                use crate::callable::SelfDispatch;
                let slot = self.finalize_ty(&var);
                // `never` names no implementor (it satisfies any bound
                // vacuously by subtyping, which is exactly why it must be
                // caught here), and a LITERAL type is not an implementor
                // either - impls attach to its base, so a `Self`-returning
                // method would produce a base-typed value inhabiting the
                // literal type.
                let names_no_implementor =
                    matches!(slot.kind(), InferTy::Never | InferTy::Literal(..));
                if !names_no_implementor
                    && !matches!(slot.kind(), InferTy::Interface(..) | InferTy::Union(..))
                {
                    return None;
                }
                let interface_name = self.interface_name(&interface);
                let method_name = member;
                let self_ty = slot.to_plain();
                let error = match dispatch {
                    SelfDispatch::Breaks(position) if !names_no_implementor => {
                        TirTypeError::InvalidSelfCallThroughInterface {
                            interface_name,
                            method_name,
                            position,
                        }
                    }
                    // A CALL dispatches off the `Self`-typed argument's
                    // runtime type; a reified value has no resolution
                    // moment.
                    SelfDispatch::OnParam(_) if !names_no_implementor => {
                        if !value_position {
                            return None;
                        }
                        TirTypeError::ErasedSelfMethodValue {
                            interface_name,
                            method_name,
                            self_ty,
                        }
                    }
                    SelfDispatch::Breaks(_)
                    | SelfDispatch::OnParam(_)
                    | SelfDispatch::NoSelfParam => TirTypeError::SelflessMethodNeedsConcreteSelf {
                        interface_name,
                        method_name,
                        self_ty,
                    },
                };
                TirDiagnostic::error(expr, error)
            }
            PendingDiag::UnionNoCommonInterface { expr, base, member } => TirDiagnostic::error(
                expr,
                TirTypeError::UnionMemberNoCommonInterface {
                    union: self.plain_finalized(&base),
                    member,
                },
            ),
            PendingDiag::UnionAssociatedTypeConflict {
                expr,
                base,
                member,
                is_method,
                types,
            } => TirDiagnostic::error(
                expr,
                TirTypeError::UnionMemberAssociatedTypeConflict {
                    union: self.plain_finalized(&base),
                    member,
                    is_method,
                    types: types.iter().map(|ty| self.plain_finalized(ty)).collect(),
                },
            ),
            PendingDiag::BoundedArgNotConcrete {
                expr,
                arg,
                bound,
                required_for,
            } => TirDiagnostic {
                related: self.required_for_notes(expr, &required_for),
                ..TirDiagnostic::error(
                    expr,
                    TirTypeError::BoundedTypeArgNotConcrete {
                        arg: self.plain_finalized(&arg),
                        bound: Box::new([self.materialize_interface(&bound)]),
                    },
                )
            },
            PendingDiag::QualifierNotInterface { expr, target } => TirDiagnostic::error(
                expr,
                TirTypeError::InvalidInterfaceUpcastTarget {
                    target: self.plain_finalized(&target),
                },
            ),
            PendingDiag::DoesNotImplement {
                expr,
                value,
                interface,
                required_for,
            } => {
                let related = self.required_for_notes(expr, &required_for);
                let interface = self.with_unsolved_pins_elided(&interface);
                let value = self.finalize_ty(&value);
                let interface = self.finalize_ty(&interface);
                let error = self
                    .interface_failure(value.as_ty(), interface.as_ty())
                    .unwrap_or_else(|| TirTypeError::TypeDoesNotImplementInterface {
                        value_type: value.to_plain(),
                        interface: interface.to_plain(),
                    });
                TirDiagnostic {
                    related,
                    ..TirDiagnostic::error(expr, error)
                }
            }
            PendingDiag::AmbiguousImplementation {
                expr,
                value,
                interface,
                required_for,
            } => {
                let related = self.required_for_notes(expr, &required_for);
                let interface = self.with_unsolved_pins_elided(&interface);
                TirDiagnostic {
                    related,
                    ..TirDiagnostic::error(
                        expr,
                        TirTypeError::AmbiguousImplementation {
                            value_type: self.plain_finalized(&value),
                            interface: self.plain_finalized(&interface),
                        },
                    )
                }
            }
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
                if !unconditional
                    && !inference_evidence
                        .iter()
                        .any(|arg| self.finalize_ty(arg).has_error())
                {
                    return None;
                }
                let vp = self.viewpoint();
                let mut example_ty = |ty: &Ty| {
                    let finalized = self.finalize_ty(ty);
                    rendered_plain(&diagnostic_example_ty(&finalized))
                };
                let specialization_example = (specialization_example_is_safe
                    && specialization_syntax_available)
                    .then(|| {
                        match &specialization_args {
                            Some(args) => {
                                args.iter().map(|arg| example_ty(arg).spell(&vp)).collect()
                            }
                            None => vec!["int".to_string(); generic_params.len()],
                        }
                        .join(", ")
                    });
                // Insertable source: an example naming a package this
                // package cannot spell is no example.
                let annotation_example =
                    annotation_ty.and_then(|ty| vp.source_text(&example_ty(&ty)).ok());
                TirDiagnostic::error(
                    expr,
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
                )
            }
            PendingDiag::ScopedTypeEscapesBlock {
                at,
                name,
                value,
                kind,
            } => {
                let value = self.plain_finalized(&value);
                // The thrown type is final here, so this is where the remedy
                // the label names can be computed rather than described.
                let kind = match kind {
                    ScopedTypeEscapeKind::Thrown { .. } => ScopedTypeEscapeKind::Thrown {
                        relaxation: Some(nearest_scoped_relaxation(
                            &value,
                            RelaxationVariance::Covariant,
                        )),
                    },
                    other => other,
                };
                TirDiagnostic::error(
                    at,
                    TirTypeError::ScopedTypeEscapesBlock { name, value, kind },
                )
            }
            PendingDiag::NotCallable { expr, ty } => TirDiagnostic::error(
                expr,
                TirTypeError::NotCallable {
                    ty: self.plain_finalized(&ty),
                },
            ),
            PendingDiag::InvalidSpreadOperand {
                expr,
                ty,
                container,
            } => {
                let ty = self.plain_finalized(&ty);
                // The error type is only ever filled in beside a diagnostic
                // of its own (the unannotated lambda parameter, the unknown
                // type).
                if baml_type::contains_error(&ty) {
                    return None;
                }
                TirDiagnostic::error(expr, TirTypeError::InvalidSpreadOperand { ty, container })
            }
            PendingDiag::OperatorNotApplicable {
                expr,
                interface,
                lhs,
                rhs,
            } => {
                use baml_compiler2_ast::{BinaryOp, UnaryOp};
                let lhs = self.plain_finalized(&lhs);
                let error = match rhs {
                    Some(_) if interface == crate::ops::INDEX_DISPATCH.interface => {
                        TirTypeError::NotIndexable { ty: lhs }
                    }
                    Some(rhs) => TirTypeError::InvalidBinaryOp {
                        op: [
                            BinaryOp::Add,
                            BinaryOp::Sub,
                            BinaryOp::Mul,
                            BinaryOp::Div,
                            BinaryOp::Mod,
                            BinaryOp::BitAnd,
                            BinaryOp::BitOr,
                            BinaryOp::BitXor,
                            BinaryOp::Shl,
                            BinaryOp::Shr,
                        ]
                        .into_iter()
                        .find(|&op| {
                            crate::ops::binary_operator(op)
                                .is_some_and(|dispatch| dispatch.interface == interface)
                        })
                        .expect("a binary operator dispatched through an interface it has"),
                        lhs,
                        rhs: self.plain_finalized(&rhs),
                    },
                    None => TirTypeError::InvalidUnaryOp {
                        op: UnaryOp::Neg,
                        operand: lhs,
                    },
                };
                TirDiagnostic::error(expr, error)
            }
            PendingDiag::InterpolatedMaybeNull { expr, ty } => TirDiagnostic::error(
                expr,
                TirTypeError::InterpolatedValueMaybeNull {
                    ty: self.plain_finalized(&ty),
                },
            ),
            PendingDiag::InterpolatedRoleMarker { expr, ty } => TirDiagnostic::error(
                expr,
                TirTypeError::RoleMarkerInUntaggedTemplate {
                    ty: self.plain_finalized(&ty),
                },
            ),
            PendingDiag::ConditionAlwaysConst {
                expr,
                ty,
                always_true,
            } => match (body, self.plain_finalized(&ty)) {
                (Some(body), baml_type::Ty::Function { params, .. }) => {
                    Self::uncalled_function_diagnostic(
                        body,
                        expr,
                        params.iter().all(baml_type::FunctionParamTy::is_optional),
                    )
                }
                (_, ty) => TirDiagnostic::warning(
                    expr,
                    TirTypeError::ConditionAlwaysConstant {
                        ty: Some(ty),
                        always_true,
                    },
                ),
            },
            PendingDiag::ListPatternNeverMatches { pat, scrutinee } => TirDiagnostic::error(
                pat,
                TirTypeError::ListPatternNeverMatches {
                    scrutinee: self.plain_finalized(&scrutinee),
                },
            ),
            PendingDiag::ImplicitUnit { site, demand } => {
                if reported_units.contains(&site.at) {
                    return None;
                }
                let context = self.unmet_unit_demand(demand)?;
                reported_units.push(site.at.clone());
                self.implicit_unit_diagnostic(site, &context, result)
            }
            PendingDiag::ComparisonAlwaysDisjoint { at, op, lhs, rhs } => TirDiagnostic::warning(
                at,
                TirTypeError::ComparisonAlwaysDisjoint {
                    op,
                    lhs: self.plain_finalized(&lhs),
                    rhs: self.plain_finalized(&rhs),
                },
            ),
            PendingDiag::OrderingDifferentTypes { at, op, lhs, rhs } => TirDiagnostic::error(
                at,
                TirTypeError::OrderingDifferentTypes {
                    op,
                    lhs: self.plain_finalized(&lhs),
                    rhs: self.plain_finalized(&rhs),
                },
            ),
            PendingDiag::OrderingRequiresCompare { at, op, ty } => TirDiagnostic::error(
                at,
                TirTypeError::OrderingRequiresCompare {
                    op,
                    ty: self.plain_finalized(&ty),
                },
            ),
            PendingDiag::ThrowsViolation {
                at,
                declared,
                extra,
            } => {
                let declared = self.finalize_ty(&declared);
                let extra = self.finalize_ty(&extra);
                // A check can fail MID-INFERENCE on open variables later
                // resolution satisfies; cascades suppress.
                if declared.has_error()
                    || extra.has_error()
                    || self.cached_subtype(&extra, &declared)
                {
                    return None;
                }
                let error = self.throws_violation(at, &declared, &extra)?;
                // The error-CHANNEL pin (B-1082): a surviving violation also
                // records on the mismatch channel at the thrown value. This
                // runs AFTER the mismatch table was reported, so E0096 stays
                // the one user-facing diagnostic for it.
                if matches!(error, TirTypeError::ThrowsContractViolation { .. }) {
                    result
                        .type_mismatches
                        .entry(at)
                        .or_insert((declared.into_ty(), extra.into_ty()));
                }
                TirDiagnostic::error(at, error)
            }
            PendingDiag::PatternScrutMismatch {
                pat,
                expected,
                found,
            } => {
                let expected = self.plain_finalized(&expected);
                let got = self.plain_finalized(&found);
                // A hole in the pattern's type, `[..let r: (_)[]]`, was
                // filled with what the pattern has to take.
                if expected == got {
                    return None;
                }
                TirDiagnostic::error(pat, TirTypeError::TypeMismatch { expected, got })
            }
            PendingDiag::TupleTypeTestNeverMatches {
                pat,
                scrutinee,
                tested,
            } => TirDiagnostic::error(
                pat,
                TirTypeError::TupleTypeTestNeverMatches {
                    scrutinee: self.plain_finalized(&scrutinee),
                    tested: self.plain_finalized(&tested),
                },
            ),
            PendingDiag::OrBindingConflict {
                pat,
                name,
                first,
                other,
            } => TirDiagnostic::error(
                pat,
                TirTypeError::OrPatternBindingTypeMismatch {
                    name,
                    first_type: self.plain_finalized(&first),
                    other_type: self.plain_finalized(&other),
                },
            ),
            PendingDiag::LetElseMustDiverge { expr, got } => TirDiagnostic::error(
                expr,
                TirTypeError::LetElseMustDiverge {
                    got: self.plain_finalized(&got),
                },
            ),
        })
    }

    /// The type an implicit unit's context wants when `null` alone does not
    /// meet it.
    fn unmet_unit_demand(&mut self, demand: UnitDemand) -> Option<ClosedTy> {
        let (context, met) = match demand {
            UnitDemand::Expected(expected) => {
                // An error sentinel is a context already diagnosed - but not
                // the one a variable nothing solved finalizes to: that has no
                // report of its own, and it did not solve to unit.
                let unsolved = self.table.resolve_completely(&expected).has_infer();
                let expected = self.finalize_ty(&expected);
                let met = !unsolved
                    && (matches!(expected.kind(), InferTy::Error)
                        || self.cached_equivalent(&expected, &Ty::null()));
                (expected, met)
            }
            UnitDemand::Joined(others) => {
                let others = self.finalize_ty(&others);
                let met = self.cached_subtype(&others, &Ty::null());
                (others, met)
            }
        };
        (!met).then_some(context)
    }

    fn implicit_unit_diagnostic(
        &mut self,
        site: UnitSite,
        context: &ClosedTy,
        result: &WorkingResult<'db>,
    ) -> TirDiagnostic<'db> {
        // A context with a hole in it (`!error`) is compatible with
        // anything, so nothing is known of what would fit it.
        let whole = !context.has_error();
        let mut primary = site.at;
        let form = match site.form {
            UnitSiteForm::BlockWithoutTail { last_value } => {
                // A value of the wanted type right before the end of the
                // block is the likelier slip than a missing one, and reports
                // where its `;` is.
                let discarded = last_value.filter(|(_, value)| {
                    whole
                        && result.type_of_expr.get(value).is_some_and(|ty| {
                            !ty.has_error()
                                && !matches!(ty.kind(), InferTy::Never)
                                && !self.cached_subtype(ty, &Ty::null())
                                && self.cached_subtype(ty, context)
                        })
                });
                if let Some((stmt, _)) = discarded {
                    primary = stmt.into();
                }
                ImplicitUnitForm::BlockWithoutTail {
                    discards_value: discarded.is_some(),
                }
            }
            UnitSiteForm::IfWithoutElse => ImplicitUnitForm::IfWithoutElse,
            UnitSiteForm::BareReturn => ImplicitUnitForm::BareReturn,
        };
        TirDiagnostic::error(
            primary,
            TirTypeError::ImplicitUnit {
                form,
                expected: context.to_plain(),
                admits_unit: whole && self.cached_subtype(&Ty::null(), context),
            },
        )
    }

    /// The report for `extra` escaping the clause `declared` at `at`; `None`
    /// when `extra` holds nothing that can be thrown.
    fn throws_violation(
        &mut self,
        at: ExprId,
        declared: &ClosedTy,
        extra: &ClosedTy,
    ) -> Option<TirTypeError> {
        // A synthetic effect parameter traces to a CALLBACK parameter: the
        // report names it.
        if let InferTy::TypeVar(param) = extra.kind()
            && baml_type::is_synthetic_effect_param(param.name())
            && let Some(callback_name) = self.callback_param_for_effect(param)
        {
            return Some(TirTypeError::CallbackThrowsContractViolation {
                callback_name,
                declared: declared.to_plain(),
                concrete_throws: None,
            });
        }
        let extra = throws_clause_union(crate::throw_facts::flatten_declared_ty_to_facts(
            &extra.to_plain(),
        ))?;
        let declared = declared.to_plain();
        let unknown_help = match &extra {
            baml_type::Ty::Unknown => true,
            baml_type::Ty::Union(members) => members.contains(&baml_type::Ty::Unknown),
            _ => false,
        }
        .then(|| self.unknown_throws_help(&declared, at));
        Some(TirTypeError::ThrowsContractViolation {
            declared,
            extra,
            unknown_help,
        })
    }

    /// How a finalized receiver type is spelled where a message takes a name.
    fn finalized_name(&mut self, ty: &Ty) -> baml_type::Name {
        baml_type::Name::new(self.plain_finalized(ty).spell(&self.viewpoint()))
    }

    fn interface_name(&self, interface: &InferInterface) -> baml_type::Name {
        baml_type::Name::new(self.qualified_interface_display(interface))
    }

    /// A note for each goal whose confirmed impl required a reported goal,
    /// the nearest first (rustc's "required for `X` to implement `I`"), all
    /// at the reported expression: they tie a bound replayed from an impl
    /// header back to the goal the program wrote. A self-satisfying impl
    /// repeats one requirement down its chain, which is noted once.
    fn required_for_notes(
        &mut self,
        at: ExprId,
        required_for: &[obligations::RequiredFor],
    ) -> Vec<RelatedNote<'db>> {
        let vp = self.viewpoint();
        let mut notes: Vec<RelatedNote<'db>> = Vec::new();
        for goal in required_for.iter().rev() {
            let interface = self.with_unsolved_pins_elided(&goal.interface.existential());
            let message = format!(
                "required for `{}` to implement `{}`",
                self.plain_finalized(&goal.subject).render_with(&vp),
                self.plain_finalized(&interface).render_with(&vp),
            );
            if notes.iter().all(|note| note.message != message) {
                notes.push(RelatedNote::new(RelatedLocation::Expr(at), message));
            }
        }
        notes
    }

    /// `interface` (an existential) without the pins inference never solved.
    /// A failed goal leaves its pins open - only the impl that proved it
    /// would have bound them - so they say nothing about what the user has
    /// to fix, and the interface reads better named by the part that DID
    /// resolve. Not a spelling rule: an unsolved type printing as `!error`
    /// is a true report of an inference failure and is left alone
    /// everywhere else.
    fn with_unsolved_pins_elided(&mut self, interface: &Ty) -> Ty {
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
    /// re-canonicalized. Projections are left as they are in a type that
    /// carries an error.
    /// The [`ClosedTy`] return IS the finalize guarantee: nothing leaves
    /// this function still carrying a variable.
    pub(super) fn finalize_ty(&mut self, ty: &Ty) -> ClosedTy {
        let erased = erase_infer(&self.table.resolve_completely(ty));
        if erased.has_error() {
            return self.canonicalize_unions(&erased);
        }
        self.canonicalize_unions(&self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL))
    }

    fn finalize_in_place(&mut self, ty: &mut Ty) {
        *ty = self.finalize_ty(ty).into_ty();
    }

    /// Finalize a written type for runtime emission. This performs the same
    /// substitution, inference cleanup, and mandatory projection reduction as
    /// semantic finalization, but deliberately leaves every union node in its
    /// written order instead of applying union set algebra.
    fn finalize_emission_ty(&mut self, ty: &Ty) -> ClosedTy {
        let erased = erase_infer(&self.table.resolve_completely(ty));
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

    fn deduped_unions_memo(&mut self, ty: &Ty, memo: &mut FxHashMap<Ty, Ty>) -> Ty {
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
