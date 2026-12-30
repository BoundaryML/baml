//! Statement typing: `let`, assignment, `while` and block-scoped `let type`.

use super::*;

impl<'db> InferenceContext<'db> {
    pub(super) fn infer_stmt(&mut self, body: &ExprBody, stmt: StmtId) {
        match &body.stmts[stmt] {
            Stmt::Expr(expr) => {
                self.infer_expr(body, *expr, &Expectation::Discarded);
            }
            Stmt::TypeBinding {
                name,
                operand,
                bounds,
                else_branch,
            } => {
                if !bounds.is_empty() && else_branch.is_none() {
                    self.report(PendingDiag::BoundedLetTypeRequiresElse {
                        stmt,
                        name: name.clone(),
                    });
                }
                self.bind_scoped_type(body, stmt, name.clone(), *operand, *else_branch);
            }
            Stmt::Let {
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                self.infer_let(body, *pattern, *initializer, *else_branch);
            }
            Stmt::Return(value) => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                );
                self.set_diverges(Diverges::Always);
            }
            Stmt::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
            }
            // Loop-local terminators: the path past them is dead, and the
            // flow where they are taken is an edge of the innermost loop -
            // into its exit (`break`) or its update slot (`continue`). With
            // no loop open in the frame there is no edge, only an error:
            // MIR has no target to jump to.
            Stmt::Break | Stmt::Continue => {
                let edge = if matches!(body.stmts[stmt], Stmt::Break) {
                    flow::LoopEdge::Break
                } else {
                    flow::LoopEdge::Continue
                };
                // A rejected jump still ends the flow as written, but records
                // no edge, and the reachability pass does not report the
                // code after it: the rejection is the only report it gets.
                let rejected = match self.loop_control_escape() {
                    Some(frames::LoopControlEscape::Defer) => Some(PendingDiag::DeferEscape {
                        at: crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                        keyword: edge.keyword(),
                    }),
                    Some(frames::LoopControlEscape::OutsideLoop(barrier)) => {
                        Some(PendingDiag::LoopControlOutsideLoop {
                            stmt,
                            keyword: edge.keyword(),
                            barrier,
                        })
                    }
                    // A loop is left from its body: a jump in a header slot
                    // (rustc's E0590 rule) is refused.
                    None => self
                        .loop_header()
                        .map(|slot| PendingDiag::LoopControlInLoopHeader {
                            stmt,
                            keyword: edge.keyword(),
                            slot,
                        }),
                };
                match rejected {
                    Some(diag) => {
                        self.report(diag);
                        self.loop_verdicts.rejected_jumps.insert(stmt);
                        self.mark_rejected_jump();
                    }
                    None => self.record_loop_edge(edge),
                }
                self.set_diverges(Diverges::Always);
            }
            Stmt::Defer { body: defer_body } => {
                // BEP-042: the defer body runs at scope exit; escaping
                // control flow is rejected (loop-aware - a loop opened
                // inside the defer may break/continue freely).
                // Registration-time facts need not hold when the defer runs,
                // and its writes and divergence do not happen at registration.
                let saved_flow = std::mem::take(&mut self.flow);
                self.enter_frame(FrameKind::Defer);
                self.infer_expr(body, *defer_body, &Expectation::Discarded);
                self.leave_frame();
                self.flow = saved_flow;
            }
            Stmt::Assign { target, value } => {
                self.infer_assign(body, *target, *value, None);
            }
            Stmt::AssignOp { target, op, value } => {
                self.infer_assign(body, *target, *value, Some(*op));
            }
            Stmt::While {
                condition,
                body: loop_body,
                after,
                ..
            } => {
                let roots = [BodyNode::Expr(*condition), BodyNode::Expr(*loop_body)]
                    .into_iter()
                    .chain(after.map(BodyNode::Stmt));
                self.infer_while(body, stmt, roots, *loop_body, *after, |this| {
                    this.set_loop_header(Some(LoopHeaderSlot::WhileCondition));
                    let (_, facts) = this.check_condition(body, *condition);
                    this.set_loop_header(None);
                    // A statically true condition has no false edge.
                    let misses = !this.condition_is_statically_true(body, *condition);
                    (facts, misses)
                });
            }
            Stmt::WhileLet {
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                let roots = [BodyNode::Expr(*scrutinee), BodyNode::Expr(*loop_body)];
                self.infer_while(body, stmt, roots, *loop_body, None, |this| {
                    this.set_loop_header(Some(LoopHeaderSlot::WhileLetScrutinee));
                    let facts = this.infer_pattern_test(body, *scrutinee, *pattern, false);
                    this.set_loop_header(None);
                    (facts, true)
                });
            }
            Stmt::For {
                binding,
                collection,
                body: loop_body,
            } => {
                // The collection is evaluated once, at loop entry, so it is
                // typed in the entry flow.
                let collection_ty = self.infer_expr(body, *collection, &Expectation::None);
                let resolved = self.table.resolve_completely(&collection_ty);
                let collection_ty = self.matrix_scrut(&resolved);
                // List elements directly; a collection that never produces
                // a value yields no element (the bottom type is iterable, as
                // it is everything); everything else through the Iterator
                // protocol (the `iter.Iterable` Item projection).
                let element = match collection_ty.kind() {
                    InferTy::List(element) => element.clone(),
                    InferTy::Never => Ty::never(),
                    _ => self.iteration_item(&collection_ty, *collection),
                };
                let outcome = self.lower_pattern(body, *binding, &element);
                if !outcome.covers_type
                    && !outcome.matched_ty.has_error()
                    && !element.has_error()
                    && !element.has_infer()
                {
                    self.report(PendingDiag::RefutableLet {
                        pat: *binding,
                        context: crate::diagnostics::IrrefutableContextKind::ForLet,
                    });
                }
                // The exits: zero iterations (the entry flow, where the
                // collection completes), the end of the last iteration, every
                // `continue` (the header it returns to may end the loop) and
                // every `break`. The body is typed with the facts about the
                // bindings it assigns dropped, which covers every iteration
                // after the first, and where the collection completes: a
                // collection that never does leaves the body dead.
                let entry_edge = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                for havoced in self.assigned_bindings(body, *loop_body) {
                    self.flow.remove(&havoced);
                }
                self.enter_loop();
                self.infer_expr(body, *loop_body, &Expectation::Discarded);
                let body_end = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                let frame = self.leave_loop();
                let exits = entry_edge
                    .into_iter()
                    .chain(body_end)
                    .chain(frame.continues)
                    .chain(frame.breaks)
                    .collect();
                // Only a diverging collection leaves no exit; the code
                // after the loop is as unreachable as after it.
                self.continue_from(exits);
            }
            Stmt::Missing => {
                let mut children = Vec::new();
                body.stmt_children(stmt, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
            }
        }
    }

    /// A `while` or `while let` loop. The loop discipline (no fixpoint):
    /// drop the facts about every binding the loop assigns anywhere (`roots`:
    /// its header, body and update slot), since each evaluation after the
    /// first follows the earlier writes; then type each once. `header` types
    /// the test in that flow and returns its facts, and whether it can miss.
    /// The body runs under the true facts, the update slot where the body
    /// completes and where every `continue` lands. The loop's exits are the
    /// header's miss edge (its false facts) and the body's `break`s (a header
    /// holds no jump: E0188); the post-loop flow is their merge, and the code
    /// after the loop is reachable exactly when some exit is. The miss edge
    /// leaves the havoced flow, so a zero-iteration loop keeps no body
    /// narrowing (B-735).
    pub(super) fn infer_while(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        roots: impl IntoIterator<Item = BodyNode>,
        loop_body: ExprId,
        after: Option<StmtId>,
        header: impl FnOnce(&mut Self) -> (CondFacts, bool),
    ) {
        for binding in self.assigned_bindings_in(body, roots) {
            self.flow.remove(&binding);
        }
        self.enter_loop();
        let (facts, misses) = header(self);
        // The miss edge exists only where the header completes: a header
        // that always returns leaves none, and its body is dead code that
        // records no edge.
        let header_completes = self.diverges() == Diverges::Maybe;
        let header_flow = self.flow.clone();
        self.apply_facts(&facts.when_true);
        self.infer_expr(body, loop_body, &Expectation::Discarded);
        if let Some(after) = after {
            let mut reaching = self.take_continues();
            if self.diverges() == Diverges::Maybe {
                reaching.push(self.flow.clone());
            }
            // Nothing reaching the update slot leaves it dead code.
            self.continue_from(reaching);
            self.set_loop_header(Some(LoopHeaderSlot::ForUpdate));
            self.infer_stmt(body, after);
            self.set_loop_header(None);
        }
        let frame = self.leave_loop();
        let mut exits = frame.breaks;
        if header_completes && misses {
            let mut miss_edge = header_flow.clone();
            miss_edge.extend(facts.when_false);
            exits.push(miss_edge);
        }
        // An exit is reached exactly when the loop is entered (the header is
        // typed under the entry divergence, and a dead body records no edge),
        // so some exit means the entry point was live.
        if !self.continue_from(exits) {
            // No exit edge at all: the loop never completes, and everything
            // after it is unreachable - unless the exit the author wrote was
            // rejected, which is report enough.
            self.flow = header_flow;
            if frame.has_rejected_jump {
                self.set_diverges(Diverges::Maybe);
            } else {
                self.loop_verdicts.diverging_loops.insert(stmt);
            }
        }
    }

    /// Whether a loop condition is `true` on every iteration.
    ///
    /// The oracle is the condition's INFERRED TYPE, not its syntax, so its
    /// reach is wider than the literal `while (true)`. Anything that lands on
    /// the literal type `true` answers yes:
    ///
    /// - the literal itself, which is also matched syntactically so the
    ///   answer never depends on inference succeeding;
    /// - a constant fold — comparisons over literal operands close under
    ///   `const_fold_binary`, so `while (1 == 1)` qualifies;
    /// - a flow-narrowed binding — after `if (c is true)`, `while (c)` sees
    ///   the narrowed `true`;
    /// - a call whose return type is declared `-> true`.
    ///
    /// All of those are genuinely true on every iteration, which is what
    /// divergence needs. Narrowed bindings stay sound because a loop havocs
    /// every binding it assigns before the condition is checked, so a
    /// binding the loop can falsify is no longer narrowed here. A condition
    /// that merely happens to be true at runtime is not, and must not be,
    /// recognized. `for (;;)` is out of scope: its empty condition lowers to
    /// `Expr::Missing`, not to a literal.
    pub(super) fn condition_is_statically_true(
        &mut self,
        body: &ExprBody,
        condition: ExprId,
    ) -> bool {
        // Truthiness (B-1563) widens "statically true" beyond the literal
        // `true`: any always-truthy condition (`while ("x")`, an instance,
        // a closure, `flag || true`) has no exit edge. The walk is
        // reachability's, on the types resolved so far.
        reachability::static_condition(
            body,
            &mut |expr| {
                self.result
                    .type_of_expr
                    .get(&expr)
                    .map(|ty| self.table.resolve_completely(ty))
            },
            condition,
        ) == Some(true)
    }

    /// `let type T extends … = operand else { … };`: mint the block-scoped
    /// rigid parameter, give it its declared bounds, and record where its
    /// runtime type comes from. The operand, the bounds and the `else` block
    /// are judged BEFORE the new name enters scope, so none of them can refer
    /// to `T`.
    pub(super) fn bind_scoped_type(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        name: baml_type::Name,
        operand: ExprId,
        else_branch: Option<ExprId>,
    ) {
        self.validate_runtime_type_operand(body, operand);
        let bounds = self.scoped_type_bounds(stmt);
        // The statement checks each bound at run time. A miss runs the
        // `else` block, which must diverge like a `let … else`; a bounded
        // statement without one is reported where it is visited.
        self.finish_let_else(body, else_branch, &FxHashMap::default());
        // The parameter's identity is its statement's index in the body:
        // exact (two statements never share an index) and source-derived,
        // so it is stable across runs. A scoped parameter never leaves its
        // body, so no cross-body component is needed.
        let index = stmt.into_raw().into_u32();
        debug_assert_eq!(
            index & SCOPED_PARAM_BIT,
            0,
            "a body's statement arena stays below the scoped-parameter bit"
        );
        let binding = ScopedTypeBinding {
            name: name.clone(),
            parameter: baml_type::ParamTy::new(SCOPED_PARAM_BIT | index, name),
            operand,
            bounds,
        };
        // The bounds join the param env exactly as a declared generic
        // parameter's do: obligations, member lookup, and the written-type
        // well-formedness judgment all read `T`'s conjunction from there.
        if !binding.bounds.is_empty() {
            self.facts
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
            self.lower
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
        }
        self.result.type_bindings.insert(stmt, binding.clone());
        self.table.bind_scoped_param(&binding.parameter);
        self.scoped_type_bindings.push(binding);
    }

    /// The written `extends` bounds of a `let type` statement as interface
    /// constraints. Each is judged like a generic parameter's bound: an
    /// unresolved name or a `_` reports at the bound, and a type that is not
    /// an interface (or is `reflect.AnyFunction`) reports and is left out.
    pub(super) fn scoped_type_bounds(&mut self, stmt: StmtId) -> Vec<baml_type::Interface> {
        let Some(type_refs) = self.type_refs.stmt_type_binding_bounds.get(&stmt).cloned() else {
            return Vec::new();
        };
        let mut bounds = Vec::with_capacity(type_refs.len());
        for type_ref in type_refs.iter().copied() {
            let (lowered, diagnostics) = self.lower_body_type_ref_at(
                type_ref,
                crate::lower::TypePosition::ConstraintHead,
                // The statement checks the bound at run time, from the
                // written type alone.
                crate::lower::HolePolicy::Forbidden,
            );
            self.queue_body_lowering_diagnostics(diagnostics);
            let diagnosed = lowered.contains_error();
            let lowered = crate::lower::reject_holes(&lowered);
            match lowered.as_interface() {
                // As for a generic parameter, the reflection-only function
                // interface is not a bound.
                Some(bound)
                    if bound.name.is_lang_root_type(
                        self.lang(),
                        baml_base::LangPackage::Reflect,
                        "AnyFunction",
                    ) =>
                {
                    self.report(PendingDiag::AnnotWf {
                        type_ref,
                        error: crate::diagnostics::TirTypeError::BuiltinInterfaceNotABound {
                            interface: bound.name,
                        },
                    });
                }
                Some(bound) => bounds.push(bound),
                None if diagnosed => {}
                None => self.report(PendingDiag::AnnotWf {
                    type_ref,
                    error: crate::diagnostics::TirTypeError::GenericBoundNotInterface {
                        bound: lowered,
                    },
                }),
            }
        }
        bounds
    }

    /// Close the `let type T = …` bindings this block introduced. Nothing typed
    /// by a closed binding may be observable afterwards: the binding
    /// re-executes on every pass through its block and may bind `T` to a
    /// different type each time, so a `T`-typed value that outlived the
    /// block could enter a container whose element type it no longer
    /// satisfies. Hence:
    /// - the block's VALUE leaves only through an expected type that
    ///   mentions no closed binding and admits it (`-> unknown`,
    ///   `let v: unknown = { … }`), or not at all when the value is
    ///   discarded; otherwise E0172 at the tail and the `Error` fill;
    /// - flow narrowings typed by a closed binding end here (the binding
    ///   reverts to its declared type);
    /// - the effect channel is judged where it is consumed
    ///   ([`Self::drop_escaping_effects`]): a declared clause already judged
    ///   each contribution at its throw and publishes nothing.
    ///
    /// Interior expression and pattern tables keep the rigid identity: MIR
    /// binds the frame slot from them.
    pub(super) fn finish_scoped_type_bindings(
        &mut self,
        body: &ExprBody,
        checkpoint: usize,
        block: ExprId,
        tail: Option<ExprId>,
        block_ty: Ty,
        expected: &Expectation,
    ) -> Ty {
        if self.scoped_type_bindings.len() == checkpoint {
            return block_ty;
        }
        let outer_universe = u32::try_from(checkpoint)
            .unwrap_or_else(|_| unreachable!("a body's open scoped bindings fit in u32"));
        let at = tail.unwrap_or(block);
        let closing: Vec<baml_type::ParamTy> = self.scoped_type_bindings[checkpoint..]
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect();
        self.generalize_closing_scope(outer_universe, &closing, at);
        // After the leak check, not before: the check itself relates types and
        // may refuse one on a road with no anchor, and this block's tail is the
        // last place such a refusal can be reported against the binding it
        // names.
        for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
            if closing.contains(&param) {
                self.report_scoped_type_escape(at, &param, &value, ScopedTypeEscapeKind::Inferred);
            } else {
                self.journals.anchorless_escapes.push((param, value));
            }
        }
        self.scoped_type_bindings.truncate(checkpoint);
        self.table.close_scopes_to(outer_universe);
        let narrowed: Vec<(BindingId, Ty)> = self
            .flow
            .iter()
            .filter(|(_, ty)| ty.has_typevar() || ty.has_infer())
            .map(|(binding, ty)| (*binding, ty.clone()))
            .collect();
        for (binding, ty) in narrowed {
            if self.escaping_scoped_param(&ty).is_some() {
                self.flow.remove(&binding);
            }
        }
        let Some(escaped) = self.escaping_scoped_param(&block_ty) else {
            return block_ty;
        };
        match expected {
            // Nobody reads the value, so its slot takes the top type: no
            // reader can observe the binding through it.
            //
            // The top type rather than `null`, which would be a claim: the
            // block DID produce a value of some type, and MIR still lowers the
            // expression that made it. `unknown` says "something, and nobody
            // is looking", which is what a discarded position means; `null`
            // would say the expression yields the unit value and put every
            // later reader of this slot's type at odds with the code. Nothing is
            // erased by it either - the interior tables keep the rigid type,
            // and this fills only the discarded slot.
            Expectation::Discarded => Ty::intern(InferTy::Unknown),
            Expectation::HasType(context) => {
                let context = self.table.resolve_completely(context);
                // Where the unit type is expected the value is not leaving
                // at all: it is one the author did not discard, and reports
                // as that.
                if let Some(tail) = tail
                    && self.is_unit_ty(&context)
                {
                    self.unit_positions
                        .insert(tail, (value_tail(body, tail), UnitContext::Block));
                    self.check_fits(tail, &block_ty, &context);
                    return Ty::error();
                }
                let context = self
                    .escaping_scoped_param(&context)
                    .is_none()
                    .then_some(context);
                self.publish_scoped_value(at, &escaped, &block_ty, context)
            }
            Expectation::None => self.publish_scoped_value(at, &escaped, &block_ty, None),
            // The context is already diagnosed; a second report here would
            // only cascade.
            Expectation::Erroneous => Ty::error(),
        }
    }

    /// A value typed by a binding that is closing leaves only through a
    /// context that admits it and is ground — an open one would SOLVE to the
    /// escaping type — and that the caller has vetted as free of the closing
    /// binding; the value then takes the context's type. Otherwise E0172 at
    /// `at` and the `Error` fill. Shared by a block's tail and a `return`.
    pub(super) fn publish_scoped_value(
        &mut self,
        at: ExprId,
        escaped: &baml_type::ParamTy,
        value: &Ty,
        context: Option<Ty>,
    ) -> Ty {
        if let Some(context) = context
            && !context.has_infer()
        {
            let saved_anchor = self.obligation_anchor.replace(at);
            let fits = self.sub(value, &context);
            self.obligation_anchor = saved_anchor;
            if fits {
                return context;
            }
        }
        self.report_scoped_type_escape(at, escaped, value, ScopedTypeEscapeKind::Value)
    }

    /// The first binding `ty` mentions (through solved variables) that the
    /// return frame with `floor` opened — at or past `floor` in the binding
    /// stack — and so closes before the frame publishes its value.
    pub(super) fn frame_scoped_param(
        &mut self,
        ty: &Ty,
        floor: usize,
    ) -> Option<baml_type::ParamTy> {
        debug_assert!(floor <= self.scoped_type_bindings.len());
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && self.scoped_type_bindings[floor..]
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    /// rustc's leak check at a scope exit. A variable minted inside the
    /// block outlives it (as the block's value, in an outer binding's
    /// bounds, in a deferred obligation), so once the block's parameters
    /// die it may not be solved to one of them. A variable whose bounds
    /// already mention a closing parameter IS a value of that parameter and
    /// is solved now, while the parameter is still open, so the block's
    /// value check sees it; every other open variable the block minted
    /// moves out to the enclosing universe. Then every open class is
    /// judged once more: a bound naming a parameter the class may not take
    /// (deposited while the class was still inner, or carried into an
    /// outer class by a deposit, a union, or an assignment, and decided
    /// only now) is an escape, reported at the bound's own deposit and
    /// filled with `Error`. This is the same universe rule the deposit
    /// applies eagerly, applied at the last moment the bound's anchor is
    /// still the right place to report.
    pub(super) fn generalize_closing_scope(
        &mut self,
        outer_universe: u32,
        closing: &[baml_type::ParamTy],
        at: ExprId,
    ) {
        loop {
            let mut progressed = false;
            for var in self.table.unsolved_vars_deeper_than(outer_universe) {
                let bounds = self.table.var_bounds(var);
                let decides_a_closing_param = bounds
                    .lowers
                    .iter()
                    .chain(bounds.uppers.iter())
                    .any(|bound| self.closing_param_in(&bound.ty, closing).is_some());
                if decides_a_closing_param && self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        for var in self.table.unsolved_vars_deeper_than(outer_universe) {
            self.table.demote_to(var, outer_universe);
        }
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            let escaped = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .find_map(|bound| {
                    self.table
                        .escaping_scoped_param(var, &bound.ty)
                        .map(|param| (param, bound.clone()))
                });
            let Some((param, bound)) = escaped else {
                continue;
            };
            let value = self.table.resolve_completely(&bound.ty);
            self.report_scoped_type_escape(
                bound.anchor.unwrap_or(at),
                &param,
                &value,
                ScopedTypeEscapeKind::Inferred,
            );
            self.refuse_with_error_fill(var);
        }
    }

    /// The first parameter of `closing` that `ty` mentions through solved
    /// variables.
    pub(super) fn closing_param_in(
        &mut self,
        ty: &Ty,
        closing: &[baml_type::ParamTy],
    ) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut found = None;
        scoped_params_in(&ty, &mut |param| {
            if found.is_none() && closing.contains(param) {
                found = Some(param.clone());
            }
        });
        found
    }

    /// The first block-scoped parameter `ty` mentions (through solved
    /// variables) whose binding is no longer in scope.
    pub(super) fn escaping_scoped_param(&mut self, ty: &Ty) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && !self
                    .scoped_type_bindings
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    /// Fills a class an escape refusal just reported on with `Error`: a
    /// solved class owes no "cannot infer" of its own, so the refusal's
    /// report stands alone.
    pub(super) fn refuse_with_error_fill(&mut self, var: baml_type::interned::InferVar) {
        self.table.solve(var, Ty::error());
    }

    pub(super) fn report_scoped_type_escape(
        &mut self,
        at: ExprId,
        param: &baml_type::ParamTy,
        value: &Ty,
        kind: ScopedTypeEscapeKind,
    ) -> Ty {
        self.report(PendingDiag::ScopedTypeEscapesBlock {
            at,
            name: param.name().clone(),
            value: value.clone(),
            kind,
        });
        Ty::error()
    }

    /// The effect channel's escape rule: whoever consumes a channel
    /// PUBLISHES its contributions - an inferred owner or lambda clause as
    /// its surface, a `catch` as its arms' bindings - so a contribution
    /// typed by a scoped binding whose block has closed is reported at its
    /// throw (E0172) and dropped.
    ///
    /// `declared` is the clause's own NAMED half, which only a PARTIAL
    /// clause (`throws X | _`) brings here: a closed clause judged every
    /// contribution at the throw and publishes nothing, and an omitted one
    /// names nothing. A name the author wrote that already admits the
    /// contribution says everything a caller needs, so the surface carries
    /// the name and the contribution needs no entry of its own - it is not
    /// an escape. That is the same verdict, by the same relation, that a
    /// closed clause reaches at the throw; an open clause can only reach it
    /// here, where its named half is known. Deciding by the relation rather
    /// than by the contribution's nearest relaxation is equivalent and
    /// needs no relaxation: the relaxation is the LEAST supertype free of
    /// the binding, so it fits a binding-free name exactly when the
    /// contribution itself does.
    pub(super) fn drop_escaping_effects(
        &mut self,
        channel: Vec<(ExprId, Ty)>,
        declared: Option<&Ty>,
    ) -> Vec<(ExprId, Ty)> {
        let mut kept = Vec::with_capacity(channel.len());
        for (at, contribution) in channel {
            let Some(param) = self.escaping_scoped_param(&contribution) else {
                kept.push((at, contribution));
                continue;
            };
            if let Some(declared) = declared
                && self.declared_name_publishes(&contribution, declared)
            {
                continue;
            }
            self.report_scoped_type_escape(
                at,
                &param,
                &contribution,
                ScopedTypeEscapeKind::Thrown { relaxation: None },
            );
            // Only the members that NAME the binding are unpublishable. A
            // `throw` of `string | T` still tells the caller a `string` can
            // come out, and dropping the whole contribution would lose that
            // fact from an inferred clause and from a `catch`'s arm set, where
            // a missing fact changes arm reachability rather than just wording.
            let members = match self.table.resolve_completely(&contribution).kind() {
                InferTy::Union(members) => members.to_vec(),
                _ => continue,
            };
            let publishable: Vec<Ty> = members
                .into_iter()
                .filter(|member| self.escaping_scoped_param(member).is_none())
                .collect();
            if !publishable.is_empty() {
                let publishable = self.union_of(&publishable);
                kept.push((at, publishable));
            }
        }
        kept
    }

    /// Whether the names a clause WROTE already admit `contribution`, so a
    /// caller reading the surface learns nothing more from the contribution
    /// itself.
    ///
    /// A clause's open remainder is not a name: `_` is instantiated as an
    /// effect variable that the body's own contributions fill, so it is
    /// stripped before the question is asked - otherwise every clause would
    /// "admit" everything through its own hole. What is left must be ground,
    /// or the answer is not provable and the contribution is treated as
    /// escaping (the conservative direction: the author can always widen the
    /// name they wrote).
    pub(super) fn declared_name_publishes(&mut self, contribution: &Ty, declared: &Ty) -> bool {
        let contribution = self.table.resolve_completely(contribution);
        if contribution.has_infer() {
            return false;
        }
        let declared = self.table.resolve_completely(declared);
        let named = match declared.kind() {
            InferTy::Union(members) => {
                let named: Vec<Ty> = members
                    .iter()
                    .filter(|member| !member.has_infer())
                    .cloned()
                    .collect();
                if named.is_empty() {
                    return false;
                }
                self.union_of(&named)
            }
            _ => declared,
        };
        !named.has_infer() && !named.has_error() && self.cached_subtype(&contribution, &named)
    }

    /// The `let` rule: with an annotation, the initializer is CHECKED
    /// against it (`_` holes as fresh vars, filled by the resulting bounds);
    /// without one, the initializer synthesizes and fresh literals widen at
    /// the binding site.
    pub(super) fn infer_let(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        initializer: Option<ExprId>,
        else_branch: Option<ExprId>,
    ) {
        if else_branch.is_some() {
            // let-else is REFUTABLE (Rust's let-else): every pattern -
            // the ascribed-bind form (`let o: Ok = r else ..`) included
            // - is a pattern TEST against the synthesized initializer,
            // narrowing to the matched type; the else arm covers the
            // residual, so the initializer is never CHECKED against the
            // written type.
            let outcome = self.infer_let_destructure(body, pattern, initializer, true);
            let binding = initializer.and_then(|init| self.narrowable_binding(body, init));
            let facts = self.pattern_facts(binding, &outcome);
            self.finish_let_else(body, else_branch, &facts.when_false);
            self.apply_facts(&facts.when_true);
            return;
        }
        match &body.patterns[pattern] {
            Pattern::Bind { subpat, .. } => {
                // The `let` rule decides check-vs-synthesize from the
                // leading ascription alone; the pattern itself then
                // lowers through the ONE recursive walk match arms use
                // (r-a's `infer_top_pat` shape) - so chains
                // (`let x: let y`) and structural subpatterns
                // (`let xs: [..]: int[]`) record every binding.
                let subpat = *subpat;
                let annotation = subpat.and_then(|sub| self.pattern_ascription_ty(body, sub));
                let settled = match annotation {
                    Some(annotation_ty) => {
                        if let Some(init) = initializer {
                            self.check_expr(body, init, &annotation_ty);
                        }
                        annotation_ty
                    }
                    None => match initializer {
                        Some(init) => {
                            let init_ty = self.infer_expr(body, init, &Expectation::None);
                            self.widen_fresh(&init_ty)
                        }
                        None => Ty::error(),
                    },
                };
                self.lower_pattern(body, pattern, &settled);
            }
            // Typed wildcard `let _: T = expr` (lowered to a pure type
            // ascription pattern): check the initializer against the written
            // type just like `let x: T = expr`, without introducing a binding.
            Pattern::Type(_) | Pattern::Or(_) => {
                if let Some(annotation_ty) = self.pattern_ascription_ty(body, pattern) {
                    if let Some(init) = initializer {
                        self.check_expr(body, init, &annotation_ty);
                    }
                    self.lower_pattern(body, pattern, &annotation_ty);
                } else {
                    self.infer_let_destructure(body, pattern, initializer, false);
                }
            }
            // Destructures: the pattern walk records each binding's type
            // itself; the let-level entry keeps the initializer type for
            // the pattern node (refutability is S17's diagnostic).
            _ => {
                self.infer_let_destructure(body, pattern, initializer, false);
            }
        }
    }

    /// Assignment typing. The value checks against the DECLARED binding
    /// type - never the narrowed overlay (B-618: a narrowed local may be
    /// re-assigned anything its declaration admits) - then the overlay
    /// re-narrows to the assigned value when it provably fits (the
    /// narrow-on-assign rule), else clears to declared.
    pub(super) fn infer_assign(
        &mut self,
        body: &ExprBody,
        target: ExprId,
        value: ExprId,
        op: Option<baml_compiler2_ast::AssignOp>,
    ) {
        let mut place = target;
        if let Expr::OptionalChain { expr } = body.exprs[place] {
            place = expr;
        }
        if let Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } =
            &body.exprs[place]
        {
            if member.as_str().parse::<u32>().is_ok() {
                self.infer_expr(body, target, &Expectation::None);
                self.infer_expr(body, value, &Expectation::None);
                self.report(PendingDiag::TupleElementAssign { expr: target });
                return;
            }
        }
        // An INDEX target (`xs[0] = v`, `xs[0] += v`): the element type
        // comes from the same `baml.ops.Index` dispatch as a read, the
        // value checks against it (expectation propagation - an empty
        // literal on the right adopts the element type), and a compound
        // op dispatches on (element, value) with the result checked
        // against the element. No binding narrows: the container's
        // declared element type is the contract.
        if let Expr::Index { base, index } = &body.exprs[target] {
            let (base, index) = (*base, *index);
            let element = self.infer_index(body, target, base, index, false, true);
            self.result.type_of_expr.insert(target, element.clone());
            match op {
                None => {
                    if !element.has_error() {
                        self.check_expr(body, value, &element);
                    } else {
                        self.infer_expr(body, value, &Expectation::None);
                    }
                }
                Some(op) => {
                    let rhs = self.infer_expr(body, value, &Expectation::None);
                    let result = self.compound_op_result(value, op, &element, &rhs);
                    if !element.has_error() && !self.sub(&result, &element) {
                        self.result.type_mismatches.insert(value, (element, result));
                    }
                }
            }
            return;
        }
        let binding = self.narrowable_binding(body, target);
        let declared = binding.map(|binding| self.binding_declared_ty(binding));
        // A MEMBER/PLACE target (`a.b[i].f = v`) types as an ordinary
        // place expression (r-a's `infer_assignee_expr` mirrors
        // expression inference for assignee position): the chain's types
        // and resolutions RECORD - MIR's field-slot road resolves the
        // store through them instead of falling to the dynamic
        // string-keyed store - and the place's type is the value's
        // expectation (TIR checks the assigned value against the field
        // type the same way).
        //
        // A `?.` target (`a?.f = v`) stores only when the chain reaches the
        // place, so the value checks against the place's own type: the `null`
        // the chain adds for a skipped link is not a value the place admits.
        // It is read from the place, not peeled off the chain's type, because
        // a nullable field does admit null.
        let place_ty = (binding.is_none() && op.is_none()).then(|| {
            let target_ty = self.infer_expr(body, target, &Expectation::None);
            if place == target {
                target_ty
            } else {
                self.result.type_of_expr[&place].clone()
            }
        });
        let assigned = match op {
            None => match (&declared, &place_ty) {
                (Some(declared), _) if !declared.has_error() => {
                    self.check_expr(body, value, declared)
                }
                (_, Some(place)) if !place.has_error() => self.check_expr(body, value, place),
                (Some(_), _) | (_, Some(_)) => {
                    self.infer_expr(body, value, &Expectation::Erroneous)
                }
                (None, None) => self.infer_expr(body, value, &Expectation::None),
            },
            Some(op) => {
                // Compound assignment: `target op value` through the same
                // operator machinery, the result checked against declared.

                let lhs = binding
                    .map(|binding| self.binding_flow_ty(binding))
                    .unwrap_or_else(|| self.infer_expr(body, target, &Expectation::None));
                // An optional-chain place (`user?.id += 1`) SKIPS on
                // null - the op only runs when the chain produces a
                // value, so it dispatches on the peeled type (the
                // corpus pins the skip semantics).
                let lhs = if matches!(body.exprs[target], Expr::OptionalChain { .. }) {
                    // Outside the chain's own frame, so the null is removed
                    // here; MIR reads the place at this type.
                    let resolved = self.structurally_resolve(&lhs);
                    let present = self.remove_null(&resolved);
                    self.result.present_types.insert(target, present.clone());
                    present
                } else {
                    // The place is recorded at its declared type, the one it
                    // is written at; MIR reads it at this one.
                    if binding.is_some() {
                        self.result.present_types.insert(target, lhs.clone());
                    }
                    lhs
                };
                let rhs = self.infer_expr(body, value, &Expectation::None);
                let result = self.compound_op_result(value, op, &lhs, &rhs);
                if let Some(declared) = &declared
                    && !declared.has_error()
                    && !self.sub(&result, declared)
                {
                    self.result
                        .type_mismatches
                        .insert(value, (declared.clone(), result.clone()));
                }
                result
            }
        };
        // A top-level binding is written once, by `$init`, and then shared by
        // every call: the binding itself never changes. Only a target that
        // IS the global (`x = v`, `root.ns.x += v`) is refused — `x.f = v` and
        // `x[i] = v` change what the global holds, not the binding.
        if binding.is_none()
            && let Expr::Path(segments) = &body.exprs[target]
            && let Some(path) = self.result.path_resolutions.get(&target)
            && let PathBase::Global {
                binding: global,
                segments: base_segments,
            } = path.base
            && base_segments == segments.len()
        {
            let name = match global {
                DeclRef::Source(binding) => {
                    baml_compiler2_hir::item_data::let_data(self.db, binding)
                        .name
                        .clone()
                }
                DeclRef::External(binding) => binding.head(self.db).name().clone(),
            };
            self.report(PendingDiag::AssignmentToGlobal { target, name });
        }
        if let Some(declared) = &declared {
            self.result.type_of_expr.insert(target, declared.clone());
        }
        self.check_assignment_target(body, target);
        if let Some(binding) = binding {
            // The overlay narrows to the assigned value's OWN type
            // (B-618's rule; TS narrows assignments to the literal the
            // same way): an assignment is a flow fact, not a binding
            // site, so ruling 1's widening does not apply - the fresh
            // literal survives into the overlay and still widens
            // wherever it later reaches a real binding or join.
            let narrowed = self.table.resolve_completely(&assigned);
            let fits = match &declared {
                Some(declared) if !declared.has_error() => {
                    self.provable_subtype(&narrowed, declared)
                }
                _ => false,
            };
            if fits {
                self.flow.insert(binding, narrowed);
            } else {
                self.flow.remove(&binding);
            }
        }
    }

    /// Reports a target that names something other than a place: a method, or a
    /// path to a declaration.
    pub(super) fn check_assignment_target(&mut self, body: &ExprBody, target: ExprId) {
        let names_a_method = match self.result.member_resolutions.get(&target) {
            Some(MemberResolution::Method { .. }) => true,
            Some(
                MemberResolution::Field { .. }
                | MemberResolution::InterfaceVirtualField { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::Free { .. },
            )
            | None => false,
        };
        if names_a_method {
            let path = match &body.exprs[target] {
                Expr::Path(segments) => segments
                    .last()
                    .unwrap_or_else(|| unreachable!("a path has a segment"))
                    .clone(),
                Expr::MemberAccess { member, .. }
                | Expr::OptionalMemberAccess { member, .. }
                | Expr::QualifiedPath { member, .. } => member.clone(),
                other => unreachable!("only a member access resolves to a method, not {other:?}"),
            };
            self.report(PendingDiag::InvalidAssignmentTarget { expr: target, path });
            return;
        }
        let Expr::Path(segments) = &body.exprs[target] else {
            return;
        };
        match self
            .result
            .path_resolutions
            .get(&target)
            .map(|path| &path.base)
        {
            Some(PathBase::Global { .. } | PathBase::Variant { .. }) => return,
            Some(PathBase::Local) | None => {}
        }
        let resolves_to_local = self
            .metadata_key(target)
            .and_then(|key| self.index.path_resolution(key))
            .is_some_and(|resolution| {
                matches!(
                    resolution,
                    baml_compiler2_hir::semantic_index::PathResolution::Local(_)
                )
            });
        if resolves_to_local
            || self
                .result
                .type_of_expr
                .get(&target)
                .is_none_or(Ty::has_error)
        {
            return;
        }
        let path = dotted(segments);
        self.report(PendingDiag::InvalidAssignmentTarget { expr: target, path });
    }

    /// The TYPE a binding's `:`-ascribed sub-pattern denotes, when it is
    /// a pure type ascription: a `Pattern::Type`, or an OR of type
    /// ascriptions - `let v: int | string` parses its annotation as an
    /// or-pattern, and the binding's recorded type is the WRITTEN union
    /// (ruling 3: bindings record what the user wrote; narrowing is for
    /// uses). Structural sub-patterns return None (the destructure walk
    /// owns those).
    pub(super) fn pattern_ascription_ty(&mut self, body: &ExprBody, sub: PatId) -> Option<Ty> {
        match &body.patterns[sub] {
            Pattern::Type(_) => {
                let type_ref = self.type_refs.pattern_types.get(&sub).copied()?;
                Some(self.lower_body_annotation(type_ref))
            }
            Pattern::Or(alternatives) => {
                let alternatives = alternatives.clone();
                let mut members = Vec::new();
                for alt in alternatives {
                    members.push(self.pattern_ascription_ty(body, alt)?);
                }
                Some(Ty::union(members))
            }
            _ => None,
        }
    }

    /// The `let ... else` tail: the else branch runs where the pattern
    /// failed (`when_false`) and must diverge; the check itself is an S17
    /// diagnostic. Its divergence does not leak past the let.
    pub(super) fn finish_let_else(
        &mut self,
        body: &ExprBody,
        else_branch: Option<ExprId>,
        when_false: &FxHashMap<BindingId, Ty>,
    ) {
        if let Some(else_expr) = else_branch {
            let saved_flow = self.flow.clone();
            self.apply_facts(when_false);
            let saved = self.diverges();
            self.set_diverges(Diverges::Maybe);
            let got = self.infer_expr(body, else_expr, &Expectation::None);
            let branch_diverges = self.diverges();
            self.set_diverges(saved);
            self.flow = saved_flow;
            let resolved = self.table.resolve_completely(&got);
            if branch_diverges != Diverges::Always
                && !resolved.has_error()
                && !matches!(resolved.kind(), InferTy::Never)
            {
                self.report(PendingDiag::LetElseMustDiverge {
                    expr: else_expr,
                    got,
                });
            }
        }
    }
}
