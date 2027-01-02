//! Expression typing: the `infer_expr` dispatch, branches and implicit units.

use super::{
    ArrayExprElement, BodyNode, ChainFrame, CondFacts, DeclRef, Definition, Diverges, Expectation,
    Expr, ExprBody, ExprId, FrameKind, Freshness, FxHashMap, FxHashSet, InferInterface, InferTy,
    InferenceContext, MapExprMember, MemberResolution, ObjectExprMember, OwnArgs, PatId,
    PendingDiag, PropertySyntax, Returned, SpreadContainer, Stmt, StmtId, Suppress, TestPosition,
    ThrowsChannel, TirDiagnostic, TirTypeError, Ty, UnitContext, UnitDemand, UnitSite,
    UnitSiteForm, UnitVerdict, bind_receiver, unify, value_tail,
};

impl InferenceContext<'_> {
    pub(super) fn infer_expr_body(&mut self, body: &ExprBody) {
        self.register_property_shorthands(body);
        self.body_root = body.root_expr;
        if let Some(root) = body.root_expr {
            let return_ty = self.return_frame().expected.clone();
            self.check_against(body, root, return_ty.as_ref());
        }
        self.check_tag_values(body);
        self.backfill_untyped_patterns(body);
    }

    /// Backfills patterns the walk did not type. A TYPE-EXPRESSION node
    /// (an annotation or ascription, or an OR of them) records the type
    /// it DENOTES; everything else records the sentinel so gaps stay
    /// visible.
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
            if let Expr::Object { members, .. } = expr {
                for field in ObjectExprMember::fields(members) {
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
    pub(super) fn check_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Ty) -> Ty {
        self.check_expr_fits(body, expr, expected).0
    }

    /// [`Self::check_expr`] against a context that may be missing, or already
    /// diagnosed: an erroneous one asks nothing more of the expression.
    pub(super) fn check_against(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: Option<&Ty>,
    ) -> Ty {
        match Expectation::of(expected) {
            Expectation::HasType(expected) => self.check_expr(body, expr, &expected),
            unchecked => self.infer_expr(body, expr, &unchecked),
        }
    }

    /// [`Self::check_expr`], also answering whether the expression fits as
    /// far as is known now.
    ///
    /// A block that ends in a value is marked as a [`Self::unit_positions`]
    /// entry: where the unit type is expected the value would be dropped
    /// silently, so its mismatch reports at the expression that produces it
    /// and names the remedy.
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
    /// `ty` to `expected` at `expr`, recording a mismatch.
    pub(super) fn check_inferred(&mut self, expr: ExprId, ty: Ty, expected: &Ty) -> Ty {
        self.check_fits(expr, &ty, expected);
        ty
    }

    /// [`Self::check_inferred`], answering whether `ty` fits as far as is
    /// known now.
    pub(super) fn check_fits(&mut self, expr: ExprId, ty: &Ty, expected: &Ty) -> bool {
        let fits = self.sub_at(expr, ty, expected);
        if !fits {
            self.result
                .type_mismatches
                .insert(expr, (expected.clone(), ty.clone()));
        } else {
            // Checked while a side was still open, it passed by DEPOSITING
            // a bound; whether it fits is only known once the variable
            // solves, so finish checks it again.
            if (expected.has_infer() || ty.has_infer()) && !ty.has_error() {
                self.journals
                    .provisional_checks
                    .push((expr, expected.clone(), ty.clone()));
            }
        }
        fits
    }

    /// Supplies value context without checking the outer relation, which the
    /// caller judges in its own way.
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

    /// Checks the value expression of a `return` or `lend` statement against
    /// the enclosing callable's return frame, handling block-scoped type
    /// escapes and (for `lends mut`) invariant type matching.
    pub(super) fn check_returned_value(
        &mut self,
        body: &ExprBody,
        value: ExprId,
        expected: Option<Ty>,
        floor: usize,
        is_mut_lend: bool,
    ) -> Returned {
        let expectation = Expectation::of(expected.as_ref());
        let ty = self.infer_expr(body, value, &expectation);
        let units = self.take_units(value);
        let ty = if matches!(expectation, Expectation::Erroneous) {
            // A context already diagnosed suppresses the escape too.
            ty
        } else if let Some(escaped) = self.frame_scoped_param(&ty, floor) {
            // A `return`/`lend` leaves every block of its frame at once, so a
            // value typed by a binding the frame opened is judged here, at the
            // statement, the way a declared `throws` judges a throw: the
            // binding is still in scope, so the closing brace would never see
            // it, and a frame candidate carries no anchor to report at.
            // An invariant `lends mut` cannot widen a scoped type to an outer
            // supertype (such as `unknown`).
            let context = (!is_mut_lend)
                .then(|| {
                    expected
                        .map(|context| self.table.resolve_completely(&context))
                        .filter(|context| self.frame_scoped_param(context, floor).is_none())
                })
                .flatten();
            self.publish_scoped_value(value, &escaped, &ty, context)
        } else if let Some(context) = &expected {
            if is_mut_lend {
                self.check_mut_borrow_exact(
                    value,
                    Some(value),
                    &ty,
                    context,
                    crate::diagnostics::MutBorrowSite::Lend,
                );
                ty
            } else {
                self.check_inferred(value, ty, context)
            }
        } else {
            ty
        };
        Returned {
            value: Some(value),
            ty,
            units,
        }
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
        if let Some(rejection) = self.return_escape() {
            self.report_error(at.clone(), rejection);
        }
        let frame = self.return_frame();
        let (expected, floor) = (frame.expected.clone(), frame.scoped_bindings_floor);
        let returned = match value {
            Some(value) => self.check_returned_value(body, value, expected, floor, false),
            // `return;` is shorthand for `return null;`.
            None => {
                let verdict = self.unit_verdict(expected.as_ref());
                let site = UnitSite {
                    at,
                    form: UnitSiteForm::BareReturn,
                };
                let (ty, units) = self.settle_unit(site, verdict);
                if let Some(expected) = &expected
                    && !ty.has_error()
                {
                    self.sub(&ty, expected);
                }
                Returned { value, ty, units }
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
        let expanded = self.expand_alias_ty(&expected);
        // Only a variable, or what can reduce through one, may still solve to
        // the unit type: any other constructor has already ruled it out,
        // whatever variables it holds.
        let open = expanded.has_infer()
            && matches!(
                expanded.kind(),
                InferTy::InferVar { .. }
                    | InferTy::Union(..)
                    | InferTy::AssociatedTypeProjection { .. }
            );
        if matches!(expanded.kind(), InferTy::Error)
            || (!open && self.cached_equivalent(&expected, &Ty::null()))
        {
            UnitVerdict::Admitted
        } else {
            UnitVerdict::Unmet {
                expected,
                refused: !open,
            }
        }
    }

    /// Records `verdict` for the implicit unit at `site`. Returns its type,
    /// the error sentinel when refused so the one mistake does not report
    /// again as a mismatch against the same context, and the units its value
    /// carries: the site itself when it is left to its join.
    pub(super) fn settle_unit(
        &mut self,
        site: UnitSite,
        verdict: UnitVerdict,
    ) -> (Ty, Vec<UnitSite>) {
        match verdict {
            UnitVerdict::Admitted => (Ty::null(), Vec::new()),
            UnitVerdict::Unjudged => (Ty::null(), vec![site]),
            UnitVerdict::Unmet { expected, refused } => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                let ty = if refused { Ty::error() } else { Ty::null() };
                (ty, Vec::new())
            }
        }
    }

    /// Makes `units` the ones `expr`'s value carries.
    pub(super) fn carry_units(&mut self, expr: ExprId, units: Vec<UnitSite>) {
        if !units.is_empty() {
            self.unjudged_units.insert(expr, units);
        }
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
        // Nothing reads the join, or its context is already diagnosed.
        if matches!(expected, Expectation::Discarded | Expectation::Erroneous) {
            return Vec::new();
        }
        let others = self.join(&others);
        let others = self.widen_fresh(&others);
        let resolved = self.table.resolve_completely(&others);
        let all_unit = !resolved.has_infer() && self.cached_subtype(&resolved, &Ty::null());
        let demands = [
            (!all_unit).then_some(UnitDemand::Joined(others)),
            expected.only_has_type().cloned().map(UnitDemand::Expected),
        ];
        let mut judged = false;
        for demand in demands.into_iter().flatten() {
            judged = true;
            for site in &sites {
                self.report(PendingDiag::ImplicitUnit {
                    site: site.clone(),
                    demand: demand.clone(),
                });
            }
        }
        if judged { Vec::new() } else { sites }
    }

    /// Joins the values `parts` produce: a canonical union, never a forced
    /// equality. Also returns the implicit units the join itself carries
    /// ([`Self::join_units`]).
    pub(super) fn join_values(
        &mut self,
        parts: &[(ExprId, Ty)],
        expected: &Expectation,
    ) -> (Ty, Vec<UnitSite>) {
        let units = parts
            .iter()
            .map(|(value, ty)| (ty.clone(), self.take_units(*value)))
            .collect();
        let units = self.join_units(units, expected);
        let tys: Vec<Ty> = parts.iter().map(|(_, ty)| ty.clone()).collect();
        (self.join(&tys), units)
    }

    /// [`Self::join_values`] for the branches whose join is `expr`'s value.
    pub(super) fn join_branches(
        &mut self,
        expr: ExprId,
        parts: &[(ExprId, Ty)],
        expected: &Expectation,
    ) -> Ty {
        let (ty, units) = self.join_values(parts, expected);
        self.carry_units(expr, units);
        ty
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
        // guard-with-early-return narrowing the ordinary rule.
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
        self.join_branches(
            expr,
            &[(then_branch, then_ty), (else_branch, else_ty)],
            expected,
        )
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
        if matches!(verdict, UnitVerdict::Unmet { refused: true, .. }) {
            // The context refused the `if`; its branch owes nothing.
            self.infer_expr(body, branch, &Expectation::Erroneous);
        } else {
            let unit = Ty::null();
            let ty = self.infer_expr(body, branch, &Expectation::HasType(unit.clone()));
            // Discarding the branch's value is a remedy only where the `if`
            // itself is meant to be unit, not where its value is used.
            let context = if matches!(verdict, UnitVerdict::Admitted) {
                UnitContext::IfWithoutElse
            } else {
                UnitContext::UsedIfWithoutElse
            };
            self.unit_positions
                .insert(branch, (value_tail(body, branch), context));
            if !self.check_fits(branch, &ty, &unit) {
                return Ty::error();
            }
        }
        let site = UnitSite {
            at: crate::diagnostics::DiagnosticLocation::Expr(expr),
            form: UnitSiteForm::IfWithoutElse,
        };
        let (ty, units) = self.settle_unit(site, verdict);
        self.carry_units(expr, units);
        ty
    }

    /// A block: its value is its final expression's, or an implicit unit.
    fn infer_block(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        stmts: &[StmtId],
        tail_expr: Option<ExprId>,
        expected: &Expectation,
    ) -> Ty {
        let type_scope = self.scoped_type_bindings.len();
        let entry_diverges = self.diverges();
        self.block_defer_writes.push(FxHashSet::default());
        let mut deferred_diverges = false;
        for &stmt in stmts {
            let Stmt::Defer { body: deferred } = body.stmts[stmt] else {
                self.infer_stmt(body, stmt);
                continue;
            };
            let writes = self.assigned_bindings(body, deferred);
            self.block_defer_writes
                .last_mut()
                .unwrap_or_else(|| unreachable!("pushed above"))
                .extend(writes);
            self.infer_stmt(body, stmt);
            deferred_diverges |= self
                .result
                .type_of_expr
                .get(&deferred)
                .is_some_and(|ty| matches!(ty.kind(), InferTy::Never));
        }
        let (ty, units) = match tail_expr {
            Some(tail) => {
                let ty = self.infer_expr(body, tail, expected);
                (ty, self.take_units(tail))
            }
            // A tail-less block that always diverged - in its statements, or
            // in a `defer` it registered, which runs before the block yields -
            // is never; otherwise it is an implicit unit.
            None if deferred_diverges
                || (self.diverges() == Diverges::Always && entry_diverges == Diverges::Maybe) =>
            {
                (Ty::never(), Vec::new())
            }
            None => {
                let last_value = stmts.last().and_then(|&last| match body.stmts[last] {
                    Stmt::Expr(value) => Some((last, value)),
                    _ => None,
                });
                let verdict = self.unit_verdict(expected.only_has_type());
                let site = UnitSite {
                    at: crate::diagnostics::DiagnosticLocation::Expr(expr),
                    form: UnitSiteForm::BlockWithoutTail { last_value },
                };
                self.settle_unit(site, verdict)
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
            Ty::never()
        } else {
            self.carry_units(expr, units);
            ty
        };
        // Before the block's `let type`s close: a task's error may name one.
        if self
            .open_scopes
            .last()
            .is_some_and(|(block, _)| *block == expr)
        {
            self.throw_task_errors();
        }
        self.finish_scoped_type_bindings(body, type_scope, expr, tail_expr, ty, expected)
    }

    /// The end of the innermost open `scope`: it can throw what each of its
    /// tasks can. Whether every such error was already caught at an `await`
    /// is not something the types say, so all of them count.
    fn throw_task_errors(&mut self) {
        let Some((_, spawns)) = self.open_scopes.last().cloned() else {
            return;
        };
        for spawn in spawns {
            let Some(future) = self.result.type_of_expr.get(&spawn).cloned() else {
                continue;
            };
            let future = self.resolve_future(&future);
            if let InferTy::Future(_, error) = future.kind() {
                self.record_throw(spawn, error);
            }
        }
    }

    /// `base.upcast<I>()`: the value viewed through a WRITTEN interface. The
    /// base proves the view, and the result IS the target, so members resolve
    /// with exactly the requested arguments and pins, which tells apart
    /// same-name members of different instantiations.
    fn infer_upcast(&mut self, body: &ExprBody, expr: ExprId, base: ExprId) -> Ty {
        let base_ty = self.infer_expr(body, base, &Expectation::None);
        let Some(target_ref) = self.type_refs.upcast_targets.get(&expr).copied() else {
            return Ty::error();
        };
        let (lowered, diagnostics) = self.lower_body_type_ref_at(
            target_ref,
            crate::lower::TypePosition::Existential,
            crate::lower::HolePolicy::Allowed,
        );
        self.queue_judged_body_type(target_ref, &lowered, diagnostics);
        let target = self.reject_expr_position_holes(&lowered, expr);
        // An alias naming an interface answers as the interface.
        let target = self.expand_alias_ty(&target);
        if target.has_error() {
            return Ty::error();
        }
        let Some(interface) = InferInterface::of_ty(&target) else {
            self.report(PendingDiag::QualifierNotInterface { expr, target });
            return Ty::error();
        };
        // An interface with an unconditional universal `default implements<T>
        // I for T` is implemented by every runtime value, so the upcast
        // succeeds without adding an upper bound onto inference variables
        // (`identity(x).upcast<Check>()` where `x: unknown`).
        if !crate::impls::has_unconditional_default(self.db, &interface)
            && !self.sub_at(expr, &base_ty, &target)
        {
            self.report(PendingDiag::DoesNotImplement {
                expr,
                value: base_ty,
                interface: target.clone(),
                required_for: Vec::new(),
            });
        }
        target
    }

    /// A tagged template (BEP-049 §10): its value is what the TAG function
    /// returns (`prompt` yields the `(Context) -> PromptAst` render closure).
    /// `flatten`, the desugared block that builds the tag's argument, sees the
    /// tag's body-lambda params by name; its effects and divergence are the
    /// deferred closure's, not the enclosing function's.
    fn infer_tagged_template(&mut self, body: &ExprBody, tag: ExprId, flatten: ExprId) -> Ty {
        let tag_ty = self.infer_expr(body, tag, &Expectation::None);
        let tag_ty = self.table.resolve_completely(&tag_ty);
        let (result, params) = self
            .template_tag_signature(body, tag, &tag_ty)
            .unwrap_or_else(|| (Ty::error(), FxHashMap::default()));
        // No metadata scope switch: the template's Lambda scope is a capture
        // boundary for MIR, but its expressions register in the ENCLOSING
        // metadata namespace.
        self.enter_frame(FrameKind::Template { params });
        self.throws_channels.push(ThrowsChannel::default());
        self.infer_expr(body, flatten, &Expectation::None);
        // The tag's `body` parameter declares the effects the template may
        // have, but nothing checks them against it yet: they are dropped.
        self.throws_channels.pop();
        self.leave_frame();
        result
    }

    /// What a template tag returns and the params its body lambda names. The
    /// tag must be a `//baml:tagged_string`-marked function whose first
    /// parameter is `body: (...) -> baml.TaggedString`; `None` after reporting
    /// that it is not.
    fn template_tag_signature(
        &mut self,
        body: &ExprBody,
        tag: ExprId,
        tag_ty: &Ty,
    ) -> Option<(Ty, FxHashMap<baml_type::Name, Ty>)> {
        let name = match &body.exprs[tag] {
            Expr::Path(segments) => segments.last().cloned(),
            _ => None,
        }
        .unwrap_or_else(|| baml_type::Name::new("<tag>"));
        // What is wrong, and the remedy to note at the function.
        let (func, error, remedy) = match tag_ty.kind() {
            InferTy::Function { params, ret, .. } => {
                let (func, is_tagged) = match self.result.member_resolutions.get(&tag) {
                    Some(MemberResolution::Free {
                        func: DeclRef::Source(func),
                    }) => (
                        Some(*func),
                        baml_compiler2_hir::item_data::function_data(self.db, *func)
                            .is_tagged_template_tag,
                    ),
                    Some(MemberResolution::Free {
                        func: DeclRef::External(func),
                    }) => (
                        None,
                        crate::extern_loc::extern_function_row(self.db, *func)
                            .is_tagged_template_tag,
                    ),
                    _ => (None, false),
                };
                let body_params = params
                    .first()
                    .filter(|param| param.name.as_ref().is_some_and(|n| n.as_str() == "body"))
                    .and_then(|param| match param.ty.kind() {
                        InferTy::Function { params, ret, .. } => Some((params, ret)),
                        _ => None,
                    })
                    .filter(|(_, ret)| {
                        matches!(ret.kind(), InferTy::Class(qtn, _) if qtn.is_lang_root_type(
                            self.lang(),
                            baml_base::LangPackage::Baml,
                            "TaggedString",
                        ))
                    })
                    .map(|(params, _)| params);
                match body_params {
                    _ if !is_tagged => (
                        func,
                        TirTypeError::TaggedTagNotMarked { name },
                        "add a `//baml:tagged_string` marker comment above this function",
                    ),
                    None => (
                        func,
                        TirTypeError::TaggedTagBadBodyParam { name },
                        "the first parameter must be `body: (...) -> baml.TaggedString`",
                    ),
                    Some(body_params) => {
                        let named = body_params
                            .iter()
                            .filter_map(|param| Some((param.name.clone()?, param.ty.clone())))
                            .collect();
                        return Some((ret.clone(), named));
                    }
                }
            }
            // An unresolved tag has reported already.
            _ if tag_ty.has_error() => return None,
            _ => {
                self.report_error(tag, TirTypeError::TaggedTagNotAFunction { name });
                return None;
            }
        };
        let mut diag = TirDiagnostic::error(tag, error);
        if let Some(func) = func {
            diag = diag.with_related(crate::diagnostics::RelatedNote::new(
                crate::diagnostics::RelatedLocation::Item(Definition::Function(func)),
                remedy,
            ));
        }
        self.report(PendingDiag::Final(diag));
        None
    }

    /// A list literal. With an expected element type, elements are CHECKED
    /// against it; otherwise they synthesize and JOIN, fresh literals
    /// widening at the join.
    ///
    /// A spread (`...xs`) follows the same rule through its operand's ELEMENT
    /// type: `xs: S[]` contributes `S` exactly as a plain element of type `S`
    /// would. The literal is a fresh list that the operand's elements are
    /// copied into, so it never aliases the operand, and invariance (spec:
    /// Variance) is not in play between `S[]` and the literal's own type:
    /// `[...dogs]` checked against `Animal[]` needs `Dog <: Animal`, not
    /// `Dog[] <: Animal[]`.
    fn infer_array(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        elements: &[ArrayExprElement],
        expected: &Expectation,
    ) -> Ty {
        if let Some(element_ty) = self.expected_list_element(expected) {
            for element in elements {
                match *element {
                    ArrayExprElement::Item { expr: item, .. } => {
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
            return Ty::list(element_ty);
        }
        if elements.is_empty() {
            return self.untyped_empty_container_ty(expr, Ty::list);
        }
        let parts: Vec<(ExprId, Ty)> = elements
            .iter()
            .map(|element| {
                let ty = match *element {
                    ArrayExprElement::Item { expr: item, .. } => {
                        self.infer_expr(body, item, &Expectation::None)
                    }
                    // A rejected operand was reported; the error type keeps
                    // the join quiet.
                    ArrayExprElement::Spread(operand) => self
                        .infer_list_spread(body, operand)
                        .unwrap_or_else(Ty::error),
                };
                (element.expr(), self.widen_fresh(&ty))
            })
            .collect();
        let (joined, _) = self.join_values(&parts, &Expectation::None);
        // An element still carrying inference variables takes the join of its
        // GROUND siblings as an upper bound, so `[[1], []]` is `int[][]`: the
        // empty list's element solves from the siblings. With no such
        // evidence (`[[], []]`) it stays unconstrained.
        let (ground, open): (Vec<Ty>, Vec<Ty>) = parts
            .into_iter()
            .map(|(_, ty)| ty)
            .partition(|ty| !self.table.resolve_completely(ty).has_infer());
        if !ground.is_empty() && !open.is_empty() {
            let evidence = self.join(&ground);
            for ty in &open {
                self.sub(ty, &evidence);
            }
        }
        Ty::list(joined)
    }

    /// A map literal: [`Self::infer_array`]'s rules, over the entries' keys
    /// and values. `{"input": s}` in a `map<string, unknown>` position IS
    /// that map, not a `map<string, string>` tripping invariance.
    fn infer_map(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        members: &[MapExprMember],
        expected: &Expectation,
    ) -> Ty {
        if let Some((key_ty, value_ty)) = self.expected_map_entry(expected) {
            for member in members {
                match member {
                    MapExprMember::Entry(entry) => {
                        self.check_expr(body, entry.key, &key_ty);
                        self.check_expr(body, entry.value, &value_ty);
                    }
                    MapExprMember::Spread(operand) => {
                        // One mismatch is recorded per operand: the key's,
                        // else the value's.
                        if let Some((key, value)) = self.infer_map_spread(body, *operand)
                            && self.check_spread_part(*operand, &key, &key_ty, SpreadContainer::Map)
                        {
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
            return Ty::intern(InferTy::Map {
                key: key_ty,
                value: value_ty,
            });
        }
        if members.is_empty() {
            let key = self.table.new_var_ty_of(unify::VarPolicy::MapKeySlot);
            return self
                .untyped_empty_container_ty(expr, |value| Ty::intern(InferTy::Map { key, value }));
        }
        let (keys, values): (Vec<_>, Vec<_>) = members
            .iter()
            .map(|member| {
                let ((key, key_ty), (value, value_ty)) = match member {
                    MapExprMember::Entry(entry) => (
                        (
                            entry.key,
                            self.infer_expr(body, entry.key, &Expectation::None),
                        ),
                        (
                            entry.value,
                            self.infer_expr(body, entry.value, &Expectation::None),
                        ),
                    ),
                    // A rejected operand was reported; the error type keeps
                    // the joins quiet.
                    MapExprMember::Spread(operand) => {
                        let (key_ty, value_ty) = self
                            .infer_map_spread(body, *operand)
                            .unwrap_or_else(|| (Ty::error(), Ty::error()));
                        ((*operand, key_ty), (*operand, value_ty))
                    }
                };
                (
                    (key, self.widen_fresh(&key_ty)),
                    (value, self.widen_fresh(&value_ty)),
                )
            })
            .unzip();
        let (key, _) = self.join_values(&keys, &Expectation::None);
        let (value, _) = self.join_values(&values, &Expectation::None);
        Ty::intern(InferTy::Map { key, value })
    }

    /// Whether `ty` is known to be the uninhabited `never`, written as such
    /// or through an alias, which can name a union of types without values.
    fn is_never_ty(&mut self, ty: &Ty) -> bool {
        let head = self.table.shallow_resolve(ty);
        match head.kind() {
            InferTy::Never => return true,
            InferTy::TypeAlias(_) => {}
            _ => return false,
        }
        let resolved = self.table.resolve_completely(&head);
        !resolved.has_infer() && self.provable_subtype(&resolved, &Ty::never())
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
                | baml_compiler2_ast::SiteToken::QuoteFile
                | baml_compiler2_ast::SiteToken::Function
                | baml_compiler2_ast::SiteToken::PackageName => Ty::intern(InferTy::String),
                baml_compiler2_ast::SiteToken::Line | baml_compiler2_ast::SiteToken::Column => {
                    Ty::intern(InferTy::Int)
                }
            },
            Expr::Null => Ty::null(),
            // No literal type per byte-string: `b"..."` is a `uint8array`.
            Expr::ByteStringLiteral(_) => Ty::intern(InferTy::Uint8Array),
            Expr::Path(segments) => self.resolve_value_path(body, expr, segments, expected),
            Expr::Index { base, index } => self.infer_index(body, expr, *base, *index, false),
            Expr::Await { future } => self.infer_await(body, expr, *future),
            Expr::OptionalIndex { base, index } => {
                self.infer_index(body, expr, *base, *index, true)
            }
            Expr::Block { stmts, tail_expr } => {
                self.infer_block(body, expr, stmts, *tail_expr, expected)
            }
            // The value of the block, through which the units travel too.
            Expr::Scope {
                body: block,
                spawns,
            } => {
                self.open_scopes.push((*block, spawns.clone()));
                let ty = self.infer_expr(body, *block, expected);
                self.open_scopes.pop();
                let units = self.take_units(*block);
                self.carry_units(expr, units);
                ty
            }
            Expr::GlobalSpawn { lambda, name, with } => {
                if let Some(name_expr) = name {
                    self.check_expr(body, *name_expr, &Ty::string());
                }
                let lambda_ty = self.infer_expr(body, *lambda, &Expectation::None);
                self.check_global_spawn_modifiers(body, with, &lambda_ty);
                Ty::null()
            }
            Expr::BindingLifetime { target } => {
                self.infer_expr(body, *target, &Expectation::None);
                baml_type::normalize::well_known_decl(
                    self.lang(),
                    baml_type::normalize::WellKnownHead::BindingLifetime,
                )
                .map_or_else(Ty::error, |decl| {
                    crate::lower::class_ty(self.lang(), decl, Vec::new())
                })
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let (_, facts) = self.check_condition(body, *condition);
                self.infer_if_branches(body, expr, *then_branch, *else_branch, expected, &facts)
            }
            // `if let PAT = scrut`: the branches follow the `If` arm under
            // what the match proves.
            Expr::IfLet {
                ownership,
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                let borrow_mut = *ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
                let facts = self.infer_pattern_test(body, *scrutinee, *pattern, false, borrow_mut);
                let ty = self.infer_if_branches(
                    body,
                    expr,
                    *then_branch,
                    *else_branch,
                    expected,
                    &facts,
                );
                if borrow_mut && let Some(binding) = self.narrowable_binding(body, *scrutinee) {
                    self.flow.remove(&binding);
                }
                ty
            }
            Expr::QualifiedPath { member, .. } => {
                // A fully-qualified item reference used as a VALUE. Its own
                // generic suffix is fresh: only a call site can spell a
                // turbofish, exactly as for the two path spellings.
                self.qualified_path_value(expr, member, OwnArgs::Fresh)
            }
            Expr::Upcast { base, .. } => self.infer_upcast(body, expr, *base),
            Expr::GenericApply { base, .. } => {
                // Value-position turbofish (`let f = identity<int>`): resolves
                // as a call's callee does, reading the type args written at
                // THIS expression, minus the call. A resolved METHOD binds its
                // receiver like any instance-accessed method value.
                let (fn_ty, bound) = self.infer_callee(body, expr, *base);
                if bound { bind_receiver(fn_ty) } else { fn_ty }
            }
            Expr::Template { tag, segments } => match tag {
                baml_compiler2_ast::TemplateTag::Default { elaborated } => {
                    // Untagged backtick (BEP-049 §11): the value IS the
                    // desugared `string.from`-wrapped `+` concat, which
                    // types every `${expr}` in place on its original span.
                    let result = self.infer_expr(body, *elaborated, &Expectation::None);
                    self.check_template_interps_strict(segments);
                    result
                }
                baml_compiler2_ast::TemplateTag::Custom { tag, body: flatten } => {
                    self.infer_tagged_template(body, *tag, *flatten)
                }
            },
            Expr::Array { elements } => self.infer_array(body, expr, elements, expected),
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
            Expr::Map { members } => self.infer_map(body, expr, members, expected),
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
                type_name, members, ..
            } => self.infer_object(body, expr, expected, type_name, members),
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
                self.check_call_args(body, expr, *callee, &nonnull, false, args)
            }
            Expr::Lambda(def) => self.infer_lambda(body, expr, def, expected),
            Expr::Match {
                scrutinee,
                scrutinee_ownership,
                arms,
                ..
            } => self.infer_match(body, expr, *scrutinee, *scrutinee_ownership, arms, expected),
            Expr::Is { scrutinee, pattern } => {
                self.infer_is(body, *scrutinee, *pattern, TestPosition::Value)
                    .0
            }
            Expr::Catch { base, clause } => self.infer_catch(body, expr, *base, clause, expected),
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
        // An expression of type `never` (a call to a `-> never` function like
        // `baml.sys.panic`) does not return, so control flow after it
        // diverges, as after `return` and `throw`.
        if self.is_never_ty(&ty) {
            self.set_diverges(Diverges::Always);
        }
        self.report_unspecialized_generic_method_value(body, expr, expected, &ty);
        self.result.type_of_expr.insert(expr, ty.clone());
        ty
    }

    /// Typechecks `with` modifiers on `global_spawn` against
    /// `baml.spawn.Modifier<T, E>` (mirroring `baml.spawn.Plan.with` used by
    /// `spawn with ...`): each modifier transforms `(T, E)` into
    /// `(Self.Output, Self.Error)` and records `Self.ApplyError` in the
    /// enclosing function's throws channel.
    fn check_global_spawn_modifiers(&mut self, body: &ExprBody, with: &[ExprId], lambda_ty: &Ty) {
        if with.is_empty() {
            return;
        }
        let modifier_iface = self
            .lang_decl(baml_base::LangPackage::Baml, &["spawn"], "Modifier")
            .filter(|decl| {
                matches!(
                    self.facts.definition_of(decl),
                    Some(baml_compiler2_hir::contributions::Definition::Interface(_))
                ) || crate::extern_loc::mounted_interface_loc(self.db, decl).is_some()
            });
        let Some(modifier_iface) = modifier_iface else {
            for &modifier in with {
                self.infer_expr(body, modifier, &Expectation::None);
            }
            return;
        };
        let lambda_ty = self.structurally_resolve(lambda_ty);
        let (mut plan_t, mut plan_e) = match lambda_ty.kind() {
            InferTy::Function { ret, throws, .. } => (ret.clone(), throws.clone()),
            _ => (Ty::error(), Ty::error()),
        };
        for &modifier in with {
            let out_ty = self.table.new_var_ty();
            let err_ty = self.table.new_var_ty();
            let apply_err_ty = self.table.new_var_ty();
            let expected = Ty::intern(InferTy::Interface(
                modifier_iface.clone(),
                Box::new([plan_t, plan_e]),
                Box::new([
                    (baml_type::Name::new("Output"), out_ty.clone()),
                    (baml_type::Name::new("Error"), err_ty.clone()),
                    (baml_type::Name::new("ApplyError"), apply_err_ty.clone()),
                ]),
            ));
            self.check_expr(body, modifier, &expected);
            self.record_throw(modifier, &apply_err_ty);
            plan_t = out_ty;
            plan_e = err_ty;
        }
    }
}
