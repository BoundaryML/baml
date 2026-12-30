//! Pattern typing and match exhaustiveness.
//!
//! [`InferenceContext::lower_pattern`] types one pattern against a scrutinee:
//! it records what each binding holds, reports a pattern that can never match,
//! and returns a [`PatternOutcome`] - the type the match proves, and the
//! pattern as `crate::exhaustiveness` reads it, which judges the arms of a
//! `match` together.

use baml_compiler2_ast::{ExprBody, ExprId, MatchArmId, PatId, Pattern};
use baml_compiler2_hir::{contributions::Definition, semantic_index::BindingId};
use baml_type::{
    DeclName, Name,
    interned::{ClosedTy, InferInterface, InferTy, OpenTy, Ty},
    normalize::{TypeContext as _, normalize_interned},
};

use super::{
    Expectation, InferenceContext, PendingDiag, Suppress,
    flow::{CondFacts, TestPosition},
    obligations::InterfaceInstantiation,
};
use crate::exhaustiveness::{Ctor, DPat, PatCtx, SliceShape, check_match};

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
        let mut arm_tys = Vec::new();
        let mut unguarded: Vec<DPat> = Vec::new();
        let mut unguarded_bodies: Vec<ExprId> = Vec::new();
        let mut any_pattern_error = false;
        let mut all_diverge = super::Diverges::Always;
        // The scrutinee minus what earlier unguarded arms took by type: what
        // a later catch-all arm binds.
        let mut residual = scrut.clone();
        let pending_before = self.journals.pending_diags.len();
        for &arm_id in arms {
            let arm = &body.match_arms[arm_id];
            let outcome = self.lower_pattern_reaching(body, arm.pattern, &scrut, &residual);
            any_pattern_error |= outcome.matched_ty.has_error();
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
            arm_tys.push(arm_ty);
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
            if let Some((binding, held)) = scrut_local {
                fall_through.insert(binding, held);
            }
            arm_flows.push(fall_through);
        }
        if let Some(flow) = self.merge_reaching(arm_flows) {
            self.flow = flow;
        }
        let parts = arms
            .iter()
            .zip(&arm_tys)
            .map(|(&arm, ty)| (ty.clone(), self.take_units(body.match_arms[arm].body)))
            .collect();
        let units = self.join_units(parts, expected);

        let Some(report) = report else {
            return Ty::error();
        };
        // An arm whose pattern has an error matches something other than what
        // was meant, so which arms it leaves unreachable says nothing.
        any_pattern_error |= self.journals.pending_diags[pending_before..]
            .iter()
            .any(|pending| matches!(pending, PendingDiag::UnknownPatternField { .. }));
        if !any_pattern_error {
            for &arm in &report.unreachable {
                self.report(PendingDiag::UnreachableArm {
                    expr: unguarded_bodies[arm],
                    warning: false,
                });
            }
        }
        if !report.missing.is_empty() {
            let viewpoint = self.viewpoint();
            let missing = report
                .missing
                .iter()
                .map(|witness| witness.render(self, &viewpoint))
                .collect();
            self.report(PendingDiag::NonExhaustiveMatch {
                expr: match_expr,
                scrutinee: scrut,
                missing,
            });
            self.result.non_exhaustive_matches.insert(match_expr);
            return Ty::error();
        }
        if !units.is_empty() {
            self.unjudged_units.insert(match_expr, units);
        }
        self.join(&arm_tys)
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
                self.report(PendingDiag::ScrutineeTypeMustBeKnown {
                    expr: scrutinee,
                    full_type,
                });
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

    /// A pattern test of `scrutinee` (`is`, `if let`, `while let`): types
    /// both and returns what the match proves. A pattern provably disjoint
    /// from the scrutinee is the dead-pattern error a match arm gets, unless
    /// `silent`.
    pub(super) fn infer_pattern_test(
        &mut self,
        body: &ExprBody,
        scrutinee: ExprId,
        pattern: PatId,
        silent: bool,
    ) -> CondFacts {
        let scrut_ty = self.infer_expr(body, scrutinee, &Expectation::None);
        let binding = self.narrowable_binding(body, scrutinee);
        let scrut = match binding {
            Some(binding) => self.binding_flow_ty(binding),
            None => scrut_ty,
        };
        let scrut = self.scrutinee_demand(&scrut);
        let outcome = if silent {
            self.with_suppressed(Suppress::SilentTest, |this| {
                this.lower_pattern(body, pattern, &scrut)
            })
        } else {
            self.lower_pattern(body, pattern, &scrut)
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
        let facts = self.infer_pattern_test(body, scrutinee, pattern, silent);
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
    ) -> PatternOutcome {
        let init_ty = match initializer {
            Some(init) => {
                // A class destructure tells a generic call what to return.
                // It only informs: the pattern walk below is the check.
                let informed = self.pattern_informative_ty(body, pattern);
                let expectation = match informed.clone() {
                    Some(informed) => Expectation::has_type(informed),
                    // `let _ = …` binds nothing: nobody reads the value.
                    None if matches!(body.patterns[pattern], Pattern::Wildcard) => {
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
        let outcome = self.lower_pattern(body, pattern, &resolved);
        if !has_else
            && !outcome.covers_type
            && !outcome.matched_ty.has_error()
            && !resolved.has_error()
            && !resolved.has_infer()
        {
            self.report(PendingDiag::RefutableLet {
                pat: pattern,
                context: crate::diagnostics::IrrefutableContextKind::Let,
            });
        }
        outcome
    }

    /// The type a pattern asks of its initializer, if it names one class: a
    /// class pattern's head, with variables for unwritten arguments.
    fn pattern_informative_ty(&mut self, body: &ExprBody, pat: PatId) -> Option<Ty> {
        match &body.patterns[pat] {
            Pattern::Bind { subpat, .. } => self.pattern_informative_ty(body, (*subpat)?),
            Pattern::Class { class: path, .. } => {
                let Some(Definition::Class(class)) = self.pattern_head(path) else {
                    return None;
                };
                let args = if self.type_refs.pattern_class_args.contains_key(&pat) {
                    self.written_pattern_args(pat)
                } else {
                    let generics =
                        &baml_compiler2_hir::item_data::class_data(self.db, class).generic_params;
                    generics.iter().map(|_| self.table.new_var_ty()).collect()
                };
                let name = crate::lower::class_qualified_name(self.db, class);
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
            Ok(closed) if !ty.has_error() => normalize_interned(&closed, &self.facts).into_ty(),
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
        self.lower_pattern_reaching(body, pat, scrut, scrut)
    }

    /// [`Self::lower_pattern`] for a pattern that only part of the scrutinee
    /// can reach: `reaching` is the scrutinee minus the values that earlier
    /// `match` arms consumed. A pattern that writes no type of its own (`_`,
    /// a bare `let name`, a chain of bare bindings) takes whatever reaches
    /// it, so `reaching` is its type. Every other pattern is typed by what
    /// it writes, against `scrut`.
    pub(super) fn lower_pattern_reaching(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        reaching: &Ty,
    ) -> PatternOutcome {
        let outcome = match &body.patterns[pat] {
            Pattern::Wildcard | Pattern::Bind { subpat: None, .. } => {
                PatternOutcome::catch_all(reaching)
            }
            // Every binding in a chain takes the type of its last link.
            Pattern::Bind {
                subpat: Some(sub), ..
            } => self.lower_pattern_reaching(body, *sub, scrut, reaching),
            Pattern::Type(_) => {
                let tested = match self.type_refs.pattern_types.get(&pat).copied() {
                    Some(type_ref) => self.lower_body_annotation(type_ref),
                    None => Ty::error(),
                };
                self.lower_type_pattern(pat, scrut, &tested)
            }
            Pattern::Class { class, fields, .. } => {
                let fields: Vec<(&Name, PatId)> = fields
                    .iter()
                    .map(|field| (&field.field, field.pat))
                    .collect();
                self.lower_class_pattern(body, pat, class, &fields, scrut)
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => self.lower_array_pattern(body, pat, prefix, rest.as_ref(), suffix, scrut),
            Pattern::Tuple(elements) => self.lower_tuple_pattern(body, pat, elements, scrut),
            Pattern::Or(alternatives) => {
                self.lower_or_pattern(body, pat, alternatives, scrut, reaching)
            }
        };
        self.result
            .type_of_pat
            .insert(pat, outcome.recorded().clone());
        outcome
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
    ) -> PatternOutcome {
        let outcomes: Vec<PatternOutcome> = self.with_suppressed(Suppress::OrPattern, |this| {
            alternatives
                .iter()
                .map(|&alternative| this.lower_pattern_reaching(body, alternative, scrut, reaching))
                .collect()
        });
        let recorded: Vec<Ty> = outcomes.iter().map(|o| o.recorded().clone()).collect();
        let recorded = self.union_of(&recorded);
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
        DPat::any(tests)
    }

    fn tuple_type_test_never_matches(&self, scrut: &Ty, tested: &Ty) -> bool {
        let is_tuple = |ty: &Ty| matches!(ty.kind(), InferTy::Tuple(_));
        is_tuple(&self.expand_alias_ty(tested))
            && self.union_members(scrut).iter().any(is_tuple)
            && self.provably_disjoint(scrut, tested)
    }

    /// Whether the dead-pattern rule is quiet here: inside an or-pattern
    /// alternative, under a silent `is` test or in a rejected rest's
    /// subtree.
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

    /// The definition a destructure's path names. A type parameter or scoped
    /// `type` binding at its head shadows every item, so it names none.
    fn pattern_head(&self, path: &[Name]) -> Option<Definition<'db>> {
        let head = self.lower.path_head(path);
        if self.scoped_type_param_heads(head, path) {
            return None;
        }
        self.lower.resolve_type_definition(head, path)
    }

    /// The type arguments written on a destructure; empty when there are
    /// none.
    fn written_pattern_args(&mut self, pat: PatId) -> Vec<Ty> {
        let written = self
            .type_refs
            .pattern_class_args
            .get(&pat)
            .cloned()
            .unwrap_or_default();
        written
            .iter()
            .map(|&type_ref| self.lower_body_annotation(type_ref))
            .collect()
    }

    /// `Head { field: pattern, .. }` for a class or an interface.
    fn lower_class_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        path: &[Name],
        field_pats: &[(&Name, PatId)],
        scrut: &Ty,
    ) -> PatternOutcome {
        let head = if scrut.has_error() {
            None
        } else {
            self.class_pattern_head(pat, path, scrut)
        };
        let Some((name, head)) = head else {
            for &(_, field_pat) in field_pats {
                self.lower_pattern(body, field_pat, &Ty::error());
            }
            return PatternOutcome::error(Ty::error());
        };

        let declared = self.fields(&head);
        let mut fields = vec![DPat::Wildcard; declared.len()];
        let mut fields_cover = true;
        for &(field_name, field_pat) in field_pats {
            if let Some(index) = declared.iter().position(|(field, _)| field == field_name) {
                let outcome = self.lower_pattern(body, field_pat, &declared[index].1);
                fields_cover &= outcome.covers_type;
                fields[index] = outcome.dpat;
            } else {
                self.report(PendingDiag::UnknownPatternField {
                    pat,
                    class_name: name.clone(),
                    field_name: field_name.clone(),
                    declared: declared.iter().map(|(field, _)| field.clone()).collect(),
                });
                self.lower_pattern(body, field_pat, &Ty::error());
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
                let sole = head.has_error().then(|| sole_member_of_class(scrut, class));
                let class = sole.flatten().unwrap_or(&head);
                (Ctor::Class(class.clone()), None)
            }
            // A builtin class that is another type's name (`Array<T>`).
            _ => (Ctor::Type(head.clone()), None),
        };
        PatternOutcome {
            // Another interface may split the column, whose fields are not
            // this one's.
            dpat: if covers_type && matches!(ctor, Ctor::Interface(_)) {
                DPat::Wildcard
            } else {
                DPat::Ctor(ctor, fields)
            },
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
            self.report(PendingDiag::UnresolvedPatternName {
                pat,
                name: Name::new(segments.join(".")),
                suggestions: self.lower.type_suggestions(path),
            });
            return None;
        };
        let short = path.last().expect("type paths are never empty");
        let name = self.lower.qualify_definition(definition, short);
        let head = match definition {
            Definition::Class(class) => {
                let args = self.class_pattern_args(pat, class, &name, scrut);
                crate::lower::class_ty(self.lang(), name.clone(), args)
            }
            Definition::Interface(interface) => {
                self.interface_pattern_head(pat, interface, &name, scrut)
            }
            Definition::TypeAlias(alias) => self.aliased_head(pat, alias, &name)?,
            Definition::Enum(_) => Ty::intern(InferTy::Enum(name.clone())),
            Definition::Function(_) | Definition::Let(_) => {
                unreachable!("a type path names a type")
            }
        };
        Some((name, head))
    }

    /// The type that an alias at the head of a class pattern stands for.
    fn aliased_head(
        &mut self,
        pat: PatId,
        alias: baml_compiler2_hir::loc::TypeAliasLoc<'db>,
        name: &DeclName,
    ) -> Option<Ty> {
        let args = self.written_pattern_args(pat);
        let generic = !crate::lower::type_alias_generic_frame(self.db, alias).is_empty();
        if generic && args.is_empty() {
            self.report(PendingDiag::GenericDestructureNoArgs {
                pat,
                class_name: name.name().clone(),
            });
            return None;
        }
        let written = if generic {
            InferTy::GenericTypeAlias(name.clone(), args.into())
        } else {
            InferTy::TypeAlias(name.clone())
        };
        Some(self.expand_alias_ty(&Ty::intern(written)))
    }

    /// A class destructure's type arguments. A generic class must write them;
    /// after that report, the scrutinee's own stand in where one member of it
    /// is the class.
    fn class_pattern_args(
        &mut self,
        pat: PatId,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        name: &DeclName,
        scrut: &Ty,
    ) -> Vec<Ty> {
        let generic_count = crate::lower::class_generic_frame(self.db, class).len();
        if generic_count > 0 && !self.type_refs.pattern_class_args.contains_key(&pat) {
            self.report(PendingDiag::GenericDestructureNoArgs {
                pat,
                class_name: name.name().clone(),
            });
        }
        let written = self.written_pattern_args(pat);
        if !written.is_empty() || generic_count == 0 {
            return written;
        }
        match sole_member_of_class(scrut, name).map(Ty::kind) {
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
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
        name: &DeclName,
        scrut: &Ty,
    ) -> Ty {
        let data = baml_compiler2_hir::item_data::interface_data(self.db, interface);
        let written_args = self.written_pattern_args(pat);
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
        let existential = scrut_members(scrut).find_map(|member| match member.kind() {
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
            let associated: Vec<Name> = data
                .associated_types
                .iter()
                .map(|assoc| assoc.name.clone())
                .collect();
            let mut provided = None;
            for member in scrut_members(scrut) {
                let Some(instantiation) = self.implemented_instantiation(
                    member,
                    name,
                    data.generic_params.len(),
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
                    for param in &data.generic_params {
                        self.report(PendingDiag::UninferredPatternTypeParam {
                            pat,
                            name: param.name.clone(),
                        });
                    }
                }
                (vec![Ty::error(); data.generic_params.len()], Vec::new())
            }
        };
        if !written_args.is_empty() {
            args = written_args;
        }
        if !written_pins.is_empty() {
            pins = written_pins;
        }
        for assoc in &data.associated_types {
            if pins.iter().any(|(name, _)| *name == assoc.name) {
                continue;
            }
            if !quiet {
                self.report(PendingDiag::UninferredPatternAssociatedType {
                    pat,
                    name: assoc.name.clone(),
                });
            }
            pins.push((assoc.name.clone(), Ty::error()));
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
        for member in scrut_members(&structure) {
            let member = self.structurally_resolve(member);
            let slots = match member.kind() {
                InferTy::Tuple(slots) if slots.len() == arity => slots.to_vec(),
                InferTy::Never => vec![Ty::never(); arity],
                _ if tuple_pattern_is_open(&member) => {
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
            consumes &= covers && !tuple_pattern_is_open(member);
            let tuple = DPat::Ctor(Ctor::Tuple(arity), fields);
            dpats.push(if of_union {
                DPat::Ctor(Ctor::Member(member.clone()), vec![tuple])
            } else {
                tuple
            });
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
            dpat: DPat::any(dpats),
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
        let mut holders: Vec<(Ty, ListHolding)> = Vec::new();
        for member in self.union_members(&effective) {
            let Some(holding) = list_holding(&member) else {
                only_lists = false;
                continue;
            };
            only_lists &= matches!(holding, ListHolding::Elements(_));
            holders.push((member, holding));
        }
        // Among several, the pattern claims those its ascriptions and nested
        // shapes may fit. One that fits none is dead, and its sub-patterns
        // report that against the elements of them all.
        let holder_count = holders.len();
        let mut claimed = holders.clone();
        if holder_count > 1 {
            claimed.retain(|(member, holding)| {
                matches!(holding, ListHolding::AnyElements) || self.pattern_fits(body, pat, member)
            });
            if claimed.is_empty() {
                claimed = holders;
            }
        }
        let element = if erroneous {
            // The scrutinee's own error was reported; its elements are
            // that error too, never a type of their own.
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
        } else if claimed
            .iter()
            .any(|(_, holding)| matches!(holding, ListHolding::AnyElements))
        {
            Ty::intern(InferTy::Unknown)
        } else {
            let elements: Vec<Ty> = claimed
                .iter()
                .filter_map(|(_, holding)| match holding {
                    ListHolding::Elements(element) => Some(element.clone()),
                    ListHolding::AnyElements => None,
                })
                .collect();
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
                self.report(PendingDiag::RestNotBinding { pat: rest_pat });
            }
            let rest_ty = Ty::list(element.clone());
            if shape_ok {
                let outcome = self.lower_pattern(body, rest_pat, &rest_ty);
                // Coverage counts only the fixed elements, so a rest has to
                // take any middle: `[..let r: int[]]` on a `T[]` would stand
                // for every list. A disjoint type is reported already.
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
                && claimed
                    .iter()
                    .all(|(_, holding)| matches!(holding, ListHolding::Elements(_))),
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
            Pattern::Wildcard | Pattern::Bind { subpat: None, .. } => true,
            Pattern::Bind {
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
                let element = match list_holding(ty) {
                    Some(ListHolding::Elements(element)) => element,
                    Some(ListHolding::AnyElements) => return true,
                    None => return false,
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
            Pattern::Tuple(elements) => match ty.kind() {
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
            Some(Definition::Class(class)) => {
                let name = crate::lower::class_qualified_name(self.db, class);
                let params = crate::lower::class_generic_frame(self.db, class);
                crate::lower::class_ty(self.lang(), name, vec![Ty::error(); params.len()])
            }
            Some(Definition::TypeAlias(alias)) => {
                let value = crate::lower::type_alias_value(self.db, alias);
                self.expand_alias_ty(&Ty::from_plain(&value))
            }
            Some(Definition::Interface(interface)) => {
                let short = path.last().expect("type paths are never empty");
                let name = self
                    .lower
                    .qualify_definition(Definition::Interface(interface), short);
                return matches!(ty.kind(), InferTy::Interface(..))
                    || crate::impls::interface_default_impl(self.db, &name).is_some()
                    || crate::impls::is_compare_interface(self.db, &name)
                    || !crate::impls::impl_candidates(self.db, ty, &name).is_empty();
            }
            Some(_) | None => return true,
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
            Ok(closed) if closed.has_projection() => self
                .reduce_projections(&closed, super::PROJECTION_FINALIZE_FUEL)
                .into_ty(),
            Ok(_) | Err(OpenTy) => ty.clone(),
        }
    }

    /// An interface's own field names, whether it is declared in source or by
    /// a package served from its interface.
    fn interface_field_names(&self, name: &DeclName) -> Vec<Name> {
        if let Some(Definition::Interface(interface)) = self.facts.definition_of(name) {
            return baml_compiler2_hir::item_data::interface_data(self.db, interface)
                .fields
                .iter()
                .map(|field| field.name.clone())
                .collect();
        }
        let Some(interface) = crate::extern_loc::mounted_interface_loc(self.db, name) else {
            return Vec::new();
        };
        crate::extern_loc::extern_interface_row(self.db, interface)
            .fields
            .iter()
            .map(|(field, ..)| field.clone())
            .collect()
    }
}

/// Whether `pat` binds without writing a type or a shape: the wildcard, a
/// bare binding, a chain of bare bindings, or an or-pattern of these. Such a
/// pattern asks nothing of its scrutinee's structure and takes every value
/// that reaches it (`TYPE_SYSTEM.md`, Pattern Matching: "a pattern that
/// writes no type of its own").
pub(super) fn binds_without_a_type(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, true)
}

/// Whether `pat` takes every value that reaches it: a pattern that
/// [`binds_without_a_type`], or an or-pattern one of whose alternatives
/// does (`Panic | _`).
pub(super) fn takes_every_value(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, false)
}

/// [`binds_without_a_type`] (`every_alternative`) or [`takes_every_value`].
fn catches_all(body: &ExprBody, pat: PatId, every_alternative: bool) -> bool {
    match &body.patterns[pat] {
        Pattern::Wildcard => true,
        Pattern::Bind { subpat: None, .. } => true,
        Pattern::Bind {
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
        Pattern::Type(_) | Pattern::Class { .. } | Pattern::Array { .. } | Pattern::Tuple(_) => {
            false
        }
    }
}

/// Whether `pat` may bind the middle of a list: `_`, or a binding that is at
/// most ascribed a type (`..let name: T[]`).
fn rest_pattern_shape_ok(body: &ExprBody, pat: PatId) -> bool {
    match &body.patterns[pat] {
        Pattern::Wildcard => true,
        Pattern::Bind { subpat: None, .. } => true,
        Pattern::Bind {
            subpat: Some(sub), ..
        } => matches!(body.patterns[*sub], Pattern::Type(_)) || rest_pattern_shape_ok(body, *sub),
        _ => false,
    }
}

/// A scrutinee's members: union members, or the type itself.
fn scrut_members(scrut: &Ty) -> impl Iterator<Item = &Ty> {
    match scrut.kind() {
        InferTy::Union(members) => members.iter(),
        _ => std::slice::from_ref(scrut).iter(),
    }
}

/// The one member of `scrut` that is an instance of `class`.
fn sole_member_of_class<'t>(scrut: &'t Ty, class: &DeclName) -> Option<&'t Ty> {
    let mut held = scrut_members(scrut)
        .filter(|member| matches!(member.kind(), InferTy::Class(name, _) if name == class));
    let sole = held.next();
    sole.filter(|_| held.next().is_none())
}

/// Whether values of `ty` may be tuples of any slot types, and may be no
/// tuple at all.
fn tuple_pattern_is_open(ty: &Ty) -> bool {
    matches!(
        ty.kind(),
        InferTy::Unknown
            | InferTy::Interface(..)
            | InferTy::TypeVar(_)
            | InferTy::AssociatedTypeProjection { .. }
            | InferTy::InferVar { .. }
            | InferTy::TypeAlias(_)
            | InferTy::GenericTypeAlias(..)
            | InferTy::Error
    )
}

/// The lists a list pattern can match among one type's values.
#[derive(Clone)]
enum ListHolding {
    /// Lists of exactly this element type.
    Elements(Ty),
    /// Lists of any element type, among other values: no one list type
    /// describes them, and their elements are only known to be `unknown`.
    AnyElements,
}

/// What a list pattern can match among the values of `ty`, a type that is
/// neither a union nor an alias; `None` when no value of it is a list.
fn list_holding(ty: &Ty) -> Option<ListHolding> {
    match ty.kind() {
        InferTy::List(element) => Some(ListHolding::Elements(element.clone())),
        // Any value at all, an implementor of an interface, whatever a type
        // parameter or projection is instantiated with, or a type that is
        // still being inferred: each may be a list of any element.
        InferTy::Unknown
        | InferTy::Interface(..)
        | InferTy::TypeVar(_)
        | InferTy::AssociatedTypeProjection { .. }
        | InferTy::InferVar { .. }
        | InferTy::Error => Some(ListHolding::AnyElements),
        // An alias that did not unfold: its shape is not known here.
        InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..) => Some(ListHolding::AnyElements),
        InferTy::Union(_) => Some(ListHolding::AnyElements),
        InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Bool
        | InferTy::Null
        | InferTy::Uint8Array
        | InferTy::Literal(..)
        | InferTy::Class(..)
        | InferTy::Enum(_)
        | InferTy::EnumVariant(..)
        | InferTy::FreshEnumVariant(..)
        | InferTy::Tuple(..)
        | InferTy::Map { .. }
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst
        | InferTy::Never => None,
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
                let at_args = |field: &Name, declared: &baml_type::Ty| {
                    let declared = Ty::from_plain(declared);
                    let ty = crate::lower::substitute_params(&declared, args);
                    (field.clone(), self.reduced_for_pattern(&ty))
                };
                if let Some(Definition::Class(class)) = self.facts.definition_of(name) {
                    return crate::lower::resolve_class_fields(self.db, class)
                        .iter()
                        .map(|(field, ty)| at_args(field, ty))
                        .collect();
                }
                let Some(class) = crate::extern_loc::mounted_class_loc(self.db, name) else {
                    return Vec::new();
                };
                crate::extern_loc::extern_class_row(self.db, class)
                    .body
                    .fields()
                    .iter()
                    .map(|(field, ty, _)| at_args(field, ty))
                    .collect()
            }
            InferTy::Interface(name, args, pins) => {
                let target = InferInterface::new(name.clone(), args.clone(), pins.clone());
                let field_ty = |field: &Name| {
                    crate::method_resolution::member_on_interface(
                        self.db,
                        &self.facts,
                        &target,
                        ty,
                        field,
                        true,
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
        let Some(Definition::Class(class_loc)) = self.facts.definition_of(class_name) else {
            return None;
        };
        // The block for these arguments: a class may implement one interface
        // at several argument lists, each with field links of its own.
        let goal = InferInterface::new(name.clone(), args.clone(), pins.clone());
        let resolved = crate::impls::resolve_impl(self.db, class, &goal)?;
        // An interface with fields is implemented in the class body, so in
        // source.
        let crate::impls::ResolvedImplFacts::Source { block, .. } = resolved.facts else {
            return None;
        };
        let links = &baml_compiler2_hir::item_data::impl_block_data(self.db, block).field_links;
        let class_fields = &baml_compiler2_hir::item_data::class_data(self.db, class_loc).fields;
        self.interface_field_names(name)
            .iter()
            .map(|field| {
                let supplied_by = links
                    .iter()
                    .find(|link| link.interface_field == *field)
                    .map_or(field, |link| &link.class_field);
                class_fields
                    .iter()
                    .position(|candidate| candidate.name == *supplied_by)
            })
            .collect()
    }

    fn is_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        self.provable_subtype(sub, sup)
    }

    fn is_disjoint(&self, a: &Ty, b: &Ty) -> bool {
        self.provably_disjoint(a, b)
    }
}

/// Every `(name, recorded type)` bind under `pat` (or-alternative
/// conflict detection walks each alternative's binds).
fn collect_bind_types(
    ctx: &super::InferenceContext<'_>,
    body: &ExprBody,
    pat: PatId,
    out: &mut Vec<(baml_type::Name, Ty)>,
) {
    match &body.patterns[pat] {
        Pattern::Bind { name, subpat } => {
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
        Pattern::Or(alts) | Pattern::Tuple(alts) => {
            for &alt in alts {
                collect_bind_types(ctx, body, alt, out);
            }
        }
        Pattern::Wildcard | Pattern::Type(_) => {}
    }
}
