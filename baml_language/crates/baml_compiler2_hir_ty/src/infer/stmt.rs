//! Statement typing: `let` and `let … else`, assignment, loops and their jumps,
//! and block-scoped `let type`.

use super::{
    BindingId, BodyNode, DeclRef, Diverges, Expectation, Expr, ExprBody, ExprId, FrameKind,
    FxHashMap, InferTy, InferenceContext, LoopHeaderSlot, MemberResolution, PatId, PathBase,
    Pattern, PendingDiag, SCOPED_PARAM_BIT, ScopedTypeBinding, ScopedTypeEscapeKind, Stmt, StmtId,
    TirTypeError, Ty, UnitContext, dotted, first_scoped_param, flow, reachability, value_tail,
};

impl InferenceContext<'_> {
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
                    self.report_error(
                        stmt,
                        TirTypeError::BoundedLetTypeRequiresElse { name: name.clone() },
                    );
                }
                self.bind_scoped_type(body, stmt, name.clone(), *operand, *else_branch);
            }
            Stmt::Let {
                ownership,
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                self.infer_let(body, *ownership, *pattern, *initializer, *else_branch);
            }
            Stmt::Drop { target } => {
                self.infer_expr(body, *target, &Expectation::None);
            }
            Stmt::Lend { value } => {
                self.infer_lend(body, *value, stmt);
                self.set_diverges(Diverges::Always);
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
                match self.loop_control_escape(edge.keyword()) {
                    Some(rejection) => {
                        self.report_error(stmt, rejection);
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
                self.infer_while(body, stmt, None, *condition, *loop_body, *after);
            }
            Stmt::WhileLet {
                ownership,
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                self.infer_while(
                    body,
                    stmt,
                    Some((*pattern, *ownership)),
                    *scrutinee,
                    *loop_body,
                    None,
                );
            }
            Stmt::For {
                ownership,
                binding,
                collection,
                body: loop_body,
            } => {
                self.infer_for(body, *ownership, *binding, *collection, *loop_body);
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

    fn infer_lend(&mut self, body: &ExprBody, value: ExprId, stmt: StmtId) {
        if let Some(rejection) = self.return_escape() {
            self.report_error(stmt, rejection);
        }
        let frame = self.return_frame();
        let (expected, lends, floor) = (
            frame.expected.clone(),
            frame.lends.clone(),
            frame.scoped_bindings_floor,
        );
        if lends.is_none() {
            self.report_error(stmt, TirTypeError::LendWithoutLendsClause);
        }
        let is_mut_lend = lends.as_ref().is_some_and(|l| l.ret_mut);
        let returned = self.check_returned_value(body, value, expected, floor, is_mut_lend);
        self.return_frame_mut().candidates.push(returned);
    }

    /// The flow at the current point, if execution reaches it.
    fn reaching_flow(&self) -> Option<flow::Flow> {
        (self.diverges() == Diverges::Maybe).then(|| self.flow.clone())
    }

    /// Goes on from where paths out of a loop's body meet. A jump records the
    /// flow it is taken in, inside the blocks it leaves, so what their `let
    /// type` bindings narrowed ends here, as at a closing brace.
    fn continue_outside_body(&mut self, flows: Vec<flow::Flow>) -> bool {
        let reached = self.continue_from(flows);
        self.drop_closed_narrowings();
        reached
    }

    /// Drops the facts about every binding that `roots` assign: the parts of
    /// a loop are typed once each, and every evaluation after the first
    /// follows the earlier writes.
    fn forget_assigned(&mut self, body: &ExprBody, roots: impl IntoIterator<Item = BodyNode>) {
        for binding in self.assigned_bindings_in(body, roots) {
            self.flow.remove(&binding);
        }
    }

    /// A `for let` loop. Its exits are zero iterations (the entry flow, where
    /// the collection completes), the end of the last iteration, every
    /// `continue` (the header it returns to may end the loop) and every
    /// `break`.
    fn infer_for(
        &mut self,
        body: &ExprBody,
        ownership: baml_compiler2_ast::BindingOwnership,
        binding: PatId,
        collection: ExprId,
        loop_body: ExprId,
    ) {
        // The collection is evaluated once, at loop entry, so it is typed in
        // the entry flow.
        let collection_ty = self.infer_expr(body, collection, &Expectation::None);
        let resolved = self.table.resolve_completely(&collection_ty);
        let collection_ty = self.matrix_scrut(&resolved);
        // List elements directly; a collection that never produces a value
        // yields no element (the bottom type is iterable, as it is
        // everything); everything else through the Iterator protocol (the
        // `iter.Iterable` Item projection).
        let element = match collection_ty.kind() {
            InferTy::List(element) => element.clone(),
            InferTy::Never => Ty::never(),
            _ => self.iteration_item(&collection_ty, collection),
        };
        let borrow_mut = ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
        let outcome = self.lower_pattern_with_mut(body, binding, &element, borrow_mut);
        if !outcome.covers_type
            && !outcome.matched_ty.has_error()
            && !element.has_error()
            && !element.has_infer()
        {
            self.report_error(
                binding,
                TirTypeError::RefutablePatternInLet {
                    context: crate::diagnostics::IrrefutableContextKind::ForLet,
                },
            );
        }
        // A collection that never completes leaves the body dead.
        let entry_edge = self.reaching_flow();
        self.forget_assigned(body, [BodyNode::Expr(loop_body)]);
        self.enter_loop();
        self.infer_expr(body, loop_body, &Expectation::Discarded);
        let body_end = self.reaching_flow();
        let frame = self.leave_loop();
        let exits = entry_edge
            .into_iter()
            .chain(body_end)
            .chain(frame.continues)
            .chain(frame.breaks)
            .collect();
        // Only a diverging collection leaves no exit; the code after the loop
        // is as unreachable as after it.
        self.continue_outside_body(exits);
    }

    /// A `while` loop, or a `while let` with its `pattern`; `tested` is the
    /// condition or the scrutinee. The loop discipline (no fixpoint): drop
    /// the facts about every binding the loop assigns anywhere (its header,
    /// body and update slot `after`), then type each part once. The body runs
    /// under the header's true facts, the update slot where the body
    /// completes and where every `continue` lands. The loop's exits are the
    /// header's miss edge (its false facts) and the body's `break`s (a header
    /// holds no jump: E0188); the post-loop flow is their merge, and the code
    /// after the loop is reachable exactly when some exit is. The miss edge
    /// leaves the flow without the dropped facts, so a zero-iteration loop
    /// keeps no body narrowing (B-735).
    fn infer_while(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        pattern: Option<(PatId, baml_compiler2_ast::BindingOwnership)>,
        tested: ExprId,
        loop_body: ExprId,
        after: Option<StmtId>,
    ) {
        let roots = [BodyNode::Expr(tested), BodyNode::Expr(loop_body)];
        self.forget_assigned(body, roots.into_iter().chain(after.map(BodyNode::Stmt)));
        self.enter_loop();
        let (facts, may_miss) = match pattern {
            Some((pattern, ownership)) => {
                self.set_loop_header(Some(LoopHeaderSlot::WhileLetScrutinee));
                let borrow_mut = ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
                (
                    self.infer_pattern_test(body, tested, pattern, false, borrow_mut),
                    true,
                )
            }
            None => {
                self.set_loop_header(Some(LoopHeaderSlot::WhileCondition));
                let (_, facts) = self.check_condition(body, tested);
                (facts, !self.condition_is_statically_true(body, tested))
            }
        };
        self.set_loop_header(None);
        // The miss edge exists only where the header completes: a header
        // that always returns leaves none, and its body is dead code that
        // records no edge.
        let header_misses = may_miss && self.diverges() == Diverges::Maybe;
        let header_flow = self.flow.clone();
        self.apply_facts(&facts.when_true);
        self.infer_expr(body, loop_body, &Expectation::Discarded);
        if let Some(after) = after {
            let mut reaching = self.take_continues();
            reaching.extend(self.reaching_flow());
            // Nothing reaching the update slot leaves it dead code.
            self.continue_outside_body(reaching);
            self.set_loop_header(Some(LoopHeaderSlot::ForUpdate));
            self.infer_stmt(body, after);
            self.set_loop_header(None);
        }
        let frame = self.leave_loop();
        let mut exits = frame.breaks;
        if header_misses {
            let mut miss_edge = header_flow.clone();
            miss_edge.extend(facts.when_false);
            exits.push(miss_edge);
        }
        // An exit is reached exactly when the loop is entered (the header is
        // typed under the entry divergence, and a dead body records no edge),
        // so some exit means the entry point was live.
        if !self.continue_outside_body(exits) {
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

    /// Whether a loop condition is truthy on every iteration, so that the loop
    /// has no false exit. The condition's inferred types decide, not its
    /// syntax: a constant fold (`1 == 1`), a call that returns `true`, a
    /// binding narrowed to `true` and any always-truthy value (`"x"`, an
    /// instance, `flag || true`) count beside the literal. A narrowed binding
    /// is sound because the loop has already dropped the facts about every
    /// binding it assigns. `for (;;)` does not count: its empty condition is
    /// `Expr::Missing`.
    pub(super) fn condition_is_statically_true(
        &mut self,
        body: &ExprBody,
        condition: ExprId,
    ) -> bool {
        reachability::static_condition(
            body,
            &mut |expr| {
                let ty = self.result.type_of_expr.get(&expr)?;
                let ty = self.table.resolve_completely(ty);
                self.truthiness(&ty)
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
        if let Some(else_branch) = else_branch {
            self.finish_let_else(body, else_branch, &FxHashMap::default());
        }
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
    /// constraints. Each is judged by the rules of a generic parameter's bound:
    /// an unresolved name, a `_`, or a pin that misses its associated type's
    /// own bound reports at the bound, and a type that is not an interface (or
    /// is `reflect.AnyFunction`) reports and is left out.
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
            let (bound, errors) = crate::lower::judge_lowered_constraint_head(self.db, &lowered);
            for error in errors {
                self.report_error(type_ref, error);
            }
            bounds.extend(bound);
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
        let at = tail.unwrap_or(block);
        self.generalize_closing_scope(checkpoint, at);
        let closed = self.scoped_type_bindings.split_off(checkpoint);
        // After the leak check, not before: the check itself relates types and
        // may refuse one on a road with no anchor, and this block's tail is the
        // last place such a refusal can be reported against the binding it
        // names.
        for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
            if closed.iter().any(|binding| binding.parameter == param) {
                self.report_scoped_type_escape(at, &param, &value, ScopedTypeEscapeKind::Inferred);
            } else {
                self.journals.anchorless_escapes.push((param, value));
            }
        }
        self.drop_closed_narrowings();
        let Some(escaped) = self.escaping_scoped_param(&block_ty) else {
            return block_ty;
        };
        let context = match expected {
            // Nobody reads the value, so its slot takes the top type: no
            // reader can observe the binding through it. Not `null`, which
            // would claim that the block yields the unit value: it did
            // produce a value of some type, and MIR still lowers the
            // expression that made it.
            Expectation::Discarded => return Ty::intern(InferTy::Unknown),
            // The context is already diagnosed; a second report here would
            // only cascade.
            Expectation::Erroneous => return Ty::error(),
            Expectation::HasType(context) => Some(self.table.resolve_completely(context)),
            Expectation::None => None,
        };
        // Where the unit type is expected the value is not leaving at all: it
        // is one the author did not discard, and reports as that.
        if let Some(tail) = tail
            && let Some(context) = &context
            && self.is_unit_ty(context)
        {
            self.unit_positions
                .insert(tail, (value_tail(body, tail), UnitContext::Block));
            self.check_fits(tail, &block_ty, context);
            return Ty::error();
        }
        let context = context.filter(|context| self.escaping_scoped_param(context).is_none());
        self.publish_scoped_value(at, &escaped, &block_ty, context)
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
            && self.sub_at(at, value, &context)
        {
            return context;
        }
        self.report_scoped_type_escape(at, escaped, value, ScopedTypeEscapeKind::Value)
    }

    /// Drops the narrowings typed by a binding that is no longer in scope:
    /// each local they are about reverts to its declared type.
    fn drop_closed_narrowings(&mut self) {
        let mut flow = std::mem::take(&mut self.flow);
        flow.retain(|_, ty| self.escaping_scoped_param(ty).is_none());
        self.flow = flow;
    }

    /// The first block-scoped parameter `ty` mentions (through solved
    /// variables) that is `wanted`, given the bindings now open.
    fn find_scoped_param(
        &mut self,
        ty: &Ty,
        wanted: impl Fn(&[ScopedTypeBinding], &baml_type::ParamTy) -> bool,
    ) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        first_scoped_param(&ty, &|param| wanted(&self.scoped_type_bindings, param))
    }

    /// The first binding `ty` mentions that sits at or past `floor` in the
    /// binding stack. With a return frame's floor it is one the frame opened,
    /// which closes before the frame publishes its value; with a block's, one
    /// the block closes.
    pub(super) fn frame_scoped_param(
        &mut self,
        ty: &Ty,
        floor: usize,
    ) -> Option<baml_type::ParamTy> {
        debug_assert!(floor <= self.scoped_type_bindings.len());
        self.find_scoped_param(ty, |open, param| {
            open[floor..]
                .iter()
                .any(|binding| &binding.parameter == param)
        })
    }

    /// The first block-scoped parameter `ty` mentions whose binding is no
    /// longer in scope.
    pub(super) fn escaping_scoped_param(&mut self, ty: &Ty) -> Option<baml_type::ParamTy> {
        self.find_scoped_param(ty, |open, param| {
            !open.iter().any(|binding| &binding.parameter == param)
        })
    }

    /// The leak check at a scope exit, for the block that opened the
    /// bindings from `checkpoint` on; it closes their universes. A variable
    /// minted inside the block outlives it (as the block's value, in an outer
    /// binding's bounds, in a deferred obligation), so once the block's
    /// parameters die it may not be solved to one of them. A variable whose bounds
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
    fn generalize_closing_scope(&mut self, checkpoint: usize, at: ExprId) {
        let outer_universe = u32::try_from(checkpoint)
            .unwrap_or_else(|_| unreachable!("a body's open scoped bindings fit in u32"));
        loop {
            let mut progressed = false;
            for var in self.table.unsolved_vars_deeper_than(outer_universe) {
                let bounds = self.table.var_bounds(var);
                let decides_a_closing_param = bounds
                    .iter()
                    .any(|bound| self.frame_scoped_param(&bound.ty, checkpoint).is_some());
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
            let escaped = bounds.iter().find_map(|bound| {
                self.table
                    .escaping_scoped_param(var, &bound.ty)
                    .map(|param| (param, bound))
            });
            let Some((param, bound)) = escaped else {
                continue;
            };
            let value = self.table.resolve_completely(&bound.ty);
            self.refuse_scoped_escape(var, param, &value, Some(bound.anchor.unwrap_or(at)));
        }
        self.table.close_scopes_to(outer_universe);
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
            self.report_scoped_type_escape(at, &param, &contribution, ScopedTypeEscapeKind::Thrown);
            // Only the members that NAME the binding are unpublishable. A
            // `throw` of `string | T` still tells the caller a `string` can
            // come out, and dropping the whole contribution would lose that
            // fact from an inferred clause and from a `catch`'s arm set, where
            // a missing fact changes arm reachability rather than just wording.
            let resolved = self.table.resolve_completely(&contribution);
            let InferTy::Union(members) = resolved.kind() else {
                continue;
            };
            let publishable: Vec<Ty> = members
                .iter()
                .filter(|member| self.escaping_scoped_param(member).is_none())
                .cloned()
                .collect();
            if !publishable.is_empty() {
                kept.push((at, self.union_of(&publishable)));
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
        ownership: baml_compiler2_ast::BindingOwnership,
        pattern: PatId,
        initializer: Option<ExprId>,
        else_branch: Option<ExprId>,
    ) {
        let is_borrow_mut = ownership == baml_compiler2_ast::BindingOwnership::BorrowMut;
        if let Some(else_branch) = else_branch {
            // let-else is REFUTABLE: every pattern - the ascribed-bind form
            // (`let o: Ok = r else ..`) included - is a pattern TEST against
            // the synthesized initializer, narrowing to the matched type;
            // the else arm covers the residual, so the initializer is never
            // CHECKED against the written type.
            let outcome =
                self.infer_let_destructure(body, pattern, initializer, true, is_borrow_mut);
            let binding = initializer.and_then(|init| self.narrowable_binding(body, init));
            let facts = self.pattern_facts(binding, &outcome);
            self.finish_let_else(body, else_branch, &facts.when_false);
            self.apply_facts(&facts.when_true);
            if is_borrow_mut && let Some(binding) = binding {
                self.flow.remove(&binding);
            }
            return;
        }
        // The leading ascription alone decides check-vs-synthesize: a
        // binding's, or the whole pattern of a typed wildcard
        // (`let _: T = expr` lowers to a pure type ascription). The pattern
        // then lowers through the one recursive walk match arms use, so
        // chains (`let x: let y`) and structural subpatterns
        // (`let xs: [..]: int[]`) record every binding.
        let (binds, ascription) = match &body.patterns[pattern] {
            Pattern::Bind { subpat, .. } => (true, *subpat),
            _ => (false, Some(pattern)),
        };
        let annotation = ascription.and_then(|pat| self.pattern_ascription_ty(body, pat));
        let settled = match (annotation, initializer) {
            (Some(annotation), Some(init)) if is_borrow_mut => {
                // `borrow mut` of an existing storage location is invariant:
                // check against its declared storage type (never a flow-narrowed
                // overlay), invalidate its narrowing, and enforce exact type
                // equality so writes through the alias cannot store a wider type
                // into the borrowed place. Fresh rvalues (literals, empty
                // containers, fresh closures/objects) still use bidirectional
                // checking.
                let narrowable = self.narrowable_binding(body, init);
                if let Some(binding) = narrowable {
                    self.flow.remove(&binding);
                }
                let init_ty = self.infer_expr_with_hint(body, init, Some(&annotation));
                if self.is_mut_borrow_source(body, init) {
                    self.check_mut_borrow_exact(
                        init,
                        Some(init),
                        &init_ty,
                        &annotation,
                        crate::diagnostics::MutBorrowSite::Binding,
                    );
                } else {
                    self.check_inferred(init, init_ty, &annotation);
                }
                annotation
            }
            (Some(annotation), Some(init)) => {
                self.check_expr(body, init, &annotation);
                annotation
            }
            (Some(annotation), None) => annotation,
            (None, _) if !binds => {
                self.infer_let_destructure(body, pattern, initializer, false, is_borrow_mut);
                return;
            }
            (None, Some(init)) => {
                if is_borrow_mut && let Some(binding) = self.narrowable_binding(body, init) {
                    self.flow.remove(&binding);
                }
                let init_ty = self.infer_expr(body, init, &Expectation::None);
                self.widen_fresh(&init_ty)
            }
            (None, None) => Ty::error(),
        };
        self.lower_pattern(body, pattern, &settled);
    }

    /// Whether `expr` borrows an existing storage location (a local/global place,
    /// a `lends mut` call, or a block/branch/match yielding one) rather than
    /// constructing a fresh rvalue (such as a literal, empty container, fresh
    /// closure, or newly constructed object/enum variant).
    fn is_mut_borrow_source(&mut self, body: &ExprBody, expr: ExprId) -> bool {
        match &body.exprs[expr] {
            Expr::Path(_) => {
                self.path_resolves_locally(expr)
                    || matches!(
                        self.result.path_resolutions.get(&expr).map(|p| &p.base),
                        Some(PathBase::Global { .. })
                    )
            }
            Expr::MemberAccess { base, .. } | Expr::Index { base, .. } => {
                self.is_mut_borrow_source(body, *base)
            }
            Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } => {
                self.callee_lends_mut(*callee)
            }
            Expr::Block {
                tail_expr: Some(tail),
                ..
            } => self.is_mut_borrow_source(body, *tail),
            Expr::If {
                then_branch,
                else_branch,
                ..
            }
            | Expr::IfLet {
                then_branch,
                else_branch,
                ..
            } => {
                self.is_mut_borrow_source(body, *then_branch)
                    || else_branch.is_some_and(|e| self.is_mut_borrow_source(body, e))
            }
            Expr::Match { arms, .. } => arms
                .iter()
                .any(|&arm| self.is_mut_borrow_source(body, body.match_arms[arm].body)),
            _ => false,
        }
    }

    fn callee_lends_mut(&mut self, callee: ExprId) -> bool {
        let Some(ty) = self.result.type_of_expr.get(&callee).cloned() else {
            return false;
        };
        let resolved = self.table.shallow_resolve(&ty);
        matches!(
            resolved.kind(),
            InferTy::Function { lends: Some(lends), .. } if lends.ret_mut
        )
    }

    /// Assignment typing. The value checks against the type the place is
    /// DECLARED with - never the narrowed overlay (B-618: a narrowed local may
    /// be re-assigned anything its declaration admits) - then a binding's
    /// overlay re-narrows to the assigned value when it provably fits, else
    /// clears to declared.
    pub(super) fn infer_assign(
        &mut self,
        body: &ExprBody,
        target: ExprId,
        value: ExprId,
        op: Option<baml_compiler2_ast::AssignOp>,
    ) {
        // The place a `?.` chain ends at.
        let place = match body.exprs[target] {
            Expr::OptionalChain { expr } => expr,
            _ => target,
        };
        if let Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } =
            &body.exprs[place]
            && member.as_str().parse::<u32>().is_ok()
        {
            self.infer_expr(body, target, &Expectation::None);
            self.infer_expr(body, value, &Expectation::None);
            self.report_error(target, TirTypeError::TupleElementNotAssignable);
            return;
        }
        let binding = self.narrowable_binding(body, target);
        let is_index = matches!(body.exprs[target], Expr::Index { .. });
        let target_ty = match (binding, &body.exprs[target]) {
            (Some(binding), _) => {
                let declared = self.binding_declared_ty(binding);
                self.result.type_of_expr.insert(target, declared.clone());
                declared
            }
            // The same `baml.ops.Index` dispatch as a read, but not through
            // `infer_expr`: storing into a `never[]` reads no `never`, so it
            // does not diverge.
            (None, Expr::Index { base, index }) => {
                let element = self.infer_index(body, target, *base, *index, false);
                self.result.type_of_expr.insert(target, element.clone());
                element
            }
            // Any other place (`a.b[i].f = v`) types as an ordinary
            // expression, so that the chain's types and resolutions RECORD:
            // MIR resolves the store's field slot through them.
            (None, _) => self.infer_expr(body, target, &Expectation::None),
        };
        // A `?.` target (`a?.f = v`) stores only when the chain reaches the
        // place, so what is stored checks against the place's own type: the
        // `null` the chain adds for a skipped link is not a value the place
        // admits. It is read from the place, not peeled off the chain's type,
        // because a nullable field does admit null.
        let elements = self.union_base_elements(body, place);
        let narrowest = elements.iter().find(|element| {
            elements
                .iter()
                .all(|other| self.provable_subtype(element, other))
        });
        let admitted = match narrowest {
            Some(element) => element.clone(),
            None if place == target => target_ty.clone(),
            None => self.result.type_of_expr[&place].clone(),
        };
        // Where the chain skips the place, it skips the value too.
        let skip = (place != target).then(|| self.skip_point());
        let assigned = match op {
            None => {
                // An erroneous element leaves the value without a context,
                // so the value still reports what is wrong with itself.
                let expected = (!is_index || !admitted.has_error()).then_some(&admitted);
                self.check_against(body, value, expected)
            }
            Some(op) => {
                let lhs = if let Some(binding) = binding {
                    // The place is recorded at its declared type, the one it
                    // is written at; MIR reads it at this one.
                    let held = self.binding_flow_ty(binding);
                    self.result.present_types.insert(target, held.clone());
                    held
                } else {
                    // An optional-chain place (`user?.id += 1`) SKIPS when a
                    // link is null, so the op only ever sees the place's own
                    // type; a nullable field's own null does reach it.
                    self.result.type_of_expr[&place].clone()
                };
                let rhs = self.infer_expr(body, value, &Expectation::None);
                let result = self.compound_op_result(value, op, &lhs, &rhs);
                if !admitted.has_error() {
                    self.check_fits(value, &result, &admitted);
                }
                result
            }
        };
        for element in elements {
            if !self.result.type_mismatches.contains_key(&value)
                && !self.sub_at(value, &assigned, &element)
            {
                self.result
                    .type_mismatches
                    .insert(value, (element, assigned.clone()));
            }
        }
        if let Some(skip) = skip {
            let reassigned = self.assigned_bindings(body, value);
            self.rejoin_skipped(skip, &reassigned);
        }
        self.check_assignment_target(body, target);
        if let Some(binding) = binding {
            // The overlay narrows to the assigned value's OWN type: an
            // assignment is a flow fact, not a binding site, so the fresh
            // literal survives into the overlay and still widens wherever it
            // later reaches a real binding or join.
            let narrowed = self.table.resolve_completely(&assigned);
            if !target_ty.has_error() && self.provable_subtype(&narrowed, &target_ty) {
                self.flow.insert(binding, narrowed);
            } else {
                self.flow.remove(&binding);
            }
        }
    }

    /// The element types of the containers that `place` may write into, when it
    /// indexes a union of them. Reading one gives any of these; a write goes to
    /// whichever container the value is, so what is stored must fit each: the
    /// narrowest when one fits all the others.
    fn union_base_elements(&mut self, body: &ExprBody, place: ExprId) -> Vec<Ty> {
        let (Expr::Index { base, .. } | Expr::OptionalIndex { base, .. }) = &body.exprs[place]
        else {
            return Vec::new();
        };
        let base_ty = self.result.type_of_expr[base].clone();
        let base_ty = self.structurally_resolve(&base_ty);
        let InferTy::Union(members) = base_ty.kind() else {
            return Vec::new();
        };
        members
            .iter()
            .filter_map(|member| match self.structurally_resolve(member).kind() {
                InferTy::List(element) | InferTy::Map { value: element, .. } => {
                    Some(element.clone())
                }
                _ => None,
            })
            .collect()
    }

    /// Reports a target that names something other than a place that can be
    /// written: a top-level binding, a method, or a path to a declaration.
    fn check_assignment_target(&mut self, body: &ExprBody, target: ExprId) {
        if let Some(MemberResolution::Method { .. }) = self.result.member_resolutions.get(&target) {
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
            self.report_error(target, TirTypeError::InvalidAssignmentTarget { path });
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
            // A top-level binding is written once, by `$init`, and then shared
            // by every call: the binding itself never changes. Only a target
            // that IS the global (`x = v`, `root.ns.x += v`) is refused —
            // `x.f = v` changes what the global holds, not the binding.
            Some(&PathBase::Global {
                binding: global,
                segments: base_segments,
            }) => {
                if base_segments == segments.len() {
                    let name = match global {
                        DeclRef::Source(binding) => {
                            baml_compiler2_hir::item_data::let_data(self.db, binding)
                                .name
                                .clone()
                        }
                        DeclRef::External(binding) => binding.head(self.db).name().clone(),
                    };
                    self.report_error(target, TirTypeError::AssignmentToGlobal { name });
                }
                return;
            }
            Some(PathBase::Variant { .. }) => return,
            Some(PathBase::Local) | None => {}
        }
        if self.path_resolves_locally(target)
            || self
                .result
                .type_of_expr
                .get(&target)
                .is_none_or(Ty::has_error)
        {
            return;
        }
        let path = dotted(segments);
        self.report_error(target, TirTypeError::InvalidAssignmentTarget { path });
    }

    /// The TYPE a binding's `:`-ascribed sub-pattern denotes, when it is
    /// a pure type ascription: a `Pattern::Type`, or an OR of type
    /// ascriptions - `let v: int | string` parses its annotation as an
    /// or-pattern, and the binding's recorded type is the WRITTEN union
    /// (narrowing is for uses). Structural sub-patterns return None (the destructure walk
    /// owns those).
    pub(super) fn pattern_ascription_ty(&mut self, body: &ExprBody, sub: PatId) -> Option<Ty> {
        match &body.patterns[sub] {
            Pattern::Type(_) => {
                let type_ref = self.type_refs.pattern_types.get(&sub).copied()?;
                Some(self.lower_body_annotation(type_ref))
            }
            Pattern::Or(alternatives) => {
                let members: Option<Vec<Ty>> = alternatives
                    .iter()
                    .map(|&alt| self.pattern_ascription_ty(body, alt))
                    .collect();
                Some(Ty::union(members?))
            }
            _ => None,
        }
    }

    /// The `let ... else` tail: the else branch runs where the pattern
    /// failed (`when_false`) and must diverge. Its divergence does not leak
    /// past the let.
    fn finish_let_else(
        &mut self,
        body: &ExprBody,
        else_branch: ExprId,
        when_false: &FxHashMap<BindingId, Ty>,
    ) {
        let saved_flow = self.flow.clone();
        self.apply_facts(when_false);
        let saved = self.diverges();
        self.set_diverges(Diverges::Maybe);
        let got = self.infer_expr(body, else_branch, &Expectation::None);
        let branch_diverges = self.diverges();
        self.set_diverges(saved);
        self.flow = saved_flow;
        let resolved = self.table.resolve_completely(&got);
        if branch_diverges != Diverges::Always
            && !resolved.has_error()
            && !matches!(resolved.kind(), InferTy::Never)
        {
            self.report(PendingDiag::LetElseMustDiverge {
                expr: else_branch,
                got,
            });
        }
    }
}
