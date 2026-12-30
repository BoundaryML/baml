//! Expression typing: the `infer_expr` dispatch, branches and implicit units.

use super::*;

impl<'db> InferenceContext<'db> {
    pub(super) fn infer_expr_body(&mut self, body: &ExprBody) {
        self.register_property_shorthands(body);
        self.body_root = body.root_expr;
        if let Some(root) = body.root_expr {
            let return_ty = self.return_frame().expected.clone();
            match return_ty {
                Some(return_ty) if !return_ty.has_error() => {
                    self.check_expr(body, root, &return_ty);
                }
                Some(_) => {
                    self.infer_expr(body, root, &Expectation::Erroneous);
                }
                None => {
                    self.infer_expr(body, root, &Expectation::None);
                }
            }
        }
        self.check_tag_values(body);
        self.backfill_untyped_patterns(body);
    }

    /// Backfills patterns the walk did not type. A TYPE-EXPRESSION node
    /// (an annotation or ascription, or an OR of them) records the type
    /// it DENOTES - typed coverage, TIR's convention (A2); everything
    /// else records the sentinel so gaps stay visible. Shared by the
    /// body drive and the parameter-defaults drive.
    pub(super) fn backfill_untyped_patterns(&mut self, body: &ExprBody) {
        let unfilled: Vec<PatId> = body
            .patterns
            .iter()
            .map(|(pat_id, _)| pat_id)
            .filter(|pat_id| !self.result.type_of_pat.contains_key(pat_id))
            .collect();
        for pat_id in unfilled {
            let ty = self
                .pattern_ascription_ty(body, pat_id)
                .unwrap_or_else(Ty::error);
            self.result.type_of_pat.insert(pat_id, ty);
        }
    }

    pub(super) fn register_property_shorthands(&mut self, body: &ExprBody) {
        for (_, expr) in body.exprs.iter() {
            if let Expr::Object { fields, .. } = expr {
                for field in fields {
                    if field.syntax == PropertySyntax::Shorthand {
                        self.property_shorthand_values
                            .insert(field.value, field.name.clone());
                    }
                }
            }
        }
    }

    /// Checking mode: infer with the expectation, then constrain -
    /// `Sub(actual, expected)`, discharged eagerly. Definite failures are
    /// recorded against the checked expression, never dropped.
    ///
    /// A block that ends in a value where the unit type is expected is
    /// marked as a [`Self::unit_positions`] entry: the value would be
    /// dropped silently, so its mismatch reports at the expression that
    /// produces it and names the remedy.
    pub(super) fn check_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Ty) -> Ty {
        self.check_expr_fits(body, expr, expected).0
    }

    /// [`Self::check_expr`], also answering whether the expression fits as
    /// far as is known now.
    pub(super) fn check_expr_fits(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Ty,
    ) -> (Ty, bool) {
        let ty = self.infer_expr_with_hint(body, expr, Some(expected));
        // Whether the unit type is what was expected is asked when the
        // mismatch reports: the expectation may not be solved yet.
        let tail = value_tail(body, expr);
        if tail != expr {
            self.unit_positions.insert(expr, (tail, UnitContext::Block));
        }
        let fits = self.check_fits(expr, &ty, expected);
        (ty, fits)
    }

    /// Types one branch of an `if`, `match` or `catch`. A hard expectation
    /// CHECKS each branch (rustc coerces every arm to the expectation): a
    /// failing one reports at ITSELF and recovers as the expectation, so the
    /// join does not report the same mismatch again on the whole expression,
    /// nor one branch's mistake hide another's. A passing one keeps its
    /// ACTUAL type (literal grain survives the join).
    pub(super) fn infer_branch(
        &mut self,
        body: &ExprBody,
        branch: ExprId,
        expected: &Expectation,
    ) -> Ty {
        match expected.only_has_type() {
            Some(expected_ty) => {
                let (actual, fits) = self.check_expr_fits(body, branch, expected_ty);
                if fits { actual } else { expected_ty.clone() }
            }
            None => self.infer_expr(body, branch, expected),
        }
    }

    /// The checking half of [`Self::check_expr`]: relate an already inferred
    /// `ty` to `expected` at `expr`, recording the mismatch or the adapter.
    pub(super) fn check_inferred(&mut self, expr: ExprId, ty: Ty, expected: &Ty) -> Ty {
        self.check_fits(expr, &ty, expected);
        ty
    }

    /// [`Self::check_inferred`], answering whether `ty` fits as far as is
    /// known now.
    pub(super) fn check_fits(&mut self, expr: ExprId, ty: &Ty, expected: &Ty) -> bool {
        let saved_anchor = self.obligation_anchor.replace(expr);
        let fits = self.sub(ty, expected);
        self.obligation_anchor = saved_anchor;
        if !fits {
            self.result
                .type_mismatches
                .insert(expr, (expected.clone(), ty.clone()));
        } else {
            // A GROUND value checked against a still-open expectation
            // passed by DEPOSITING a bound; whether it actually fits is
            // only known once the var solves. Stash for the finalize
            // re-check (the establishment-order road: a later push's
            // incompatible element reports here).
            if (expected.has_infer() || ty.has_infer()) && !ty.has_error() {
                self.journals
                    .provisional_checks
                    .push((expr, expected.clone(), ty.clone()));
            }
        }
        fits
    }

    /// Supply value context without checking the outer relation. Return values
    /// use `check_expr`; thrown values need effect diagnostics and panic filtering
    /// instead, but share the same contextual inference.
    pub(super) fn infer_expr_with_hint(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        let expectation = expected
            .cloned()
            .map_or(Expectation::None, Expectation::has_type);
        self.infer_expr(body, expr, &expectation)
    }

    pub(super) fn infer_throw(&mut self, body: &ExprBody, value: ExprId) {
        let expected = self
            .throws_channels
            .last()
            .and_then(|channel| channel.clause.closed().cloned());
        let thrown = self.infer_expr_with_hint(body, value, expected.as_ref());
        self.record_throw(value, &thrown);
    }

    /// A tagged-template tag naming a function that fails BEP-049 SS10's
    /// contract: it is not `marked` as a tag, or its first parameter is not
    /// the template body. The note at the function is the remedy.
    fn report_invalid_tag(
        &mut self,
        tag: ExprId,
        name: Name,
        func: Option<baml_compiler2_hir::loc::FunctionLoc<'db>>,
        marked: bool,
    ) {
        let (error, note) = if marked {
            (
                TirTypeError::TaggedTagBadBodyParam { name },
                "the first parameter must be `body: (...) -> baml.TaggedString`",
            )
        } else {
            (
                TirTypeError::TaggedTagNotMarked { name },
                "add a `//baml:tagged_string` marker comment above this function",
            )
        };
        let mut diag = TirDiagnostic::error(tag, error);
        if let Some(func) = func {
            diag = diag.with_related(crate::diagnostics::RelatedNote::new(
                crate::diagnostics::RelatedLocation::Item(Definition::Function(func)),
                note,
            ));
        }
        self.report(PendingDiag::Final(diag));
    }

    /// `at` is the `return` itself, for a bare `return;` to report at. A
    /// `return` that leaves a `defer` body or an expression context
    /// ([`Self::return_escape`]) is rejected and still typed against the
    /// innermost callable, so its value gets no second report.
    pub(super) fn infer_return(
        &mut self,
        body: &ExprBody,
        value: Option<ExprId>,
        at: crate::diagnostics::DiagnosticLocation,
    ) {
        match self.return_escape() {
            Some(frames::ReturnEscape::Defer) => {
                self.report_error(
                    at.clone(),
                    TirTypeError::DeferControlFlowEscape { keyword: "return" },
                );
            }
            Some(frames::ReturnEscape::Outside(context)) => {
                self.report_error(
                    at.clone(),
                    TirTypeError::ReturnOutsideFunctionBody { context },
                );
            }
            None => {}
        }
        let frame = self.return_frame();
        let (expected, floor) = (frame.expected.clone(), frame.scoped_bindings_floor);
        let returned = match value {
            Some(value) => {
                let context = expected.as_ref().filter(|expected| !expected.has_error());
                let expectation = match (&expected, context) {
                    (_, Some(context)) => Expectation::has_type(context.clone()),
                    (Some(_), None) => Expectation::Erroneous,
                    (None, None) => Expectation::None,
                };
                let ty = self.infer_expr(body, value, &expectation);
                let units = self.take_units(value);
                let ty = match self.frame_scoped_param(&ty, floor) {
                    // A context already diagnosed suppresses the escape too.
                    Some(_) if expected.as_ref().is_some_and(Ty::has_error) => ty,
                    // A `return` leaves every block of its frame at once, so a
                    // value typed by a binding the frame opened is judged
                    // here, at the return, the way a declared `throws` judges
                    // a throw: the binding is still in scope, so the closing
                    // brace would never see it, and a frame candidate carries
                    // no anchor to report at.
                    Some(escaped) => {
                        let context = context
                            .map(|context| self.table.resolve_completely(context))
                            .filter(|context| self.frame_scoped_param(context, floor).is_none());
                        self.publish_scoped_value(value, &escaped, &ty, context)
                    }
                    None => match context {
                        Some(context) => self.check_inferred(value, ty, context),
                        None => ty,
                    },
                };
                Returned { ty, units }
            }
            // `return;` is shorthand for `return null;`.
            None => {
                let site = UnitSite {
                    at,
                    form: UnitSiteForm::BareReturn,
                };
                let verdict = self.unit_verdict(expected.as_ref());
                let (ty, unjudged) = self.settle_unit(site, verdict);
                if let Some(expected) = &expected
                    && !ty.has_error()
                {
                    self.sub(&ty, expected);
                }
                Returned {
                    ty,
                    units: unjudged.into_iter().collect(),
                }
            }
        };
        self.return_frame_mut().candidates.push(returned);
    }

    /// What its context makes of an *implicit unit*: a block with no final
    /// expression, an `if` with no `else`, or a bare `return;`. Each
    /// evaluates to the unit value without the author writing it, so it is
    /// admitted only where the unit type itself is expected. Subtyping alone
    /// would be too permissive: `null <: int?`, so a forgotten value would
    /// become a silent `null`. Where nothing is expected the form is unit as
    /// long as nothing else joins it, which its join decides.
    pub(super) fn unit_verdict(&mut self, expected: Option<&Ty>) -> UnitVerdict {
        let Some(expected) = expected else {
            return UnitVerdict::Unjudged;
        };
        let expected = self.table.resolve_completely(expected);
        let expanded = if matches!(
            expected.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) {
            self.expand_alias_ty(&expected)
        } else {
            expected.clone()
        };
        if matches!(expanded.kind(), InferTy::Error) {
            return UnitVerdict::Admitted;
        }
        if may_become_unit(&expanded) {
            UnitVerdict::Pending(expected)
        } else if self.cached_equivalent(&expected, &Ty::null()) {
            UnitVerdict::Admitted
        } else {
            UnitVerdict::Refused(expected)
        }
    }

    /// Records `verdict` for the implicit unit at `site`. Returns its type,
    /// the error sentinel when refused so the one mistake does not report
    /// again as a mismatch against the same context, and the site itself
    /// when it is left to its join.
    pub(super) fn settle_unit(
        &mut self,
        site: UnitSite,
        verdict: UnitVerdict,
    ) -> (Ty, Option<UnitSite>) {
        match verdict {
            UnitVerdict::Admitted => (Ty::null(), None),
            UnitVerdict::Unjudged => (Ty::null(), Some(site)),
            UnitVerdict::Pending(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::null(), None)
            }
            UnitVerdict::Refused(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::error(), None)
            }
        }
    }

    /// [`Self::settle_unit`] for an implicit unit that is an expression: a
    /// tail-less block or a lone `if`. One left to its join is carried as
    /// that expression's value.
    pub(super) fn implicit_unit(
        &mut self,
        expr: ExprId,
        form: UnitSiteForm,
        verdict: UnitVerdict,
    ) -> Ty {
        let site = UnitSite {
            at: crate::diagnostics::DiagnosticLocation::Expr(expr),
            form,
        };
        let (ty, unjudged) = self.settle_unit(site, verdict);
        if let Some(site) = unjudged {
            self.unjudged_units.insert(expr, vec![site]);
        }
        ty
    }

    /// The implicit units `expr`'s value carries, unjudged.
    pub(super) fn take_units(&mut self, expr: ExprId) -> Vec<UnitSite> {
        self.unjudged_units.remove(&expr).unwrap_or_default()
    }

    /// Judges the implicit units among the values a join combines (the
    /// branches of an `if`, the arms of a `match` or `catch`, a literal's
    /// elements, a lambda's returns) that met no expectation on their way
    /// to it. A join of nothing but unit values is itself unit, so its units
    /// are returned to be carried on; beside any other value, each is a
    /// silent `null` and is reported. The join's own expectation judges them
    /// too: the branches did not see it when it was an inference variable,
    /// held back so the first branch cannot fix it for the rest.
    pub(super) fn join_units(
        &mut self,
        parts: Vec<(Ty, Vec<UnitSite>)>,
        expected: &Expectation,
    ) -> Vec<UnitSite> {
        let mut others = Vec::new();
        let mut sites = Vec::new();
        for (ty, units) in parts {
            if units.is_empty() {
                others.push(ty);
            } else {
                sites.extend(units);
            }
        }
        if sites.is_empty() {
            return sites;
        }
        let expected = match expected {
            Expectation::None => None,
            Expectation::HasType(expected) => Some(expected.clone()),
            // Nothing reads the join, or its context is already diagnosed.
            Expectation::Discarded | Expectation::Erroneous => return Vec::new(),
        };
        let others = self.join(&others);
        let others = self.widen_fresh(&others);
        let resolved = self.table.resolve_completely(&others);
        let all_unit = !resolved.has_infer() && self.cached_subtype(&resolved, &Ty::null());
        if !all_unit {
            for site in &sites {
                self.report(PendingDiag::ImplicitUnit {
                    site: site.clone(),
                    demand: UnitDemand::Joined(others.clone()),
                });
            }
        }
        match expected {
            Some(expected) => {
                for site in sites {
                    self.report(PendingDiag::ImplicitUnit {
                        site,
                        demand: UnitDemand::Expected(expected.clone()),
                    });
                }
                Vec::new()
            }
            None if all_unit => sites,
            None => Vec::new(),
        }
    }

    /// Whether `ty` is the unit type itself, as opposed to a type that
    /// merely admits the unit value (`int?`) or one not yet solved.
    pub(super) fn is_unit_ty(&mut self, ty: &Ty) -> bool {
        let ty = self.table.resolve_completely(ty);
        !ty.has_infer() && !ty.has_error() && self.cached_equivalent(&ty, &Ty::null())
    }

    /// The branches of an `if` / `if let`, after its condition, each under
    /// what the condition proves on its side.
    pub(super) fn infer_if_branches(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        expected: &Expectation,
        facts: &CondFacts,
    ) -> Ty {
        let condition_diverges = self.diverges();
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        let base_flow = self.flow.clone();

        self.apply_facts(&facts.when_true);
        self.set_diverges(Diverges::Maybe);
        // With no `else`, this is the type of the whole `if`.
        let then_ty = match else_branch {
            Some(_) => self.infer_branch(body, then_branch, &branch_expectation),
            None => self.infer_lone_if(body, expr, then_branch, expected),
        };
        let then_diverges = self.diverges();
        let then_flow = self.end_branch(base_flow.clone());

        // The else path (written or implicit fall-through) carries the
        // condition's false facts; the divergence-aware merge makes
        // guard-with-early-return narrowing the ordinary rule (B-688), no
        // special case.
        self.apply_facts(&facts.when_false);
        let Some(else_branch) = else_branch else {
            let else_flow = std::mem::replace(&mut self.flow, base_flow);
            self.set_diverges(condition_diverges);
            self.flow = self.merge_flows(else_flow, then_flow);
            return then_ty;
        };
        self.set_diverges(Diverges::Maybe);
        let else_ty = self.infer_branch(body, else_branch, &branch_expectation);
        let else_diverges = self.diverges();
        let else_flow = self.end_branch(base_flow.clone());
        self.set_diverges(condition_diverges.or(then_diverges.and(else_diverges)));
        // Both branches diverged: everything after is unreachable; keep entry.
        self.flow = self
            .merge_reaching(then_flow.into_iter().chain(else_flow).collect())
            .unwrap_or(base_flow);
        let parts = vec![
            (then_ty.clone(), self.take_units(then_branch)),
            (else_ty.clone(), self.take_units(else_branch)),
        ];
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(expr, units);
        }
        // The merge point: a canonical union, never a forced equality
        // (joins happen at generation sites).
        self.join(&[then_ty, else_ty])
    }

    /// The type of an `if` / `if let` with no `else`, given its branch.
    /// Where the `if` is observed it is an implicit unit, so its branch must
    /// be unit too. A branch that produces a value anyway is the author
    /// reading the `if` as one: that is the mistake reported, and the `if`
    /// takes the error sentinel rather than report again wherever its `null`
    /// then fails to fit.
    pub(super) fn infer_lone_if(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        branch: ExprId,
        expected: &Expectation,
    ) -> Ty {
        let verdict = match expected {
            Expectation::None | Expectation::HasType(_) => {
                self.unit_verdict(expected.only_has_type())
            }
            // Nothing reads it (a statement), or its context is already
            // diagnosed: the slot is typed by what it can hold, the
            // branch's value or `null` when the branch did not run.
            Expectation::Discarded | Expectation::Erroneous => {
                let branch_ty = self.infer_expr(body, branch, expected);
                return self.join(&[branch_ty, Ty::null()]);
            }
        };
        if let UnitVerdict::Refused(_) = verdict {
            // The context refused the `if`; its branch owes nothing.
            self.infer_expr(body, branch, &Expectation::Erroneous);
            return self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict);
        }
        let unit = Ty::null();
        let ty = self.infer_expr(body, branch, &Expectation::HasType(unit.clone()));
        // Discarding the branch's value is a remedy only where the `if`
        // itself is meant to be unit, not where its value is used.
        let context = match verdict {
            UnitVerdict::Admitted => UnitContext::IfWithoutElse,
            UnitVerdict::Unjudged | UnitVerdict::Pending(_) | UnitVerdict::Refused(_) => {
                UnitContext::UsedIfWithoutElse
            }
        };
        self.unit_positions
            .insert(branch, (value_tail(body, branch), context));
        if !self.check_fits(branch, &ty, &unit) {
            return Ty::error();
        }
        self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict)
    }

    pub(super) fn infer_expr(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
    ) -> Ty {
        let ty = match &body.exprs[expr] {
            Expr::Literal(lit) => Ty::intern(InferTy::Literal(lit.clone(), Freshness::Fresh)),
            Expr::SiteToken(token) => match token {
                baml_compiler2_ast::SiteToken::File
                | baml_compiler2_ast::SiteToken::Function
                | baml_compiler2_ast::SiteToken::PackageName => Ty::intern(InferTy::String),
                baml_compiler2_ast::SiteToken::Line | baml_compiler2_ast::SiteToken::Column => {
                    Ty::intern(InferTy::Int)
                }
            },
            Expr::Null => Ty::null(),
            // A byte-string literal (`b"..."`) IS a `uint8array` value -
            // its own expr kind, not a `Literal` (no literal TYPE per
            // byte-string; TIR agrees).
            Expr::ByteStringLiteral(_) => Ty::intern(InferTy::Uint8Array),
            Expr::Path(segments) => self.resolve_value_path(body, expr, segments, expected),
            Expr::Index { base, index } => {
                self.infer_index(body, expr, *base, *index, false, false)
            }
            Expr::Await { future } => self.infer_await(body, expr, *future),
            Expr::OptionalIndex { base, index } => {
                self.infer_index(body, expr, *base, *index, true, false)
            }
            Expr::Block { stmts, tail_expr } => {
                let type_scope = self.scoped_type_bindings.len();
                let entry_diverges = self.diverges();
                self.block_defer_writes.push(FxHashSet::default());
                let mut deferred_diverges = false;
                for stmt in stmts {
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        let writes = self.assigned_bindings(body, deferred);
                        self.block_defer_writes
                            .last_mut()
                            .unwrap_or_else(|| unreachable!("pushed above"))
                            .extend(writes);
                    }
                    self.infer_stmt(body, *stmt);
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        deferred_diverges |= self
                            .result
                            .type_of_expr
                            .get(&deferred)
                            .is_some_and(|ty| matches!(ty.kind(), InferTy::Never));
                    }
                }
                let ty = match tail_expr {
                    Some(tail) => {
                        let ty = self.infer_expr(body, *tail, expected);
                        let units = self.take_units(*tail);
                        if !units.is_empty() {
                            self.unjudged_units.insert(expr, units);
                        }
                        ty
                    }
                    // A tail-less block that always diverged - in its
                    // statements, or in a `defer` it registered, which runs
                    // before the block yields - is never; otherwise it is
                    // an implicit unit.
                    None if deferred_diverges
                        || (self.diverges() == Diverges::Always
                            && entry_diverges == Diverges::Maybe) =>
                    {
                        Ty::never()
                    }
                    None => {
                        let last_value = stmts.last().and_then(|&last| match body.stmts[last] {
                            Stmt::Expr(value) => Some((last, value)),
                            _ => None,
                        });
                        let verdict = self.unit_verdict(expected.only_has_type());
                        self.implicit_unit(
                            expr,
                            UnitSiteForm::BlockWithoutTail { last_value },
                            verdict,
                        )
                    }
                };
                // Defers run after the tail value is evaluated. Their writes
                // may change outer locals before the enclosing code resumes.
                let deferred_writes = self
                    .block_defer_writes
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                for binding in deferred_writes {
                    self.flow.remove(&binding);
                }
                let ty = if deferred_diverges {
                    self.set_diverges(Diverges::Always);
                    self.unjudged_units.remove(&expr);
                    Ty::never()
                } else {
                    ty
                };
                self.finish_scoped_type_bindings(body, type_scope, expr, *tail_expr, ty, expected)
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let (_, facts) = self.check_condition(body, *condition);
                self.infer_if_branches(body, expr, *then_branch, *else_branch, expected, &facts)
            }
            // `if let PAT = scrut`: the pattern types its bindings (the S10
            // walk), and the branches follow the If arm under what the match
            // proves.
            Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                let facts = self.infer_pattern_test(body, *scrutinee, *pattern, false);
                self.infer_if_branches(body, expr, *then_branch, *else_branch, expected, &facts)
            }
            Expr::QualifiedPath { member, .. } => {
                // A fully-qualified item reference used as a VALUE. Its own
                // generic suffix is fresh: only a call site can spell a
                // turbofish, exactly as for the two path spellings.
                let member = member.clone();
                self.qualified_path_value(expr, &member, OwnArgs::Fresh, Some(expr))
            }
            Expr::Upcast { base, .. } => {
                // Rust's qualified trait path (`<X as Parent<i32>>`,
                // r-a's trait-object coercion): the value viewed through
                // a WRITTEN interface. The base proves the view - ground
                // pairs through the implements oracle, var-carrying
                // targets as an Implements obligation anchored HERE -
                // and the result IS the target, so members flow through
                // the existential road with exactly the requested
                // args/pins (what disambiguates same-name members across
                // instantiations). Interface views only (TIR's rule);
                // the non-interface diagnostic is S17's.
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                let target =
                    if let Some(target_ref) = self.type_refs.upcast_targets.get(&expr).copied() {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            target_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(target_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, expr)
                    } else {
                        Ty::error()
                    };
                // The interface-view gate is a STRUCTURE demand: an
                // alias naming an interface answers as the interface.
                let target = self.expand_alias_ty(&target);
                if target.has_error() {
                    Ty::error()
                } else if !matches!(target.kind(), InferTy::Interface(..)) {
                    self.report(PendingDiag::QualifierNotInterface {
                        expr,
                        target: target.clone(),
                    });
                    Ty::error()
                } else {
                    // BEP-104: an interface with an unconditional universal
                    // `default implements<T> I for T` is implemented by every
                    // runtime value, so explicit `.upcast<I>()` succeeds
                    // unconditionally without adding a subtype upper bound onto
                    // inference variables (e.g. `identity(x).upcast<Check>()`
                    // where `x: unknown`).
                    let has_default = matches!(
                        target.kind(),
                        InferTy::Interface(name, args, pins)
                            if crate::impls::has_unconditional_default(
                                self.db,
                                &baml_type::interned::InferInterface::new(
                                    name.clone(),
                                    args.clone(),
                                    pins.clone(),
                                ),
                            )
                    );
                    let fits = if has_default {
                        true
                    } else {
                        let saved_anchor = self.obligation_anchor.replace(expr);
                        let fits = self.sub(&base_ty, &target);
                        self.obligation_anchor = saved_anchor;
                        fits
                    };
                    if !fits {
                        // BEP-044's dedicated form: the value's type does
                        // not implement the requested interface - clearer
                        // than the generic mismatch.
                        self.report(PendingDiag::DoesNotImplement {
                            expr,
                            value: base_ty,
                            interface: target.clone(),
                            required_for: Vec::new(),
                        });
                    }
                    target
                }
            }
            Expr::GenericApply { base, .. } => {
                // Value-position turbofish (rustc's `let f =
                // identity::<i32>`; r-a's `substs_from_path`): the SAME
                // resolution ladder a call's callee takes, reading the
                // written type args keyed at THIS expression (the
                // `instantiation_args` channel), minus the call. A
                // resolved METHOD binds its receiver like any
                // instance-accessed method value.
                let (fn_ty, bound) = self.infer_callee(body, expr, *base);
                if bound { bind_receiver(fn_ty) } else { fn_ty }
            }
            Expr::Template { tag, segments } => match tag {
                baml_compiler2_ast::TemplateTag::Default { elaborated } => {
                    // Untagged backtick (BEP-049 §11): the value IS the
                    // desugared `string.from`-wrapped `+` concat, which
                    // types every `${expr}` in place on its original span.
                    let segments = segments.clone();
                    let result = self.infer_expr(body, *elaborated, &Expectation::None);
                    // §11 strict stringify: a NULLABLE interpolated value
                    // errors at check time (the structured segments exist
                    // exactly for these per-`${...}` diagnostics on the
                    // original spans).
                    self.check_template_interps_strict(&segments);
                    result
                }
                baml_compiler2_ast::TemplateTag::Custom { tag, body: flatten } => {
                    // Tagged template (BEP-049 §10): the result is the TAG
                    // fn's return type (`prompt` yields the `(Context) ->
                    // PromptAst` render closure). The desugared flatten
                    // block types under the template's synthetic Lambda
                    // scope with the tag's body-lambda params name-visible;
                    // its effects and divergence stay the deferred
                    // closure's, not the enclosing function's - the
                    // `infer_lambda` discipline.
                    let tag_ty = self.infer_expr(body, *tag, &Expectation::None);
                    let resolved = self.table.resolve_completely(&tag_ty);
                    let tag_name = match &body.exprs[*tag] {
                        Expr::Path(segments) => segments.last().cloned(),
                        _ => None,
                    }
                    .unwrap_or_else(|| baml_type::Name::new("<tag>"));
                    // BEP-049 SS10 tag validation (TIR's rules): the tag must
                    // be a `//baml:tagged_string`-marked function whose first
                    // parameter is `body: (...) -> baml.TaggedString`. The
                    // body-lambda params scope into the interpolations only
                    // when the tag validated; an unresolved tag already
                    // reported UnresolvedName and stays quiet here.
                    let (result, template_params) = match resolved.kind() {
                        InferTy::Function { params, ret, .. } => {
                            let func = match self.result.member_resolutions.get(tag) {
                                Some(MemberResolution::Free {
                                    func: DeclRef::Source(func),
                                }) => Some(*func),
                                _ => None,
                            };
                            let is_tagged = func.is_some_and(|func| {
                                baml_compiler2_hir::item_data::function_data(self.db, func)
                                    .is_tagged_template_tag
                            });
                            let body_param_ok = params.first().is_some_and(|param| {
                                param.name.as_ref().is_some_and(|n| n.as_str() == "body")
                                    && matches!(
                                        param.ty.kind(),
                                        InferTy::Function { ret: body_ret, .. }
                                            if matches!(
                                                body_ret.kind(),
                                                InferTy::Class(qtn, _)
                                                    if qtn.is_lang_root_type(self.lang(), baml_base::LangPackage::Baml, "TaggedString")
                                            )
                                    )
                            });
                            if !is_tagged || !body_param_ok {
                                self.report_invalid_tag(*tag, tag_name, func, is_tagged);
                                (Ty::error(), FxHashMap::default())
                            } else {
                                let mut template_params = FxHashMap::default();
                                if let Some(first) = params.first()
                                    && let InferTy::Function {
                                        params: body_params,
                                        ..
                                    } = first.ty.kind()
                                {
                                    for param in body_params {
                                        if let Some(name) = &param.name {
                                            template_params.insert(name.clone(), param.ty.clone());
                                        }
                                    }
                                }
                                (ret.clone(), template_params)
                            }
                        }
                        // Unresolved: `UnresolvedName` already reported for a
                        // bare-path tag - no double report.
                        _ if resolved.has_error() => (Ty::error(), FxHashMap::default()),
                        _ => {
                            self.report_error(
                                *tag,
                                TirTypeError::TaggedTagNotAFunction { name: tag_name },
                            );
                            (Ty::error(), FxHashMap::default())
                        }
                    };
                    // NO scope switch: the builder marks the template's
                    // Lambda scope `is_template_body` - a capture boundary
                    // for MIR, but its expressions register in the
                    // ENCLOSING metadata namespace (TIR's
                    // `inference_owner_scope` climbs past it the same way).
                    // Entering it here would key every lookup into a
                    // namespace nothing was registered under.
                    self.enter_frame(FrameKind::Template {
                        params: template_params,
                    });
                    self.throws_channels.push(ThrowsChannel::default());
                    self.infer_expr(body, *flatten, &Expectation::None);
                    // The tag's `body` param declares the flatten block's
                    // effect contract (`throws never` for `prompt`); the
                    // contract diagnostic is S17's, so the channel drops.
                    self.throws_channels.pop();
                    self.leave_frame();
                    result
                }
            },
            Expr::Array { elements } => {
                // With an expected element type, elements are CHECKED against
                // it; otherwise they synthesize and JOIN (fresh literals
                // widening at the join, per ruling 1's generation-site rule).
                //
                // A spread (`...xs`) follows the same rule through its
                // operand's ELEMENT type: `xs: S[]` contributes `S` exactly
                // as a plain element of type `S` would. The literal is a
                // fresh list that the operand's elements are copied into,
                // so it never aliases the operand, and invariance (spec:
                // Variance) is not in play between `S[]` and the literal's
                // own type: `[...dogs]` checked against `Animal[]` needs
                // `Dog <: Animal`, not `Dog[] <: Animal[]`.
                let expected_element = self.expected_list_element(expected);
                match expected_element {
                    Some(element_ty) => {
                        for element in elements {
                            match *element {
                                ArrayExprElement::Item(item) => {
                                    self.check_expr(body, item, &element_ty);
                                }
                                ArrayExprElement::Spread(operand) => {
                                    if let Some(source) = self.infer_list_spread(body, operand) {
                                        self.check_spread_part(
                                            operand,
                                            &source,
                                            &element_ty,
                                            SpreadContainer::List,
                                        );
                                    }
                                }
                            }
                        }
                        Ty::list(element_ty)
                    }
                    None if elements.is_empty() => {
                        // `[]`: a list over a fresh element variable - the
                        // honest replacement for TIR's evolving-list sentinel.
                        self.untyped_empty_container_ty(expr, Ty::list)
                    }
                    None => {
                        let joined: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = match *element {
                                    ArrayExprElement::Item(item) => {
                                        self.infer_expr(body, item, &Expectation::None)
                                    }
                                    // A rejected operand was reported; the
                                    // error type keeps the join quiet.
                                    ArrayExprElement::Spread(operand) => self
                                        .infer_list_spread(body, operand)
                                        .unwrap_or_else(Ty::error),
                                };
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        let parts = elements
                            .iter()
                            .zip(&joined)
                            .map(|(element, ty)| {
                                // A spread operand's own value is no element:
                                // only a plain element can be a silent `null`.
                                let units = match *element {
                                    ArrayExprElement::Item(item) => self.take_units(item),
                                    ArrayExprElement::Spread(_) => Vec::new(),
                                };
                                (ty.clone(), units)
                            })
                            .collect();
                        self.join_units(parts, &Expectation::None);
                        // TS's best-common-type adoption (rustc likewise
                        // unifies vec elements; E0282 needs NO evidence):
                        // an element still carrying inference vars takes
                        // the join of its GROUND siblings as an upper
                        // bound, so `[[1], []]` is `int[][]` - the empty
                        // list's element solves from the siblings instead
                        // of erasing under the rustc-strict rule, which
                        // remains for genuinely unconstrained literals
                        // (`[[], []]` has no evidence and stays strict).
                        let (ground, open): (Vec<Ty>, Vec<Ty>) = joined
                            .iter()
                            .cloned()
                            .partition(|ty| !self.table.resolve_completely(ty).has_infer());
                        if !ground.is_empty() && !open.is_empty() {
                            let evidence = self.join(&ground);
                            for ty in &open {
                                self.sub(ty, &evidence);
                            }
                        }
                        Ty::list(self.union_of(&joined))
                    }
                }
            }
            Expr::Tuple { elements } => {
                match self.expected_tuple_elements(expected, elements.len()) {
                    Some(slots) => {
                        for (element, slot) in elements.iter().zip(&slots) {
                            self.check_expr(body, *element, slot);
                        }
                        Ty::tuple(slots)
                    }
                    None => {
                        let element_tys: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = self.infer_expr(body, *element, &Expectation::None);
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        Ty::tuple(element_tys)
                    }
                }
            }
            Expr::Map { members } => {
                // With an expected map type, entries are CHECKED against
                // its key/value (the Array arm's rule; r-a's
                // expectation-driven literal typing) - `{"input": s}` in
                // a `map<string, unknown>` position IS that map, not a
                // synthesized `map<string, string>` tripping invariance.
                //
                // A spread (`...m`) follows the same rule through its
                // operand's key and value types: `m: map<K, V>` contributes
                // `K` and `V` exactly as an entry `k: v` of those types
                // would. The literal is a fresh map the entries are copied
                // into (the Array arm's reasoning).
                let expected_entry = self.expected_map_entry(expected);
                if let Some((key_ty, value_ty)) = expected_entry {
                    for member in members {
                        match member {
                            MapExprMember::Entry(entry) => {
                                self.check_expr(body, entry.key, &key_ty);
                                self.check_expr(body, entry.value, &value_ty);
                            }
                            MapExprMember::Spread(operand) => {
                                if let Some((key, value)) = self.infer_map_spread(body, *operand) {
                                    // One mismatch is recorded per operand:
                                    // the key's, else the value's.
                                    if self.check_spread_part(
                                        *operand,
                                        &key,
                                        &key_ty,
                                        SpreadContainer::Map,
                                    ) {
                                        self.check_spread_part(
                                            *operand,
                                            &value,
                                            &value_ty,
                                            SpreadContainer::Map,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Ty::intern(InferTy::Map {
                        key: key_ty,
                        value: value_ty,
                    })
                } else if members.is_empty() {
                    let key = self.table.new_var_ty_of(unify::VarPolicy::MapKeySlot);
                    self.untyped_empty_container_ty(expr, |value| {
                        Ty::intern(InferTy::Map { key, value })
                    })
                } else {
                    let (keys, values): (Vec<Ty>, Vec<Ty>) = members
                        .iter()
                        .map(|member| {
                            let (key_ty, value_ty) = match member {
                                MapExprMember::Entry(entry) => (
                                    self.infer_expr(body, entry.key, &Expectation::None),
                                    self.infer_expr(body, entry.value, &Expectation::None),
                                ),
                                // A rejected operand was reported; the error
                                // type keeps the joins quiet.
                                MapExprMember::Spread(operand) => self
                                    .infer_map_spread(body, *operand)
                                    .unwrap_or_else(|| (Ty::error(), Ty::error())),
                            };
                            (self.widen_fresh(&key_ty), self.widen_fresh(&value_ty))
                        })
                        .unzip();
                    // A spread operand's own value is neither a key nor a
                    // value: only an entry's can be a silent `null`.
                    let key_parts = members
                        .iter()
                        .zip(&keys)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.key),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(key_parts, &Expectation::None);
                    let value_parts = members
                        .iter()
                        .zip(&values)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.value),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(value_parts, &Expectation::None);
                    Ty::intern(InferTy::Map {
                        key: self.union_of(&keys),
                        value: self.union_of(&values),
                    })
                }
            }
            Expr::Return { value } => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Expr(expr),
                );
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Binary { op, lhs, rhs } => {
                self.infer_binary(body, expr, expected, *op, *lhs, *rhs)
            }
            Expr::Unary { op, expr: operand } => self.infer_unary(body, *op, *operand),
            Expr::Call { callee, args, .. } => self.infer_call(body, expr, *callee, args),
            Expr::Object {
                type_name,
                fields,
                spreads,
                ..
            } => self.infer_object(body, expr, expected, type_name, fields, spreads),
            Expr::MemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.field_access(expr, &base_ty, member)
            }
            // TS short-circuit chains: the boundary owns the `| null`, and
            // is where the links skipped by a null base rejoin the flow.
            Expr::OptionalChain { expr: inner } => {
                self.chains.push(ChainFrame::default());
                let ty = self.infer_expr(body, *inner, &Expectation::None);
                let ChainFrame { nullable, skip } = self
                    .chains
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                let skip = skip.unwrap_or_else(|| {
                    unreachable!("an `OptionalChain` wraps at least one `?.` link")
                });
                let reassigned = self.assigned_bindings(body, *inner);
                self.rejoin_skipped(skip, &reassigned);
                if nullable {
                    self.union_of(&[ty, Ty::null()])
                } else {
                    ty
                }
            }
            Expr::OptionalMemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.check_needless_chain(body, expr, *base, &base_ty);
                let nonnull = self.peel_chain_null(expr, &base_ty);
                self.field_access(expr, &nonnull, member)
            }
            Expr::OptionalCall { callee, args } => {
                let callee_ty = self.with_suppressed(Suppress::OptionalCallee, |this| {
                    this.infer_expr(body, *callee, &Expectation::None)
                });
                self.report_mounted_reserved_call(expr, *callee);
                self.check_needless_chain(body, expr, *callee, &callee_ty);
                let nonnull = self.peel_chain_null(expr, &callee_ty);
                let args = args.clone();
                self.check_call_args(body, expr, *callee, &nonnull, false, &args)
            }
            Expr::Lambda(def) => self.infer_lambda(body, expr, def, expected),
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let arms = arms.clone();
                self.infer_match(body, expr, *scrutinee, &arms, expected)
            }
            Expr::Is { scrutinee, pattern } => {
                self.infer_is(body, *scrutinee, *pattern, TestPosition::Value)
                    .0
            }
            Expr::Catch { base, clause } => {
                let clause = clause.clone();
                self.infer_catch(body, expr, *base, &clause, expected)
            }
            // The parse-recovery hole: no children in practice; the
            // generic visit stays as recovery if that ever changes.
            Expr::Missing => {
                let mut children = Vec::new();
                body.expr_children(expr, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
                Ty::error()
            }
        };
        // Any expression whose resolved type is the uninhabited `never` type
        // (e.g. a call to a `-> never` function like `baml.sys.panic`) cannot
        // return normally, so control flow after it diverges — matching
        // `return` and `throw` for flow-sensitive narrowing (`NB-134`).
        // `Ty::error()` is `InferTy::Error`, not `InferTy::Never`, so parse/type
        // errors never falsely diverge.
        let resolved = self.table.resolve_completely(&ty);
        let is_never = matches!(resolved.kind(), InferTy::Never)
            || (matches!(
                resolved.kind(),
                InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
            ) && {
                let expanded = self.expand_alias_ty(&resolved);
                matches!(expanded.kind(), InferTy::Never)
                    || (!expanded.has_error()
                        && matches!(expanded.kind(), InferTy::Union(..))
                        && ClosedTy::try_from(&expanded).is_ok_and(|closed| {
                            matches!(
                                self.canonical_cache
                                    .normalize(&closed, &self.facts)
                                    .as_ty()
                                    .kind(),
                                InferTy::Never
                            )
                        }))
            });
        if is_never {
            self.set_diverges(Diverges::Always);
        }
        self.report_unspecialized_generic_method_value(body, expr, expected, &ty);
        self.result.type_of_expr.insert(expr, ty.clone());
        ty
    }
}
