//! `catch`, `throws` contracts and panic partitioning.

use super::*;

impl<'db> InferenceContext<'db> {
    /// `base catch (e) { arms }` / `catch_all` / `catch_all_panics`:
    /// narrowing on the ERROR channel, one road for every clause kind. The
    /// protected expression's effects collect into their own channel; the
    /// clause binding takes their union, and arms subtract what
    /// they provably handle (the pattern set-subtraction machinery). A clause
    /// whose kind [`requires_error_coverage`] reports what its arms left
    /// (E0062) and clears diagnosed input residuals; partial catches propagate
    /// residuals. Own arm errors enter the outer channel. The result joins the base value with the arm
    /// values.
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
        // What the arms leave is re-recorded at `base`. When `base` is a
        // call that carries an E0096 parameter marker, the marker stays only
        // if that call's callee is the sole source of `unknown` in the base:
        // an argument that also throws `unknown` (`f((tool.run)())`) makes
        // the merged fact unattributable.
        if let Some(marker) = self.unknown_throws_params.get(&base).cloned() {
            let mut sole = true;
            for (at, contribution) in &channel {
                if *at == base || self.unknown_throws_params.get(at) == Some(&marker) {
                    continue;
                }
                let finalized = self.finalize_incoming_effect(contribution);
                let resolved = self.table.resolve_completely(&finalized);
                if self.effect_may_be_unknown(&resolved) {
                    sole = false;
                    break;
                }
            }
            if !sole {
                self.unknown_throws_params.remove(&base);
            }
        }
        // Like a `match`, the code after the catch has the facts every path
        // that completes agrees on: the base's, and each arm's.
        let mut exit_flows = Vec::new();
        let base_flow = std::mem::replace(&mut self.flow, entry_flow);
        if base_diverges == Diverges::Maybe {
            exit_flows.push(base_flow);
        }
        // catch discharges a SET of throw FACTS, never a value of a
        // union type (match scrutinizes values; catch removes facts):
        // each contribution finalizes and top-level unions split into
        // their member facts, so per-arm matching and subtraction work
        // at fact grain - which is what "rethrow the rest" means.
        let mut facts: Vec<Ty> = Vec::new();
        for (_, contribution) in &channel {
            let finalized = self.finalize_incoming_effect(contribution);
            if matches!(finalized.kind(), InferTy::Never) {
                continue;
            }
            let resolved = self.table.resolve_completely(&finalized);
            let canonical = self.matrix_scrut(&resolved);
            match canonical.kind() {
                InferTy::Union(members) => {
                    for member in members {
                        if !facts.contains(member) {
                            facts.push(member.clone());
                        }
                    }
                }
                _ => {
                    if !facts.contains(&canonical) {
                        facts.push(canonical);
                    }
                }
            }
        }

        let had_facts = !facts.is_empty();
        let mut arm_tys = vec![base_ty];
        let mut all_arms_diverge = Diverges::Always;
        let clause_facts = facts.clone();
        // Whether an earlier arm in this clause traps every panic (via a
        // wildcard in `catch_all_panics` or a total arm matching
        // `baml.panics.Panic`). A nested catch's own handlers may raise fresh
        // panics even when they trap every panic from their base. Without
        // inferred panic effects, each boundary must cover `baml.panics.Panic`
        // itself.
        let mut traps_every_panic = false;
        let clause_binding_ty = if facts.is_empty() {
            Ty::never()
        } else {
            self.union_of(&facts)
        };
        self.result
            .type_of_pat
            .insert(clause.binding, clause_binding_ty);
        if let Some(context) = clause.stack_trace_binding {
            // The second binding (`catch (e, ctx)`) is the full error
            // CONTEXT - `baml.errors.Context` (the AST field's
            // "stack trace" name understates it; TIR resolves the
            // class). Lookup-gated, fail-safe to Error.
            let context_ty = match self
                .lang_decl(baml_base::LangPackage::Baml, &["errors"], "Context")
                .filter(|context| {
                    matches!(
                        self.facts.definition_of(context),
                        Some(baml_compiler2_hir::contributions::Definition::Class(_))
                    ) || mounted_class_loc(self.db, context).is_some()
                }) {
                Some(context) => crate::lower::class_ty(self.lang(), context, Vec::new()),
                None => Ty::error(),
            };
            self.result.type_of_pat.insert(context, context_ty);
        }
        for &arm_id in &clause.arms {
            let arm = &body.catch_arms[arm_id];
            // The arm's CLAIM: its pattern's own denotation, probed
            // against `unknown` (TIR's probe). The probe is silent -
            // bindings recorded here are overwritten by the walk against
            // the arm's scrutinee, and that walk is the one that reports.
            let pending_before = self.journals.pending_diags.len();
            self.silent_probe_depth += 1;
            let probe = self.lower_pattern(body, arm.pattern, &Ty::intern(InferTy::Unknown));
            self.silent_probe_depth -= 1;
            self.journals.pending_diags.truncate(pending_before);
            // A claim the probe could not decide - an interface pattern
            // whose instantiation only the facts can determine, a name that
            // resolves nowhere - is taken from the walk against everything
            // still reaching the arm instead: it adopts from the facts
            // where `unknown` offered none, and its report names the arm's
            // own world.
            let walked = probe.matched_ty.has_error().then(|| {
                let world = if facts.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&facts)
                };
                self.lower_pattern(body, arm.pattern, &world)
            });
            let decided = walked.as_ref().unwrap_or(&probe);
            let claim = decided.matched_ty.clone();
            // A refutable pattern (`Foo { x: 1 }`) handles only SOME
            // values of its claimed type, so it discharges nothing - the
            // B-1069 rule `match` applies to its residual.
            let claim_is_total = decided.consumes_matched;
            // A pattern that takes every value (`_`, a bare bind, `Panic |
            // _`) is decided from its syntax: a list pattern's claim on
            // `unknown` is `unknown` too, and takes only the lists.
            let takes_everything = pat::takes_every_value(body, arm.pattern);
            // Fact-by-fact matching: a claim MAY receive every fact it
            // shares values with, and a total claim takes those values from
            // it: all of a fact inside the claim, else the shared ones
            // (`Color.Red | Oops` takes `Color.Red` from `Color`).
            let mut may: Vec<Ty> = Vec::new();
            let mut left: Vec<Ty> = Vec::new();
            for fact in &facts {
                if self.provable_subtype(fact, &claim) {
                    may.push(fact.clone());
                    if !claim_is_total {
                        left.push(fact.clone());
                    }
                    continue;
                }
                let rest = self.narrow_minus(fact, &claim);
                if rest != *fact || self.provable_subtype(&claim, fact) {
                    may.push(fact.clone());
                }
                if !claim_is_total {
                    left.push(fact.clone());
                } else if !matches!(rest.kind(), InferTy::Never) {
                    left.push(rest);
                }
            }
            // The panic side-rule: a claim naming panic types (classes
            // implementing `baml.panics.Panic`, `baml.panics.Panic` itself,
            // sub-interfaces requiring it, or type parameters bounded by it)
            // is ALWAYS live - panics are catchable at runtime but never part
            // of a `throws` contract, so they fold in beside the facts without
            // consulting them.
            // A wildcard or bare bind in a clause whose wildcards trap panics
            // traps every panic (`baml.panics.Panic`), so it is live however
            // many errors earlier arms drained (until an earlier arm already
            // trapped every panic).
            let wildcard_traps_panics = takes_everything && clause.kind.wildcard_traps_panics();
            if wildcard_traps_panics {
                if traps_every_panic {
                    if may.is_empty() && had_facts {
                        self.report(PendingDiag::Final(TirDiagnostic::warning(
                            arm.body,
                            TirTypeError::UnreachableArm,
                        )));
                    }
                } else {
                    if let Some(panic_iface) = self.panic_interface_ty() {
                        may.push(panic_iface);
                    }
                    traps_every_panic = true;
                }
            } else if let Some(panic) = self.panic_subset(&claim) {
                if claim_is_total
                    && self
                        .panic_interface_ty()
                        .is_some_and(|all_panics| self.provable_subtype(&all_panics, &panic))
                {
                    traps_every_panic = true;
                }
                may.push(panic);
            } else if had_facts && may.is_empty() && !claim.has_error() {
                // Earlier arms drained every fact this arm could
                // receive (and it claims no panic): unreachable. An
                // ERRORED claim (unresolved class pattern) judges
                // nothing - its own report stands alone.
                self.report(PendingDiag::Final(TirDiagnostic::warning(
                    arm.body,
                    TirTypeError::UnreachableArm,
                )));
            }
            // The arm's scrutinee: its may-set; else the WRITTEN
            // claim (ruling 3's fallback - an arm no fact reaches
            // still types by what the user wrote; unreachability is
            // S17's warning). A wildcard/bare bind WROTE nothing -
            // its claim probed as `unknown` - so with no facts left
            // its world is `never`, not the top type.
            let outcome = match walked {
                Some(outcome) => outcome,
                None => {
                    let arm_scrut = if may.is_empty() {
                        if takes_everything {
                            Ty::never()
                        } else {
                            claim.clone()
                        }
                    } else {
                        self.union_of(&may)
                    };
                    self.lower_pattern(body, arm.pattern, &arm_scrut)
                }
            };
            // The clause binding NARROWS to the arm's matched type
            // inside the arm body - the match-arm discipline applied
            // to `e` (`Boom => e.m` sees `Boom`, not the whole set).
            let entry_flow = self.flow.clone();
            if let Some(binding) = self
                .binding_for_pattern(clause.binding)
                .and_then(|binding| self.narrowable(binding))
            {
                self.flow.insert(binding, outcome.matched_ty);
            }
            self.set_diverges(Diverges::Maybe);
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_arms_diverge = all_arms_diverge.and(self.diverges());
            exit_flows.extend(self.end_branch(entry_flow));
            arm_tys.push(arm_ty);
            // What is left of the facts is the next arm's world and, at
            // the end, the rethrow.
            facts = left;
        }
        self.set_diverges(entry_diverges.or(base_diverges.and(all_arms_diverge)));
        if let Some(flow) = self.merge_reaching(exit_flows) {
            self.flow = flow;
        }
        if clause.kind.requires_error_coverage() {
            self.judge_catch_coverage(
                catch_expr,
                clause.kind,
                &clause_facts,
                &facts,
                traps_every_panic,
            );
            // The clause promised to handle everything that reached it:
            // nothing it received propagates, reported or not.
            facts.clear();
        }
        for fact in &facts {
            self.record_throw(base, fact);
        }
        let parts = std::iter::once(base)
            .chain(clause.arms.iter().map(|&arm| body.catch_arms[arm].body))
            .zip(&arm_tys)
            .map(|(value, ty)| (ty.clone(), self.take_units(value)))
            .collect();
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(catch_expr, units);
        }
        self.join(&arm_tys)
    }

    /// E0062 for a clause that must cover what reaches it: `unhandled` are
    /// the error facts its arms left, out of `received`; a clause that must
    /// also cover panics (`catch_all_panics`) requires an arm trapping
    /// `baml.panics.Panic` (explicitly or via `_`) because `baml.panics.Panic`
    /// is an open interface. Errors are spelled widened (a thrown `"oops"` is
    /// a missing `string`), as the `throws` contract reports them.
    pub(super) fn judge_catch_coverage(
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
                .flat_map(|fact| {
                    crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(fact))
                })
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
    pub(super) fn panic_interface_ty(&self) -> Option<Ty> {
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
    pub(super) fn is_panic_leaf(&self, ty: &Ty) -> bool {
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

    /// The panic component of a catch claim (alias-aware, union members
    /// collected) - the types an arm may always trap.
    pub(super) fn panic_subset(&mut self, claim: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(claim);
        if self.is_panic_leaf(&expanded) {
            return Some(expanded);
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let panics: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.panic_subset(member))
                    .collect();
                if panics.is_empty() {
                    None
                } else {
                    Some(self.union_of(&panics))
                }
            }
            _ => None,
        }
    }

    /// The non-panic component of a thrown type - what a `throw` actually
    /// contributes to the channel.
    ///
    /// The complement of [`Self::panic_subset`]: that one keeps the half a
    /// catch arm may always trap, this one keeps the half a `throws` clause
    /// must account for. `None` means the type was panics all the way down.
    pub(super) fn non_panic_subset(&mut self, ty: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(ty);
        if self.is_panic_leaf(&expanded) {
            return None;
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let rest: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.non_panic_subset(member))
                    .collect();
                if rest.is_empty() {
                    None
                } else {
                    Some(self.union_of(&rest))
                }
            }
            _ => Some(expanded),
        }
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
    pub(super) fn finalize_incoming_effect(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.force_occurring_vars(ty);
        while resolved.has_infer() && self.force_classes_naming(&resolved) {
            resolved = self.force_occurring_vars(&resolved);
        }
        if !resolved.has_infer() {
            return resolved;
        }
        // BUG: a class can also be open here WITH evidence. An explicit type
        // parameter in throws position that takes two unrelated lower bounds
        // (`run2(a, b)`, `a` throwing `A` and `b` throwing `B`) has no join,
        // so it stays open, reads as `never` here, and is erased at finish
        // with no diagnostic. It needs a ruling: the union, or an error.
        let InferTy::Union(members) = resolved.kind() else {
            return Ty::never();
        };
        let known: Vec<Ty> = members
            .iter()
            .filter(|member| !member.has_infer())
            .cloned()
            .collect();
        if known.is_empty() {
            Ty::never()
        } else {
            self.union_of(&known)
        }
    }

    /// One round of the finish fixpoint for the classes that hold evidence
    /// about `ty`: commits every open class whose bounds name an inference
    /// var of `ty`, and no other class, then relates the bounds of solved
    /// classes against their solutions and re-drives the deferred residue.
    /// Those two steps are not restricted to `ty`: they deposit bounds
    /// that finish would deposit later, and commit nothing. Returns whether
    /// anything progressed.
    pub(super) fn force_classes_naming(&mut self, ty: &Ty) -> bool {
        let mut named = Vec::new();
        collect_infer_vars(ty, &mut named);
        let mut progressed = false;
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if named.contains(&var) {
                continue;
            }
            let names_one = bounds.lowers.iter().chain(&bounds.uppers).any(|bound| {
                let mut in_bound = Vec::new();
                collect_infer_vars(&self.table.resolve_completely(&bound.ty), &mut in_bound);
                in_bound.iter().any(|var| named.contains(var))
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
    /// bases stay silent as cascades; chain-internal nullability (an
    /// earlier `?.` peeled it) counts as nullable, so only the outermost
    /// truly-non-null base fires - TIR's per-link rule.
    pub(super) fn check_needless_chain(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        base_ty: &Ty,
    ) {
        let resolved = self.table.resolve_completely(base_ty);
        if resolved.has_error() || resolved.has_infer() {
            return;
        }
        let resolved = self.structurally_resolve(&resolved);
        let nullable = match resolved.kind() {
            InferTy::Null | InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| matches!(member.kind(), InferTy::Null)),
            _ => false,
        };
        // An optional link INSIDE a chain sees its base already peeled;
        // the sugar is what makes the chain work, so it is never noise.
        let base_is_chain = matches!(
            body.exprs[base],
            Expr::OptionalMemberAccess { .. } | Expr::OptionalCall { .. }
        );
        if !nullable && !base_is_chain {
            self.report_error(
                expr,
                TirTypeError::UnnecessaryOptionalChaining {
                    expr: body.display_expr(expr),
                    base: body.display_expr(base),
                },
            );
        }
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
            let resolved = self.table.resolve_completely(&ty);
            if resolved.has_error() || resolved.has_infer() {
                continue;
            }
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
                    let resolved = self.table.resolve_completely(&ty);
                    if resolved.has_error() || resolved.has_infer() {
                        continue;
                    }
                    let nullable = match resolved.kind() {
                        InferTy::Null => true,
                        InferTy::Union(members) => members
                            .iter()
                            .any(|member| matches!(member.kind(), InferTy::Null)),
                        _ => false,
                    };
                    if nullable {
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
    pub(super) fn holds_role_marker(&self, ty: &Ty, fuel: u8) -> bool {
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
    /// recurs through itself, contributes nothing past the first visit.
    pub(super) fn alias_member_facts(
        &self,
        ty: &baml_type::Ty,
    ) -> std::collections::BTreeSet<baml_type::Ty> {
        fn visit(
            facts: &Facts<'_>,
            ty: &baml_type::Ty,
            seen: &mut FxHashSet<baml_type::Ty>,
            out: &mut std::collections::BTreeSet<baml_type::Ty>,
        ) {
            for leaf in crate::throw_facts::flatten_declared_ty_to_facts(ty) {
                match &leaf {
                    baml_type::Ty::TypeAlias(name) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::alias_def(facts, name)
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    baml_type::Ty::GenericTypeAlias(name, args) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::generic_alias_def(
                                    facts, name, args,
                                )
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    _ => {
                        out.insert(leaf);
                    }
                }
            }
        }

        let mut out = std::collections::BTreeSet::new();
        visit(&self.facts, ty, &mut FxHashSet::default(), &mut out);
        out
    }

    /// E0097 judges only explicit, closed clauses, at their body roots.
    /// Contextual expectations constrain effects but do not claim coverage.
    pub(super) fn judge_throws_contract_coverage(&mut self, contract: ThrowsContract) {
        let ThrowsContract {
            declared,
            contributions,
            at: root,
        } = contract;
        if declared.has_error() {
            return;
        }
        let is_open_contract = crate::lower::is_open_throws_contract(self.db, &declared);
        // Coverage compares WIDENED facts (TIR's fact grain: a thrown
        // `"boom"` covers a declared `string`) while the report keeps
        // the declared spelling.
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
        // Finalizing a union expands its alias members (`SendError |
        // string` becomes `BaseError | LimitError | string`, and an alias
        // nested in a container is normalized too), so the aliases come
        // from the written surface and every fact equivalent to a member
        // they stand for leaves the per-fact judgment below.
        let written_aliases: Vec<baml_type::Ty> =
            crate::package_interface::flatten_ty_to_facts(&rendered_plain(&declared))
                .into_iter()
                .filter(|fact| {
                    matches!(
                        fact,
                        baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                    )
                })
                .collect();
        let alias_members: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .flat_map(|alias| self.alias_member_facts(alias))
            .collect();
        let declared_facts: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .cloned()
            .chain(
                crate::package_interface::flatten_ty_to_facts(&declared_for_coverage)
                    .into_iter()
                    .filter(|fact| {
                        crate::throw_facts::flatten_declared_ty_to_facts(fact)
                            .iter()
                            .any(|leaf| {
                                !alias_members.contains(leaf)
                                    && !alias_members.iter().any(|member| {
                                        baml_type::normalize::equivalent(leaf, member, &self.facts)
                                    })
                            })
                    }),
            )
            .collect();
        let effective: std::collections::BTreeSet<baml_type::Ty> = contributions
            .iter()
            .flat_map(|(_, ty)| {
                crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(ty))
            })
            .collect();
        // A contribution typed by a block-scoped binding was judged at
        // its throw, where the name was in scope; the clause outside
        // cannot name it, so what the clause may say about it is its
        // NEAREST RELAXATION: `Boom<T>` and `T[]` relax to `unknown`
        // (invariant arguments), `() -> T throws never` to
        // `() -> unknown throws never`. Coverage judges declared facts
        // against those relaxations too.
        let relaxed: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .filter(|fact| mentions_scoped_param(fact))
            .flat_map(|fact| {
                crate::throw_facts::flatten_declared_ty_to_facts(&nearest_scoped_relaxation(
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
                .any(|ty| crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty)))
                || relaxed
                    .iter()
                    .any(|ty| matches!(ty, baml_type::Ty::Unknown));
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
        let effective_members: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .flat_map(|fact| self.alias_member_facts(fact))
            .collect();
        // Exact membership misses an alias nested in a container
        // (`Element[]` for a thrown `int[]`), so a fact also counts as
        // thrown when a thrown fact is equivalent to it. Equivalence, not
        // mutual subtyping: an unresolved `throw []` is compatible with
        // every list type but covers none of them.
        let leaf_covered = |leaf: &baml_type::Ty| {
            effective.contains(leaf)
                || effective_members.contains(leaf)
                || relaxed.contains(leaf)
                || effective
                    .iter()
                    .any(|eff| baml_type::normalize::equivalent(eff, leaf, &self.facts))
                || matches!(leaf, baml_type::Ty::Interface(..))
                    && effective
                        .iter()
                        .any(|eff| baml_type::normalize::is_subtype(eff, leaf, &self.facts))
        };
        // A meaningful `unknown` (including aliases) is not extraneous,
        // but uncovered named members of its union still are.
        let mut extra_types: Vec<String> = declared_facts
            .iter()
            .filter(|decl| {
                let covered = if matches!(
                    decl,
                    baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                ) {
                    // A clause names an alias to share one error set across
                    // functions, so the alias is judged as written: it is
                    // extraneous only when nothing it stands for is thrown.
                    self.alias_member_facts(decl).iter().any(&leaf_covered)
                } else {
                    crate::throw_facts::flatten_declared_ty_to_facts(decl)
                        .iter()
                        .all(&leaf_covered)
                };
                !covered
            })
            .filter(|ty| {
                !is_open_contract
                    || !crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty))
            })
            .map(|ty| ty.spell(&self.viewpoint()))
            .collect();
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

    /// Whether an effect may be `unknown` at its root: through unions and
    /// type aliases (`type AnyError = unknown`), not inside containers. Out
    /// of fuel counts as yes, so a deep or recursive alias never yields an
    /// attribution.
    pub(super) fn effect_may_be_unknown(&self, ty: &Ty) -> bool {
        fn walk(this: &InferenceContext<'_>, ty: &Ty, fuel: u8) -> bool {
            match ty.kind() {
                InferTy::Unknown => true,
                InferTy::Union(members) => members.iter().any(|member| walk(this, member, fuel)),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => {
                    fuel == 0 || walk(this, &this.expand_alias_ty(ty), fuel - 1)
                }
                _ => false,
            }
        }
        walk(self, ty, 8)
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
            if !self.effect_may_be_unknown(ty) {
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
        // errors contributes only the ordinary half. Untouched when no panic is
        // present, so every other throw records exactly the type it always did.
        let ty = if self.panic_subset(ty).is_some() {
            match self.non_panic_subset(ty) {
                Some(rest) => rest,
                None => return,
            }
        } else {
            ty.clone()
        };
        // Thrown literals KEEP their literal types (no widening): catch
        // arms match on literal error codes, and the canonical union at
        // the channel is the generation site. The RUNTIME boundary
        // widens (the provider's conversion): `reflect.signature` on a
        // `throw "negative"` lambda reconstructs `string`.
        let contribution = ty;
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
