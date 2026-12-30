//! `catch`, `throws` contracts and panic partitioning.

use std::collections::BTreeSet;

use baml_type::{DeclName, normalize::TypeContext as _};

use super::{
    BindingKind, DeclRef, Diverges, Expectation, Expr, ExprBody, ExprId, FxHashSet, InferTy,
    InferenceContext, Name, PatId, PathResolution, PendingDiag, ROLE_MARKER_FUEL,
    RelaxationVariance, Spell, ThrowsChannel, ThrowsContract, TirDiagnostic, TirTypeError, Ty,
    callable_signature, infer_function_body, mentions_scoped_param, mounted_class_loc,
    nearest_scoped_relaxation, pat, relate::top_members, rendered_plain, throws_clause_union,
};
use crate::{lower::is_open_throws_contract, throw_facts::flatten_declared_ty_to_facts};

impl InferenceContext<'_> {
    /// `base catch (e) { arms }` / `catch_all` / `catch_all_panics`:
    /// narrowing on the ERROR channel, one road for every clause kind. The
    /// protected expression's effects collect into their own channel; the
    /// clause binding takes their union, and arms subtract what
    /// they provably handle (the pattern set-subtraction machinery). A clause
    /// whose kind [`requires_error_coverage`] reports what its arms left
    /// (E0062) and clears diagnosed input residuals; partial catches propagate
    /// residuals. Own arm errors enter the outer channel. The result joins the
    /// base value with the arm values.
    ///
    /// [`requires_error_coverage`]: baml_compiler2_ast::CatchClauseKind::requires_error_coverage
    pub(super) fn infer_catch(
        &mut self,
        body: &ExprBody,
        catch_expr: ExprId,
        base: ExprId,
        clause: &baml_compiler2_ast::CatchClause,
        expected: &Expectation,
    ) -> Ty {
        // An exception can leave the base at any point (a defer there
        // included), so an arm knows nothing of what the base writes. Arms
        // exclude each other, and a throw from one goes past this clause.
        let mut entry_flow = self.flow.clone();
        for binding in self.assigned_bindings(body, base) {
            entry_flow.remove(&binding);
        }
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        // Each chained catch is a nested base expression. Its residual and
        // handler-arm throws enter this channel, so this handler can catch
        // both. Throws from this handler's own arms stay in the outer channel.
        // Caught values need not satisfy the enclosing callable's contract.
        self.throws_channels.push(ThrowsChannel::default());
        // Execution proceeds past the catch when the base completes or when
        // the arm that takes its throw does. Divergence cannot tell a base
        // that returns from one that throws, so the catch diverges only
        // when the base and every arm do.
        let entry_diverges = self.diverges();
        let base_ty = self.infer_branch(body, base, &branch_expectation);
        let base_diverges = self.diverges();
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        // An arm's binding would carry the fact's type past the block that
        // scoped it.
        let channel = self.drop_escaping_effects(channel, None);
        // Like a `match`, the code after the catch has the facts every path
        // that completes agrees on: the base's, and each arm's.
        let mut exit_flows = Vec::new();
        let base_flow = std::mem::replace(&mut self.flow, entry_flow);
        if base_diverges == Diverges::Maybe {
            exit_flows.push(base_flow);
        }
        let received = self.caught_facts(base, &channel);
        let clause_binding_ty = self.union_of(&received);
        self.result
            .type_of_pat
            .insert(clause.binding, clause_binding_ty);
        if let Some(context) = clause.stack_trace_binding {
            let context_ty = self.error_context_ty();
            self.result.type_of_pat.insert(context, context_ty);
        }
        let mut values = vec![(base, base_ty)];
        let mut all_arms_diverge = Diverges::Always;
        // What still reaches the next arm and, after the last, propagates.
        let mut facts = received.clone();
        // Whether an earlier arm in this clause traps every panic (via a
        // wildcard in `catch_all_panics` or a total arm matching
        // `baml.panics.Panic`). A nested catch's own handlers may raise fresh
        // panics even when they trap every panic from their base. Without
        // inferred panic effects, each boundary must cover `baml.panics.Panic`
        // itself.
        let mut traps_every_panic = false;
        for &arm_id in &clause.arms {
            let arm = &body.catch_arms[arm_id];
            let (outcome, walked) = self.lower_arm_claim(body, arm.pattern, &facts);
            let claim = outcome.matched_ty;
            // A refutable pattern (`Foo { x: 1 }`) handles only SOME values
            // of its claimed type, so it discharges nothing, as in `match`.
            let claim_is_total = outcome.consumes_matched;
            // A pattern that takes every value (`_`, a bare bind, `Panic |
            // _`) is decided from its syntax: a list pattern's claim on
            // `unknown` is `unknown` too, and takes only the lists.
            let takes_everything = pat::takes_every_value(body, arm.pattern);
            let (mut may, left) = self.split_facts_by_claim(&facts, &claim, claim_is_total);
            // Panics are catchable but never part of a `throws` contract, so
            // an arm that names panic types is live without consulting the
            // facts. So is a wildcard or bare bind in a clause whose
            // wildcards trap panics, until an earlier arm trapped them all.
            let wildcard_traps_panics = takes_everything && clause.kind.wildcard_traps_panics();
            if wildcard_traps_panics {
                if !traps_every_panic {
                    may.extend(self.panic_interface_ty());
                }
                traps_every_panic = true;
            } else {
                let (panics, _) = self.partition_panics(&claim);
                // A written `unknown` names no panic type and takes every
                // panic; a wildcard here takes errors alone, and a list
                // pattern, whose claim is `unknown` too, only lists.
                if claim_is_total
                    && !takes_everything
                    && let Some(every_panic) = self.panic_interface_ty()
                    && self.provable_subtype(&every_panic, &claim)
                {
                    if panics.is_empty() && !traps_every_panic {
                        may.push(every_panic);
                    }
                    traps_every_panic = true;
                }
                may.extend(panics);
            }
            // Earlier arms drained every fact this arm could receive. A
            // claim with an error judges nothing: its own report stands alone.
            if may.is_empty()
                && !received.is_empty()
                && (wildcard_traps_panics || !claim.has_error())
            {
                self.report(PendingDiag::Final(TirDiagnostic::warning(
                    arm.body,
                    TirTypeError::UnreachableArm,
                )));
            }
            let matched_ty = if walked {
                claim
            } else {
                // An arm no fact reaches still types by what the user wrote.
                // A wildcard wrote nothing, so its world is `never`.
                let arm_scrut = if may.is_empty() && !takes_everything {
                    claim
                } else {
                    self.union_of(&may)
                };
                self.lower_pattern(body, arm.pattern, &arm_scrut).matched_ty
            };
            // The clause binding NARROWS to the arm's matched type
            // inside the arm body - the match-arm discipline applied
            // to `e` (`Boom => e.m` sees `Boom`, not the whole set).
            let entry_flow = self.flow.clone();
            if let Some(binding) = self
                .binding_for_pattern(clause.binding)
                .and_then(|binding| self.narrowable(binding))
            {
                self.flow.insert(binding, matched_ty);
            }
            self.set_diverges(Diverges::Maybe);
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_arms_diverge = all_arms_diverge.and(self.diverges());
            exit_flows.extend(self.end_branch(entry_flow));
            values.push((arm.body, arm_ty));
            facts = left;
        }
        self.set_diverges(entry_diverges.or(base_diverges.and(all_arms_diverge)));
        if let Some(flow) = self.merge_reaching(exit_flows) {
            self.flow = flow;
        }
        if clause.kind.requires_error_coverage() {
            // The clause promised to handle everything that reached it:
            // nothing it received propagates, reported or not.
            self.judge_catch_coverage(
                catch_expr,
                clause.kind,
                &received,
                &facts,
                traps_every_panic,
            );
        } else {
            for fact in &facts {
                self.record_throw(base, fact);
            }
        }
        self.join_branches(catch_expr, &values, expected)
    }

    /// The facts a `catch` over `base` receives, out of the effects its base
    /// contributed.
    ///
    /// A catch discharges a SET of throw facts, never a value of a union type
    /// (`match` scrutinizes values; `catch` removes facts), so each effect's
    /// top-level union splits into its members and arms match and subtract
    /// one fact at a time.
    fn caught_facts(&mut self, base: ExprId, channel: &[(ExprId, Ty)]) -> Vec<Ty> {
        let effects: Vec<(ExprId, Ty)> = channel
            .iter()
            .map(|(at, contribution)| (*at, self.finalize_incoming_effect(contribution)))
            .collect();
        // What the arms leave is re-recorded at `base`. When `base` is a
        // call that carries an E0096 parameter marker, the marker stays only
        // if that call's callee is the sole source of `unknown` in the base:
        // an argument that also throws `unknown` (`f((tool.run)())`) makes
        // the merged fact unattributable.
        if let Some(marker) = self.unknown_throws_params.get(&base)
            && effects.iter().any(|(at, effect)| {
                *at != base
                    && self.unknown_throws_params.get(at) != Some(marker)
                    && is_open_throws_contract(self.db, effect)
            })
        {
            self.unknown_throws_params.remove(&base);
        }
        let mut facts: Vec<Ty> = Vec::new();
        for (_, effect) in &effects {
            if matches!(effect.kind(), InferTy::Never) {
                continue;
            }
            let canonical = self.matrix_scrut(effect);
            for member in top_members(&canonical) {
                if !facts.contains(member) {
                    facts.push(member.clone());
                }
            }
        }
        facts
    }

    /// The type of a clause's second binding (`catch (e, ctx)`):
    /// `baml.errors.Context`, or `Error` where it does not resolve.
    fn error_context_ty(&self) -> Ty {
        self.lang_decl(baml_base::LangPackage::Baml, &["errors"], "Context")
            .filter(|context| {
                matches!(
                    self.facts.definition_of(context),
                    Some(baml_compiler2_hir::contributions::Definition::Class(_))
                ) || mounted_class_loc(self.db, context).is_some()
            })
            .map_or_else(Ty::error, |context| {
                crate::lower::class_ty(self.lang(), context, Vec::new())
            })
    }

    /// What an arm's pattern claims: its own denotation, probed against
    /// `unknown`. The probe is silent, and the bindings it records are
    /// overwritten when the pattern is lowered against the arm's scrutinee,
    /// which is the walk that reports.
    ///
    /// A claim the probe cannot decide - an interface pattern whose
    /// instantiation only the facts can determine, a name that resolves
    /// nowhere - is taken from the reporting walk instead, against every fact
    /// still reaching the arm. Returns whether that walk has happened.
    fn lower_arm_claim(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        facts: &[Ty],
    ) -> (pat::PatternOutcome, bool) {
        let pending_before = self.journals.pending_diags.len();
        self.silent_probe_depth += 1;
        let probe = self.lower_pattern(body, pattern, &Ty::intern(InferTy::Unknown));
        self.silent_probe_depth -= 1;
        self.journals.pending_diags.truncate(pending_before);
        if !probe.matched_ty.has_error() {
            return (probe, false);
        }
        let reaching = self.union_of(facts);
        (self.lower_pattern(body, pattern, &reaching), true)
    }

    /// The facts an arm claiming `claim` may receive, and what it leaves for
    /// the arms after it. A claim may receive every fact it shares values
    /// with. A total one takes those values: all of a fact inside the claim,
    /// else the shared ones (`Color.Red | Oops` takes `Color.Red` from
    /// `Color`). Where neither side holds the other (two interfaces, a
    /// callback's effect) a value of the fact may still be one of the claim,
    /// and all the arm knows of it is the claim.
    fn split_facts_by_claim(
        &mut self,
        facts: &[Ty],
        claim: &Ty,
        claim_is_total: bool,
    ) -> (Vec<Ty>, Vec<Ty>) {
        let mut may = Vec::new();
        let mut left = Vec::new();
        for fact in facts {
            let inside = self.provable_subtype(fact, claim);
            let rest = if inside {
                Ty::never()
            } else {
                self.narrow_minus(fact, claim)
            };
            if inside || rest != *fact || self.provable_subtype(claim, fact) {
                may.push(fact.clone());
            } else if !claim.has_error() && !self.provably_disjoint(fact, claim) {
                may.push(claim.clone());
            }
            if !claim_is_total {
                left.push(fact.clone());
            } else if !matches!(rest.kind(), InferTy::Never) {
                left.push(rest);
            }
        }
        (may, left)
    }

    /// E0062 for a clause that must cover what reaches it: `unhandled` are
    /// the error facts its arms left, out of `received`; a clause that must
    /// also cover panics (`catch_all_panics`) requires an arm trapping
    /// `baml.panics.Panic` (explicitly or via `_`) because `baml.panics.Panic`
    /// is an open interface. Errors are spelled widened (a thrown `"oops"` is
    /// a missing `string`), as the `throws` contract reports them.
    fn judge_catch_coverage(
        &mut self,
        at: ExprId,
        kind: baml_compiler2_ast::CatchClauseKind,
        received: &[Ty],
        unhandled: &[Ty],
        traps_every_panic: bool,
    ) {
        if unhandled.iter().any(Ty::has_error) {
            return;
        }
        let mut widened = |facts: &[Ty]| -> Vec<baml_type::Ty> {
            facts
                .iter()
                .flat_map(|fact| flatten_declared_ty_to_facts(&self.plain_finalized(fact)))
                .collect()
        };
        let caught = throws_clause_union(widened(received)).unwrap_or(baml_type::Ty::Never);
        let mut missing: Vec<String> = widened(unhandled)
            .iter()
            .map(|leaf| leaf.spell(&self.viewpoint()))
            .collect();
        if kind.requires_panic_coverage()
            && !traps_every_panic
            && let Some(panic_iface) = self.panic_interface_ty()
        {
            missing.push(self.plain_finalized(&panic_iface).spell(&self.viewpoint()));
        }
        if missing.is_empty() {
            return;
        }
        missing.sort();
        missing.dedup();
        self.report_error(
            at,
            TirTypeError::NonExhaustiveCatchAll {
                keyword: kind.keyword(),
                caught_type: caught,
                missing_cases: missing,
            },
        );
    }

    /// The `baml.panics.Panic` open marker interface type, if `baml` is installed.
    fn panic_interface_ty(&self) -> Option<Ty> {
        let head = crate::layout::panic_interface_head(self.db)?;
        Some(Ty::intern(InferTy::Interface(
            head,
            Box::new([]),
            Box::new([]),
        )))
    }

    /// Whether an already-expanded non-union type is a panic type:
    /// - a class declaring in-body `implements baml.panics.Panic {}`;
    /// - `baml.panics.Panic` or an interface transitively requiring it;
    /// - a type parameter bounded by a panic interface.
    fn is_panic_leaf(&self, ty: &Ty) -> bool {
        match ty.kind() {
            InferTy::Class(qtn, _) => crate::layout::class_head_is_panic(self.db, qtn),
            InferTy::Interface(qtn, _, _) => crate::layout::interface_head_is_panic(self.db, qtn),
            InferTy::TypeVar(param) => self.facts.bounds().get(param).is_some_and(|bounds| {
                bounds
                    .iter()
                    .any(|bound| crate::layout::interface_head_is_panic(self.db, &bound.name))
            }),
            _ => false,
        }
    }

    /// The leaves of `ty` (union members, through aliases), split into the
    /// panic types, which a catch arm may always trap, and the rest, which a
    /// `throws` clause must account for.
    fn partition_panics(&self, ty: &Ty) -> (Vec<Ty>, Vec<Ty>) {
        fn go(
            this: &InferenceContext<'_>,
            ty: &Ty,
            unfolded: &mut Vec<Ty>,
            panics: &mut Vec<Ty>,
            rest: &mut Vec<Ty>,
        ) {
            let expanded = this.expand_alias_ty(ty);
            if expanded != *ty {
                // An alias met again adds no leaf; one met on its own
                // unfolding (`type A = A | A[]`) would never bottom out.
                if unfolded.contains(ty) {
                    return;
                }
                unfolded.push(ty.clone());
            }
            if let InferTy::Union(members) = expanded.kind() {
                for member in members {
                    go(this, member, unfolded, panics, rest);
                }
            } else if this.is_panic_leaf(&expanded) {
                panics.push(expanded);
            } else {
                rest.push(expanded);
            }
        }
        let (mut panics, mut rest) = (Vec::new(), Vec::new());
        go(self, ty, &mut Vec::new(), &mut panics, &mut rest);
        (panics, rest)
    }

    /// A caught effect contribution, resolved for the error channel. A
    /// `catch` needs the facts of the effect now, so a still-open effect
    /// class commits from the evidence it has, as at every structure
    /// demand ([`InferenceContext::force_occurring_vars`]).
    ///
    /// That evidence can sit in the bounds of ANOTHER open class.
    /// `run(ident(thrower))` passes a value of type `?F` where
    /// `() -> T throws ?E` is expected: only an upper bound of `?F` names
    /// `?E`, and `?E` gets its own lower bound when `?F` commits and that
    /// bound is related again. The finish fixpoint walks this road at
    /// quiescence; the classes behind this effect walk it here.
    ///
    /// A class that is still open afterwards is read as `never` (the
    /// effect default for a class nothing flows into), and it drops out of
    /// a union so the facts beside it stay.
    fn finalize_incoming_effect(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.force_occurring_vars(ty);
        while resolved.has_infer() && self.force_classes_naming(&resolved) {
            resolved = self.force_occurring_vars(&resolved);
        }
        if !resolved.has_infer() {
            return resolved;
        }
        // A class can also be open here WITH evidence: an explicit type
        // parameter in throws position that takes two unrelated lower bounds
        // (`run2(a, b)`, `a` throwing `A` and `b` throwing `B`) has no join.
        // The call reports the disagreement. Whether it should take the
        // union instead needs a ruling.
        let InferTy::Union(members) = resolved.kind() else {
            return Ty::never();
        };
        let known: Vec<Ty> = members
            .iter()
            .filter(|member| !member.has_infer())
            .cloned()
            .collect();
        self.union_of(&known)
    }

    /// One round of the finish fixpoint for the classes that hold evidence
    /// about `ty`: commits every open class whose bounds name an inference
    /// var of `ty`, and no other class, then relates the bounds of solved
    /// classes against their solutions and re-drives the deferred residue.
    /// Those two steps are not restricted to `ty`: they deposit bounds
    /// that finish would deposit later, and commit nothing. Returns whether
    /// anything progressed.
    fn force_classes_naming(&mut self, ty: &Ty) -> bool {
        let named = self.table.open_roots_in(ty);
        let mut progressed = false;
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if named.contains(&var) {
                continue;
            }
            let names_one = bounds.iter().any(|bound| {
                let in_bound = self.table.open_roots_in(&bound.ty);
                in_bound.iter().any(|root| named.contains(root))
            });
            if names_one && self.try_solve_bounded_var(var, &bounds) {
                progressed = true;
            }
        }
        // Not short-circuited: both steps must run in a round.
        let replayed = self.replay_solved_class_bounds();
        let drained = self.drain_deferred_subs();
        progressed || replayed || drained
    }

    /// A `?.` link whose base PROVABLY cannot be null is noise the user
    /// probably didn't intend (E0004's did-you-mean family). Error/var
    /// bases stay silent as cascades.
    pub(super) fn check_needless_chain(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        base_ty: &Ty,
    ) {
        // An optional link INSIDE a chain sees its base already peeled;
        // the sugar is what makes the chain work, so it is never noise.
        if matches!(
            body.exprs[base],
            Expr::OptionalMemberAccess { .. } | Expr::OptionalCall { .. }
        ) {
            return;
        }
        let Some(resolved) = self.settled(base_ty) else {
            return;
        };
        let resolved = self.structurally_resolve(&resolved);
        if !matches!(resolved.kind(), InferTy::Unknown) && !includes_null(&resolved) {
            self.report_error(
                expr,
                TirTypeError::UnnecessaryOptionalChaining {
                    expr: body.display_expr(expr),
                    base: body.display_expr(base),
                },
            );
        }
    }

    /// `ty` with its variables substituted, when that determines it. `None`
    /// for a type that is still open or carries an error, which a nullability
    /// check leaves to the report that owns it.
    fn settled(&mut self, ty: &Ty) -> Option<Ty> {
        let resolved = self.table.resolve_completely(ty);
        (!resolved.has_error() && !resolved.has_infer()).then_some(resolved)
    }

    /// A tag takes its values as they are, `null` among them. One that can
    /// only ever be `null` is an expression written for its effect, which
    /// the statement form (`${ f(); }`) runs without handing the tag
    /// anything: as a value it is refused, as it is in an untagged template.
    pub(super) fn check_tag_values(&mut self, body: &ExprBody) {
        for &value in &body.tag_values {
            let Some(ty) = self.result.type_of_expr.get(&value).cloned() else {
                continue;
            };
            let Some(resolved) = self.settled(&ty) else {
                continue;
            };
            if self.cached_equivalent(&resolved, &Ty::null()) {
                self.report(PendingDiag::InterpolatedMaybeNull {
                    expr: value,
                    ty: resolved,
                });
            }
        }
    }

    /// BEP-049 §11: every `${expr}` in an UNTAGGED template must be
    /// non-nullable (implicit `.to_string()` on null has no sound
    /// rendering). Nested `${for}`/`${if}` segments walk recursively.
    pub(super) fn check_template_interps_strict(
        &mut self,
        segments: &[baml_compiler2_ast::TemplateSegment],
    ) {
        use baml_compiler2_ast::TemplateSegment;
        for segment in segments {
            match segment {
                TemplateSegment::Interp(expr) => {
                    let Some(ty) = self.result.type_of_expr.get(expr).cloned() else {
                        continue;
                    };
                    let Some(resolved) = self.settled(&ty) else {
                        continue;
                    };
                    // An alias of a nullable type is nullable.
                    if includes_null(&self.matrix_scrut(&resolved)) {
                        self.report(PendingDiag::InterpolatedMaybeNull {
                            expr: *expr,
                            ty: resolved,
                        });
                    } else if self.holds_role_marker(&resolved, ROLE_MARKER_FUEL) {
                        self.report(PendingDiag::InterpolatedRoleMarker {
                            expr: *expr,
                            ty: resolved,
                        });
                    }
                }
                TemplateSegment::For { body, .. } | TemplateSegment::CStyleFor { body, .. } => {
                    self.check_template_interps_strict(body);
                }
                TemplateSegment::If {
                    branches,
                    else_body,
                } => {
                    for branch in branches {
                        self.check_template_interps_strict(&branch.body);
                    }
                    if let Some(else_body) = else_body {
                        self.check_template_interps_strict(else_body);
                    }
                }
                // Text, and an interpolation with no value to refuse.
                TemplateSegment::Text(_) | TemplateSegment::Effect { .. } => {}
            }
        }
    }

    /// Whether stringifying `ty` would render an `ai.Role` as text: the
    /// type is `ai.Role` or holds it through a union, list, map value, or
    /// type alias. Fuel bounds recursive aliases such as `baml.json.json`.
    fn holds_role_marker(&self, ty: &Ty, fuel: u8) -> bool {
        if fuel == 0 {
            return false;
        }
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(name, _) => {
                name.is_lang_root_type(self.lang(), baml_base::LangPackage::Ai, "Role")
            }
            InferTy::Union(members) => members
                .iter()
                .any(|member| self.holds_role_marker(member, fuel - 1)),
            InferTy::List(element) => self.holds_role_marker(element, fuel - 1),
            InferTy::Map { value, .. } => self.holds_role_marker(value, fuel - 1),
            _ => false,
        }
    }

    /// The widened throw facts `ty` stands for once its type aliases are
    /// expanded, through unions and nested aliases. A leaf that is not an
    /// alias is its own fact. An alias that does not resolve, or that
    /// recurs through itself, contributes nothing.
    fn alias_member_facts(&self, ty: &baml_type::Ty) -> BTreeSet<baml_type::Ty> {
        let mut facts = BTreeSet::new();
        let mut unfolded: FxHashSet<DeclName> = FxHashSet::default();
        let mut pending = vec![ty.clone()];
        while let Some(ty) = pending.pop() {
            for leaf in flatten_declared_ty_to_facts(&ty) {
                let baml_type::Ty::TypeAlias(name) = &leaf else {
                    facts.insert(leaf);
                    continue;
                };
                if unfolded.insert(name.clone()) {
                    pending.extend(self.facts.alias_def(name));
                }
            }
        }
        facts
    }

    /// E0097 judges only explicit, closed clauses, at their body roots.
    /// Contextual expectations constrain effects but do not claim coverage.
    pub(super) fn judge_throws_contract_coverage(&mut self, contract: ThrowsContract) {
        let ThrowsContract {
            declared,
            aliases,
            contributions,
            at: root,
        } = contract;
        if declared.has_error() {
            return;
        }
        let is_open_contract = is_open_throws_contract(self.db, &declared);
        // Coverage compares WIDENED facts (a thrown `"boom"` covers a
        // declared `string`) while the report keeps the declared spelling.
        // An open union needs its preserved written surface: finalizing
        // `unknown | SomeError` canonicalizes it to semantic `unknown`
        // and erases `SomeError` before coverage can report it. Other
        // contracts still need finalization so projections and solved
        // variables compare against the effective facts correctly.
        let declared_for_coverage = if is_open_contract {
            rendered_plain(&declared)
        } else {
            self.plain_finalized(&declared)
        };
        let effective: BTreeSet<baml_type::Ty> = contributions
            .iter()
            .flat_map(|(_, ty)| flatten_declared_ty_to_facts(&self.plain_finalized(ty)))
            .collect();
        // Finalizing a union expands its alias members (`SendError |
        // string` becomes `BaseError | LimitError | string`, and an alias
        // nested in a container is normalized too), so the aliases come
        // from the written surface and every fact equivalent to a member
        // they stand for leaves the per-fact judgment below.
        // An alias that the body of a used alias names (`Base` in
        // `type Errors<T> = Base | T`) is part of that use, unless the
        // clause also writes it.
        let named_by_a_use: Vec<baml_type::Ty> = aliases
            .uses
            .iter()
            .flat_map(|alias_use| {
                crate::package_interface::flatten_ty_to_facts(&alias_use.replaced)
            })
            .collect();
        let written_aliases: Vec<baml_type::Ty> =
            crate::package_interface::flatten_ty_to_facts(&rendered_plain(&declared))
                .into_iter()
                .filter(|fact| {
                    is_alias(fact)
                        && (aliases.named.contains(fact) || !named_by_a_use.contains(fact))
                })
                .collect();
        // A use of an alias with parameters was replaced by its body when
        // the clause was lowered, so what it stands for comes with it.
        let alias_uses: Vec<(String, BTreeSet<baml_type::Ty>)> = aliases
            .uses
            .into_iter()
            .map(|alias_use| {
                let members = self.alias_member_facts(&alias_use.replaced);
                (alias_use.written, members)
            })
            .collect();
        let alias_members: BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .flat_map(|alias| self.alias_member_facts(alias))
            .chain(alias_uses.iter().flat_map(|(_, members)| members.clone()))
            .collect();
        // Exact membership misses an alias nested in a container
        // (`Element[]` for a thrown `int[]`), so equivalent facts match too.
        // Equivalence, not mutual subtyping: an unresolved `throw []` is
        // compatible with every list type but covers none of them.
        let has_equivalent = |facts: &BTreeSet<baml_type::Ty>, leaf: &baml_type::Ty| {
            facts.contains(leaf)
                || facts
                    .iter()
                    .any(|fact| baml_type::normalize::equivalent(fact, leaf, &self.facts))
        };
        let declared_facts: BTreeSet<baml_type::Ty> =
            crate::package_interface::flatten_ty_to_facts(&declared_for_coverage)
                .into_iter()
                .filter(|fact| {
                    !flatten_declared_ty_to_facts(fact)
                        .iter()
                        .all(|leaf| has_equivalent(&alias_members, leaf))
                })
                .chain(written_aliases)
                .collect();
        // A contribution typed by a block-scoped binding was judged at
        // its throw, where the name was in scope; the clause outside
        // cannot name it, so what the clause may say about it is its
        // NEAREST RELAXATION: `Boom<T>` and `T[]` relax to `unknown`
        // (invariant arguments), `() -> T throws never` to
        // `() -> unknown throws never`. Coverage judges declared facts
        // against those relaxations too.
        let relaxed: BTreeSet<baml_type::Ty> = effective
            .iter()
            .filter(|fact| mentions_scoped_param(fact))
            .flat_map(|fact| {
                flatten_declared_ty_to_facts(&nearest_scoped_relaxation(
                    fact,
                    RelaxationVariance::Covariant,
                ))
            })
            .collect();
        if is_open_contract {
            // A declared `unknown` is precise exactly when something
            // thrown relaxes to nothing closer than `unknown` itself.
            let throws_unknown = effective
                .iter()
                .chain(&relaxed)
                .any(|ty| is_open_throws_contract(self.db, &Ty::from_plain(ty)));
            if !throws_unknown {
                // Report what the clause SHOULD say: a scoped
                // contribution by its relaxation, everything else as is.
                let inferred = throws_clause_union(
                    effective
                        .iter()
                        .filter(|fact| !mentions_scoped_param(fact))
                        .chain(relaxed.iter())
                        .cloned(),
                );
                self.report_error(
                    root,
                    TirTypeError::ImpreciseUnknownThrows {
                        inferred,
                        needs_declaration: !relaxed.is_empty(),
                    },
                );
                return;
            }
        }
        // A thrown value typed by an alias (a rethrown `e: SendError`)
        // covers the members the alias stands for.
        let thrown: BTreeSet<baml_type::Ty> = effective
            .iter()
            .flat_map(|fact| self.alias_member_facts(fact))
            .chain(effective.iter().cloned())
            .chain(relaxed)
            .collect();
        // Throwing a class covers an interface it implements, a variant its
        // enum, and a function each function type that admits it.
        let leaf_covered = |leaf: &baml_type::Ty| {
            has_equivalent(&thrown, leaf)
                || matches!(
                    leaf,
                    baml_type::Ty::Interface(..)
                        | baml_type::Ty::Enum(..)
                        | baml_type::Ty::Function { .. }
                ) && thrown
                    .iter()
                    .any(|fact| baml_type::normalize::is_subtype(fact, leaf, &self.facts))
        };
        // A meaningful `unknown` (including aliases) is not extraneous,
        // but uncovered named members of its union still are.
        let mut extra_types: Vec<String> = declared_facts
            .iter()
            // A clause names an alias to share one error set across
            // functions, so an alias is extraneous only when nothing it
            // stands for is thrown. Any other fact stands for itself.
            .filter(|decl| !self.alias_member_facts(decl).iter().any(&leaf_covered))
            .filter(|ty| {
                !is_open_contract || !is_open_throws_contract(self.db, &Ty::from_plain(ty))
            })
            .map(|ty| ty.spell(&self.viewpoint()))
            .collect();
        extra_types.extend(
            alias_uses
                .iter()
                .filter(|(_, members)| !members.iter().any(&leaf_covered))
                .map(|(written, _)| written.clone()),
        );
        extra_types.sort();
        if !extra_types.is_empty() {
            self.report(PendingDiag::Final(TirDiagnostic::warning(
                root,
                TirTypeError::ExtraneousThrowsDeclaration { extra_types },
            )));
        }
    }

    /// Ground contributions constrain written holes immediately. Open
    /// contributions must wait for writeback rather than acquiring an upper
    /// bound from the contract that could block callback effect inference.
    pub(super) fn check_throws_contribution(
        &mut self,
        at: ExprId,
        contribution: &Ty,
        declared: &Ty,
    ) {
        // Written names can publish scoped effects without depositing them
        // into an open remainder minted outside the binding's scope.
        if self.escaping_scoped_param(contribution).is_some()
            && self.declared_name_publishes(contribution, declared)
        {
            return;
        }
        if !declared.has_error() && (contribution.has_infer() || !self.sub(contribution, declared))
        {
            self.report(PendingDiag::ThrowsViolation {
                at,
                declared: declared.clone(),
                extra: contribution.clone(),
            });
        }
    }

    /// What the help of an E0096 whose uncovered type is `unknown` is
    /// spelled from: `declared` split around `baml.errors.UnknownError`, and
    /// the parameter recorded for the call at `at`, if any.
    pub(super) fn unknown_throws_help(
        &self,
        declared: &baml_type::Ty,
        at: ExprId,
    ) -> crate::diagnostics::UnknownThrowsHelp {
        let unknown_error =
            self.lang_decl(baml_base::LangPackage::Baml, &["errors"], "UnknownError");
        let is_unknown_error = |ty: &baml_type::Ty| {
            matches!(ty, baml_type::Ty::Class(name, args)
                if args.is_empty() && Some(name) == unknown_error.as_ref())
        };
        let members: Vec<baml_type::Ty> = match declared {
            baml_type::Ty::Never => Vec::new(),
            baml_type::Ty::Union(members) => members.to_vec(),
            other => vec![other.clone()],
        };
        crate::diagnostics::UnknownThrowsHelp {
            declares_unknown_error: members.iter().any(is_unknown_error),
            known: throws_clause_union(
                members
                    .into_iter()
                    .filter(|member| !is_unknown_error(member)),
            )
            .unwrap_or(baml_type::Ty::Never),
            param: self.unknown_throws_params.get(&at).cloned(),
        }
    }

    /// The function-typed parameter whose WRITTEN `throws unknown` is where
    /// the `unknown` thrown by calling `callee` enters: a parameter of the
    /// enclosing function called directly, or a parameter of the source
    /// function `callee` names. An omitted clause is an effect variable
    /// solved per call, never `unknown`, so only a written one matches; a
    /// parameter typed through an alias is skipped because an alias body
    /// must keep its clause. Asked while the walk is at the call, where the
    /// callee's scope is current.
    pub(super) fn unknown_throws_param_of_callee(
        &self,
        callee: ExprId,
    ) -> Option<crate::diagnostics::UnknownThrowsParam> {
        fn writes_unknown_throws(ty: &baml_type::Ty) -> bool {
            match ty {
                baml_type::Ty::Function { throws, .. } => {
                    matches!(**throws, baml_type::Ty::Unknown)
                }
                baml_type::Ty::Union(members) => members.iter().any(writes_unknown_throws),
                _ => false,
            }
        }
        if let Some(PathResolution::Local(binding)) = self.path_resolution(callee)
            && let BindingKind::Parameter(index) = binding.kind
            && Some(binding.scope) == self.owner_scope
            && let Some(function) = self.owner_function()
            && let Some(param_ty) = self.param_tys.get(index)
            && let InferTy::Function { throws, .. } = param_ty.kind()
            && matches!(throws.kind(), InferTy::Unknown)
        {
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            return Some(crate::diagnostics::UnknownThrowsParam {
                param: data.params.get(index)?.name.clone(),
                callee: None,
            });
        }
        // Anything else names its callee through a resolution: a free
        // function, or a method reached through a value (`tools.apply(f)`).
        // Its parameter is named only when the callee's own inference traced
        // every `unknown` it throws to that parameter: an unused parameter
        // that writes `throws unknown` is not where the effect enters.
        let DeclRef::Source(function) = self.result.callee_resolution(callee)?.callable(self.db)?
        else {
            return None;
        };
        let traced = infer_function_body(self.db, function)
            .unknown_throws_param
            .as_ref()?;
        let param = callable_signature(self.db, DeclRef::Source(function))
            .params
            .iter()
            .find(|param| {
                param.name.as_ref() == Some(traced) && writes_unknown_throws(&param.ty)
            })?;
        Some(crate::diagnostics::UnknownThrowsParam {
            param: param.name.clone()?,
            callee: Some(
                baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone(),
            ),
        })
    }

    /// The one own parameter every `unknown` among the owner's effect
    /// contributions comes from (see `InferenceResult::unknown_throws_param`).
    /// `contributions` and `resolved` are parallel: the raw entries and
    /// their finalized types.
    pub(super) fn sole_unknown_throws_param(
        &self,
        contributions: &[(ExprId, Ty)],
        resolved: &[Ty],
    ) -> Option<Name> {
        let mut found: Option<Name> = None;
        for ((at, _), ty) in contributions.iter().zip(resolved) {
            if !is_open_throws_contract(self.db, ty) {
                continue;
            }
            let param = self.own_unknown_param_callees.get(at)?;
            match &found {
                Some(name) if name != param => return None,
                _ => found = Some(param.clone()),
            }
        }
        found
    }

    /// One effect contribution: a thrown value or a callee's throws,
    /// accumulated into the current channel and, when the owner DECLARED
    /// its clause, checked against that contract - including when the
    /// clause mentions rigid type vars (the check defers through bounds
    /// rather than being skipped: B-1082's rule).
    pub(super) fn record_throw(&mut self, at: ExprId, ty: &Ty) {
        if matches!(ty.kind(), InferTy::Never) || ty.has_error() {
            return;
        }
        // Panics are RAISED, not thrown: catchable at runtime, but never part
        // of a `throws` contract. Throwing any panic type (a class implementing
        // `baml.panics.Panic`, `baml.panics.Panic` or a sub-interface requiring
        // it, or a type parameter bounded by it) therefore contributes nothing
        // to the channel - it re-raises, exactly as `baml.sys.panic` does, and
        // a catch's wildcard arm tests for panics and lets them pass unless its
        // clause traps them. A throw whose type mixes panics with ordinary
        // errors contributes only the ordinary half; one with no panic
        // records exactly the type it has. Literals stay literal: catch arms
        // match on literal error codes, and only the runtime boundary widens.
        let (panics, errors) = self.partition_panics(ty);
        let contribution = if panics.is_empty() {
            ty.clone()
        } else if errors.is_empty() {
            return;
        } else {
            self.union_of(&errors)
        };
        // The owner's closed clause judges each contribution as it comes;
        // an OPEN clause (`throws T | _`) admits every contribution and the
        // remainder joins the surface at finalize instead. A lambda's clause
        // judges its channel when it closes.
        let owner_contract = match self.throws_channels.as_slice() {
            [owner] => owner.clause.closed().cloned(),
            _ => None,
        };
        if let Some(declared) = owner_contract {
            self.check_throws_contribution(at, &contribution, &declared);
        }
        self.throws_channels
            .last_mut()
            .expect("channel stack never empty")
            .contributions
            .push((at, contribution));
    }
}

/// Whether `ty` is `null` or a union with a `null` member.
fn includes_null(ty: &Ty) -> bool {
    top_members(ty)
        .iter()
        .any(|member| matches!(member.kind(), InferTy::Null))
}

fn is_alias(ty: &baml_type::Ty) -> bool {
    matches!(ty, baml_type::Ty::TypeAlias(..))
}
