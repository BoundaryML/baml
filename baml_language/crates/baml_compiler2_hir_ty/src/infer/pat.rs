use baml_compiler2_ast::{ExprBody, ExprId, MatchArmId, PatId, Pattern};
use baml_type::{
    Freshness,
    interned::{InferInterface, InferTy, Ty},
    normalize::{TypeContext as _, normalize_interned},
};

use super::{
    Expectation, InferenceContext, Suppress,
    flow::{CondFacts, TestPosition},
};
use crate::exhaustiveness::{Ctor, DPat, PatCtx, compute_match_usefulness};

pub(super) struct PatternOutcome {
    pub dpat: DPat,
    pub matched_ty: Ty,
    pub recorded_ty: Option<Ty>,
    pub covers_type: bool,
    pub consumes_matched: bool,
}

impl<'db> InferenceContext<'db> {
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
            Some(type_ref) => {
                let annotation = self.lower_body_annotation(type_ref);
                self.check_expr(body, scrutinee, &annotation);
                annotation
            }
            None => self.infer_expr(body, scrutinee, &Expectation::None),
        };
        let scrut_resolved = self.scrutinee_demand(&scrut_ty);
        let needs_structure = arms
            .iter()
            .any(|&arm| !binds_without_a_type(body, body.match_arms[arm].pattern));
        let refused_open = needs_structure
            && !scrut_resolved.has_error()
            && baml_type::interned::ClosedTy::try_from(&scrut_resolved).is_err();
        if refused_open {
            let roots = self.table.open_roots_in(&scrut_resolved);
            let owed = roots.iter().any(|&root| !self.table.is_tainted(root));
            for root in roots {
                self.table.taint_root(root);
            }
            if owed {
                let full_type = self.plain_finalized(&scrut_resolved);
                self.report(super::PendingDiag::ScrutineeTypeMustBeKnown {
                    expr: scrutinee,
                    full_type,
                });
            }
        }
        let mut scrut_binding = self.narrowable_binding(body, scrutinee);
        let branch_expectation = expected.adjust_for_branches(&mut self.table);

        for &arm in arms {
            let arm = &body.match_arms[arm];
            for root in arm.guard.into_iter().chain(std::iter::once(arm.body)) {
                for binding in self.assigned_bindings(body, root) {
                    self.flow.remove(&binding);
                }
            }
        }

        let entry_diverges = self.diverges();
        let mut arm_tys = Vec::new();
        let mut matrix_arms: Vec<DPat> = Vec::new();
        let mut matrix_arm_bodies: Vec<ExprId> = Vec::new();
        let mut any_pattern_error = false;
        let mut all_diverge = super::Diverges::Always;
        let mut residual = scrut_resolved.clone();
        let pending_before = self.journals.pending_diags.len();
        for &arm_id in arms {
            let arm = &body.match_arms[arm_id];
            let outcome =
                self.lower_pattern_reaching(body, arm.pattern, &scrut_resolved, &residual);
            any_pattern_error |= outcome.matched_ty.has_error();
            let narrow_ty = if outcome.covers_type {
                residual.clone()
            } else {
                outcome.matched_ty.clone()
            };

            let saved_flow = self.flow.clone();
            if let Some(binding) = scrut_binding {
                self.flow.insert(binding, narrow_ty);
            }
            self.set_diverges(super::Diverges::Maybe);
            if let Some(guard) = arm.guard {
                let (_, guard_facts) = self.check_condition(body, guard);
                self.apply_facts(&guard_facts.when_true);
            }
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_diverge = all_diverge.and(self.diverges());
            self.flow = saved_flow;
            arm_tys.push(arm_ty);
            if let (Some(binding), Some(guard)) = (scrut_binding, arm.guard)
                && self.assigned_bindings(body, guard).contains(&binding)
            {
                scrut_binding = None;
            }
            if arm.guard.is_none() {
                if outcome.consumes_matched {
                    residual = self.subtract_narrow(&residual, &outcome.matched_ty);
                }
                matrix_arms.push(outcome.dpat);
                matrix_arm_bodies.push(arm.body);
            }
        }
        self.set_diverges(entry_diverges.or(all_diverge));
        let parts = arms
            .iter()
            .zip(&arm_tys)
            .map(|(&arm, ty)| (ty.clone(), self.take_units(body.match_arms[arm].body)))
            .collect();
        let units = self.join_units(parts, expected);
        any_pattern_error |= self.journals.pending_diags[pending_before..]
            .iter()
            .any(|pending| matches!(pending, super::PendingDiag::UnknownPatternField { .. }));

        if scrut_resolved.has_error() {
            return Ty::error();
        }
        let Ok(scrut_closed) = baml_type::interned::ClosedTy::try_from(&scrut_resolved) else {
            if refused_open {
                return Ty::error();
            }
            debug_assert!(
                !needs_structure,
                "an open scrutinee an arm needs the structure of was refused before its arms"
            );
            let Some((_, later)) = matrix_arm_bodies.split_first() else {
                self.report(super::PendingDiag::NonExhaustiveMatch {
                    expr: match_expr,
                    scrutinee: scrut_resolved.clone(),
                    missing: vec!["_".to_string()],
                });
                self.result.non_exhaustive_matches.insert(match_expr);
                return Ty::error();
            };
            for &arm_body in later {
                self.report(super::PendingDiag::UnreachableArm {
                    expr: arm_body,
                    warning: false,
                });
            }
            if !units.is_empty() {
                self.unjudged_units.insert(match_expr, units);
            }
            return self.join(&arm_tys);
        };
        let col_ty = scrut_closed.to_plain();
        let ctx = HirPatCtx { infer: self };
        let report = compute_match_usefulness(&ctx, &matrix_arms, col_ty);
        for arm in &report.unreachable_arms {
            if any_pattern_error {
                break;
            }
            if let Some(&arm_body) = matrix_arm_bodies.get(arm.0) {
                self.report(super::PendingDiag::UnreachableArm {
                    expr: arm_body,
                    warning: false,
                });
            }
        }
        if !report.missing.is_empty() {
            let missing: Vec<String> = report
                .missing
                .iter()
                .map(|w| crate::exhaustiveness::render_witness_pat(self.db, &self.viewpoint(), w))
                .collect();
            self.report(super::PendingDiag::NonExhaustiveMatch {
                expr: match_expr,
                scrutinee: scrut_resolved.clone(),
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

    pub(super) fn scrutinee_demand(&mut self, ty: &Ty) -> Ty {
        let resolved = self.table.resolve_completely(ty);
        let resolved = if resolved.has_infer() {
            self.force_occurring_vars(&resolved)
        } else {
            resolved
        };
        self.matrix_scrut(&resolved)
    }

    pub(super) fn infer_is(
        &mut self,
        body: &ExprBody,
        scrutinee: ExprId,
        pattern: PatId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let scrut_ty = self.infer_expr(body, scrutinee, &Expectation::None);
        let binding = self.narrowable_binding(body, scrutinee);
        let scrut = match binding {
            Some(binding) => self.binding_flow_ty(binding),
            None => scrut_ty,
        };
        let scrut = self.scrutinee_demand(&scrut);
        let silent = binding.is_none() || position == TestPosition::Value;
        let outcome = if silent {
            self.with_suppressed(Suppress::SilentTest, |this| {
                this.lower_pattern(body, pattern, &scrut)
            })
        } else {
            self.lower_pattern(body, pattern, &scrut)
        };
        let mut facts = CondFacts::default();
        if let Some(binding) = binding {
            if outcome.consumes_matched {
                let complement = self.subtract_narrow(&scrut, &outcome.matched_ty);
                facts.when_false.insert(binding, complement);
            }
            facts.when_true.insert(binding, outcome.matched_ty);
        }
        (Ty::bool(), facts)
    }

    pub(super) fn infer_let_destructure(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        initializer: Option<ExprId>,
        has_else: bool,
    ) {
        let init_ty = match initializer {
            Some(init) => {
                let informed = self.pattern_informative_ty(body, pattern);
                let expectation = match informed.clone() {
                    Some(informed) => Expectation::has_type(informed),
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
            self.report(super::PendingDiag::RefutableLet {
                pat: pattern,
                context: crate::diagnostics::IrrefutableContextKind::Let,
            });
        }
    }

    fn pattern_informative_ty(&mut self, body: &ExprBody, pat: PatId) -> Option<Ty> {
        match &body.patterns[pat] {
            Pattern::Bind {
                subpat: Some(sub), ..
            } => {
                let sub = *sub;
                self.pattern_informative_ty(body, sub)
            }
            Pattern::Class { class, .. } => {
                let class = class.clone();
                let segments: Vec<baml_type::Name> = class
                    .iter()
                    .map(|s| baml_type::Name::new(s.as_str()))
                    .collect();
                let head = self.lower.path_head(&segments);
                if self.scoped_type_param_heads(head, &segments) {
                    return None;
                }
                let def = self.lower.resolve_type_definition(head, &segments)?;
                let baml_compiler2_hir::contributions::Definition::Class(class_loc) = def else {
                    return None;
                };
                let short = segments.last()?;
                let qtn = self.lower.qualify_definition(def, short);
                let generic_count = baml_compiler2_hir::item_data::class_data(self.db, class_loc)
                    .generic_params
                    .len();
                let written = self.type_refs.pattern_class_args.get(&pat).cloned();
                let args: Vec<Ty> = match written {
                    Some(written) => written
                        .iter()
                        .map(|&type_ref| self.lower_body_annotation(type_ref))
                        .collect(),
                    None => (0..generic_count)
                        .map(|_| self.table.new_var_ty())
                        .collect(),
                };
                Some(crate::lower::class_ty(self.lang(), qtn, args))
            }
            Pattern::Or(alts) => {
                let alts = alts.clone();
                let mut informative = None;
                for alt in alts {
                    if let Some(ty) = self.pattern_informative_ty(body, alt) {
                        if informative.is_some() {
                            return None;
                        }
                        informative = Some(ty);
                    }
                }
                informative
            }
            _ => None,
        }
    }

    pub(super) fn matrix_scrut(&self, ty: &Ty) -> Ty {
        if ty.has_error() {
            return ty.clone();
        }
        match baml_type::interned::ClosedTy::try_from(ty) {
            Ok(closed) => normalize_interned(&closed, &self.facts).into_ty(),
            Err(baml_type::interned::OpenTy) => ty.clone(),
        }
    }

    pub(super) fn narrowable_binding(
        &self,
        body: &ExprBody,
        expr: ExprId,
    ) -> Option<baml_compiler2_hir::semantic_index::BindingId> {
        let baml_compiler2_ast::Expr::Path(segments) = &body.exprs[expr] else {
            return None;
        };
        if segments.len() != 1 {
            return None;
        }
        let key = self.metadata_key(expr)?;
        match self.index.path_resolution(key) {
            Some(baml_compiler2_hir::semantic_index::PathResolution::Local(binding)) => {
                let captured = self
                    .index
                    .scope_bindings
                    .get(binding.scope.index() as usize)
                    .is_some_and(|bindings| bindings.captured_bindings.contains(&binding));
                (!captured).then_some(binding)
            }
            _ => None,
        }
    }

    pub(super) fn lower_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
    ) -> PatternOutcome {
        self.lower_pattern_reaching(body, pat, scrut, scrut)
    }

    pub(super) fn lower_pattern_reaching(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        reaching: &Ty,
    ) -> PatternOutcome {
        debug_assert!(
            reaching == scrut || {
                let members = scrut_members(scrut);
                scrut_members(reaching).into_iter().all(|member| {
                    matches!(member.kind(), InferTy::Never) || members.contains(&member)
                })
            },
            "`reaching` must be made of members of the scrutinee",
        );
        let outcome = self.lower_pattern_inner(body, pat, scrut, reaching);
        let recorded = outcome
            .recorded_ty
            .clone()
            .unwrap_or_else(|| outcome.matched_ty.clone());
        self.result.type_of_pat.insert(pat, recorded);
        outcome
    }

    fn lower_pattern_inner(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        scrut: &Ty,
        reaching: &Ty,
    ) -> PatternOutcome {
        let mut written_refs = Vec::new();
        written_refs.extend(self.type_refs.pattern_types.get(&pat).copied());
        written_refs.extend(self.type_refs.array_ascriptions.get(&pat).copied());
        written_refs.extend(
            self.type_refs
                .pattern_class_args
                .get(&pat)
                .into_iter()
                .flatten()
                .copied(),
        );
        written_refs.extend(
            self.type_refs
                .pattern_assoc_bindings
                .get(&pat)
                .into_iter()
                .flatten()
                .map(|(_, type_ref)| *type_ref),
        );
        match &body.patterns[pat] {
            Pattern::Wildcard => PatternOutcome {
                dpat: DPat::wildcard(dpat_ty(scrut)),
                matched_ty: reaching.clone(),
                recorded_ty: None,
                covers_type: true,
                consumes_matched: true,
            },
            Pattern::Bind { subpat, .. } => {
                let inner = match subpat {
                    Some(sub) => self.lower_pattern_reaching(body, *sub, scrut, reaching),
                    None => PatternOutcome {
                        dpat: DPat::wildcard(dpat_ty(scrut)),
                        matched_ty: reaching.clone(),
                        recorded_ty: None,
                        covers_type: true,
                        consumes_matched: true,
                    },
                };
                let recorded = inner
                    .recorded_ty
                    .clone()
                    .unwrap_or_else(|| inner.matched_ty.clone());
                self.result.type_of_pat.insert(pat, recorded);
                inner
            }
            Pattern::Type(_) => {
                let pat_ty = self
                    .type_refs
                    .pattern_types
                    .get(&pat)
                    .copied()
                    .map(|type_ref| self.lower_body_annotation(type_ref))
                    .unwrap_or_else(Ty::error);
                self.type_pattern_outcome(pat, scrut, &pat_ty)
            }
            Pattern::Class { class, fields, .. } => {
                let class = class.clone();
                let fields: Vec<(baml_type::Name, PatId)> = fields
                    .iter()
                    .map(|field| (field.field.clone(), field.pat))
                    .collect();
                self.lower_class_pattern(body, pat, &class, &fields, scrut)
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                let prefix = prefix.clone();
                let rest = rest.clone();
                let suffix = suffix.clone();
                self.lower_array_pattern(body, pat, &prefix, rest.as_ref(), &suffix, scrut)
            }
            Pattern::Tuple(elements) => {
                let elements = elements.clone();
                self.lower_tuple_pattern(body, pat, &elements, scrut)
            }
            Pattern::Or(alts) => {
                let alts = alts.clone();
                let outcomes: Vec<PatternOutcome> =
                    self.with_suppressed(Suppress::OrPattern, |this| {
                        alts.iter()
                            .map(|&alt| this.lower_pattern_reaching(body, alt, scrut, reaching))
                            .collect()
                    });
                let whole: Vec<Ty> = outcomes
                    .iter()
                    .map(|outcome| {
                        outcome
                            .recorded_ty
                            .clone()
                            .unwrap_or_else(|| outcome.matched_ty.clone())
                    })
                    .collect();
                let whole = self.union_of(&whole);
                self.check_pattern_type_overlap(pat, scrut, &whole);
                {
                    let mut first: rustc_hash::FxHashMap<baml_type::Name, Ty> =
                        rustc_hash::FxHashMap::default();
                    for &alt in &alts {
                        let mut binds = Vec::new();
                        collect_bind_types(self, body, alt, &mut binds);
                        for (name, ty) in binds {
                            if ty.has_error() || ty.has_infer() {
                                continue;
                            }
                            match first.get(&name) {
                                None => {
                                    first.insert(name, ty);
                                }
                                Some(existing) if *existing == ty => {}
                                Some(existing) => {
                                    self.report(super::PendingDiag::OrBindingConflict {
                                        pat,
                                        name: name.clone(),
                                        first: existing.clone(),
                                        other: ty,
                                    });
                                }
                            }
                        }
                    }
                }
                let matched = self.join(
                    &outcomes
                        .iter()
                        .map(|outcome| outcome.matched_ty.clone())
                        .collect::<Vec<_>>(),
                );
                PatternOutcome {
                    covers_type: outcomes.iter().any(|outcome| outcome.covers_type),
                    consumes_matched: outcomes.iter().all(|outcome| outcome.consumes_matched),
                    dpat: DPat::or(
                        outcomes.into_iter().map(|outcome| outcome.dpat).collect(),
                        dpat_ty(scrut),
                    ),
                    matched_ty: matched,
                    recorded_ty: None,
                }
            }
        }
    }

    fn lower_interface_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
        path: &[baml_type::Name],
        field_pats: &[(baml_type::Name, PatId)],
        scrut: &Ty,
    ) -> PatternOutcome {
        let data = baml_compiler2_hir::item_data::interface_data(self.db, interface);
        let short = path.last().expect("type paths are never empty");
        let qtn = self.lower.qualify_definition(
            baml_compiler2_hir::contributions::Definition::Interface(interface),
            short,
        );

        let written_args: Vec<Ty> = self
            .type_refs
            .pattern_class_args
            .get(&pat)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|&type_ref| self.lower_body_annotation(type_ref))
            .collect();
        let written_pins: Vec<(baml_type::Name, Ty)> = self
            .type_refs
            .pattern_assoc_bindings
            .get(&pat)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|(name, type_ref)| (name.clone(), self.lower_body_annotation(*type_ref)))
            .collect();
        let existential = scrut_members(scrut)
            .into_iter()
            .find_map(|member| match member.kind() {
                InferTy::Interface(member_qtn, args, pins)
                    if *member_qtn == qtn
                        && (written_args.is_empty()
                            || (written_args.len() == args.len()
                                && written_args
                                    .iter()
                                    .zip(args.iter())
                                    .all(|(a, b)| self.cached_equivalent(a, b)))) =>
                {
                    Some(super::obligations::InterfaceInstantiation {
                        args: args.to_vec(),
                        pins: pins.to_vec(),
                    })
                }
                _ => None,
            });
        let adopted = existential.or_else(|| {
            if !written_args.is_empty() || scrut.has_error() {
                return None;
            }
            let associated: Vec<baml_type::Name> = data
                .associated_types
                .iter()
                .map(|assoc| assoc.name.clone())
                .collect();
            let mut provided: Option<super::obligations::InterfaceInstantiation> = None;
            for member in scrut_members(scrut) {
                let Some(instantiation) = self.implemented_instantiation(
                    member,
                    &qtn,
                    data.generic_params.len(),
                    &associated,
                ) else {
                    continue;
                };
                match &provided {
                    Some(seen) if *seen != instantiation => return None,
                    Some(_) => {}
                    None => provided = Some(instantiation),
                }
            }
            provided
        });
        let super::obligations::InterfaceInstantiation { args, pins } = {
            if adopted.is_none()
                && written_args.is_empty()
                && !scrut.has_error()
                && !self.open_classes_owned(scrut)
            {
                for param in &data.generic_params {
                    self.report(super::PendingDiag::UninferredPatternTypeParam {
                        pat,
                        name: param.name.clone(),
                    });
                }
            }
            let adopted = adopted.unwrap_or_else(|| super::obligations::InterfaceInstantiation {
                args: (0..data.generic_params.len())
                    .map(|_| Ty::error())
                    .collect(),
                pins: Vec::new(),
            });
            super::obligations::InterfaceInstantiation {
                args: if written_args.is_empty() {
                    adopted.args
                } else {
                    written_args
                },
                pins: if written_pins.is_empty() {
                    adopted.pins
                } else {
                    written_pins
                },
            }
        };
        let mut pins = pins;
        for assoc in &data.associated_types {
            if pins.iter().any(|(name, _)| *name == assoc.name) {
                continue;
            }
            if !scrut.has_error() && !self.open_classes_owned(scrut) {
                self.report(super::PendingDiag::UninferredPatternAssociatedType {
                    pat,
                    name: assoc.name.clone(),
                });
            }
            pins.push((assoc.name.clone(), Ty::error()));
        }
        let head = Ty::intern(InferTy::Interface(
            qtn.clone(),
            args.clone().into_boxed_slice(),
            pins.clone().into_boxed_slice(),
        ));
        let target = InferInterface::new(
            qtn.clone(),
            args.into_boxed_slice(),
            pins.into_boxed_slice(),
        );

        let declared: Vec<baml_type::Name> =
            data.fields.iter().map(|field| field.name.clone()).collect();
        let mut field_covers = true;
        let mut sub_dpats: Vec<Option<DPat>> = vec![None; declared.len()];
        for (name, field_pat) in field_pats {
            let field_ty = crate::method_resolution::member_on_interface(
                self.db,
                &self.facts,
                &target,
                &head,
                name,
                true,
            )
            .filter(|member| !member.is_method)
            .map(|member| self.reduced_for_pattern(&member.ty));
            match field_ty {
                Some(field_ty) => {
                    let index = declared.iter().position(|field| field == name);
                    let outcome = self.lower_pattern(body, *field_pat, &field_ty);
                    field_covers &= outcome.covers_type;
                    if let Some(index) = index {
                        sub_dpats[index] = Some(outcome.dpat);
                    }
                }
                None => {
                    self.lower_pattern(body, *field_pat, &Ty::error());
                    field_covers = false;
                }
            }
        }
        let fields: Vec<DPat> = declared
            .iter()
            .zip(sub_dpats)
            .map(|(name, sub)| {
                sub.unwrap_or_else(|| {
                    let field_ty = crate::method_resolution::member_on_interface(
                        self.db,
                        &self.facts,
                        &target,
                        &head,
                        name,
                        true,
                    )
                    .map(|member| self.reduced_for_pattern(&member.ty))
                    .unwrap_or_else(Ty::error);
                    DPat::wildcard(dpat_ty(&field_ty))
                })
            })
            .collect();
        let head_covers = self.provable_subtype(scrut, &head);

        let dpat = {
            let iface_dpat = DPat::interface(dpat_ty(&head), fields, dpat_ty(scrut));
            match scrut.kind() {
                InferTy::Union(members) => {
                    let claimed: Vec<&Ty> = members
                        .iter()
                        .filter(|member| {
                            matches!(member.kind(), InferTy::Interface(member_qtn, _, _) if *member_qtn == qtn)
                        })
                        .collect();
                    match claimed.as_slice() {
                        [member] => DPat::union_member(dpat_ty(member), iface_dpat, dpat_ty(scrut)),
                        _ => iface_dpat,
                    }
                }
                _ => iface_dpat,
            }
        };
        PatternOutcome {
            dpat,
            matched_ty: if head_covers {
                scrut.clone()
            } else {
                head.clone()
            },
            recorded_ty: Some(head),
            covers_type: head_covers && field_covers,
            consumes_matched: field_covers,
        }
    }

    fn type_pattern_outcome(&mut self, pat: PatId, scrut: &Ty, pat_ty: &Ty) -> PatternOutcome {
        let mut outcome = self.type_pattern_outcome_inner(scrut, pat_ty);
        if !pat_ty.has_error() {
            outcome.recorded_ty = Some(pat_ty.clone());
        }
        if !outcome.covers_type {
            if self.tuple_type_test_never_matches(scrut, pat_ty) {
                if !self.suppressed(Suppress::OrPattern) && !self.suppressed(Suppress::RestReject) {
                    self.report(super::PendingDiag::TupleTypeTestNeverMatches {
                        pat,
                        scrutinee: scrut.clone(),
                        tested: pat_ty.clone(),
                    });
                }
            } else {
                self.check_pattern_type_overlap(pat, scrut, pat_ty);
            }
        }
        outcome
    }

    fn tuple_type_test_never_matches(&mut self, scrut: &Ty, pat_ty: &Ty) -> bool {
        if !matches!(self.expand_alias_ty(pat_ty).kind(), InferTy::Tuple(_)) {
            return false;
        }
        let expanded = self.expand_alias_ty(scrut);
        let members = match expanded.kind() {
            InferTy::Union(members) => members.to_vec(),
            _ => vec![expanded.clone()],
        };
        members
            .iter()
            .any(|member| matches!(self.expand_alias_ty(member).kind(), InferTy::Tuple(_)))
            && self.provably_disjoint(scrut, pat_ty)
    }

    fn dead_pattern_is_quiet(&self) -> bool {
        self.suppressed(Suppress::OrPattern)
            || self.suppressed(Suppress::SilentTest)
            || self.suppressed(Suppress::RestReject)
    }

    fn check_pattern_type_overlap(&mut self, pat: PatId, scrut: &Ty, pat_ty: &Ty) {
        if self.dead_pattern_is_quiet() {
            return;
        }
        if self.provably_disjoint(scrut, pat_ty) {
            self.report(super::PendingDiag::PatternScrutMismatch {
                pat,
                expected: scrut.clone(),
                found: pat_ty.clone(),
            });
        }
    }

    fn provably_disjoint(&self, scrut: &Ty, pat_ty: &Ty) -> bool {
        if pat_ty.has_error() || scrut.has_error() {
            return false;
        }
        let (Ok(pat_closed), Ok(scrut_closed)) = (
            baml_type::interned::ClosedTy::try_from(pat_ty),
            baml_type::interned::ClosedTy::try_from(scrut),
        ) else {
            return false;
        };
        let pat_plain = pat_closed.to_plain();
        let scrut_plain = scrut_closed.to_plain();
        let vars = self.lower.generic_params();
        let oracle_no = baml_type::unify::all_typevars_within(&pat_plain, vars)
            && baml_type::unify::all_typevars_within(&scrut_plain, vars)
            && self.pattern_overlap_verdict(&pat_plain, &scrut_plain)
                == baml_type::unify::Overlap::No;
        let ground = !pat_ty.has_typevar()
            && !scrut.has_typevar()
            && !pat_ty.has_projection()
            && !scrut.has_projection();
        oracle_no
            || (ground
                && !self.pattern_matchable(&pat_plain, &scrut_plain)
                && !self.pattern_overlaps_scrut_member(&pat_plain, &scrut_plain))
    }

    fn pattern_matchable(&self, pat: &baml_type::Ty, scrut: &baml_type::Ty) -> bool {
        use baml_type::Ty as P;
        let pat = self.facts.unfold_alias(pat.clone(), 64);
        let scrut = self.facts.unfold_alias(scrut.clone(), 64);
        match (&pat, &scrut) {
            (P::Never, _) => true,
            (P::List(a), P::List(b)) => self.pattern_matchable(a, b),
            (P::Tuple(_), P::Tuple(_)) => {
                baml_type::normalize::equivalent(&pat, &scrut, &self.facts)
            }
            (
                P::Map {
                    key: ka, value: va, ..
                },
                P::Map {
                    key: kb, value: vb, ..
                },
            ) => self.pattern_matchable(ka, kb) && self.pattern_matchable(va, vb),
            (
                P::Interface(pat_qtn, pat_args, pat_assoc),
                P::Interface(scrut_qtn, scrut_args, _),
            ) if pat_qtn == scrut_qtn
                && pat_assoc.is_empty()
                && (pat_args.is_empty()
                    || (pat_args.len() == scrut_args.len()
                        && pat_args.iter().zip(scrut_args.iter()).all(|(a, b)| {
                            baml_type::normalize::equivalent(a, b, &self.facts)
                        }))) =>
            {
                true
            }
            (P::Interface(pat_qtn, ..), P::Interface(scrut_qtn, ..)) if pat_qtn != scrut_qtn => {
                true
            }
            _ => {
                baml_type::normalize::is_subtype(&pat, &scrut, &self.facts)
                    || baml_type::normalize::is_subtype(&scrut, &pat, &self.facts)
            }
        }
    }

    fn pattern_overlaps_scrut_member(&self, pat: &baml_type::Ty, scrut: &baml_type::Ty) -> bool {
        let members = self.flatten_union_members(scrut);
        members.len() > 1
            && members
                .iter()
                .any(|member| self.pattern_matchable(pat, member))
    }

    fn flatten_union_members(&self, ty: &baml_type::Ty) -> Vec<baml_type::Ty> {
        match self.facts.unfold_alias(ty.clone(), 64) {
            baml_type::Ty::Union(members) => members
                .iter()
                .flat_map(|member| self.flatten_union_members(member))
                .collect(),
            other => vec![other],
        }
    }

    fn type_pattern_outcome_inner(&mut self, scrut: &Ty, pat_ty: &Ty) -> PatternOutcome {
        if pat_ty.has_error() {
            return PatternOutcome {
                dpat: DPat::wildcard(dpat_ty(scrut)),
                matched_ty: pat_ty.clone(),
                recorded_ty: None,
                covers_type: false,
                consumes_matched: false,
            };
        }
        let covers = self.provable_subtype(scrut, pat_ty);
        if let InferTy::Union(members) = scrut.kind()
            && !covers
        {
            let members: Vec<Ty> = members.to_vec();
            let claimed: Vec<&Ty> = members
                .iter()
                .filter(|member| {
                    self.provable_subtype(member, pat_ty) || self.provable_subtype(pat_ty, member)
                })
                .collect();
            if !claimed.is_empty() {
                let scrut_plain = dpat_ty(scrut);
                let alts: Vec<DPat> = claimed
                    .iter()
                    .map(|member| {
                        let inner = if self.provable_subtype(member, pat_ty) {
                            DPat::wildcard(dpat_ty(member))
                        } else {
                            self.dpat_for_type(pat_ty, member)
                        };
                        DPat::union_member(dpat_ty(member), inner, scrut_plain.clone())
                    })
                    .collect();
                let dpat = if alts.len() == 1 {
                    alts.into_iter().next().expect("checked len")
                } else {
                    DPat::or(alts, scrut_plain)
                };
                let claims_every_match = members.iter().all(|member| {
                    claimed.contains(&member) || self.provably_disjoint(member, pat_ty)
                });
                let matched_ty = if claims_every_match {
                    let matched =
                        self.union_of(&claimed.iter().map(|&ty| ty.clone()).collect::<Vec<_>>());
                    self.narrow_to(&matched, pat_ty)
                } else {
                    pat_ty.clone()
                };
                return PatternOutcome {
                    dpat,
                    matched_ty,
                    recorded_ty: None,
                    covers_type: false,
                    consumes_matched: true,
                };
            }
            return PatternOutcome {
                dpat: DPat::type_test(dpat_ty(pat_ty), dpat_ty(scrut)),
                matched_ty: pat_ty.clone(),
                recorded_ty: None,
                covers_type: false,
                consumes_matched: true,
            };
        }
        PatternOutcome {
            dpat: self.dpat_for_type(pat_ty, scrut),
            matched_ty: if covers {
                scrut.clone()
            } else {
                self.narrow_to(scrut, pat_ty)
            },
            recorded_ty: None,
            covers_type: covers,
            consumes_matched: true,
        }
    }

    fn narrow_to(&self, scrut: &Ty, pat_ty: &Ty) -> Ty {
        if self.provable_subtype(scrut, pat_ty) {
            scrut.clone()
        } else {
            pat_ty.clone()
        }
    }

    fn dpat_for_type(&self, pat_ty: &Ty, col: &Ty) -> DPat {
        let col_plain = dpat_ty(col);
        let pat_plain = dpat_ty(pat_ty);
        if self.provable_subtype(col, pat_ty) {
            return DPat::wildcard(col_plain);
        }
        match pat_ty.kind() {
            InferTy::Bool => DPat::or(
                [true, false]
                    .into_iter()
                    .map(|value| {
                        DPat::type_test(
                            baml_type::Ty::Literal(
                                baml_base::Literal::Bool(value),
                                Freshness::Regular,
                            ),
                            col_plain.clone(),
                        )
                    })
                    .collect(),
                col_plain,
            ),
            InferTy::Enum(qtn) => {
                let variants = self.facts.enum_variants(qtn).unwrap_or_default();
                DPat::or(
                    variants
                        .into_iter()
                        .map(|variant| {
                            DPat::type_test(
                                baml_type::Ty::EnumVariant(qtn.clone(), variant),
                                col_plain.clone(),
                            )
                        })
                        .collect(),
                    col_plain,
                )
            }
            InferTy::Union(members) => DPat::or(
                members
                    .iter()
                    .map(|member| self.dpat_for_type(member, col))
                    .collect(),
                col_plain,
            ),
            InferTy::Class(qtn, args) => {
                let fields = self.class_pattern_field_types(qtn, args);
                DPat::class_inst(
                    qtn.clone(),
                    args.iter().map(dpat_ty).collect(),
                    fields
                        .iter()
                        .map(|field_ty| DPat::wildcard(dpat_ty(field_ty)))
                        .collect(),
                    pat_plain,
                )
            }
            _ => DPat::type_test(pat_plain, col_plain),
        }
    }

    fn lower_class_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        class_path: &[baml_type::Name],
        field_pats: &[(baml_type::Name, PatId)],
        scrut: &Ty,
    ) -> PatternOutcome {
        if scrut.has_error() {
            for &(_, field_pat) in field_pats {
                self.lower_pattern(body, field_pat, &Ty::error());
            }
            return PatternOutcome {
                dpat: DPat::wildcard(dpat_ty(scrut)),
                matched_ty: Ty::error(),
                recorded_ty: None,
                covers_type: false,
                consumes_matched: false,
            };
        }
        let head = self.lower.path_head(class_path);
        let definition = (!self.scoped_type_param_heads(head, class_path))
            .then(|| self.lower.resolve_type_definition(head, class_path))
            .flatten();
        if let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
            definition
        {
            return self
                .lower_interface_pattern(body, pat, interface, class_path, field_pats, scrut);
        }
        let Some(baml_compiler2_hir::contributions::Definition::Class(class)) = definition else {
            if definition.is_none() {
                self.report(super::PendingDiag::UnresolvedPatternName {
                    pat,
                    name: baml_type::Name::new(
                        class_path
                            .iter()
                            .map(baml_type::Name::as_str)
                            .collect::<Vec<_>>()
                            .join("."),
                    ),
                    suggestions: self.lower.type_suggestions(class_path),
                });
            }
            for &(_, field_pat) in field_pats {
                self.lower_pattern(body, field_pat, &Ty::error());
            }
            return PatternOutcome {
                dpat: DPat::wildcard(dpat_ty(scrut)),
                matched_ty: Ty::error(),
                recorded_ty: None,
                covers_type: false,
                consumes_matched: false,
            };
        };
        let qtn = crate::lower::class_qualified_name(self.db, class);
        let generic_count = crate::lower::class_generic_frame(self.db, class).len();
        if generic_count > 0 && !self.type_refs.pattern_class_args.contains_key(&pat) {
            self.report(super::PendingDiag::GenericDestructureNoArgs {
                pat,
                class_name: qtn.name().clone(),
            });
        }

        let written: Vec<Ty> = self
            .type_refs
            .pattern_class_args
            .get(&pat)
            .cloned()
            .unwrap_or_default()
            .iter()
            .map(|&type_ref| self.lower_body_annotation(type_ref))
            .collect();
        let args: Vec<Ty> = if !written.is_empty() || generic_count == 0 {
            written
        } else {
            let candidates: Vec<&Ty> = scrut_members(scrut)
                .into_iter()
                .filter(|member| {
                    matches!(member.kind(), InferTy::Class(member_qtn, _) if *member_qtn == qtn)
                })
                .collect();
            match candidates.as_slice() {
                [only] => match only.kind() {
                    InferTy::Class(_, args) => args.to_vec(),
                    _ => Vec::new(),
                },
                _ => (0..generic_count).map(|_| Ty::error()).collect(),
            }
        };

        let head = crate::lower::class_ty(self.lang(), qtn.clone(), args.clone());
        let declared = crate::lower::class_field_types(self.db, class);
        let mut field_covers = true;
        let mut sub_dpats: Vec<Option<DPat>> = vec![None; declared.len()];
        for (name, field_pat) in field_pats {
            let index = declared.iter().position(|(field, _)| field == name);
            match index {
                Some(index) => {
                    let field_ty = self
                        .pattern_field_ty(&crate::impls::interned_ty(&declared[index].1), &args);
                    let outcome = self.lower_pattern(body, *field_pat, &field_ty);
                    field_covers &= outcome.covers_type;
                    sub_dpats[index] = Some(outcome.dpat);
                }
                None => {
                    self.report(super::PendingDiag::UnknownPatternField {
                        pat,
                        class_name: qtn.clone(),
                        field_name: name.clone(),
                        declared: declared.iter().map(|(field, _)| field.clone()).collect(),
                    });
                    self.lower_pattern(body, *field_pat, &Ty::error());
                }
            }
        }
        let fields: Vec<DPat> = declared
            .iter()
            .zip(sub_dpats)
            .map(|((_, field_ty), sub)| {
                sub.unwrap_or_else(|| {
                    DPat::wildcard(dpat_ty(
                        &self.pattern_field_ty(&crate::impls::interned_ty(field_ty), &args),
                    ))
                })
            })
            .collect();
        let head_covers = self.provable_subtype(scrut, &head);

        let dpat = {
            let class_dpat = DPat::class_inst(
                qtn.clone(),
                args.iter().map(dpat_ty).collect(),
                fields,
                dpat_ty(&head),
            );
            match scrut.kind() {
                InferTy::Union(members) => {
                    let claimed: Vec<&Ty> = members
                        .iter()
                        .filter(|member| match member.kind() {
                            InferTy::Class(member_qtn, member_args) => {
                                *member_qtn == qtn
                                    && (args.is_empty()
                                        || (member_args.len() == args.len()
                                            && member_args.iter().zip(args.iter()).all(
                                                |(member_arg, arg)| {
                                                    crate::impls::eq_admitted(
                                                        member_arg,
                                                        arg,
                                                        &self.facts,
                                                    )
                                                },
                                            )))
                            }
                            _ => false,
                        })
                        .collect();
                    match claimed.as_slice() {
                        [member] => DPat::union_member(dpat_ty(member), class_dpat, dpat_ty(scrut)),
                        _ => class_dpat,
                    }
                }
                _ => class_dpat,
            }
        };
        PatternOutcome {
            dpat,
            matched_ty: if head_covers { scrut.clone() } else { head },
            recorded_ty: None,
            covers_type: head_covers && field_covers,
            consumes_matched: field_covers,
        }
    }

    fn lower_tuple_pattern(
        &mut self,
        body: &ExprBody,
        pat: PatId,
        elements: &[PatId],
        scrut: &Ty,
    ) -> PatternOutcome {
        let arity = elements.len();
        let structure = self.structurally_resolve(scrut);
        let tuple_slots = |ty: &Ty| match ty.kind() {
            InferTy::Tuple(slots) if slots.len() == arity => Some(slots.to_vec()),
            InferTy::Never => Some(vec![Ty::never(); arity]),
            _ if tuple_pattern_is_open(ty) => Some(vec![Ty::intern(InferTy::Unknown); arity]),
            _ => None,
        };
        if let Some(slots) = tuple_slots(&structure) {
            let mut outcome = self.lower_tuple_elements(body, elements, &slots, &structure);
            if tuple_pattern_is_open(&structure) {
                outcome.covers_type = false;
                outcome.consumes_matched = false;
            }
            return outcome;
        }
        if let InferTy::Union(members) = structure.kind() {
            let members: Vec<Ty> = members
                .iter()
                .map(|member| self.structurally_resolve(member))
                .collect();
            let mut claimed: Vec<(Ty, Vec<Ty>)> = Vec::new();
            for member in &members {
                if let Some(slots) = tuple_slots(member)
                    && self.pattern_fits(body, pat, member)
                {
                    claimed.push((member.clone(), slots));
                }
            }
            if !claimed.is_empty() {
                let scrut_plain = dpat_ty(scrut);
                let mut alts = Vec::new();
                let mut matched = Vec::new();
                let mut consumes = true;
                let single = claimed.len() == 1;
                for (member, slots) in &claimed {
                    let outcome = if single {
                        self.lower_tuple_elements(body, elements, slots, member)
                    } else {
                        self.with_suppressed(Suppress::OrPattern, |this| {
                            this.lower_tuple_elements(body, elements, slots, member)
                        })
                    };
                    consumes &= outcome.consumes_matched && !tuple_pattern_is_open(member);
                    matched.push(outcome.matched_ty);
                    alts.push(DPat::union_member(
                        dpat_ty(member),
                        outcome.dpat,
                        scrut_plain.clone(),
                    ));
                }
                if !single {
                    let joined: Vec<Ty> = (0..arity)
                        .map(|i| {
                            let at_i: Vec<Ty> =
                                claimed.iter().map(|(_, slots)| slots[i].clone()).collect();
                            self.union_of(&at_i)
                        })
                        .collect();
                    let joined_ty = Ty::tuple(joined.clone());
                    self.lower_tuple_elements(body, elements, &joined, &joined_ty);
                }
                let dpat = if single {
                    alts.pop().expect("one claim")
                } else {
                    DPat::or(alts, scrut_plain)
                };
                return PatternOutcome {
                    dpat,
                    matched_ty: self.union_of(&matched),
                    recorded_ty: None,
                    covers_type: false,
                    consumes_matched: consumes,
                };
            }
        }
        let error_slots = vec![Ty::error(); arity];
        self.with_suppressed(Suppress::OrPattern, |this| {
            this.lower_tuple_elements(body, elements, &error_slots, &Ty::error());
        });
        if !self.dead_pattern_is_quiet() && !structure.has_error() && !structure.has_infer() {
            self.report(super::PendingDiag::PatternScrutMismatch {
                pat,
                expected: scrut.clone(),
                found: Ty::tuple(vec![Ty::intern(InferTy::Unknown); arity]),
            });
        }
        PatternOutcome {
            dpat: DPat::wildcard(dpat_ty(scrut)),
            matched_ty: Ty::error(),
            recorded_ty: None,
            covers_type: false,
            consumes_matched: false,
        }
    }

    fn lower_tuple_elements(
        &mut self,
        body: &ExprBody,
        elements: &[PatId],
        slots: &[Ty],
        tuple_ty: &Ty,
    ) -> PatternOutcome {
        let outcomes: Vec<PatternOutcome> = elements
            .iter()
            .zip(slots)
            .map(|(&sub, slot)| self.lower_pattern(body, sub, slot))
            .collect();
        let covers = outcomes.iter().all(|outcome| outcome.covers_type);
        PatternOutcome {
            dpat: DPat::tuple(
                outcomes.into_iter().map(|outcome| outcome.dpat).collect(),
                dpat_ty(tuple_ty),
            ),
            matched_ty: tuple_ty.clone(),
            recorded_ty: None,
            covers_type: covers,
            consumes_matched: covers,
        }
    }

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
                self.narrow_to(scrut, ascribed)
            }
            _ => scrut.clone(),
        };
        let effective = self.structurally_resolve(&effective);
        let scrut_structure = self.structurally_resolve(scrut);
        let erroneous = effective.has_error();
        let mut holders: Vec<(Ty, ListHolding)> = Vec::new();
        let mut scrutinee_is_lists = !erroneous;
        for member in scrut_members(&effective) {
            scrutinee_is_lists &= self.collect_list_holders(member, &mut Vec::new(), &mut holders);
        }
        let holder_count = holders.len();
        let claimed: Vec<(Ty, ListHolding)> = if holders.len() > 1 {
            let mut fitting = Vec::new();
            for (member, holding) in &holders {
                let fits = match holding {
                    ListHolding::Elements(_) => self.pattern_fits(body, pat, member),
                    ListHolding::AnyElements => true,
                };
                if fits {
                    fitting.push((member.clone(), holding.clone()));
                }
            }
            if fitting.is_empty() { holders } else { fitting }
        } else {
            holders
        };
        let element = if erroneous {
            Ty::error()
        } else if claimed.is_empty() {
            let reported = ascribed.is_none()
                && !self.dead_pattern_is_quiet()
                && !matches!(effective.kind(), InferTy::Never);
            if reported {
                self.report(super::PendingDiag::ListPatternNeverMatches {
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
            effective.clone()
        } else {
            let members: Vec<Ty> = claimed.iter().map(|(member, _)| member.clone()).collect();
            self.union_of(&members)
        };
        let claims_only_lists = !claimed.is_empty()
            && claimed
                .iter()
                .all(|(_, holding)| matches!(holding, ListHolding::Elements(_)));
        let mut sub_dpats = Vec::new();
        for &sub in prefix {
            sub_dpats.push(self.lower_pattern(body, sub, &element).dpat);
        }
        if let Some(rest) = rest
            && let Some(rest_pat) = rest.pat
        {
            let shape_ok = rest_pattern_shape_ok(body, rest_pat);
            if !shape_ok && !self.suppressed(Suppress::RestReject) {
                self.report(super::PendingDiag::RestNotBinding { pat: rest_pat });
            }
            let rest_ty = Ty::list(element.clone());
            if shape_ok {
                let outcome = self.lower_pattern(body, rest_pat, &rest_ty);
                if !outcome.covers_type
                    && let Some(found) = outcome.recorded_ty
                    && !rest_ty.has_error()
                    && !self.provably_disjoint(&rest_ty, &found)
                {
                    self.report(super::PendingDiag::PatternScrutMismatch {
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
            Some(_) => crate::exhaustiveness::SliceShape::Variable {
                prefix: prefix.len(),
                suffix: suffix.len(),
            },
            None => crate::exhaustiveness::SliceShape::Fixed(prefix.len() + suffix.len()),
        };
        let covers = matches!(
            shape,
            crate::exhaustiveness::SliceShape::Variable {
                prefix: 0,
                suffix: 0
            }
        );
        let slice_dpat = |ty: &Ty| DPat::slice(shape.clone(), sub_dpats.clone(), dpat_ty(ty));
        let dpat = match scrut_structure.kind() {
            InferTy::Union(members)
                if !claimed.is_empty()
                    && claimed.iter().all(|(member, _)| members.contains(member)) =>
            {
                let mut branches: Vec<DPat> = claimed
                    .iter()
                    .map(|(member, _)| {
                        DPat::union_member(dpat_ty(member), slice_dpat(member), dpat_ty(scrut))
                    })
                    .collect();
                if branches.len() == 1 {
                    branches.remove(0)
                } else {
                    DPat::or(branches, dpat_ty(scrut))
                }
            }
            _ => slice_dpat(&matched_ty),
        };
        PatternOutcome {
            dpat,
            matched_ty,
            recorded_ty: None,
            covers_type: covers
                && ascribed.is_none()
                && scrutinee_is_lists
                && claimed.len() == holder_count,
            consumes_matched: covers && claims_only_lists,
        }
    }

    fn collect_list_holders(
        &self,
        ty: &Ty,
        unfolding: &mut Vec<Ty>,
        holders: &mut Vec<(Ty, ListHolding)>,
    ) -> bool {
        if matches!(
            ty.kind(),
            InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
        ) {
            if unfolding.contains(ty) {
                return true;
            }
            let expanded = self.expand_alias_ty(ty);
            if expanded != *ty {
                unfolding.push(ty.clone());
                let only_lists = self.collect_list_holders(&expanded, unfolding, holders);
                unfolding.pop();
                return only_lists;
            }
        }
        if let InferTy::Union(members) = ty.kind() {
            let mut only_lists = true;
            for member in members {
                only_lists &= self.collect_list_holders(member, unfolding, holders);
            }
            return only_lists;
        }
        match list_holding(ty) {
            Some(holding) => {
                let is_list = matches!(holding, ListHolding::Elements(_));
                if !holders.iter().any(|(member, _)| member == ty) {
                    holders.push((ty.clone(), holding));
                }
                is_list
            }
            None => false,
        }
    }

    fn pattern_fits(&mut self, body: &ExprBody, pat: PatId, ty: &Ty) -> bool {
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Unknown
            | InferTy::TypeVar(_)
            | InferTy::AssociatedTypeProjection { .. }
            | InferTy::InferVar { .. }
            | InferTy::Error => return true,
            InferTy::Union(members) => {
                let members = members.to_vec();
                return members
                    .iter()
                    .any(|member| self.pattern_fits(body, pat, member));
            }
            _ => {}
        }
        match &body.patterns[pat] {
            Pattern::Wildcard => true,
            Pattern::Bind { subpat, .. } => {
                let Some(sub) = *subpat else {
                    return true;
                };
                if let Some(ascribed) = self.pattern_ascription_ty(body, sub) {
                    return !self.provably_disjoint(&expanded, &ascribed);
                }
                self.pattern_fits(body, sub, &expanded)
            }
            Pattern::Array {
                prefix,
                rest,
                suffix,
                ..
            } => {
                let element = match list_holding(&expanded) {
                    Some(ListHolding::Elements(element)) => element,
                    Some(ListHolding::AnyElements) => return true,
                    None => return false,
                };
                if let Some(type_ref) = self.type_refs.array_ascriptions.get(&pat).copied() {
                    let ascribed = self.lower_body_annotation(type_ref);
                    if self.provably_disjoint(&expanded, &ascribed) {
                        return false;
                    }
                }
                let subs: Vec<PatId> = prefix.iter().chain(suffix.iter()).copied().collect();
                let rest_pat = rest.as_ref().and_then(|rest| rest.pat);
                subs.into_iter()
                    .all(|sub| self.pattern_fits(body, sub, &element))
                    && rest_pat.is_none_or(|rest| {
                        self.pattern_fits(body, rest, &Ty::list(element.clone()))
                    })
            }
            Pattern::Class { class, .. } => {
                let class = class.clone();
                self.class_head_fits(&class, &expanded)
            }
            Pattern::Tuple(elements) => match expanded.kind() {
                InferTy::Tuple(element_tys) if element_tys.len() == elements.len() => {
                    let pairs: Vec<(PatId, Ty)> = elements
                        .iter()
                        .copied()
                        .zip(element_tys.iter().cloned())
                        .collect();
                    pairs
                        .into_iter()
                        .all(|(sub, element_ty)| self.tuple_element_fits(body, sub, &element_ty))
                }
                InferTy::Unknown | InferTy::TypeVar(..) => true,
                _ => false,
            },
            Pattern::Type(_) => true,
            Pattern::Or(alternatives) => {
                let alternatives = alternatives.clone();
                alternatives
                    .into_iter()
                    .any(|alternative| self.pattern_fits(body, alternative, &expanded))
            }
        }
    }

    fn tuple_element_fits(&mut self, body: &ExprBody, sub: PatId, slot: &Ty) -> bool {
        match &body.patterns[sub] {
            Pattern::Type(_) => match self.pattern_ascription_ty(body, sub) {
                Some(tested) => !self.provably_disjoint(slot, &tested),
                None => true,
            },
            Pattern::Or(alternatives) => {
                let alternatives = alternatives.clone();
                alternatives
                    .into_iter()
                    .any(|alternative| self.tuple_element_fits(body, alternative, slot))
            }
            _ => self.pattern_fits(body, sub, slot),
        }
    }

    fn class_head_fits(&mut self, class_path: &[baml_type::Name], ty: &Ty) -> bool {
        use baml_compiler2_hir::contributions::Definition;
        let head = self.lower.path_head(class_path);
        let definition = (!self.scoped_type_param_heads(head, class_path))
            .then(|| self.lower.resolve_type_definition(head, class_path))
            .flatten();
        match definition {
            Some(Definition::Class(class)) => match ty.kind() {
                InferTy::Class(qtn, ..) => {
                    *qtn == crate::lower::class_qualified_name(self.db, class)
                }
                _ => false,
            },
            Some(Definition::Interface(interface)) => {
                if matches!(ty.kind(), InferTy::Interface(..)) {
                    return true;
                }
                let short = class_path.last().expect("type paths are never empty");
                let qtn = self
                    .lower
                    .qualify_definition(Definition::Interface(interface), short);
                crate::impls::structural_interface(self.db, &qtn).is_some()
                    || !crate::impls::impl_candidates(self.db, ty, &qtn).is_empty()
            }
            Some(_) | None => true,
        }
    }

    fn class_pattern_field_types(&self, qtn: &baml_type::DeclName, args: &[Ty]) -> Vec<Ty> {
        if let Some(baml_compiler2_hir::contributions::Definition::Class(class)) =
            self.facts.definition_of(qtn)
        {
            return crate::lower::class_field_types(self.db, class)
                .iter()
                .map(|(_, field_ty)| {
                    self.pattern_field_ty(&crate::impls::interned_ty(field_ty), args)
                })
                .collect();
        }
        crate::extern_loc::mounted_class_loc(self.db, qtn)
            .map(|class| {
                crate::extern_loc::extern_class_row(self.db, class)
                    .body
                    .fields()
                    .iter()
                    .map(|(_, field_ty, _)| self.pattern_field_ty(&Ty::from_plain(field_ty), args))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn pattern_field_ty(&self, declared: &Ty, args: &[Ty]) -> Ty {
        self.reduced_for_pattern(&crate::lower::substitute_params(declared, args))
    }

    fn reduced_for_pattern(&self, ty: &Ty) -> Ty {
        match baml_type::interned::ClosedTy::try_from(ty) {
            Ok(closed) if closed.has_projection() => self
                .reduce_projections(&closed, super::PROJECTION_FINALIZE_FUEL)
                .into_ty(),
            Ok(_) | Err(baml_type::interned::OpenTy) => ty.clone(),
        }
    }
}

fn dpat_ty(ty: &Ty) -> baml_type::Ty {
    match baml_type::interned::ClosedTy::try_from(ty) {
        Ok(closed) => closed.to_plain(),
        Err(baml_type::interned::OpenTy) => baml_type::Ty::Error,
    }
}

pub(super) fn binds_without_a_type(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, true)
}

pub(super) fn takes_every_value(body: &ExprBody, pat: PatId) -> bool {
    catches_all(body, pat, false)
}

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

fn scrut_members(scrut: &Ty) -> Vec<&Ty> {
    match scrut.kind() {
        InferTy::Union(members) => members.iter().collect(),
        _ => vec![scrut],
    }
}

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

#[derive(Clone)]
enum ListHolding {
    Elements(Ty),
    AnyElements,
}

fn list_holding(ty: &Ty) -> Option<ListHolding> {
    match ty.kind() {
        InferTy::List(element) => Some(ListHolding::Elements(element.clone())),
        InferTy::Unknown
        | InferTy::Interface(..)
        | InferTy::TypeVar(_)
        | InferTy::AssociatedTypeProjection { .. }
        | InferTy::InferVar { .. }
        | InferTy::Error => Some(ListHolding::AnyElements),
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

struct HirPatCtx<'a, 'db> {
    infer: &'a InferenceContext<'db>,
}

impl PatCtx for HirPatCtx<'_, '_> {
    fn interface_field_projection_for_class(
        &self,
        iface_ty: &baml_type::Ty,
        class_qtn: &baml_type::DeclName,
        class_type_args: &[baml_type::Ty],
    ) -> Option<Vec<usize>> {
        use baml_compiler2_hir::contributions::Definition;
        let baml_type::Ty::Interface(iface_qtn, iface_args, iface_assoc) = iface_ty else {
            return None;
        };
        let db = self.infer.db;
        let facts = &self.infer.facts;
        let Some(Definition::Class(class)) = facts.definition_of(class_qtn) else {
            return None;
        };
        let iface_fields: Vec<baml_type::Name> = match facts.definition_of(iface_qtn) {
            Some(Definition::Interface(iface_loc)) => {
                baml_compiler2_hir::item_data::interface_data(db, iface_loc)
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .collect()
            }
            _ => {
                let interface = crate::extern_loc::mounted_interface_loc(db, iface_qtn)?;
                crate::extern_loc::extern_interface_row(db, interface)
                    .fields
                    .iter()
                    .map(|(name, ..)| name.clone())
                    .collect()
            }
        };
        let concrete = crate::impls::try_interned_ty(&baml_type::Ty::Class(
            class_qtn.clone(),
            class_type_args.into(),
        ))?;
        let goal = baml_type::interned::InferInterface::from_constraint(
            &baml_type::Interface::new(iface_qtn.clone(), iface_args.clone(), iface_assoc.clone()),
        );
        let resolved = crate::impls::resolve_impl(db, &concrete, &goal)?;
        let crate::impls::ResolvedImplFacts::Source { block, .. } = resolved.facts else {
            return None;
        };
        let block = baml_compiler2_hir::item_data::impl_block_data(db, block);
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        iface_fields
            .iter()
            .map(|field| {
                let class_field = block
                    .field_links
                    .iter()
                    .find(|link| link.interface_field == *field)
                    .map(|link| link.class_field.clone())
                    .unwrap_or_else(|| field.clone());
                class_data
                    .fields
                    .iter()
                    .position(|candidate| candidate.name == class_field)
            })
            .collect()
    }

    fn enumerate_ctors(&self, ty: &baml_type::Ty) -> Vec<Ctor> {
        use baml_type::Ty as P;
        let ty = self.infer.facts.unfold_alias(ty.clone(), 8);
        match &ty {
            P::Bool => vec![
                Ctor::Type(P::Literal(
                    baml_base::Literal::Bool(true),
                    Freshness::Regular,
                )),
                Ctor::Type(P::Literal(
                    baml_base::Literal::Bool(false),
                    Freshness::Regular,
                )),
            ],
            P::Null | P::Literal(..) | P::EnumVariant(..) => vec![Ctor::Type(ty.clone())],
            P::Never => vec![],
            P::Union(members) => members
                .iter()
                .map(|member| Ctor::UnionMember(self.infer.facts.unfold_alias(member.clone(), 8)))
                .collect(),
            P::Enum(qtn) => self
                .infer
                .facts
                .enum_variants(qtn)
                .unwrap_or_default()
                .into_iter()
                .map(|variant| Ctor::Type(P::EnumVariant(qtn.clone(), variant)))
                .collect(),
            P::Class(qtn, args) => vec![Ctor::Class(qtn.clone(), args.clone())],
            P::Interface(..) => vec![Ctor::Interface(ty.clone())],
            P::List(..) => vec![],
            P::Tuple(elements) => vec![Ctor::Tuple(elements.len())],
            _ => vec![Ctor::NonExhaustive],
        }
    }

    fn interface_field_types(&self, iface_ty: &baml_type::Ty) -> Vec<baml_type::Ty> {
        use baml_compiler2_hir::contributions::Definition;
        let baml_type::Ty::Interface(qtn, args, pins) = iface_ty else {
            return Vec::new();
        };
        let field_names: Vec<baml_type::Name> = match self.infer.facts.definition_of(qtn) {
            Some(Definition::Interface(interface)) => {
                baml_compiler2_hir::item_data::interface_data(self.infer.db, interface)
                    .fields
                    .iter()
                    .map(|field| field.name.clone())
                    .collect()
            }
            _ => match crate::extern_loc::mounted_interface_loc(self.infer.db, qtn) {
                Some(interface) => {
                    crate::extern_loc::extern_interface_row(self.infer.db, interface)
                        .fields
                        .iter()
                        .map(|(name, ..)| name.clone())
                        .collect()
                }
                None => return Vec::new(),
            },
        };
        let head = Ty::from_plain(iface_ty);
        let target = InferInterface::new(
            qtn.clone(),
            args.iter()
                .map(Ty::from_plain)
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            pins.iter()
                .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                .collect(),
        );
        field_names
            .iter()
            .map(|field| {
                crate::method_resolution::member_on_interface(
                    self.infer.db,
                    &self.infer.facts,
                    &target,
                    &head,
                    field,
                    true,
                )
                .and_then(|member| {
                    baml_type::interned::ClosedTy::try_from(&member.ty)
                        .ok()
                        .map(|closed| closed.to_plain())
                })
                .unwrap_or(baml_type::Ty::Error)
            })
            .collect()
    }

    fn class_field_types(
        &self,
        qtn: &baml_type::DeclName,
        ty: &baml_type::Ty,
    ) -> Vec<baml_type::Ty> {
        let args: Vec<Ty> = match ty {
            baml_type::Ty::Class(_, args) => args
                .iter()
                .map(baml_type::interned::Ty::from_plain)
                .collect(),
            _ => Vec::new(),
        };
        self.infer
            .class_pattern_field_types(qtn, &args)
            .iter()
            .map(|ty| {
                baml_type::interned::ClosedTy::try_from(ty)
                    .map(|closed| closed.to_plain())
                    .unwrap_or_else(|_| baml_type::Ty::Error)
            })
            .collect()
    }

    fn is_subtype(&self, sub: &baml_type::Ty, sup: &baml_type::Ty) -> bool {
        !baml_type::contains_error(sub)
            && !baml_type::contains_error(sup)
            && baml_type::normalize::is_subtype(sub, sup, &self.infer.facts)
    }

    fn list_element_type(&self, ty: &baml_type::Ty) -> baml_type::Ty {
        match self.infer.facts.unfold_alias(ty.clone(), 8) {
            baml_type::Ty::List(element) => *element,
            other => other,
        }
    }
}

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
