//! Pattern typing and match exhaustiveness.
//!
//! [`InferenceContext::lower_pattern`] types one pattern against a scrutinee:
//! it records what each binding holds, reports a pattern that can never match,
//! and returns a [`PatternOutcome`] - the type the match proves, and the
//! pattern as `crate::exhaustiveness` reads it, which judges the arms of a
//! `match` together.

use baml_compiler2_ast::{ExprBody, ExprId, FieldPat, MatchArmId, PatId, Pattern};
use baml_compiler2_hir::{contributions::Definition, loc::DeclRef, semantic_index::BindingId};
use baml_type::{
    DeclName, Name,
    interned::{ClosedTy, InferInterface, InferTy, OpenTy, Ty, TyVocabulary as _},
    normalize::TypeContext as _,
};

use super::{
    Expectation, InferenceContext, PendingDiag, Suppress,
    flow::{CondFacts, TestPosition},
    obligations::InterfaceInstantiation,
};
use crate::{
    diagnostics::TirTypeError,
    exhaustiveness::{Ctor, DPat, PatCtx, SliceShape, check_match},
    extern_loc::{
        AliasRef, ClassRef, EnumRef, InterfaceRef, mounted_alias_loc, mounted_class_loc,
        mounted_enum_loc, mounted_interface_loc,
    },
    layout,
    lower::ResolvedTypeDefinition,
    package_interface::ExportedType,
};

/// The type a path names, declared in source or by a package served from its
/// interface.
pub(super) enum DeclaredType<'db> {
    Class(ClassRef<'db>),
    Interface(InterfaceRef<'db>),
    Alias(AliasRef<'db>),
    Enum(EnumRef<'db>),
}

/// What lowering one pattern against a scrutinee found.
pub(super) struct PatternOutcome {
    /// The pattern as the usefulness analysis reads it.
    pub dpat: DPat,
    /// What a scrutinee that matches is known to be.
    pub matched_ty: Ty,
    /// The type to record for the pattern where it is not `matched_ty`: a
    /// binding records the type that was written, while `matched_ty` stays
    /// the refined one that narrows the scrutinee.
    pub recorded_ty: Option<Ty>,
    /// The pattern matches every scrutinee value: it is irrefutable.
    pub covers_type: bool,
    /// The pattern matches every value of its own `matched_ty`: it is
    /// refutable by type alone. Only then does a failed match rule the type
    /// out - a `Foo { x: 1 }` failing says nothing about `Foo`.
    pub consumes_matched: bool,
}

impl PatternOutcome {
    /// A pattern that writes no type: it takes everything `reaching` it.
    fn catch_all(reaching: &Ty) -> Self {
        PatternOutcome {
            dpat: DPat::Wildcard,
            matched_ty: reaching.clone(),
            recorded_ty: None,
            covers_type: true,
            consumes_matched: true,
        }
    }

    /// A pattern an error is reported in. Its row matches anything, so the
    /// match does not report missing cases on top.
    fn error(matched_ty: Ty) -> Self {
        PatternOutcome {
            dpat: DPat::Wildcard,
            matched_ty,
            recorded_ty: None,
            covers_type: false,
            consumes_matched: false,
        }
    }

    fn recorded(&self) -> &Ty {
        self.recorded_ty.as_ref().unwrap_or(&self.matched_ty)
    }
}

impl<'db> InferenceContext<'db> {
    /// Types a `match`: each arm's pattern against the scrutinee, its body
    /// with the scrutinee narrowed, then the unguarded arms together (a guard
    /// may fail, so a guarded arm covers nothing). A match that does not
    /// cover its scrutinee is an error.
    pub(super) fn infer_match(
        &mut self,
        body: &ExprBody,
        match_expr: ExprId,
        scrutinee: ExprId,
        scrutinee_ownership: baml_compiler2_ast::BindingOwnership,
        arms: &[MatchArmId],
        expected: &Expectation,
    ) -> Ty {
        let written_scrutinee = self
            .type_refs
            .match_scrutinee_types
            .get(&match_expr)
            .copied();
        let scrut_ty = match written_scrutinee {
            // The arms are judged against the annotation, even where the
            // scrutinee's current value is narrower.
            Some(type_ref) => {
                let annotation = self.lower_body_annotation(type_ref);
                self.check_expr(body, scrutinee, &annotation);
                annotation
            }
            None => self.infer_expr(body, scrutinee, &Expectation::None),
        };
        let scrut = self.scrutinee_demand(&scrut_ty);
        let refused_open = self.refuse_open_scrutinee(body, scrutinee, arms, &scrut);
        // The scrutinee's local, with what of it reaches the next arm. This is
        // `residual` below, but for literals that are still fresh: `scrut`
        // drops that, and a `let` in an arm widens by it.
        let mut scrut_local = self.narrowable_binding(body, scrutinee).map(|binding| {
            let held = match written_scrutinee {
                Some(_) => scrut.clone(),
                None => self.held_ty(binding),
            };
            (binding, held)
        });
        let branch_expectation = expected.adjust_for_branches(&mut self.table);

        let entry_diverges = self.diverges();
        let mut entry_flow = self.flow.clone();
        let mut arm_flows = Vec::new();
        let mut arm_values = Vec::new();
        let mut unguarded: Vec<DPat> = Vec::new();
        let mut unguarded_bodies: Vec<ExprId> = Vec::new();
        let mut any_pattern_error = false;
        let mut all_diverge = super::Diverges::Always;
        // The scrutinee minus what earlier unguarded arms took by type: what
        // a later catch-all arm binds.
        let mut residual = scrut.clone();
        for &arm_id in arms {
            let arm = &body.match_arms[arm_id];
            // An arm whose pattern has an error matches something other than
            // what was meant, so which arms it leaves unreachable says
            // nothing. Only a malformed pattern reports `Final`: one that is
            // well formed but matches nothing reports against the scrutinee.
            let reported = self.journals.pending_diags.len();
            let outcome = self.lower_pattern_reaching(body, arm.pattern, &scrut, &residual);
            any_pattern_error |= outcome.matched_ty.has_error()
                || self.journals.pending_diags[reported..]
                    .iter()
                    .any(|pending| matches!(pending, PendingDiag::Final(_)));
            if let Some((binding, held)) = &scrut_local {
                let narrowed = self.narrow_meet(held, &outcome.matched_ty);
                self.flow.insert(*binding, narrowed);
            }
            self.set_diverges(super::Diverges::Maybe);
            if let Some(guard) = arm.guard {
                let (_, guard_facts) = self.check_condition(body, guard);
                self.apply_facts(&guard_facts.when_true);
            }
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_diverge = all_diverge.and(self.diverges());
            arm_values.push((arm.body, arm_ty));
            // A later arm runs after this guard, whether or not it passed:
            // the facts about what it writes do not reach that arm. Where it
            // writes the scrutinee, what an arm matches is no longer what
            // the scrutinee holds. This comes before `end_branch`, which
            // hands `entry_flow` to the next arm.
            if let Some(guard) = arm.guard {
                let assigned = self.assigned_bindings(body, guard);
                for binding in &assigned {
                    entry_flow.remove(binding);
                }
                scrut_local = scrut_local.filter(|(binding, _)| !assigned.contains(binding));
            }
            arm_flows.extend(self.end_branch(entry_flow.clone()));
            if arm.guard.is_none() {
                if outcome.consumes_matched {
                    residual = self.narrow_minus(&residual, &outcome.matched_ty);
                    if let Some((_, held)) = &mut scrut_local {
                        *held = self.narrow_minus(held, &outcome.matched_ty);
                    }
                }
                unguarded.push(outcome.dpat);
                unguarded_bodies.push(arm.body);
            }
        }
        self.set_diverges(entry_diverges.or(all_diverge));
        let report = (!refused_open && !scrut.has_error()).then(|| {
            // The arms of an open scrutinee only bind, which any column
            // judges alike.
            let column = if scrut.is_closed() {
                scrut.clone()
            } else {
                Ty::intern(InferTy::Unknown)
            };
            check_match(self, &unguarded, &column)
        });
        // Like an `if`, the code after the match has the facts every arm
        // that completes agrees on - and, where a value may reach no arm,
        // those of the fall-through.
        let falls_through = match &report {
            Some(report) => !report.missing.is_empty(),
            None => !matches!(residual.kind(), InferTy::Never),
        };
        if falls_through {
            let mut fall_through = entry_flow;
            if let Some((binding, held)) = &scrut_local {
                fall_through.insert(*binding, held.clone());
            }
            arm_flows.push(fall_through);
        }
        if let Some(flow) = self.merge_reaching(arm_flows) {
            self.flow = flow;
        }
        // `match (borrow mut x)` may mutate `x` through a `borrow mut` arm,
        // invalidating any flow narrowing on `x`.
        if scrutinee_ownership == baml_compiler2_ast::BindingOwnership::BorrowMut
            && let Some((binding, _)) = &scrut_local
        {
            self.flow.remove(binding);
        }
        let (joined, units) = self.join_values(&arm_values, expected);

        let Some(report) = report else {
            return Ty::error();
        };
        if !any_pattern_error {
            for &arm in &report.unreachable {
                self.report_error(unguarded_bodies[arm], TirTypeError::UnreachableArm);
            }
        }
        if !report.missing.is_empty() {
            let viewpoint = self.viewpoint();
            let mut missing: Vec<String> = report
                .missing
                .iter()
                .map(|witness| witness.render(self, &viewpoint))
                .collect();
            if missing.len() == crate::exhaustiveness::MAX_MISSING {
                missing.push("...".to_string());
            }
            self.report(PendingDiag::NonExhaustiveMatch {
                expr: match_expr,
                scrutinee: scrut,
                missing,
            });
            self.result.non_exhaustive_matches.insert(match_expr);
            return Ty::error();
        }
        self.carry_units(match_expr, units);
        joined
    }

    /// Whether the scrutinee of a `match` is still being inferred where an
    /// arm needs its structure. An arm that writes a type or a shape is typed
    /// against that structure here, so the type must be known, like the base
    /// of a member access, whatever a variable later solves to. Arms that
    /// only bind take the scrutinee as it is.
    ///
    /// The report owns the open classes: they get no "cannot infer" of their
    /// own, and a class an earlier error owns is that error's cascade.
    fn refuse_open_scrutinee(
        &mut self,
        body: &ExprBody,
        scrutinee: ExprId,
        arms: &[MatchArmId],
        scrut: &Ty,
    ) -> bool {
        let refused = !scrut.has_error()
            && !scrut.is_closed()
            && arms
                .iter()
                .any(|&arm| !binds_without_a_type(body, body.match_arms[arm].pattern));
        if refused {
            let roots = self.table.open_roots_in(scrut);
            let owed = roots.iter().any(|&root| !self.table.is_tainted(root));
            for root in roots {
                self.table.taint_root(root);
            }
            if owed {
                let full_type = self.plain_finalized(scrut);
                self.report_error(scrutinee, TirTypeError::TypeMustBeKnown { full_type });
            }
        }
        refused
    }

    /// The type every pattern site lowers against: resolved, with variables
    /// solved from the evidence so far, since neither exhaustiveness nor
    /// narrowing can wait.
    pub(super) fn scrutinee_demand(&mut self, ty: &Ty) -> Ty {
        let resolved = self.table.resolve_completely(ty);
        let resolved = if resolved.has_infer() {
            self.force_occurring_vars(&resolved)
        } else {
            resolved
        };
        self.matrix_scrut(&resolved)
    }

    /// What a pattern test of a scrutinee proves about it, when it is a
    /// narrowable `binding`: the test splits what the binding holds, not the
    /// widened or normalized form the pattern lowers against.
    pub(super) fn pattern_facts(
        &mut self,
        binding: Option<BindingId>,
        outcome: &PatternOutcome,
    ) -> CondFacts {
        let Some(binding) = binding else {
            return CondFacts::default();
        };
        let held = self.held_ty(binding);
        self.type_test_facts(
            binding,
            &held,
            &outcome.matched_ty,
            outcome.consumes_matched,
        )
    }

    pub(super) fn infer_pattern_test(
        &mut self,
        body: &ExprBody,
        scrutinee: ExprId,
        pattern: PatId,
        silent: bool,
        borrow_mut: bool,
    ) -> CondFacts {
        let binding = self.narrowable_binding(body, scrutinee);
        if borrow_mut && let Some(binding) = binding {
            self.flow.remove(&binding);
        }
        let scrut_ty = self.infer_expr(body, scrutinee, &Expectation::None);
        let scrut = match binding {
            Some(binding) if borrow_mut => self.binding_declared_ty(binding),
            Some(binding) => self.binding_flow_ty(binding),
            None => scrut_ty,
        };
        let scrut = self.scrutinee_demand(&scrut);
        let outcome = if silent {
            self.with_suppressed(Suppress::SilentTest, |this| {
                this.lower_pattern_with_mut(body, pattern, &scrut, borrow_mut)
            })
        } else {
            self.lower_pattern_with_mut(body, pattern, &scrut, borrow_mut)
        };
        self.pattern_facts(binding, &outcome)
    }

    /// `expr is pattern`, a `bool`. Asking whether a value has a type it
    /// never has is legal and answers `false`, except as the condition of a
    /// branch on a narrowable local: there the branch is dead code.
    pub(super) fn infer_is(
        &mut self,
        body: &ExprBody,
        scrutinee: ExprId,
        pattern: PatId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let silent =
            position == TestPosition::Value || self.narrowable_binding(body, scrutinee).is_none();
        let facts = self.infer_pattern_test(body, scrutinee, pattern, silent, false);
        (Ty::bool(), facts)
    }

    /// Destructuring `let`: the pattern lowers against the initializer's
    /// type, widened as at any binding. Without an `else`, the pattern must
    /// be irrefutable.
    pub(super) fn infer_let_destructure(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        initializer: Option<ExprId>,
        has_else: bool,
        borrow_mut: bool,
    ) -> PatternOutcome {
        let init_ty = match initializer {
            Some(init) => {
                if borrow_mut && let Some(binding) = self.narrowable_binding(body, init) {
                    self.flow.remove(&binding);
                }
                // A class destructure tells a generic call what to return.
                // It only informs: the pattern walk below is the check.
                let informed = self.pattern_informative_ty(body, pattern);
                let expectation = match informed.clone() {
                    Some(informed) => Expectation::has_type(informed),
                    None if matches!(
                        body.patterns[pattern],
                        Pattern::Wildcard { subpat: None, .. }
                    ) =>
                    {
                        Expectation::Discarded
                    }
                    None => Expectation::None,
                };
                let ty = self.infer_expr(body, init, &expectation);
                if let Some(informed) = informed
                    && ty.has_infer()
                {
                    let _ = self.sub(&ty, &informed);
                }
                self.widen_fresh(&ty)
            }
            None => Ty::error(),
        };
        let resolved = self.scrutinee_demand(&init_ty);
        let outcome = self.lower_pattern_with_mut(body, pattern, &resolved, borrow_mut);
        if !has_else
            && !outcome.covers_type
            && !outcome.matched_ty.has_error()
            && !resolved.has_error()
            && !resolved.has_infer()
        {
            self.report_error(
                pattern,
                TirTypeError::RefutablePatternInLet {
                    context: crate::diagnostics::IrrefutableContextKind::Let,
                },
            );
        }
        outcome
    }

    /// The type a pattern asks of its initializer, if it names one class: a
    /// class pattern's head, with variables for unwritten arguments.
    fn pattern_informative_ty(&mut self, body: &ExprBody, pat: PatId) -> Option<Ty> {
        match &body.patterns[pat] {
            Pattern::Bind { subpat, .. } | Pattern::Wildcard { subpat, .. } => {
                self.pattern_informative_ty(body, (*subpat)?)
            }
            Pattern::Class { class: path, .. } => {
                let Some(DeclaredType::Class(class)) = self.pattern_head(path) else {
                    return None;
                };
                let name = layout::class_head(self.db, class);
                let arity = layout::class_generic_params(self.db, class).len();
                let args = if self.type_refs.pattern_class_args.contains_key(&pat) {
                    self.written_pattern_args(pat, name.name(), arity)
                } else {
                    (0..arity).map(|_| self.table.new_var_ty()).collect()
                };
                Some(crate::lower::class_ty(self.lang(), name, args))
            }
            Pattern::Or(alternatives) => {
                let mut informative = None;
                for &alternative in alternatives {
                    if let Some(ty) = self.pattern_informative_ty(body, alternative)
                        && informative.replace(ty).is_some()
                    {
                        return None;
                    }
                }
                informative
            }
            _ => None,
        }
    }

    /// The canonical form of a scrutinee: aliases expanded and unions
    /// flattened, so its members can be read off it. The normalizer takes
    /// neither an open type nor an error.
    pub(super) fn matrix_scrut(&self, ty: &Ty) -> Ty {
        match ClosedTy::try_from(ty) {
            Ok(closed) if !ty.has_error() => self
                .canonical_cache
                .normalize(&closed, &self.facts)
                .into_ty(),
            Ok(_) | Err(OpenTy) => ty.clone(),
        }
    }

    /// The binding `expr` reads, when it is a bare local that narrowing may
    /// refine.
    pub(super) fn narrowable_binding(&self, body: &ExprBody, expr: ExprId) -> Option<BindingId> {
        use baml_compiler2_hir::semantic_index::PathResolution;
        let baml_compiler2_ast::Expr::Path(segments) = &body.exprs[expr] else {
            return None;
        };
        if segments.len() != 1 {
            return None;
        }
        match self.index.path_resolution(self.metadata_key(expr)?) {
            Some(PathResolution::Local(binding)) => self.narrowable(binding),
            _ => None,
        }
    }

    /// `binding`, unless a lambda captures it: a captured binding is never
    /// narrowed, since the lambda could write it.
    pub(super) fn narrowable(&self, binding: BindingId) -> Option<BindingId> {
        let captured = self
            .index
            .scope_bindings
            .get(binding.scope.index() as usize)
            .is_some_and(|bindings| bindings.captured_bindings.contains(&binding));
        (!captured).then_some(binding)
    }

    // -- Lowering, by kind of pattern -----------------------------------------

    /// Lowers one pattern against a resolved scrutinee type, recording the
    /// type of every pattern node in it.
    pub(super) fn lower_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
    ) -> PatternOutcome {
        self.lower_pattern_with_mut(body, pat, scrut, false)
    }

    /// [`Self::lower_pattern`] with an inherited `borrow mut` context so
    /// type-ascribed mutable bindings reject covariant widening past `scrut`.
    pub(super) fn lower_pattern_with_mut(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        borrow_mut: bool,
    ) -> PatternOutcome {
        self.lower_pattern_reaching_with_mut(body, pat, scrut, scrut, borrow_mut)
    }

    /// [`Self::lower_pattern`] for a pattern that only part of the scrutinee
    /// can reach: `reaching` is the scrutinee minus the values that earlier
    /// `match` arms consumed. A pattern that writes no type of its own (`_`,
    /// a bare `let name`, a chain of bare bindings) takes whatever reaches
    /// it, so `reaching` is its type. Every other pattern is typed by what
    /// it writes, against `scrut`.
    fn lower_pattern_reaching(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        reaching: &Ty,
    ) -> PatternOutcome {
        self.lower_pattern_reaching_with_mut(body, pat, scrut, reaching, false)
    }

    fn lower_pattern_reaching_with_mut(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        reaching: &Ty,
        borrow_mut: bool,
    ) -> PatternOutcome {
        let resolve_mut = |ownership: Option<baml_compiler2_ast::BindingOwnership>| match ownership
        {
            Some(baml_compiler2_ast::BindingOwnership::BorrowMut) => true,
            Some(_) => false,
            None => borrow_mut,
        };
        let outcome = match &body.patterns[pat] {
            Pattern::Wildcard { subpat: None, .. } | Pattern::Bind { subpat: None, .. } => {
                PatternOutcome::catch_all(reaching)
            }
            // Every binding in a chain takes the type of its last link.
            Pattern::Bind {
                subpat: Some(sub),
                ownership,
                ..
            }
            | Pattern::Wildcard {
                subpat: Some(sub),
                ownership,
            } => {
                let eff_mut = resolve_mut(*ownership);
                self.lower_pattern_reaching_with_mut(body, *sub, scrut, reaching, eff_mut)
            }
            Pattern::Type(_) => {
                let tested = match self.type_refs.pattern_types.get(&pat).copied() {
                    Some(type_ref) => self.lower_body_annotation(type_ref),
                    None => Ty::error(),
                };
                if borrow_mut {
                    self.check_borrow_mut_pattern_ty(pat, scrut, &tested);
                }
                self.lower_type_pattern(pat, scrut, &tested)
            }
            Pattern::Class { class, fields, .. } => {
                self.lower_class_pattern(body, pat, class, fields, scrut)
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => self.lower_array_pattern(body, pat, prefix, rest.as_ref(), suffix, scrut),
            Pattern::Tuple { elements, .. } => self.lower_tuple_pattern(body, pat, elements, scrut),
            Pattern::Or(alternatives) => {
                self.lower_or_pattern(body, pat, alternatives, scrut, reaching, borrow_mut)
            }
        };
        self.result
            .type_of_pat
            .insert(pat, outcome.recorded().clone());
        outcome
    }

    /// Rejects a `borrow mut` type pattern whose recorded type is wider than
    /// `scrut`: writing through the mutable binding could store a value `scrut`
    /// does not admit. Narrowing (`recorded <: scrut`) remains sound for
    /// refutable matches, and disjoint dead patterns report `PatternScrutMismatch`.
    fn check_borrow_mut_pattern_ty(&mut self, pat: PatId, scrut: &Ty, recorded: &Ty) {
        if recorded.has_error()
            || scrut.has_error()
            || self.dead_pattern_is_quiet()
            || self.provable_subtype(recorded, scrut)
            || self.provably_disjoint(scrut, recorded)
        {
            return;
        }
        let expected = self.plain_finalized(scrut);
        let got = self.plain_finalized(recorded);
        self.report_error(
            pat,
            TirTypeError::MutBorrowTypeMismatch {
                expected,
                got,
                site: crate::diagnostics::MutBorrowSite::Binding,
            },
        );
    }

    /// Every alternative is tried on the value that reached the whole
    /// pattern. One that cannot match is just never taken; the pattern is
    /// dead when none can.
    fn lower_or_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        alternatives: &[PatId],
        scrut: &Ty,
        reaching: &Ty,
        borrow_mut: bool,
    ) -> PatternOutcome {
        let check_as_union = borrow_mut && is_pure_type_ascription(body, pat);
        let child_mut = borrow_mut && !check_as_union;
        let outcomes: Vec<PatternOutcome> = self.with_suppressed(Suppress::OrPattern, |this| {
            alternatives
                .iter()
                .map(|&alternative| {
                    this.lower_pattern_reaching_with_mut(
                        body,
                        alternative,
                        scrut,
                        reaching,
                        child_mut,
                    )
                })
                .collect()
        });
        let recorded: Vec<Ty> = outcomes.iter().map(|o| o.recorded().clone()).collect();
        let recorded = self.union_of(&recorded);
        if check_as_union {
            self.check_borrow_mut_pattern_ty(pat, scrut, &recorded);
        }
        self.check_pattern_type_overlap(pat, scrut, &recorded);

        // Alternatives bind the same names, which the arm reads as one: their
        // types must agree.
        let mut first: rustc_hash::FxHashMap<Name, Ty> = rustc_hash::FxHashMap::default();
        for &alternative in alternatives {
            let mut binds = Vec::new();
            collect_bind_types(self, body, alternative, &mut binds);
            for (name, ty) in binds {
                if ty.has_error() || ty.has_infer() {
                    continue;
                }
                let existing = first.entry(name.clone()).or_insert_with(|| ty.clone());
                if *existing != ty {
                    let first = existing.clone();
                    self.report(PendingDiag::OrBindingConflict {
                        pat,
                        name,
                        first,
                        other: ty,
                    });
                }
            }
        }
        let matched: Vec<Ty> = outcomes.iter().map(|o| o.matched_ty.clone()).collect();
        PatternOutcome {
            matched_ty: self.join(&matched),
            recorded_ty: None,
            covers_type: outcomes.iter().any(|outcome| outcome.covers_type),
            consumes_matched: outcomes.iter().all(|outcome| outcome.consumes_matched),
            dpat: DPat::Or(outcomes.into_iter().map(|outcome| outcome.dpat).collect()),
        }
    }

    /// A pattern that tests for a type: `let x: T`, a literal, an enum
    /// variant, `null`.
    fn lower_type_pattern(&mut self, pat: PatId, scrut: &Ty, tested: &Ty) -> PatternOutcome {
        if tested.has_error() {
            return PatternOutcome::error(tested.clone());
        }
        let covers = self.provable_subtype(scrut, tested);
        if !covers {
            if self.tuple_type_test_never_matches(scrut, tested) {
                // Unlike other dead tests this one is reported in an `is`
                // that is only a value.
                if !self.suppressed(Suppress::OrPattern) && !self.suppressed(Suppress::RestReject) {
                    self.report(PendingDiag::TupleTypeTestNeverMatches {
                        pat,
                        scrutinee: scrut.clone(),
                        tested: tested.clone(),
                    });
                }
            } else {
                self.check_pattern_type_overlap(pat, scrut, tested);
            }
        }
        PatternOutcome {
            dpat: if covers {
                DPat::Wildcard
            } else {
                self.type_test_dpat(tested)
            },
            matched_ty: self.narrow_meet(scrut, tested),
            recorded_ty: Some(tested.clone()),
            covers_type: covers,
            consumes_matched: true,
        }
    }

    /// A test for `ty`: one alternative for each of its members, since
    /// earlier arms may have covered them one at a time.
    fn type_test_dpat(&self, ty: &Ty) -> DPat {
        let tests = self
            .union_members(ty)
            .into_iter()
            .map(|member| DPat::ctor(Ctor::Type(member)))
            .collect();
        DPat::Or(tests)
    }

    fn tuple_type_test_never_matches(&self, scrut: &Ty, tested: &Ty) -> bool {
        let is_tuple = |ty: &Ty| matches!(ty.kind(), InferTy::Tuple(_));
        is_tuple(&self.expand_alias_ty(tested))
            && self.union_members(scrut).iter().any(is_tuple)
            && self.provably_disjoint(scrut, tested)
    }

    fn dead_pattern_is_quiet(&self) -> bool {
        self.suppressed(Suppress::OrPattern)
            || self.suppressed(Suppress::SilentTest)
            || self.suppressed(Suppress::RestReject)
    }

    /// Reports a pattern whose type shares no value with the scrutinee.
    fn check_pattern_type_overlap(&mut self, pat: PatId, scrut: &Ty, tested: &Ty) {
        if !self.dead_pattern_is_quiet() && self.provably_disjoint(scrut, tested) {
            self.report(PendingDiag::PatternScrutMismatch {
                pat,
                expected: scrut.clone(),
                found: tested.clone(),
            });
        }
    }

    /// Whether `a` and `b` provably share no value. Nothing is known of a
    /// type that has an error or is still open.
    pub(super) fn provably_disjoint(&self, a: &Ty, b: &Ty) -> bool {
        if a.has_error() || b.has_error() {
            return false;
        }
        let (Ok(a_closed), Ok(b_closed)) = (ClosedTy::try_from(a), ClosedTy::try_from(b)) else {
            return false;
        };
        let (a_plain, b_plain) = (a_closed.to_plain(), b_closed.to_plain());
        // The oracle decides by unification, so its `No` counts only when it
        // can see every variable.
        let vars = self.lower.generic_params();
        let oracle_no = baml_type::unify::all_typevars_within(&b_plain, vars)
            && baml_type::unify::all_typevars_within(&a_plain, vars)
            && self.pattern_overlap_verdict(&b_plain, &a_plain) == baml_type::unify::Overlap::No;
        // A ground pair has one more check, since the oracle answers Yes for
        // any two interface types: two instantiations of one interface that
        // differ only in an associated type share no value.
        let ground = |ty: &Ty| !ty.has_typevar() && !ty.has_projection();
        oracle_no || (ground(a) && ground(b) && !self.may_overlap(b, a, 8))
    }

    /// Whether a value of `a` may also be a value of `b`: some member of one
    /// may share a value with some member of the other. `fuel` ends the walk
    /// through a recursive alias, where nothing is ruled out.
    fn may_overlap(&self, a: &Ty, b: &Ty, fuel: u8) -> bool {
        if fuel == 0 || a == b {
            return true;
        }
        let b_members = self.union_members(b);
        self.union_members(a).iter().any(|a| {
            b_members
                .iter()
                .any(|b| self.members_may_overlap(a, b, fuel - 1))
        })
    }

    /// [`Self::may_overlap`] for two types that are not unions.
    fn members_may_overlap(&self, a: &Ty, b: &Ty, fuel: u8) -> bool {
        match (a.kind(), b.kind()) {
            (InferTy::Never, _) => true,
            (InferTy::List(a), InferTy::List(b)) => self.may_overlap(a, b, fuel),
            (
                InferTy::Map {
                    key: a_key,
                    value: a_value,
                },
                InferTy::Map {
                    key: b_key,
                    value: b_value,
                },
            ) => self.may_overlap(a_key, b_key, fuel) && self.may_overlap(a_value, b_value, fuel),
            (InferTy::Tuple(_), InferTy::Tuple(_)) => self.cached_equivalent(a, b),
            // A function that accepts more, or returns less, has both types.
            (InferTy::Function { .. }, InferTy::Function { .. }) => true,
            // One type may implement two interfaces, and one interface at
            // two argument lists. At one argument list its associated types
            // are fixed; a pattern that writes none takes them all.
            (InferTy::Interface(a_name, a_args, a_pins), InferTy::Interface(b_name, b_args, _))
                if a_name != b_name
                    || a_pins.is_empty()
                    || a_args.len() != b_args.len()
                    || !a_args
                        .iter()
                        .zip(b_args)
                        .all(|(a, b)| self.cached_equivalent(a, b)) =>
            {
                true
            }
            _ => self.provable_subtype(a, b) || self.provable_subtype(b, a),
        }
    }

    /// What a destructure's path names. A type parameter or scoped `type`
    /// binding at its head shadows every item, so it names none.
    fn pattern_head(&self, path: &[Name]) -> Option<DeclaredType<'db>> {
        let head = self.lower.path_head(path);
        if self.scoped_type_param_heads(head, path) {
            return None;
        }
        self.declared_type(&self.lower.resolve_type(head, path)?)
    }

    pub(super) fn declared_type(
        &self,
        definition: &ResolvedTypeDefinition<'db>,
    ) -> Option<DeclaredType<'db>> {
        Some(match *definition {
            ResolvedTypeDefinition::Source(definition) => match definition {
                Definition::Class(class) => DeclaredType::Class(DeclRef::Source(class)),
                Definition::Interface(interface) => {
                    DeclaredType::Interface(DeclRef::Source(interface))
                }
                Definition::TypeAlias(alias) => DeclaredType::Alias(DeclRef::Source(alias)),
                Definition::Enum(enm) => DeclaredType::Enum(DeclRef::Source(enm)),
                Definition::Function(_) | Definition::Let(_) => {
                    unreachable!("a type path names a type")
                }
            },
            ResolvedTypeDefinition::Exported(exported) => match exported {
                ExportedType::Class { qtn, .. } => {
                    DeclaredType::Class(DeclRef::External(mounted_class_loc(self.db, qtn)?))
                }
                ExportedType::Interface { qtn, .. } => {
                    DeclaredType::Interface(DeclRef::External(mounted_interface_loc(self.db, qtn)?))
                }
                ExportedType::TypeAlias { qtn, .. } => {
                    DeclaredType::Alias(DeclRef::External(mounted_alias_loc(self.db, qtn)?))
                }
                ExportedType::Enum { qtn, .. } => {
                    DeclaredType::Enum(DeclRef::External(mounted_enum_loc(self.db, qtn)?))
                }
            },
        })
    }

    /// The type arguments written on a destructure of `name`; empty when
    /// there are none. A count other than `arity` is reported, and the list
    /// then fits it.
    fn written_pattern_args(&mut self, pat: PatId, name: &Name, arity: usize) -> Vec<Ty> {
        let written = self
            .type_refs
            .pattern_class_args
            .get(&pat)
            .cloned()
            .unwrap_or_default();
        let mut args: Vec<Ty> = written
            .iter()
            .map(|&type_ref| self.lower_body_annotation(type_ref))
            .collect();
        if !args.is_empty() && args.len() != arity {
            self.report_error(
                pat,
                TirTypeError::WrongNumberOfTypeArgs {
                    type_name: name.clone(),
                    expected: arity,
                    got: args.len(),
                },
            );
            args.resize_with(arity, Ty::error);
        }
        args
    }

    /// `Head { field: pattern, .. }` for a class or an interface.
    fn lower_class_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        path: &[Name],
        field_pats: &[FieldPat],
        scrut: &Ty,
    ) -> PatternOutcome {
        let head = if scrut.has_error() {
            None
        } else {
            self.class_pattern_head(pat, path, scrut)
        };
        let Some((name, head)) = head else {
            for field in field_pats {
                self.lower_pattern(body, field.pat, &Ty::error());
            }
            return PatternOutcome::error(Ty::error());
        };

        let declared = self.fields(&head);
        let mut fields = vec![DPat::Wildcard; declared.len()];
        let mut fields_cover = true;
        for FieldPat {
            field: field_name,
            pat: field_pat,
            ..
        } in field_pats
        {
            if let Some(index) = declared.iter().position(|(field, _)| field == field_name) {
                let outcome = self.lower_pattern(body, *field_pat, &declared[index].1);
                fields_cover &= outcome.covers_type;
                fields[index] = outcome.dpat;
            } else {
                self.report_error(
                    pat,
                    TirTypeError::UnknownClassField {
                        class_name: name.clone(),
                        field_name: field_name.clone(),
                        suggestions: crate::diagnostics::similar_name_suggestions(
                            field_name,
                            declared.iter().map(|(field, _)| field),
                        ),
                    },
                );
                self.lower_pattern(body, *field_pat, &Ty::error());
            }
        }
        let head_covers = self.provable_subtype(scrut, &head);
        if !head_covers {
            self.check_pattern_type_overlap(pat, scrut, &head);
        }
        let covers_type = head_covers && fields_cover;
        let (ctor, recorded_ty) = match head.kind() {
            // The pattern records the interface it names, which its test and
            // field reads dispatch through whatever the scrutinee is (a class
            // whose field links rename, a type parameter).
            InferTy::Interface(..) => (Ctor::Interface(head.clone()), Some(head.clone())),
            // Arguments that are errors have their own report. The match is
            // judged as if they were right, where there is one way to be.
            InferTy::Class(class, _) => {
                let sole = head
                    .has_error()
                    .then(|| self.sole_member_of_class(scrut, class));
                let class = sole.flatten().unwrap_or_else(|| head.clone());
                (Ctor::Class(class), None)
            }
            // A builtin class that is another type's name (`Array<T>`).
            _ => (Ctor::Type(head.clone()), None),
        };
        PatternOutcome {
            dpat: DPat::Ctor(ctor, fields),
            matched_ty: self.narrow_meet(scrut, &head),
            recorded_ty,
            covers_type,
            consumes_matched: fields_cover,
        }
    }

    /// The type at the head of a class pattern, with the name it goes by. A
    /// head that names none has been reported.
    fn class_pattern_head(
        &mut self,
        pat: PatId,
        path: &[Name],
        scrut: &Ty,
    ) -> Option<(DeclName, Ty)> {
        let Some(definition) = self.pattern_head(path) else {
            let segments: Vec<&str> = path.iter().map(Name::as_str).collect();
            self.report_error(
                pat,
                TirTypeError::UnresolvedType {
                    name: Name::new(segments.join(".")),
                    suggestions: self.lower.type_suggestions(path),
                },
            );
            return None;
        };
        Some(match definition {
            DeclaredType::Class(class) => {
                let name = layout::class_head(self.db, class);
                let args = self.class_pattern_args(pat, class, &name, scrut);
                let head = crate::lower::class_ty(self.lang(), name.clone(), args);
                (name, head)
            }
            DeclaredType::Interface(interface) => {
                let name = layout::interface_head(self.db, interface);
                let head = self.interface_pattern_head(pat, interface, &name, scrut);
                (name, head)
            }
            DeclaredType::Alias(alias) => {
                let name = layout::alias_head(self.db, alias);
                let head = self.aliased_head(pat, alias, &name)?;
                (name, head)
            }
            DeclaredType::Enum(enm) => {
                let name = layout::enum_head(self.db, enm);
                (name.clone(), Ty::intern(InferTy::Enum(name)))
            }
        })
    }

    /// The type that an alias at the head of a class pattern stands for.
    fn aliased_head(&mut self, pat: PatId, alias: AliasRef<'db>, name: &DeclName) -> Option<Ty> {
        let params = layout::alias_generic_params(self.db, alias);
        let args = self.written_pattern_args(pat, name.name(), params.len());
        if !params.is_empty() && args.is_empty() {
            self.report_error(
                pat,
                TirTypeError::GenericClassDestructureRequiresTypeArgs {
                    class_name: name.name().clone(),
                },
            );
            return None;
        }
        let bindings: rustc_hash::FxHashMap<_, _> = params.into_iter().zip(args).collect();
        let value = Ty::from_plain(&layout::alias_value(self.db, alias));
        Some(self.expand_alias_ty(&value.substitute_bindings(&bindings)))
    }

    /// The one member of `scrut` that is an instance of `class`.
    fn sole_member_of_class(&self, scrut: &Ty, class: &DeclName) -> Option<Ty> {
        let mut held = self.union_members(scrut);
        held.retain(|member| matches!(member.kind(), InferTy::Class(name, _) if name == class));
        held.pop().filter(|_| held.is_empty())
    }

    /// A class destructure's type arguments. A generic class must write them;
    /// after that report, the scrutinee's own stand in where one member of it
    /// is the class.
    fn class_pattern_args(
        &mut self,
        pat: PatId,
        class: ClassRef<'db>,
        name: &DeclName,
        scrut: &Ty,
    ) -> Vec<Ty> {
        let generic_count = layout::class_generic_params(self.db, class).len();
        if generic_count > 0 && !self.type_refs.pattern_class_args.contains_key(&pat) {
            self.report_error(
                pat,
                TirTypeError::GenericClassDestructureRequiresTypeArgs {
                    class_name: name.name().clone(),
                },
            );
        }
        let written = self.written_pattern_args(pat, name.name(), generic_count);
        // A class declares no associated types, so every written pin is an
        // error, as in a type position. Its type is lowered for its own errors.
        let pins = self.type_refs.pattern_assoc_bindings.get(&pat).cloned();
        for (pin, type_ref) in pins.iter().flatten() {
            self.report_error(
                pat,
                TirTypeError::UnresolvedType {
                    name: pin.clone(),
                    suggestions: Box::new([]),
                },
            );
            self.lower_body_annotation(*type_ref);
        }
        if !written.is_empty() || generic_count == 0 {
            return written;
        }
        match self
            .sole_member_of_class(scrut, name)
            .as_ref()
            .map(Ty::kind)
        {
            Some(InferTy::Class(_, args)) => args.to_vec(),
            _ => vec![Ty::error(); generic_count],
        }
    }

    /// The interface type an interface destructure tests for: what it writes,
    /// and for what it leaves out, what the scrutinee determines. Every
    /// associated type is pinned, so that a field typed by one
    /// (`value: Self.Item`) has a type; one that nothing determines is
    /// reported and becomes an error.
    fn interface_pattern_head(
        &mut self,
        pat: PatId,
        interface: InterfaceRef<'db>,
        name: &DeclName,
        scrut: &Ty,
    ) -> Ty {
        let declared = layout::interface_assoc_decls(self.db, interface);
        let written_args = self.written_pattern_args(pat, name.name(), declared.params.len());
        let written_pins = self
            .type_refs
            .pattern_assoc_bindings
            .get(&pat)
            .cloned()
            .unwrap_or_default();
        let written_pins: Vec<(Name, Ty)> = written_pins
            .iter()
            .map(|(name, type_ref)| (name.clone(), self.lower_body_annotation(*type_ref)))
            .collect();

        // A member of the scrutinee that is the interface itself, at the
        // written arguments if there are any.
        let members = self.union_members(scrut);
        let existential = members.iter().find_map(|member| match member.kind() {
            InferTy::Interface(member_name, args, pins)
                if member_name == name
                    && (written_args.is_empty()
                        || (written_args.len() == args.len()
                            && written_args
                                .iter()
                                .zip(args)
                                .all(|(a, b)| self.cached_equivalent(a, b)))) =>
            {
                Some(InterfaceInstantiation {
                    args: args.to_vec(),
                    pins: pins.to_vec(),
                })
            }
            _ => None,
        });
        // Else the one instantiation at which every member that implements
        // the interface does so.
        let determined = existential.or_else(|| {
            if !written_args.is_empty() {
                return None;
            }
            let associated: Vec<Name> = declared
                .members
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            let mut provided = None;
            for member in &members {
                let Some(instantiation) = self.implemented_instantiation(
                    member,
                    name,
                    declared.params.len(),
                    &associated,
                ) else {
                    continue;
                };
                if *provided.get_or_insert_with(|| instantiation.clone()) != instantiation {
                    return None;
                }
            }
            provided
        });

        // The scrutinee's own report covers what an open class of it leaves
        // undetermined.
        let quiet = self.open_classes_owned(scrut);
        let (mut args, mut pins) = match determined {
            Some(determined) => (determined.args, determined.pins),
            None => {
                if written_args.is_empty() && !quiet {
                    for param in &declared.params {
                        self.report_error(
                            pat,
                            TirTypeError::CannotInferTypeParameter {
                                name: param.name().clone(),
                            },
                        );
                    }
                }
                (vec![Ty::error(); declared.params.len()], Vec::new())
            }
        };
        if !written_args.is_empty() {
            args = written_args;
        }
        if !written_pins.is_empty() {
            pins = written_pins;
        }
        for (assoc, _) in &declared.members {
            if pins.iter().any(|(name, _)| name == assoc) {
                continue;
            }
            if !quiet {
                self.report_error(
                    pat,
                    TirTypeError::CannotInferAssociatedType {
                        name: assoc.clone(),
                    },
                );
            }
            pins.push((assoc.clone(), Ty::error()));
        }
        Ty::intern(InferTy::Interface(name.clone(), args.into(), pins.into()))
    }

    /// `(a, b)`: tests the arity and each slot, whatever tuple type the value
    /// has. In a type that may hold any tuple, the slots are `unknown`.
    fn lower_tuple_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        elements: &[PatId],
        scrut: &Ty,
    ) -> PatternOutcome {
        let arity = elements.len();
        let structure = self.structurally_resolve(scrut);
        let of_union = matches!(structure.kind(), InferTy::Union(_));
        // The members that may hold such a tuple, with the types of its slots.
        let mut claimed: Vec<(Ty, Vec<Ty>)> = Vec::new();
        for member in self.union_members(&structure) {
            let slots = match member.kind() {
                InferTy::Tuple(slots) if slots.len() == arity => slots.to_vec(),
                InferTy::Never => vec![Ty::never(); arity],
                _ if holds_any_shape(&member) => {
                    vec![Ty::intern(InferTy::Unknown); arity]
                }
                _ => continue,
            };
            if !of_union || self.pattern_fits(body, pat, &member) {
                claimed.push((member, slots));
            }
        }
        if claimed.is_empty() {
            self.with_suppressed(Suppress::OrPattern, |this| {
                this.lower_tuple_elements(body, elements, &vec![Ty::error(); arity]);
            });
            if !self.dead_pattern_is_quiet() && !structure.has_error() && !structure.has_infer() {
                self.report(PendingDiag::PatternScrutMismatch {
                    pat,
                    expected: scrut.clone(),
                    found: Ty::tuple(vec![Ty::intern(InferTy::Unknown); arity]),
                });
            }
            return PatternOutcome::error(Ty::error());
        }

        let single = claimed.len() == 1;
        let mut dpats = Vec::new();
        let mut consumes = true;
        for (member, slots) in &claimed {
            let (fields, covers) = if single {
                self.lower_tuple_elements(body, elements, slots)
            } else {
                self.with_suppressed(Suppress::OrPattern, |this| {
                    this.lower_tuple_elements(body, elements, slots)
                })
            };
            // An open member also holds what is no such tuple.
            consumes &= covers && !holds_any_shape(member);
            let tuple = DPat::Ctor(Ctor::Tuple(arity), fields);
            dpats.push(DPat::Ctor(Ctor::Member(member.clone()), vec![tuple]));
        }
        if !single {
            // The bindings hold what they do in any of the members.
            let slots: Vec<Ty> = (0..arity)
                .map(|slot| {
                    let types: Vec<Ty> = claimed.iter().map(|(_, s)| s[slot].clone()).collect();
                    self.union_of(&types)
                })
                .collect();
            self.lower_tuple_elements(body, elements, &slots);
        }
        PatternOutcome {
            dpat: DPat::Or(dpats),
            matched_ty: if of_union {
                let members: Vec<Ty> = claimed.into_iter().map(|(member, _)| member).collect();
                self.union_of(&members)
            } else {
                structure
            },
            recorded_ty: None,
            covers_type: consumes && !of_union,
            consumes_matched: consumes,
        }
    }

    /// Lowers a tuple pattern's elements against `slots`; also whether every
    /// one of them is irrefutable there.
    fn lower_tuple_elements(
        &mut self,
        body: &ExprBody,
        elements: &[PatId],
        slots: &[Ty],
    ) -> (Vec<DPat>, bool) {
        let mut covers = true;
        let fields = elements
            .iter()
            .zip(slots)
            .map(|(&element, slot)| {
                let outcome = self.lower_pattern(body, element, slot);
                covers &= outcome.covers_type;
                outcome.dpat
            })
            .collect();
        (fields, covers)
    }

    /// `[a, ..rest, z]`: tests the length and each element, whatever list
    /// type the value has.
    fn lower_array_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        prefix: &[PatId],
        rest: Option<&baml_compiler2_ast::ArrayRestPat>,
        suffix: &[PatId],
        scrut: &Ty,
    ) -> PatternOutcome {
        let ascribed = self
            .type_refs
            .array_ascriptions
            .get(&pat)
            .copied()
            .map(|type_ref| self.lower_body_annotation(type_ref));
        let effective = match &ascribed {
            Some(ascribed) if !ascribed.has_error() => {
                self.check_pattern_type_overlap(pat, scrut, ascribed);
                self.narrow_meet(scrut, ascribed)
            }
            _ => scrut.clone(),
        };
        let effective = self.structurally_resolve(&effective);
        let erroneous = effective.has_error();
        // The members of the scrutinee whose values may be lists. Generics
        // are invariant, so an `int[]` is never an `unknown[]`, and no one
        // list type describes the lists that `unknown`, an interface or a
        // type parameter may hold.
        let mut only_lists = !erroneous;
        let mut holders: Vec<(Ty, Ty)> = Vec::new();
        for member in self.union_members(&effective) {
            only_lists &= matches!(member.kind(), InferTy::List(_));
            if let Some(element) = list_element(&member) {
                holders.push((member, element));
            }
        }
        // Among several, the pattern claims those its ascriptions and nested
        // shapes may fit. One that fits none is dead, and its sub-patterns
        // report that against the elements of them all.
        let holder_count = holders.len();
        let mut claimed = holders.clone();
        if holder_count > 1 {
            claimed.retain(|(member, _)| self.pattern_fits(body, pat, member));
            if claimed.is_empty() {
                claimed = holders;
            }
        }
        let element = if erroneous {
            Ty::error()
        } else if claimed.is_empty() {
            // No value of the scrutinee is a list: the pattern is dead. A
            // written ascription made the report above, and no arm matches a
            // `never`. Unreported, a binding holds what nothing gives it.
            let reported = ascribed.is_none()
                && !self.dead_pattern_is_quiet()
                && !matches!(effective.kind(), InferTy::Never);
            if reported {
                self.report(PendingDiag::ListPatternNeverMatches {
                    pat,
                    scrutinee: scrut.clone(),
                });
                Ty::error()
            } else {
                Ty::never()
            }
        } else {
            let elements: Vec<Ty> = claimed.iter().map(|(_, e)| e.clone()).collect();
            self.union_of(&elements)
        };
        let matched_ty = if claimed.is_empty() {
            effective
        } else {
            let members: Vec<Ty> = claimed.iter().map(|(member, _)| member.clone()).collect();
            self.union_of(&members)
        };
        let mut sub_dpats = Vec::new();
        for &sub in prefix {
            sub_dpats.push(self.lower_pattern(body, sub, &element).dpat);
        }
        if let Some(rest) = rest
            && let Some(rest_pat) = rest.pat
        {
            // The rest binds the sliced middle, a list of the element, so it
            // must be a binding. A rejected one still lowers, to record its
            // bindings, without further reports.
            let shape_ok = rest_pattern_shape_ok(body, rest_pat);
            if !shape_ok && !self.suppressed(Suppress::RestReject) {
                self.report_error(rest_pat, TirTypeError::RestSubPatternNotBinding);
            }
            let rest_ty = Ty::list(element.clone());
            if shape_ok {
                let outcome = self.lower_pattern(body, rest_pat, &rest_ty);
                if !outcome.covers_type
                    && let Some(found) = outcome.recorded_ty
                    && !rest_ty.has_error()
                    && !self.provably_disjoint(&rest_ty, &found)
                {
                    self.report(PendingDiag::PatternScrutMismatch {
                        pat: rest_pat,
                        expected: rest_ty,
                        found,
                    });
                }
            } else {
                self.with_suppressed(Suppress::RestReject, |this| {
                    this.lower_pattern(body, rest_pat, &rest_ty)
                });
            }
        }
        for &sub in suffix {
            sub_dpats.push(self.lower_pattern(body, sub, &element).dpat);
        }
        let shape = match rest {
            Some(_) => SliceShape::Variable {
                prefix: prefix.len(),
                suffix: suffix.len(),
            },
            None => SliceShape::Fixed(sub_dpats.len()),
        };
        // `[..]` is every list.
        let any_length = rest.is_some() && sub_dpats.is_empty();
        let slice = DPat::Ctor(Ctor::Slice(shape), sub_dpats);
        // Each claimed list type is a test of its own: the ascription may tell
        // apart lists of one shape.
        let dpat = if claimed.is_empty() {
            slice
        } else {
            let claim = |(member, _): &(Ty, _)| {
                DPat::Ctor(Ctor::Member(member.clone()), vec![slice.clone()])
            };
            DPat::Or(claimed.iter().map(claim).collect())
        };
        PatternOutcome {
            dpat,
            matched_ty,
            recorded_ty: None,
            covers_type: any_length
                && ascribed.is_none()
                && only_lists
                && claimed.len() == holder_count,
            consumes_matched: any_length
                && !claimed.is_empty()
                && !claimed.iter().any(|(member, _)| holds_any_shape(member)),
        }
    }

    /// Whether `pat` may match a value of `ty`: false only for a provable
    /// misfit, an ascription that shares no value with `ty` or a shape no
    /// value of it has. It picks the members of a union that a tuple or list
    /// pattern is typed against, before the pattern is lowered.
    fn pattern_fits(&mut self, body: &ExprBody, pat: PatId, ty: &Ty) -> bool {
        self.union_members(ty)
            .iter()
            .any(|member| self.pattern_fits_member(body, pat, member))
    }

    fn pattern_fits_member(&mut self, body: &ExprBody, pat: PatId, ty: &Ty) -> bool {
        if matches!(
            ty.kind(),
            InferTy::Unknown
                | InferTy::TypeVar(_)
                | InferTy::AssociatedTypeProjection { .. }
                | InferTy::InferVar { .. }
                | InferTy::Error
        ) {
            return true;
        }
        match &body.patterns[pat] {
            Pattern::Wildcard { subpat: None, .. } | Pattern::Bind { subpat: None, .. } => true,
            Pattern::Bind {
                subpat: Some(sub), ..
            }
            | Pattern::Wildcard {
                subpat: Some(sub), ..
            } => match self.pattern_ascription_ty(body, *sub) {
                Some(ascribed) => !self.provably_disjoint(ty, &ascribed),
                None => self.pattern_fits_member(body, *sub, ty),
            },
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                if holds_any_shape(ty) {
                    return true;
                }
                let Some(element) = list_element(ty) else {
                    return false;
                };
                if let Some(type_ref) = self.type_refs.array_ascriptions.get(&pat).copied() {
                    let ascribed = self.lower_body_annotation(type_ref);
                    if self.provably_disjoint(ty, &ascribed) {
                        return false;
                    }
                }
                prefix
                    .iter()
                    .chain(suffix)
                    .all(|&sub| self.pattern_fits(body, sub, &element))
                    && rest
                        .as_ref()
                        .and_then(|rest| rest.pat)
                        .is_none_or(|rest| self.pattern_fits(body, rest, &Ty::list(element)))
            }
            Pattern::Class { class, .. } => self.class_head_fits(class, ty),
            Pattern::Tuple { elements, .. } => match ty.kind() {
                InferTy::Tuple(slots) => {
                    slots.len() == elements.len()
                        && elements
                            .iter()
                            .zip(slots)
                            .all(|(&element, slot)| self.tuple_element_fits(body, element, slot))
                }
                _ => false,
            },
            // A type pattern is its own run-time test.
            Pattern::Type(_) => true,
            Pattern::Or(alternatives) => alternatives
                .iter()
                .any(|&alternative| self.pattern_fits_member(body, alternative, ty)),
        }
    }

    /// [`Self::pattern_fits`] for the slot of a tuple, where a type pattern
    /// tells the tuple types apart.
    fn tuple_element_fits(&mut self, body: &ExprBody, element: PatId, slot: &Ty) -> bool {
        match &body.patterns[element] {
            Pattern::Type(_) => self
                .pattern_ascription_ty(body, element)
                .is_none_or(|tested| !self.provably_disjoint(slot, &tested)),
            Pattern::Or(alternatives) => alternatives
                .iter()
                .any(|&alternative| self.tuple_element_fits(body, alternative, slot)),
            _ => self.pattern_fits(body, element, slot),
        }
    }

    /// Whether a destructure of `path` may match a value of `ty`, which is
    /// neither a union nor a type that may hold any shape. An interface may
    /// match another interface, and any type that has a visible
    /// implementation of it. A path that names nothing is reported by the
    /// lowering.
    fn class_head_fits(&self, path: &[Name], ty: &Ty) -> bool {
        let tested = match self.pattern_head(path) {
            Some(DeclaredType::Class(class)) => {
                let name = layout::class_head(self.db, class);
                let params = layout::class_generic_params(self.db, class);
                crate::lower::class_ty(self.lang(), name, vec![Ty::error(); params.len()])
            }
            Some(DeclaredType::Alias(alias)) => {
                let value = layout::alias_value(self.db, alias);
                self.expand_alias_ty(&Ty::from_plain(&value))
            }
            Some(DeclaredType::Interface(interface)) => {
                let name = layout::interface_head(self.db, interface);
                return matches!(ty.kind(), InferTy::Interface(..))
                    || crate::impls::interface_default_impl(self.db, &name).is_some()
                    || crate::impls::is_compare_interface(self.db, &name)
                    || crate::impls::impl_candidates(self.db, [ty], &name, None)
                        .next()
                        .is_some();
            }
            Some(DeclaredType::Enum(_)) | None => return true,
        };
        match (tested.kind(), ty.kind()) {
            (InferTy::Class(tested, _), InferTy::Class(name, _)) => tested == name,
            // An implementor of it, whatever else the interface holds.
            (InferTy::Class(..), InferTy::Interface(..)) => !self.provably_disjoint(ty, &tested),
            (InferTy::Class(..), _) => false,
            _ => true,
        }
    }

    /// `ty` with its ground projections reduced (`T.Out` at `T = IntOut` is
    /// `int`): overlap and coverage need the type a field holds.
    fn reduced_for_pattern(&self, ty: &Ty) -> Ty {
        match ClosedTy::try_from(ty) {
            Ok(closed) if closed.has_projection() => self.reduce_projections(&closed).into_ty(),
            Ok(_) | Err(OpenTy) => ty.clone(),
        }
    }

    fn interface_field_names(&self, name: &DeclName) -> Vec<Name> {
        layout::interface_ref_of(self.db, name).map_or_else(Vec::new, |interface| {
            layout::interface_field_names(self.db, interface)
        })
    }
}

fn binds_without_a_type(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, true)
}

pub(super) fn takes_every_value(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, false)
}

fn catches_all(body: &ExprBody, pat: PatId, every_alternative: bool) -> bool {
    match &body.patterns[pat] {
        Pattern::Wildcard { subpat: None, .. } | Pattern::Bind { subpat: None, .. } => true,
        Pattern::Bind {
            subpat: Some(sub), ..
        }
        | Pattern::Wildcard {
            subpat: Some(sub), ..
        } => catches_all(body, *sub, every_alternative),
        Pattern::Or(alternatives) => {
            let catches = |&alternative: &PatId| catches_all(body, alternative, every_alternative);
            if every_alternative {
                alternatives.iter().all(catches)
            } else {
                alternatives.iter().any(catches)
            }
        }
        Pattern::Type(_)
        | Pattern::Class { .. }
        | Pattern::Array { .. }
        | Pattern::Tuple { .. } => false,
    }
}

/// Whether `pat` may bind the middle of a list: `_`, or a binding that is at
/// most ascribed a type (`..let name: T[]`).
fn rest_pattern_shape_ok(body: &ExprBody, pat: PatId) -> bool {
    match &body.patterns[pat] {
        Pattern::Wildcard { subpat: None, .. } | Pattern::Bind { subpat: None, .. } => true,
        Pattern::Bind {
            subpat: Some(sub), ..
        }
        | Pattern::Wildcard {
            subpat: Some(sub), ..
        } => matches!(body.patterns[*sub], Pattern::Type(_)) || rest_pattern_shape_ok(body, *sub),
        _ => false,
    }
}

/// Whether values of `ty`, a member of a union, may be tuples or lists of any
/// types, and may be neither: any value at all, an implementor of an
/// interface, whatever a type parameter or projection is instantiated with, a
/// type that is still being inferred, or one that did not unfold.
fn holds_any_shape(ty: &Ty) -> bool {
    matches!(
        ty.kind(),
        InferTy::Unknown
            | InferTy::Interface(..)
            | InferTy::TypeVar(_)
            | InferTy::AssociatedTypeProjection { .. }
            | InferTy::InferVar { .. }
            | InferTy::Error
            | InferTy::TypeAlias(_)
            | InferTy::Union(_)
    )
}

/// The element type of the lists among the values of `ty`, a member of a
/// union; `None` when none of them is a list.
fn list_element(ty: &Ty) -> Option<Ty> {
    match ty.kind() {
        InferTy::List(element) => Some(element.clone()),
        _ if holds_any_shape(ty) => Some(Ty::intern(InferTy::Unknown)),
        _ => None,
    }
}

impl PatCtx for InferenceContext<'_> {
    fn members(&self, ty: &Ty) -> Vec<Ty> {
        self.union_members(ty)
    }

    fn enum_variants(&self, name: &DeclName) -> Vec<Name> {
        self.facts.enum_variants(name).unwrap_or_default()
    }

    fn fields(&self, ty: &Ty) -> Vec<(Name, Ty)> {
        match ty.kind() {
            InferTy::Class(name, args) => {
                let Some(class) = layout::class_ref_of(self.db, name) else {
                    return Vec::new();
                };
                layout::class_fields(self.db, class)
                    .into_iter()
                    .map(|(field, declared)| {
                        let declared = Ty::from_plain(&declared);
                        let ty = crate::lower::substitute_params(&declared, args);
                        (field, self.reduced_for_pattern(&ty))
                    })
                    .collect()
            }
            InferTy::Interface(name, args, pins) => {
                let target = InferInterface::new(name.clone(), args.clone(), pins.clone());
                let field_ty = |field: &Name| {
                    crate::method_resolution::member_on_interface(
                        self.db,
                        self.viewer(),
                        &target,
                        ty,
                        field,
                    )
                    .map_or_else(Ty::error, |member| self.reduced_for_pattern(&member.ty))
                };
                self.interface_field_names(name)
                    .into_iter()
                    .map(|field| {
                        let ty = field_ty(&field);
                        (field, ty)
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn implemented_fields(&self, interface: &Ty, class: &Ty) -> Option<Vec<usize>> {
        let (InferTy::Interface(name, args, pins), InferTy::Class(class_name, _)) =
            (interface.kind(), class.kind())
        else {
            return None;
        };
        if class.has_error() {
            return None;
        }
        let class_ref = layout::class_ref_of(self.db, class_name)?;
        // The block for these arguments: a class may implement one interface
        // at several argument lists, each with field links of its own.
        let goal = InferInterface::new(name.clone(), args.clone(), pins.clone());
        let resolved = crate::impls::resolve_impl(self.db, class, &goal)?;
        self.interface_field_names(name)
            .iter()
            .map(|field| {
                let supplied_by = layout::backing_field(self.db, resolved.block, field);
                let slot = layout::class_field_index(self.db, class_ref, &supplied_by)?;
                usize::try_from(slot).ok()
            })
            .collect()
    }

    fn is_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        self.provable_subtype(sub, sup)
    }

    fn is_disjoint(&self, a: &Ty, b: &Ty) -> bool {
        self.provably_disjoint(a, b)
    }

    fn sealed_subtypes(&self, ty: &Ty) -> Option<Vec<Ty>> {
        use baml_type::normalize::{
            FunctionInterfaceKind, WellKnownHead, function_interface_kind_decl, well_known_decl,
        };
        let InferTy::Interface(head, args, pins) = ty.kind() else {
            return None;
        };
        let lang = self.lang();
        if function_interface_kind_decl(lang, head) != Some(FunctionInterfaceKind::Any) {
            return None;
        }
        let parts: Option<Vec<Ty>> = [
            WellKnownHead::SharedFunction,
            WellKnownHead::MutFunction,
            WellKnownHead::OnceFunction,
        ]
        .into_iter()
        .map(|wk| {
            let decl = well_known_decl(lang, wk)?;
            Some(Ty::intern(InferTy::Interface(
                decl,
                args.clone(),
                pins.clone(),
            )))
        })
        .collect();
        parts
    }
}

fn collect_bind_types(
    ctx: &super::InferenceContext<'_>,
    body: &ExprBody,
    pat: PatId,
    out: &mut Vec<(baml_type::Name, Ty)>,
) {
    match &body.patterns[pat] {
        Pattern::Bind { name, subpat, .. } => {
            if let Some(ty) = ctx.result.type_of_pat.get(&pat) {
                out.push((name.clone(), ty.clone()));
            }
            if let Some(sub) = subpat {
                collect_bind_types(ctx, body, *sub, out);
            }
        }
        Pattern::Class { fields, .. } => {
            for field in fields {
                collect_bind_types(ctx, body, field.pat, out);
            }
        }
        Pattern::Array {
            prefix,
            rest,
            suffix,
            ..
        } => {
            for &p in prefix.iter().chain(suffix.iter()) {
                collect_bind_types(ctx, body, p, out);
            }
            if let Some(rest) = rest
                && let Some(rest_pat) = rest.pat
            {
                collect_bind_types(ctx, body, rest_pat, out);
            }
        }
        Pattern::Or(alts) | Pattern::Tuple { elements: alts, .. } => {
            for &alt in alts {
                collect_bind_types(ctx, body, alt, out);
            }
        }
        Pattern::Wildcard { subpat, .. } => {
            if let Some(sub) = subpat {
                collect_bind_types(ctx, body, *sub, out);
            }
        }
        Pattern::Type(_) => {}
    }
}

/// Whether `pat` is a pure type ascription (`T` or `T1 | T2 | ...`), matching
/// [`InferenceContext::pattern_ascription_ty`].
fn is_pure_type_ascription(body: &ExprBody, pat: PatId) -> bool {
    match &body.patterns[pat] {
        Pattern::Type(_) => true,
        Pattern::Or(alternatives) => alternatives
            .iter()
            .all(|&alt| is_pure_type_ascription(body, alt)),
        _ => false,
    }
}
