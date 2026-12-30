//! Operator typing: binary, unary, index, `await` and null-coalescing.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Binary operator typing. Dispatching operators (arithmetic, ordered
    /// comparison) go through the interfaces - decision 3B, matching TIR's
    /// arithmetic arm; the structural ones (`&&`/`||` short-circuit
    /// control flow, `==`/`!=` structural equality over `Concrete`, `??`
    /// null-algebra) are type algebra, not dispatch. Operand-validity
    /// diagnostics are S17's; the Compare obligation on ordered
    /// comparisons lands with I4.
    pub(super) fn infer_binary(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        op: baml_compiler2_ast::BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        use baml_compiler2_ast::BinaryOp;
        match op {
            BinaryOp::And => {
                self.infer_short_circuit(body, ShortCircuit::And, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Or => {
                self.infer_short_circuit(body, ShortCircuit::Or, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                // Equality folds whenever compile time can DECIDE it
                // (ruling 2026-08-07), in TIR's layering: the literal
                // VALUE table first (same-base pairs, floats included),
                // then the shared algebra's `constant_equality` - false
                // for provably-DISJOINT operands (`int`, `float` and
                // `bigint` share no value; a non-nullable type never
                // equals `null`), true for equal unoverridable singletons.
                // A test of one operand for a single value
                // ([`Self::equals_only_itself`]) is also decided when that
                // operand's type holds nothing but the value, or lacks it.
                // Everything else is `bool`.
                // Aliases only spell a type, so all of this reads through them.
                let lhs_shape = self.expand_alias_ty(&lhs_ty);
                let rhs_shape = self.expand_alias_ty(&rhs_ty);
                let test = [(lhs, &lhs_shape, &rhs_shape), (rhs, &rhs_shape, &lhs_shape)]
                    .into_iter()
                    .find(|(_, _, value)| self.equals_only_itself(value));
                if let Some((tested, ..)) = test {
                    self.result.equality_tests.insert(expr, tested);
                }
                if let Some(folded) = const_fold_binary(op, &lhs_shape, &rhs_shape) {
                    return folded;
                }
                if !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                    && let (Ok(lhs_closed), Ok(rhs_closed)) =
                        (ClosedTy::try_from(&lhs_ty), ClosedTy::try_from(&rhs_ty))
                    && let Some(equal) = baml_type::normalize::TypeContext::constant_equality(
                        &self.facts,
                        &lhs_closed.to_plain(),
                        &rhs_closed.to_plain(),
                    )
                    .or_else(|| test.and_then(|(_, scrut, value)| self.decided_test(scrut, value)))
                {
                    if !equal {
                        // Disjoint operands: the comparison is pointless.
                        self.report(PendingDiag::ComparisonAlwaysDisjoint {
                            at: expr,
                            op,
                            lhs: lhs_ty,
                            rhs: rhs_ty,
                        });
                    }
                    let value = if matches!(op, BinaryOp::Eq) {
                        equal
                    } else {
                        !equal
                    };
                    return Ty::intern(InferTy::Literal(Literal::Bool(value), Freshness::Fresh));
                }
                Ty::bool()
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                // Exact-type ordering (TIR's rule): both operands widen
                // (literal -> base, variant -> enum) and must be the SAME
                // type - subtyping is not enough - and that type must
                // implement `baml.ops.Compare`. Open/error operands skip
                // (cascades; a var may still solve either way) - but the
                // `unknown` top type does NOT skip: it is a type the reader
                // wrote, not a cascade, and it orders against nothing, so it
                // reports here like any other non-comparable operand.
                if !lhs_ty.has_infer()
                    && !rhs_ty.has_infer()
                    && !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                {
                    let widen = |this: &mut Self, ty: &Ty| -> baml_type::Ty {
                        use baml_base::Literal as Lit;
                        let expanded = this.expand_alias_ty(ty);
                        let plain = this.materialize_ty(&expanded);
                        match plain {
                            baml_type::Ty::Literal(Lit::Int(_), _) => baml_type::Ty::Int,
                            baml_type::Ty::Literal(Lit::Bigint(_), _) => baml_type::Ty::Bigint,
                            baml_type::Ty::Literal(Lit::Float(_), _) => baml_type::Ty::Float,
                            baml_type::Ty::Literal(Lit::String(_), _) => baml_type::Ty::String,
                            baml_type::Ty::Literal(Lit::Bool(_), _) => baml_type::Ty::Bool,
                            baml_type::Ty::EnumVariant(name, _) => baml_type::Ty::Enum(name),
                            other => other,
                        }
                    };
                    let lhs_base = widen(self, &lhs_ty);
                    let rhs_base = widen(self, &rhs_ty);
                    if !baml_type::normalize::equivalent(&lhs_base, &rhs_base, &self.facts) {
                        self.report(PendingDiag::OrderingDifferentTypes {
                            at: expr,
                            op,
                            lhs: lhs_ty.clone(),
                            rhs: rhs_ty.clone(),
                        });
                    } else {
                        // Ordering needs a SINGLE concrete type (or a
                        // bounded rigid realizing to one) implementing
                        // `baml.ops.Compare`; unions and existentials are
                        // not orderable even member-wise (TIR's rule).
                        let compare_existential = self
                            .lang_decl(baml_base::LangPackage::Baml, &["ops"], "Compare")
                            .map(|compare| {
                                baml_type::Ty::Interface(compare, Box::new([]), Box::new([]))
                            });
                        let comparable =
                            !matches!(
                                lhs_base,
                                baml_type::Ty::Union(..) | baml_type::Ty::Interface(..)
                            ) && compare_existential.is_some_and(|compare_existential| {
                                baml_type::normalize::is_subtype(
                                    &lhs_base,
                                    &compare_existential,
                                    &self.facts,
                                )
                            });
                        if !comparable {
                            self.report(PendingDiag::OrderingRequiresCompare {
                                at: expr,
                                op,
                                ty: Ty::from_plain(&lhs_base),
                            });
                        }
                    }
                }
                const_fold_binary(op, &lhs_ty, &rhs_ty).unwrap_or_else(Ty::bool)
            }
            BinaryOp::NullCoalesce => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                // B-1135: the unwrapped lhs INFORMS the rhs, so `xs ?? []`
                // adopts the element type instead of leaving a hole. It
                // does not CONSTRAIN it - `v ?? "fallback"` is a join, not
                // a mismatch - which is exactly Expectation's inform/
                // constrain split (same as if-branches).
                //
                // The ENCLOSING expectation informs it first: the fallback
                // flows to the same place as the whole expression, so
                // `null ?? [1]` returned as `(int | string)[]` builds the
                // literal at that type (the if-branch rule). The unwrapped
                // lhs is the context when the enclosing one is absent or
                // gives the fallback no shape: `cb ?? (x) -> { x }`
                // returned as `unknown` still types `x` from `cb`.
                let inner = self.remove_null(&lhs_ty);
                self.result.present_types.insert(expr, inner.clone());
                let rhs_expectation = match expected.adjust_for_branches(&mut self.table) {
                    enclosing @ Expectation::HasType(_)
                        if self.expectation_shapes(body, rhs, &enclosing) =>
                    {
                        enclosing
                    }
                    _ => Expectation::has_type(inner.clone()),
                };
                // The fallback runs only when the lhs is null: it may be
                // skipped, so neither its divergence nor its writes are the
                // expression's outright.
                let skip = self.skip_point();
                let rhs_ty = self.infer_expr(body, rhs, &rhs_expectation);
                let reassigned = self.assigned_bindings(body, rhs);
                self.rejoin_skipped(skip, &reassigned);
                self.null_coalesce(inner, &rhs_ty)
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
            // Bitwise dispatches through the `baml.ops` interfaces like
            // every other operator (decision 3B); the stdlib grew them
            // with B-1075 and the hack table is gone.
            BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::Shl
            | BinaryOp::Shr => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
        }
    }

    /// `await e : T` for `e : Future<T, E>`; `E` joins the effect
    /// channel like any throw site. DISTRIBUTES over a union of futures
    /// (BEP-034: `Future` is invariant, so mixed spawns join as a union
    /// of futures, not a future of unions) - values union, each error
    /// side contributes. `never` passes through (an unreachable await);
    /// a still-unsolved operand is DEMANDED structurally (unified with
    /// `Future<?V, ?E>`); a non-future records the mismatch against
    /// `Future<unknown, unknown>` (TIR's expected render).
    pub(super) fn infer_await(&mut self, body: &ExprBody, expr: ExprId, future: ExprId) -> Ty {
        let fut = self.infer_expr(body, future, &Expectation::None);
        let resolved = self.structurally_resolve(&fut);
        // An await demands the future's ARGUMENTS, not only its head: `E`
        // joins the effect channel right here, and an enclosing `catch`
        // closes that channel during the walk, long before the finish
        // fixpoint. A `Future<T, ?E>` whose `?E` is still pinned behind a
        // pending obligation (`spawn with m { .. }` solves `Error` through
        // `m`'s impl) would contribute a variable the catch cannot subtract
        // from, and the error would never reach the enclosing surface.
        let resolved = if resolved.has_infer() {
            self.force_occurring_vars(&resolved)
        } else {
            resolved
        };
        match resolved.kind() {
            InferTy::Future(value, error) => {
                let (value, error) = (value.clone(), error.clone());
                self.record_throw(expr, &error);
                value
            }
            InferTy::Union(members)
                if !members.is_empty()
                    && members
                        .iter()
                        .all(|member| matches!(member.kind(), InferTy::Future(..))) =>
            {
                let mut values = Vec::new();
                for member in members {
                    if let InferTy::Future(value, error) = member.kind() {
                        values.push(value.clone());
                        let error = error.clone();
                        self.record_throw(expr, &error);
                    }
                }
                self.union_of(&values)
            }
            InferTy::Never => resolved,
            InferTy::InferVar { .. } => {
                let value = self.table.new_var_ty();
                let error = self.table.new_var_ty_of(unify::VarPolicy::Effect);
                let demanded = Ty::intern(InferTy::Future(value.clone(), error.clone()));
                let _ = self.table.unify(&resolved, &demanded);
                self.record_throw(expr, &error);
                value
            }
            _ if resolved.has_error() => resolved,
            _ => {
                let unknown = || Ty::intern(InferTy::Unknown);
                let expected = Ty::intern(InferTy::Future(unknown(), unknown()));
                self.result
                    .type_mismatches
                    .insert(expr, (expected, resolved));
                Ty::error()
            }
        }
    }

    /// One compound-assignment step: `lhs op rhs` through the operator
    /// machinery, shared by binding and index targets.
    pub(super) fn compound_op_result(
        &mut self,
        at: ExprId,
        op: baml_compiler2_ast::AssignOp,
        lhs: &Ty,
        rhs: &Ty,
    ) -> Ty {
        // The reporting road (an inapplicable compound operator is the
        // same E0004 the binary spelling gets), anchored at the value.
        let dispatch = crate::ops::assign_operator(op);
        self.operator_or_obligation(at, dispatch.interface, lhs, Some(rhs))
    }

    /// `base[idx]` dispatches through `baml.ops.Index` (the ruling:
    /// Rust's `ops::Index` shape - stdlib blankets cover lists, maps,
    /// and uint8array; MIR rewrites statically-typed cases to direct
    /// instructions). The OPTIONAL form (`base?[idx]`) unwraps a
    /// nullable base, dispatches on the payload, and rewraps the result
    /// with `| null`; a nullable base in the PLAIN form reaches dispatch
    /// as the union, whose `null` member has no impl - the mismatch
    /// records (TIR's `NullableMemberAccess`, rendered at S17).
    pub(super) fn infer_index(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        optional: bool,
        _write: bool,
    ) -> Ty {
        let base_ty = self.infer_expr(body, base, &Expectation::None);
        let subject = if optional {
            // Chain semantics: the base's null peels here and the
            // enclosing OptionalChain boundary re-unions it.
            self.peel_chain_null(expr, &base_ty)
        } else {
            base_ty
        };
        // Builtin indexing first (rustc's `try_index_step` order: the
        // structural forms index directly - the bytecode special case
        // TIR shares), the `baml.ops.Index` interface otherwise (generic
        // `T extends Index<..>` bounds). The structural tier is what lets
        // a rigid-element `T[]` index without `root.Concrete` evidence.
        let resolved_subject = self.structurally_resolve(&subject);
        // `?.[]` short-circuits on a null INDEX too (`arr?.[i]` with
        // `i: int?` is null), so the optional form's key check admits
        // null; the plain form stays strict.
        let key_expectation = |this: &mut Self, key: Ty| {
            if optional {
                this.union_of(&[key, Ty::null()])
            } else {
                key
            }
        };
        let element = match resolved_subject.kind() {
            InferTy::List(element) => {
                let element = element.clone();
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                element
            }
            InferTy::Map { key, value, .. } => {
                let key = key.clone();
                let value = value.clone();
                let expectation = key_expectation(self, key);
                self.check_expr(body, index, &expectation);
                value
            }
            InferTy::Uint8Array => {
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                Ty::int()
            }
            _ => {
                let index_ty = self.infer_expr(body, index, &Expectation::None);
                self.operator_or_obligation(expr, "Index", &resolved_subject, Some(&index_ty))
            }
        };
        if optional {
            // A nullable INDEX short-circuits too (`arr?.[i]` with
            // `i: int?` is null at runtime when `i` is): mark the chain
            // frame; the boundary owns the `| null`.
            let index_ty = self
                .result
                .type_of_expr
                .get(&index)
                .cloned()
                .map(|ty| self.structurally_resolve(&ty));
            let index_nullable = index_ty
                .map(|ty| self.remove_null(&ty) != ty)
                .unwrap_or(false);
            if index_nullable {
                self.chains
                    .last_mut()
                    .unwrap_or_else(|| unreachable!("a `?.[]` link is inside an `OptionalChain`"))
                    .nullable = true;
            }
        }
        element
    }

    /// `!operand`: its type, and the operand's facts with the outcomes
    /// swapped.
    pub(super) fn infer_not(
        &mut self,
        body: &ExprBody,
        operand: ExprId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let (ty, facts) = self.check_truthy_operand(body, operand, false, position);
        let facts = facts.swapped();
        // `!` on a LITERAL constant-FOLDS through its truthiness
        // (TIR's `try_fold_unary`, extended to the non-bool
        // literals truthiness admits), freshness preserved.
        let resolved = self.table.resolve_completely(&ty);
        if let InferTy::Literal(_, freshness) = resolved.kind() {
            let negated = match crate::infer::truthy::truthiness(&resolved) {
                crate::infer::truthy::Truthiness::AlwaysTruthy => false,
                crate::infer::truthy::Truthiness::AlwaysFalsy => true,
                crate::infer::truthy::Truthiness::Runtime => return (Ty::bool(), facts),
            };
            let folded = Ty::intern(InferTy::Literal(Literal::Bool(negated), *freshness));
            return (folded, facts);
        }
        (Ty::bool(), facts)
    }

    pub(super) fn infer_unary(
        &mut self,
        body: &ExprBody,
        op: baml_compiler2_ast::UnaryOp,
        operand: ExprId,
    ) -> Ty {
        match op {
            baml_compiler2_ast::UnaryOp::Not => {
                self.infer_not(body, operand, TestPosition::Value).0
            }
            baml_compiler2_ast::UnaryOp::Neg => {
                let ty = self.infer_expr(body, operand, &Expectation::None);
                let dispatched = self.operator_or_obligation(operand, "Negate", &ty, None);
                // Negative LITERAL types (ruling 2, TS parity, TIR's
                // discipline): dispatch through `Negate` is the semantic
                // gate above; a literal operand then constant-FOLDS to
                // the negated literal, preserving freshness, so `-1` has
                // type `-1`.
                let resolved = self.table.resolve_completely(&ty);
                if let InferTy::Literal(lit, freshness) = resolved.kind()
                    && !dispatched.has_error()
                    && let Some(folded) = negate_literal(lit, *freshness)
                {
                    return folded;
                }
                dispatched
            }
        }
    }

    /// Operator typing at a use site: ground operands dispatch now;
    /// operands still carrying inference variables REGISTER an operator
    /// obligation (I4 - rust-analyzer's register-and-fulfill, never
    /// guess-or-fail early) whose fresh output variable stands for the
    /// result until discharge.
    pub(super) fn operator_or_obligation(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Ty {
        let lhs_resolved = self.table.resolve_completely(lhs);
        let rhs_resolved = rhs.map(|ty| self.table.resolve_completely(ty));
        if lhs_resolved.has_infer() || rhs_resolved.as_ref().is_some_and(Ty::has_infer) {
            let out = self.table.new_var_ty();
            self.register_obligation(obligations::Obligation::Operator {
                interface,
                lhs: lhs_resolved,
                rhs: rhs_resolved,
                out: out.clone(),
                at,
            });
            return out;
        }
        let result = self.dispatch_operator(interface, &lhs_resolved, rhs_resolved.as_ref());
        if result.has_error() {
            self.report_operator_failure(at, interface, &lhs_resolved, rhs_resolved.as_ref());
        }
        result
    }

    /// A ground operator dispatch found NO impl for clean operands - the
    /// committed E0004 (an error or inference-var operand is a cascade and
    /// stays silent, the same `tainted_by_errors` rule everywhere).
    pub(super) fn report_operator_failure(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) {
        // SHALLOW error screening (TIR's gate): a nested error slot (an
        // incomplete existential's recovered pin) does not silence the
        // operator report - the operand as written still has no impl, and
        // that is this diagnostic's claim.
        //
        // The `unknown` top type is NOT screened: it is a type the reader
        // wrote, not a cascade from an earlier failure, and it implements
        // no operator - so `a + 1` on an `unknown` is a real E0004 rather
        // than something to stay quiet about. Only the error sentinel and
        // an unresolved inference var are cascades. (`dispatch_operator`
        // still suppresses the RESULT to the sentinel for unknown - that is
        // the ordinary diagnose-then-fill split, not a disagreement.)
        let dirty = |ty: &Ty| matches!(ty.kind(), InferTy::Error) || ty.has_infer();
        if dirty(lhs) || rhs.is_some_and(dirty) {
            return;
        }
        self.report(PendingDiag::OperatorNotApplicable {
            expr: at,
            interface,
            lhs: lhs.clone(),
            rhs: rhs.cloned(),
        });
    }

    /// The GROUND dispatch: every (lhs alternative, rhs alternative) pair
    /// of the operands' union members must have an impl of
    /// `baml.ops.<interface>`; the result is the join of the Outputs.
    /// Literals widen to their bases for lookup (folding literal
    /// arithmetic is a later refinement). `never` propagates
    /// (unreachable-operand rule); Error/unknown operands suppress to the
    /// sentinel. Also the discharge rule for operator obligations.
    pub(super) fn dispatch_operator(&mut self, interface: &str, lhs: &Ty, rhs: Option<&Ty>) -> Ty {
        // Normalize-then-dispatch (rustc normalizes obligations before
        // selection): operands resolve through the ONE structure demand
        // - ground projections reduce (`(T as Source).Item + ":"`
        // dispatches Add on `string`) and weak aliases expand (a union
        // alias splits pairwise like the union it names).
        let lhs_resolved = self.structurally_resolve(lhs);
        let lhs = &lhs_resolved;
        let rhs_resolved = rhs.map(|rhs_ty| self.structurally_resolve(rhs_ty));
        let rhs = rhs_resolved.as_ref();
        let lhs = self.table.resolve_completely(lhs);
        let rhs = rhs.map(|ty| self.table.resolve_completely(ty));
        if matches!(lhs.kind(), InferTy::Never)
            || rhs
                .as_ref()
                .is_some_and(|ty| matches!(ty.kind(), InferTy::Never))
        {
            return Ty::never();
        }
        let undispatchable =
            |ty: &Ty| ty.has_error() || ty.has_infer() || matches!(ty.kind(), InferTy::Unknown);
        if undispatchable(&lhs) || rhs.as_ref().is_some_and(undispatchable) {
            return Ty::error();
        }
        let mut outputs = Vec::new();
        for lhs_member in operand_members(self.lang(), &lhs) {
            match &rhs {
                Some(rhs) => {
                    for rhs_member in operand_members(self.lang(), rhs) {
                        match self.member_operator_output(interface, &lhs_member, Some(&rhs_member))
                        {
                            Some(output) => outputs.push(output),
                            None => return Ty::error(),
                        }
                    }
                }
                None => match self.member_operator_output(interface, &lhs_member, None) {
                    Some(output) => outputs.push(output),
                    None => return Ty::error(),
                },
            }
        }
        self.union_of(&outputs)
    }

    /// One operand pair's operator result: a rigid operand dispatches
    /// through its CARRIED bound (I2 - the spec's `T extends
    /// baml.ops.Add<O>` example), yielding the bound's `Output` pin or
    /// the symbolic projection; everything else asks the impl registry.
    pub(super) fn member_operator_output(
        &mut self,
        interface: &str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Option<Ty> {
        if let InferTy::TypeVar(param) = lhs.kind() {
            let bounds = baml_type::normalize::TypeContext::type_var_bound(&self.facts, param);
            let bound = bounds.iter().find(|bound| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, bound.name.root())
                    && bound.name.namespace().len() == 1
                    && bound.name.namespace()[0].as_str() == "ops"
                    && bound.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => {
                            bound.generics.len() == 1 && Ty::from_plain(&bound.generics[0]) == *rhs
                        }
                        None => bound.generics.is_empty(),
                    }
            })?;
            if let Some((_, pinned)) = bound
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")
            {
                return Some(Ty::from_plain(pinned));
            }
            // No `Output` pin: a bound whose args are still SYMBOLIC keeps
            // the canonical projection (the spec's `T extends Add<O>`
            // example - `T.Output` is the signature's own name for it). A
            // fully GROUND bound (`T extends Add<int>`) leaves the result
            // genuinely underdetermined - each implementor picks its own
            // `Output` - so the operand must pin it (the fixture rule).
            if !bound
                .generics
                .iter()
                .any(baml_type_runtime::contains_typevar)
            {
                return None;
            }
            return Some(Ty::intern(InferTy::AssociatedTypeProjection {
                base: lhs.clone(),
                interface: baml_type::interned::InferInterface::new(
                    bound.name.clone(),
                    bound.generics.iter().map(Ty::from_plain).collect(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                        .collect(),
                ),
                member: baml_type::Name::new("Output"),
            }));
        }
        // An interface-EXISTENTIAL operand dispatches through its own
        // interface (or one it `requires`): `x: baml.ops.Add<int, Output =
        // int>` adds like the virtual `x.add(rhs)` call it desugars to.
        // The pin is the result; a recovered error pin surfaces as the
        // operator failure (the completeness check already named it).
        if let InferTy::Interface(qtn, args, pins) = lhs.kind() {
            let root =
                baml_type::interned::InferInterface::new(qtn.clone(), args.clone(), pins.clone());
            let mut heads = vec![root.clone()];
            heads.extend(crate::impls::direct_requires_closure(
                self.db, &root, lhs, 8,
            ));
            let head = heads.into_iter().find(|head| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, head.name.root())
                    && head.name.namespace().len() == 1
                    && head.name.namespace()[0].as_str() == "ops"
                    && head.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => head.generics.len() == 1 && head.generics[0] == *rhs,
                        None => head.generics.is_empty(),
                    }
            })?;
            let (_, pinned) = head
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")?;
            return Some(pinned.clone());
        }
        crate::ops::operator_output(self.db, &self.facts, interface, lhs, rhs)
    }

    /// The non-null part of a type: `Null` drops from unions (an all-null
    /// type leaves `never`).
    /// A `?.` link's base, just typed: null peels off (marking the enclosing
    /// chain frame so the BOUNDARY re-unions it) and the link proceeds on
    /// the non-null part - TS short-circuit semantics. The rest of the
    /// chain is skipped when the base is null, so the chain's first `?.`
    /// link sets the point the boundary rejoins from.
    pub(super) fn peel_chain_null(&mut self, link: ExprId, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        let nonnull = self.remove_null(&resolved);
        let chain = self
            .chains
            .len()
            .checked_sub(1)
            .unwrap_or_else(|| unreachable!("a `?.` link is inside an `OptionalChain`"));
        if nonnull != resolved {
            self.chains[chain].nullable = true;
        }
        if self.chains[chain].skip.is_none() {
            let skip = self.skip_point();
            self.chains[chain].skip = Some(skip);
        }
        self.result.present_types.insert(link, nonnull.clone());
        nonnull
    }

    pub(super) fn remove_null(&mut self, ty: &Ty) -> Ty {
        // Null-peeling is a STRUCTURE demand (r-a resolves before every
        // such match): an aliased nullable answers as its union.
        let resolved = self.structurally_resolve(ty);
        self.refine_values(&resolved, |_, value| {
            (!matches!(value.kind(), InferTy::Null)).then(|| value.clone())
        })
    }

    /// `a ?? b`: given the already-unwrapped lhs, the canonical-unwrap fast
    /// paths (TIR's rule) - `rhs <: inner` keeps the unwrapped lhs, `inner
    /// <: rhs` keeps rhs - else the freshness-preserving join.
    pub(super) fn null_coalesce(&mut self, inner: Ty, rhs: &Ty) -> Ty {
        let rhs = self.table.resolve_completely(rhs);
        let ground =
            |ty: &Ty| !ty.has_infer() && !ty.has_error() && !matches!(ty.kind(), InferTy::Never);
        if ground(&inner) && ground(&rhs) {
            if self.cached_subtype(&rhs, &inner) {
                return inner;
            }
            if self.cached_subtype(&inner, &rhs) {
                return rhs;
            }
        }
        self.join(&[inner, rhs])
    }
}
