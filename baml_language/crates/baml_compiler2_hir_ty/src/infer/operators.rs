//! Operator typing: binary, unary, index, `await` and null-coalescing.

use baml_compiler2_ast::{AssignOp, BinaryOp, UnaryOp};
use baml_type::normalize::TypeContext as _;

use super::{
    ChainFrame, ClosedTy, CondFacts, Expectation, ExprBody, ExprId, Freshness, InferInterface,
    InferTy, InferenceContext, Literal, Name, PendingDiag, ShortCircuit, TestPosition,
    TirTypeError, Ty, const_fold_binary, negate_literal, obligations, operand_members, unify,
};

impl InferenceContext<'_> {
    /// Binary operator typing. Arithmetic and bitwise operators dispatch
    /// through the `baml.ops` interfaces. The rest answer without an impl's
    /// `Output`: `&&`/`||` short-circuit, `??` removes `null`, and the
    /// comparisons are `bool`, or the literal that compile time can decide.
    pub(super) fn infer_binary(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        let short_circuit = match op {
            BinaryOp::And => ShortCircuit::And,
            BinaryOp::Or => ShortCircuit::Or,
            BinaryOp::NullCoalesce => {
                return self.infer_null_coalesce(body, expr, expected, lhs, rhs);
            }
            _ => return self.infer_dispatching_binary(body, expr, op, lhs, rhs),
        };
        self.infer_short_circuit(body, short_circuit, lhs, rhs, TestPosition::Value)
            .0
    }

    fn infer_dispatching_binary(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        op: BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
        let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
        let lhs_ty = self.table.resolve_completely(&lhs_ty);
        let rhs_ty = self.table.resolve_completely(&rhs_ty);
        match op {
            BinaryOp::Eq | BinaryOp::Ne => self.equality_ty(expr, op, (lhs, lhs_ty), (rhs, rhs_ty)),
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let folded = const_fold_binary(op, &lhs_ty, &rhs_ty);
                self.report(PendingDiag::Ordering {
                    at: expr,
                    op,
                    lhs: lhs_ty,
                    rhs: rhs_ty,
                });
                folded.unwrap_or_else(Ty::bool)
            }
            _ => {
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("`{op}` does not dispatch"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
        }
    }

    /// The type of `==` / `!=`: a literal whenever compile time can DECIDE the
    /// comparison, else `bool`. Literal values are compared first (same-base
    /// pairs, floats included). Then the type algebra answers: provably
    /// disjoint operands (`int`, `float` and `bigint` share no value; a
    /// non-nullable type never equals `null`) are never equal, equal
    /// unoverridable singletons always are. A test of one operand for a single
    /// value ([`Self::equals_only_itself`]) is also decided when that
    /// operand's type holds nothing but the value, or lacks it.
    fn equality_ty(
        &mut self,
        expr: ExprId,
        op: BinaryOp,
        (lhs, lhs_ty): (ExprId, Ty),
        (rhs, rhs_ty): (ExprId, Ty),
    ) -> Ty {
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
        if lhs_ty.has_error() || rhs_ty.has_error() {
            return Ty::bool();
        }
        let (Ok(lhs_closed), Ok(rhs_closed)) =
            (ClosedTy::try_from(&lhs_ty), ClosedTy::try_from(&rhs_ty))
        else {
            return Ty::bool();
        };
        let decided = self
            .facts
            .constant_equality(&lhs_closed.to_plain(), &rhs_closed.to_plain())
            .or_else(|| test.and_then(|(_, scrut, value)| self.decided_test(scrut, value)));
        let Some(equal) = decided else {
            return Ty::bool();
        };
        if !equal {
            self.report(PendingDiag::ComparisonAlwaysDisjoint {
                at: expr,
                op,
                lhs: lhs_ty,
                rhs: rhs_ty,
            });
        }
        let value = equal == matches!(op, BinaryOp::Eq);
        Ty::intern(InferTy::Literal(Literal::Bool(value), Freshness::Fresh))
    }

    /// Ordering is exact: both operands widen (literal to base, variant to
    /// enum) and must be the SAME type - subtyping is not enough - and that
    /// type must implement `baml.ops.Compare`. An erroneous operand is a
    /// cascade and skips. The `unknown` top type does not: the reader wrote
    /// it, and it orders against nothing.
    pub(super) fn ordering_error(
        &mut self,
        op: BinaryOp,
        lhs: &ClosedTy,
        rhs: &ClosedTy,
    ) -> Option<TirTypeError> {
        if lhs.has_error() || rhs.has_error() {
            return None;
        }
        let lhs_base = self.expand_alias_ty(lhs).widen_literal();
        let rhs_base = self.expand_alias_ty(rhs).widen_literal();
        if !self.cached_equivalent(&lhs_base, &rhs_base) {
            return Some(TirTypeError::OrderingDifferentTypes {
                op,
                lhs: lhs.to_plain(),
                rhs: rhs.to_plain(),
            });
        }
        // Ordering needs a SINGLE concrete type, or a bounded parameter that
        // stands for one: two values of a union or an existential need not be
        // of the same type, even when every member is orderable.
        let comparable = !matches!(lhs_base.kind(), InferTy::Union(..) | InferTy::Interface(..))
            && self
                .lang_decl(baml_base::LangPackage::Baml, &["ops"], "Compare")
                .is_some_and(|compare| {
                    let compare = InferInterface::new(compare, Box::new([]), Box::new([]));
                    self.cached_subtype(&lhs_base, &compare.existential())
                });
        (!comparable).then(|| TirTypeError::OrderingRequiresCompare {
            op,
            ty: self.plain_finalized(&lhs_base),
        })
    }

    /// `a ?? b`. The fallback flows to the same place as the whole expression,
    /// so the ENCLOSING expectation informs it first: `null ?? [1]` returned
    /// as `(int | string)[]` builds the literal at that type. The unwrapped
    /// lhs is the context when the enclosing one is absent or gives the
    /// fallback no shape: `xs ?? []` adopts the element type, and
    /// `cb ?? (x) -> { x }` returned as `unknown` still types `x` from `cb`.
    /// Neither CONSTRAINS it: `v ?? "fallback"` is a join, not a mismatch.
    fn infer_null_coalesce(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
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
        let rhs_ty = self.table.resolve_completely(&rhs_ty);
        // A side that already holds the other keeps its own spelling.
        let ground =
            |ty: &Ty| !ty.has_infer() && !ty.has_error() && !matches!(ty.kind(), InferTy::Never);
        if ground(&inner) && ground(&rhs_ty) {
            if self.cached_subtype(&rhs_ty, &inner) {
                return inner;
            }
            if self.cached_subtype(&inner, &rhs_ty) {
                return rhs_ty;
            }
        }
        self.join(&[inner, rhs_ty])
    }

    /// `await e : T` for `e : Future<T, E>`; `E` joins the effect
    /// channel like any throw site. DISTRIBUTES over a union of futures
    /// (`Future` is invariant, so mixed spawns join as a union
    /// of futures, not a future of unions) - values union, each error
    /// side contributes. `never` passes through (an unreachable await);
    /// a still-unsolved operand is DEMANDED structurally (unified with
    /// `Future<?V, ?E>`); a non-future records the mismatch against
    /// `Future<unknown, unknown>`.
    pub(super) fn infer_await(&mut self, body: &ExprBody, expr: ExprId, future: ExprId) -> Ty {
        let fut = self.infer_expr(body, future, &Expectation::None);
        let mut resolved = self.structurally_resolve(&fut);
        // An await demands the future's ARGUMENTS, not only its head: `E`
        // joins the effect channel right here, and an enclosing `catch`
        // closes that channel during the walk, long before the finish
        // fixpoint. A `Future<T, ?E>` whose `?E` is still pinned behind a
        // pending obligation (`spawn with m { .. }` solves `Error` through
        // `m`'s impl) would contribute a variable the catch cannot subtract
        // from, and the error would never reach the enclosing surface.
        if resolved.has_infer() {
            resolved = self.force_occurring_vars(&resolved);
        }
        if matches!(resolved.kind(), InferTy::InferVar { .. }) {
            let value = self.table.new_var_ty();
            let error = self.table.new_var_ty_of(unify::VarPolicy::Effect);
            let demanded = Ty::intern(InferTy::Future(value, error));
            let _ = self.table.unify(&resolved, &demanded);
            resolved = demanded;
        }
        match resolved.kind() {
            InferTy::Future(value, error) => {
                self.record_throw(expr, error);
                return value.clone();
            }
            InferTy::Union(members) => {
                let futures: Option<Vec<(&Ty, &Ty)>> = members
                    .iter()
                    .map(|member| match member.kind() {
                        InferTy::Future(value, error) => Some((value, error)),
                        _ => None,
                    })
                    .collect();
                if let Some(futures) = futures {
                    let mut values = Vec::with_capacity(futures.len());
                    for (value, error) in futures {
                        self.record_throw(expr, error);
                        values.push(value.clone());
                    }
                    return self.union_of(&values);
                }
            }
            InferTy::Never => return resolved,
            _ => {}
        }
        if resolved.has_error() {
            return resolved;
        }
        let unknown = Ty::intern(InferTy::Unknown);
        let expected = Ty::intern(InferTy::Future(unknown.clone(), unknown));
        self.result
            .type_mismatches
            .insert(expr, (expected, resolved));
        Ty::error()
    }

    /// One compound-assignment step: `lhs op rhs` through the operator
    /// machinery, shared by binding and index targets.
    pub(super) fn compound_op_result(
        &mut self,
        at: ExprId,
        op: AssignOp,
        lhs: &Ty,
        rhs: &Ty,
    ) -> Ty {
        // The reporting road (an inapplicable compound operator is the
        // same E0004 the binary spelling gets), anchored at the value.
        let dispatch = crate::ops::assign_operator(op);
        self.operator_or_obligation(at, dispatch.interface, lhs, Some(rhs))
    }

    /// `base[idx]`. Lists, maps and `uint8array` index directly, which lets a
    /// rigid-element `T[]` index without `Concrete` evidence; every other base
    /// dispatches through `baml.ops.Index`. The OPTIONAL form (`base?.[idx]`)
    /// also short-circuits on a null INDEX, so its key check admits null. A
    /// nullable base in the PLAIN form reaches dispatch as the union, whose
    /// `null` member has no impl.
    pub(super) fn infer_index(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        optional: bool,
    ) -> Ty {
        let base_ty = self.infer_expr(body, base, &Expectation::None);
        let subject = if optional {
            self.peel_chain_null(expr, &base_ty)
        } else {
            base_ty
        };
        let subject = self.structurally_resolve(&subject);
        let builtin = match subject.kind() {
            InferTy::List(element) => Some((Ty::int(), element.clone())),
            InferTy::Map { key, value } => Some((key.clone(), value.clone())),
            InferTy::Uint8Array => Some((Ty::int(), Ty::int())),
            _ => None,
        };
        let element = match builtin {
            Some((mut key, element)) => {
                if optional {
                    key = self.union_of(&[key, Ty::null()]);
                }
                self.check_expr(body, index, &key);
                element
            }
            None => {
                let index_ty = self.infer_expr(body, index, &Expectation::None);
                self.operator_or_obligation(expr, "Index", &subject, Some(&index_ty))
            }
        };
        if optional {
            let index_ty = self.result.type_of_expr[&index].clone();
            let index_ty = self.structurally_resolve(&index_ty);
            if self.remove_null(&index_ty) != index_ty {
                self.enclosing_chain().nullable = true;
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
        use crate::infer::truthy::{Truthiness, truthiness};
        let (ty, facts) = self.check_truthy_operand(body, operand, false, position);
        let facts = facts.swapped();
        // `!` on a LITERAL constant-FOLDS through its truthiness,
        // freshness preserved.
        let resolved = self.table.resolve_completely(&ty);
        let InferTy::Literal(_, freshness) = resolved.kind() else {
            return (Ty::bool(), facts);
        };
        let negated = match truthiness(&resolved) {
            Truthiness::AlwaysTruthy => false,
            Truthiness::AlwaysFalsy => true,
            Truthiness::Runtime => return (Ty::bool(), facts),
        };
        let folded = Ty::intern(InferTy::Literal(Literal::Bool(negated), *freshness));
        (folded, facts)
    }

    pub(super) fn infer_unary(&mut self, body: &ExprBody, op: UnaryOp, operand: ExprId) -> Ty {
        match op {
            UnaryOp::Not => self.infer_not(body, operand, TestPosition::Value).0,
            UnaryOp::Neg => {
                let ty = self.infer_expr(body, operand, &Expectation::None);
                let dispatched = self.operator_or_obligation(operand, "Negate", &ty, None);
                // Dispatch through `Negate` is the semantic gate above; a
                // literal operand then constant-FOLDS to the negated literal,
                // preserving freshness, so `-1` has type `-1`.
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
    /// obligation whose fresh output variable stands for the result until
    /// discharge.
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

    /// A ground operator dispatch found NO impl for clean operands (E0004).
    /// An error or inference-var operand is a cascade and stays silent.
    pub(super) fn report_operator_failure(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) {
        // Only the error sentinel itself is screened, not a nested error slot
        // (an incomplete existential's recovered pin): the operand as written
        // still has no impl. Nor is `unknown`, a type the reader wrote and not
        // a cascade from an earlier failure: `a + 1` on an `unknown` is an
        // error of its own.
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
    /// Literals widen to their bases for lookup. `never` propagates
    /// (unreachable-operand rule); Error/unknown operands suppress to the
    /// sentinel. Also the discharge rule for operator obligations.
    pub(super) fn dispatch_operator(&mut self, interface: &str, lhs: &Ty, rhs: Option<&Ty>) -> Ty {
        // Operands resolve through the ONE structure demand: ground
        // projections reduce (`(T as Source).Item + ":"` dispatches Add on
        // `string`) and aliases expand (a union alias splits pairwise like the
        // union it names).
        let lhs = self.structurally_resolve(lhs);
        let rhs = rhs.map(|rhs| self.structurally_resolve(rhs));
        let any_operand = |test: fn(&Ty) -> bool| test(&lhs) || rhs.as_ref().is_some_and(test);
        if any_operand(|ty| matches!(ty.kind(), InferTy::Never)) {
            return Ty::never();
        }
        if any_operand(|ty| ty.has_error() || matches!(ty.kind(), InferTy::Unknown)) {
            return Ty::error();
        }
        // A unary operator has the one alternative of no rhs.
        let rhs_members: Vec<Option<Ty>> = match &rhs {
            Some(rhs) => operand_members(self.lang(), rhs)
                .into_iter()
                .map(Some)
                .collect(),
            None => vec![None],
        };
        let mut outputs = Vec::new();
        for lhs_member in operand_members(self.lang(), &lhs) {
            for rhs_member in &rhs_members {
                match self.member_operator_output(interface, &lhs_member, rhs_member.as_ref()) {
                    Some(output) => outputs.push(output),
                    None => return Ty::error(),
                }
            }
        }
        self.union_of(&outputs)
    }

    /// One operand pair's operator result. A rigid operand dispatches through
    /// its declared bounds and an interface-EXISTENTIAL one through its own
    /// interface or one it `requires` (`x: baml.ops.Add<int, Output = int>`
    /// adds like the virtual `x.add(rhs)` call it desugars to), yielding the
    /// `Output` pin; everything else asks the impl registry.
    fn member_operator_output(&self, interface: &str, lhs: &Ty, rhs: Option<&Ty>) -> Option<Ty> {
        let heads: Vec<InferInterface> = match lhs.kind() {
            InferTy::TypeVar(param) => self
                .facts
                .type_var_bound(param)
                .iter()
                .map(InferInterface::from_constraint)
                .collect(),
            _ => match InferInterface::of_ty(lhs) {
                Some(root) => crate::impls::requires_heads(
                    self.db,
                    &root,
                    lhs,
                    crate::impls::REQUIRES_CLOSURE_FUEL,
                ),
                None => return crate::ops::operator_output(self.db, interface, lhs, rhs),
            },
        };
        let goal = crate::ops::operator_goal(self.db, interface, rhs)?;
        let head = heads
            .into_iter()
            .find(|head| head.name == goal.name && head.generics == goal.generics)?;
        if let Some((_, pinned)) = head
            .associated_types
            .iter()
            .find(|(name, _)| name.as_str() == "Output")
        {
            return Some(pinned.clone());
        }
        // No `Output` pin: a bound whose args are still SYMBOLIC keeps the
        // canonical projection (`T extends Add<O>` - `T.Output` is the
        // signature's own name for it). A fully GROUND bound (`T extends
        // Add<int>`) and an existential leave the result genuinely
        // underdetermined - each implementor picks its own `Output`.
        let symbolic =
            matches!(lhs.kind(), InferTy::TypeVar(_)) && head.generics.iter().any(Ty::has_typevar);
        symbolic.then(|| {
            Ty::intern(InferTy::AssociatedTypeProjection {
                base: lhs.clone(),
                interface: head,
                member: Name::new("Output"),
            })
        })
    }

    /// The innermost `OptionalChain` being typed.
    fn enclosing_chain(&mut self) -> &mut ChainFrame {
        self.chains
            .last_mut()
            .unwrap_or_else(|| unreachable!("a `?.` link is inside an `OptionalChain`"))
    }

    /// A `?.` link's base, just typed: null peels off (marking the enclosing
    /// chain frame so the BOUNDARY re-unions it) and the link proceeds on
    /// the non-null part - TS short-circuit semantics. The rest of the
    /// chain is skipped when the base is null, so the chain's first `?.`
    /// link sets the point the boundary rejoins from.
    pub(super) fn peel_chain_null(&mut self, link: ExprId, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        let nonnull = self.remove_null(&resolved);
        if nonnull != resolved {
            self.enclosing_chain().nullable = true;
        }
        if self.enclosing_chain().skip.is_none() {
            let skip = self.skip_point();
            self.enclosing_chain().skip = Some(skip);
        }
        self.result.present_types.insert(link, nonnull.clone());
        nonnull
    }

    /// The non-null part of a type: `Null` drops from unions, through the
    /// aliases that spell them (an all-null type leaves `never`).
    pub(super) fn remove_null(&mut self, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        self.refine_values(&resolved, |_, value| {
            (!matches!(value.kind(), InferTy::Null)).then(|| value.clone())
        })
    }
}
