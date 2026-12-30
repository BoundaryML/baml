//! Relating types: `sub`, `eq_piece`, unions and joins.

use super::*;

impl<'db> InferenceContext<'db> {
    /// `Sub(actual, expected)` - eager discharge per the settled design:
    /// invariant same-heads decay to `Eq`; function types relate contra/co;
    /// var-headed pairs deposit bounds; ground pairs ask the canonical
    /// oracle; the irreducible residue defers to finish. Returns `false` on
    /// a DEFINITE mismatch (callers record it); undecided is `true`.
    pub(super) fn sub(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let mut actual = self.table.shallow_resolve(actual);
        let mut expected = self.table.shallow_resolve(expected);
        // A function-type alias used as contextual type information must
        // expose its parameter/return slots so they can determine a generic
        // function value's instantiation (`let f: StringCallback = identity`).
        // Keep the normalization shape-directed: expanding every alias here
        // would erase nominal alias identity from unrelated diagnostics.
        if matches!(actual.kind(), InferTy::Function { .. })
            && matches!(
                expected.kind(),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
            )
        {
            expected = self.expand_alias_ty(&expected);
        }
        if matches!(
            actual.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) && matches!(expected.kind(), InferTy::Function { .. })
        {
            actual = self.expand_alias_ty(&actual);
        }
        // Generic type aliases are always acyclic and transparent; when
        // inference variables are present and neither side is a bare var
        // (which should preserve the alias name as its bound), unfold
        // generic aliases so structural rules (union arms, classes, lists,
        // tuples, etc.) can infer through them.
        if !matches!(actual.kind(), InferTy::InferVar { .. })
            && !matches!(expected.kind(), InferTy::InferVar { .. })
            && (actual.has_infer() || expected.has_infer())
        {
            if matches!(actual.kind(), InferTy::GenericTypeAlias(..)) {
                actual = self.expand_alias_ty(&actual);
            }
            if matches!(expected.kind(), InferTy::GenericTypeAlias(..)) {
                expected = self.expand_alias_ty(&expected);
            }
        }
        // Normalize-then-relate (rustc's FnCtxt normalize-before-unify;
        // r-a's `normalize_projection_ty` during unification): a GROUND
        // projection the oracle can already determine reduces before the
        // pair is related, so `(Iterator<Item = int> as Iterable).Item[]`
        // meets `int[]`. VAR-CARRYING projections must not enter the
        // reduction (the oracle speaks the plain algebra, whose
        // conversion erases inference vars); they relate as lazy
        // predicates through the deferred residue (`eq_piece`).
        if actual.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&actual)
        {
            actual = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        if expected.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&expected)
        {
            expected = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        // Interned identity first: it is a pointer compare, and re-spelling a
        // union is a deep walk. Only a pair that is NOT already identical can
        // need the canonical spelling.
        if actual == expected {
            return true;
        }
        // The sentinel relates to everything, and the open classes on the
        // other side are tainted by it: the evidence that would have
        // determined them was the error (`VarValue::Unsolved::tainted`).
        if actual.has_error() {
            self.table.taint_vars_in(&expected);
            return true;
        }
        if expected.has_error() {
            self.table.taint_vars_in(&actual);
            return true;
        }
        // Relate through the canonical spelling of a union whose members
        // resolution has since ground out (see `canonical_if_ground`).
        if actual.has_union() {
            actual = self.deduped_unions(&actual);
        }
        if expected.has_union() {
            expected = self.deduped_unions(&expected);
        }
        if actual == expected {
            return true;
        }
        // An `unknown` demand commits empty-container value slots, but
        // not key slots or ordinary inference variables. Keys still need
        // a hashable type; unconstrained map keys default to string.
        // A bare inference variable still records its upper bound through
        // the Infer arm below (an `unknown` upper participates in bounds
        // resolution); only STRUCTURED actuals take the fast path.
        if matches!(expected.kind(), InferTy::Unknown)
            && !matches!(actual.kind(), InferTy::InferVar { .. })
        {
            self.commit_establishments_to_unknown(&actual);
            return true;
        }
        match (actual.kind(), expected.kind()) {
            // A variable flowing into a context: upper bound. A value
            // flowing into a variable: lower bound. (Var-var records on
            // both sides; resolution sees through whichever solves first.)
            (InferTy::InferVar { var, .. }, _) => {
                if self.reject_scoped_escape_into_var(*var, &expected) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_upper_bound(*var, expected.clone(), anchor);
                if let InferTy::InferVar { var: other, .. } = expected.kind() {
                    if self.reject_scoped_escape_into_var(*other, &actual) {
                        return false;
                    }
                    self.table.add_lower_bound(*other, actual.clone(), anchor);
                }
                true
            }
            (_, InferTy::InferVar { var, .. }) => {
                if self.reject_scoped_escape_into_var(*var, &actual) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_lower_bound(*var, actual.clone(), anchor);
                true
            }
            // A union flowing into a context decomposes universally:
            // `A | B <: C` iff `A <: C` and `B <: C` (set semantics -
            // sound and complete regardless of variables). Decomposing
            // lets a VAR-CARRYING member meet the expectation instead of
            // deferring the whole pair to the residue, where the member's
            // variable would never receive a bound and erase (B-616: a
            // catch arm's `?E[]` member gets `?E := int` from the return
            // check here). Ground unions skip this arm and keep the
            // single oracle verdict below.
            (InferTy::Union(members), _) if actual.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let mut ok = true;
                for member in members {
                    ok &= self.sub(&member, &expected);
                }
                ok
            }
            // A var-carrying value flowing into a GROUND union can use a
            // single structurally compatible arm as context. This is the
            // optional-callback case: a function can only inhabit the
            // function arm of `Callback | null`, so that arm may determine
            // its generic slots. Multiple compatible arms remain ambiguous
            // and stay deferred (`Fn<int> | Fn<string>` must not guess).
            (_, InferTy::Union(members)) if actual.has_infer() && !expected.has_infer() => {
                let targets: Vec<Ty> = members
                    .iter()
                    .map(|member| self.expand_alias_ty(member))
                    .filter(|member| same_head_constructor(&actual, member))
                    .collect();
                if let [target] = targets.as_slice() {
                    let target = target.clone();
                    return self.sub(&actual, &target);
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            // A var-carrying union TARGET: TypeScript's
            // `inferToMultipleTypes`, the union-position inference rule
            // (`int | null <: ?R | null` must conclude `?R := int`;
            // BAML's `R?` is a bare union, so no constructor exists for
            // plain unification to match on). Constituents IDENTICAL on
            // both sides match and drop; then:
            // - exactly ONE naked variable left in the target takes the
            //   whole remaining source as a lower bound (the ordinary
            //   var arm);
            // - no naked variable, a single-member remainder, and a
            //   UNIQUE structurally-matching target constituent recurse
            //   (`int[] <: ?R[] | null` solves through the list pair);
            // - anything else - several naked variables, no unique home
            //   - defers. Forced answers only, the unique-candidate
            //   discipline; TS likewise refuses to partition a source
            //   across several naked variables.
            (_, InferTy::Union(members)) if expected.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let actual_members: Vec<Ty> = match actual.kind() {
                    InferTy::Union(actual_members) => actual_members.to_vec(),
                    _ => vec![actual.clone()],
                };
                let (naked, targets): (Vec<Ty>, Vec<Ty>) = members
                    .into_iter()
                    .partition(|member| matches!(member.kind(), InferTy::InferVar { .. }));
                let closed_targets: Vec<Ty> = if naked.is_empty() {
                    targets
                        .iter()
                        .filter(|target| !target.has_infer())
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                let has_alias = |ty: &Ty| {
                    matches!(
                        ty.kind(),
                        InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
                    )
                };
                let expanded_targets: Vec<Ty> = if !naked.is_empty()
                    && (targets.iter().any(has_alias) || actual_members.iter().any(has_alias))
                {
                    targets
                        .iter()
                        .map(|target| self.expand_alias_ty(target))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut closed_union: Option<Ty> = None;
                let remainder: Vec<Ty> = actual_members
                    .into_iter()
                    .filter(|member| {
                        if targets.contains(member) {
                            return false;
                        }
                        if !expanded_targets.is_empty() {
                            let expanded_member = self.expand_alias_ty(member);
                            if expanded_targets.contains(&expanded_member) {
                                return false;
                            }
                        }
                        if !naked.is_empty() || member.has_infer() {
                            return true;
                        }
                        if closed_targets
                            .iter()
                            .any(|target| self.cached_subtype(member, target))
                        {
                            return false;
                        }
                        if closed_targets.len() > 1 {
                            let union = closed_union
                                .get_or_insert_with(|| union_of_tys(&self.facts, &closed_targets));
                            if self.cached_subtype(member, union) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();
                if remainder.is_empty() {
                    // Every source constituent found an identical target
                    // member: the pair holds with no inference.
                    return true;
                }
                if let [naked_var] = naked.as_slice() {
                    let naked_var = naked_var.clone();
                    // `join`, not `union_of`: the remainder flows on as a
                    // LOWER BOUND, and the canonical algebra would erase
                    // literal freshness - `fmu_pick(7, 0)` must leave
                    // `?R`'s lowers fresh so they widen and agree.
                    let source = self.join(&remainder);
                    return self.sub(&source, &naked_var);
                }
                if naked.is_empty()
                    && let [source] = remainder.as_slice()
                {
                    let expanded_source = if matches!(source.kind(), InferTy::GenericTypeAlias(..))
                    {
                        self.expand_alias_ty(source)
                    } else {
                        source.clone()
                    };
                    let matching: Vec<Ty> = targets
                        .iter()
                        .filter(|target| {
                            if !target.has_infer() {
                                return false;
                            }
                            let expanded_target =
                                if matches!(target.kind(), InferTy::GenericTypeAlias(..)) {
                                    self.expand_alias_ty(target)
                                } else {
                                    (*target).clone()
                                };
                            same_head_constructor(&expanded_source, &expanded_target)
                        })
                        .cloned()
                        .collect();
                    if let [target] = matching.as_slice() {
                        let source = source.clone();
                        let target = target.clone();
                        return self.sub(&source, &target);
                    }
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            // Invariant constructors: Sub decays to Eq of the pieces.
            (InferTy::Class(a_name, a_args), InferTy::Class(b_name, b_args))
                if a_name == b_name && a_args.len() == b_args.len() =>
            {
                let pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            (InferTy::List(a), InferTy::List(b)) => {
                let (a, b) = (a.clone(), b.clone());
                self.eq_piece(&a, &b)
            }
            (
                InferTy::Map {
                    key: ak, value: av, ..
                },
                InferTy::Map {
                    key: bk, value: bv, ..
                },
            ) => {
                let (ak, av, bk, bv) = (ak.clone(), av.clone(), bk.clone(), bv.clone());
                let key_ok = self.eq_piece(&ak, &bk);
                let value_ok = self.eq_piece(&av, &bv);
                key_ok && value_ok
            }
            (InferTy::Future(av, ae), InferTy::Future(bv, be)) => {
                let (av, ae, bv, be) = (av.clone(), ae.clone(), bv.clone(), be.clone());
                let value_ok = self.eq_piece(&av, &bv);
                let error_ok = self.eq_piece(&ae, &be);
                value_ok && error_ok
            }
            (InferTy::Tuple(a_elems), InferTy::Tuple(b_elems))
                if a_elems.len() == b_elems.len() =>
            {
                let pairs: Vec<(Ty, Ty)> = a_elems
                    .iter()
                    .cloned()
                    .zip(b_elems.iter().cloned())
                    .collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            // Function types: contravariant params, covariant ret/throws.
            // The parameter lists pair by the spec's rule (required
            // positionally, optional by name, the actual free to carry
            // extra optionals); a pair of lists that does not fit it is
            // the oracle's verdict below.
            (
                InferTy::Function {
                    params: a_params,
                    ret: a_ret,
                    throws: a_throws,
                    ..
                },
                InferTy::Function {
                    params: b_params,
                    ret: b_ret,
                    throws: b_throws,
                    ..
                },
            ) => {
                let Some(param_pairs) = function_param_pairs(a_params, b_params) else {
                    return self.sub_residue(&actual, &expected);
                };
                let rets = (a_ret.clone(), b_ret.clone());
                let throws = (a_throws.clone(), b_throws.clone());
                let mut ok = true;
                for (b, a) in param_pairs {
                    ok &= self.sub(&b, &a);
                }
                ok &= self.sub(&rets.0, &rets.1);
                ok &= self.sub(&throws.0, &throws.1);
                ok
            }
            // `reflect.AnyFunction` is compiler-derived for concrete function
            // values, rather than an ordinary impl obligation.  When a
            // generic consumer such as `reflect.call_any<R, E>` receives a
            // function value directly, carry its output channels into the
            // requested associated pins so `R`/`E` are inferred from the
            // function signature.  The generic-interface fallback below can
            // prove conformance, but it has no way to recover these pins and
            // leaves the call's type arguments as `Error`.
            (
                InferTy::Function {
                    ret: actual_ret,
                    throws: actual_throws,
                    ..
                },
                InferTy::Interface(name, _, expected_pins),
            ) if name.is_lang_root_type(
                self.lang(),
                baml_base::LangPackage::Reflect,
                "AnyFunction",
            ) =>
            {
                let mut ok = true;
                for (pin, expected_pin) in expected_pins {
                    let Some(actual_pin) = (match pin.as_str() {
                        "Returns" => Some(actual_ret),
                        "Throws" => Some(actual_throws),
                        _ => None,
                    }) else {
                        continue;
                    };
                    ok &= self.sub(actual_pin, expected_pin);
                }
                ok
            }
            _ => self.sub_residue(&actual, &expected),
        }
    }

    /// The pair no structural arm decided: ground on both sides, one
    /// oracle verdict; otherwise the deferred residue, an Implements goal
    /// for an interface expectation, or invariant identity for a
    /// same-interface pair.
    pub(super) fn sub_residue(&mut self, actual: &Ty, expected: &Ty) -> bool {
        // Ground on both sides: one oracle verdict. Otherwise the
        // pair is the deferred residue.
        let actual = self.table.resolve_completely(actual);
        let expected = self.table.resolve_completely(expected);
        if !actual.has_infer() && !expected.has_infer() {
            self.cached_subtype(&actual, &expected)
        } else {
            // A SAME-INTERFACE pair with variables: identity is
            // INVARIANT (args positional, pins by name) - rustc
            // unifies `dyn Trait<X>` against `Trait<?R>`
            // directly. Requires-closure upcasts between
            // DIFFERENT interfaces keep the oracle/obligation
            // road; a requested pin the actual side lacks falls
            // through (the fill-at-reference default is the
            // oracle's business).
            if let (
                InferTy::Interface(a_name, a_args, a_pins),
                InferTy::Interface(b_name, b_args, b_pins),
            ) = (actual.kind(), expected.kind())
                && a_name == b_name
                && a_args.len() == b_args.len()
                && (a_name.is_lang_root_type(
                    self.lang(),
                    baml_base::LangPackage::Reflect,
                    "AnyFunction",
                ) || b_pins
                    .iter()
                    .all(|(pin, _)| a_pins.iter().any(|(a_pin, _)| a_pin == pin)))
            {
                let arg_pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                // An `AnyFunction` pin the actual side leaves unwritten
                // reads as its declared `unknown` default (BEP-062), so
                // a bare value binds the expectation's pin variables to
                // `unknown` instead of stranding them.
                let pin_pairs: Vec<(Ty, Ty)> = b_pins
                    .iter()
                    .map(
                        |(pin, b_ty)| match a_pins.iter().find(|(a_pin, _)| a_pin == pin) {
                            Some((_, a_ty)) => (a_ty.clone(), b_ty.clone()),
                            None => (Ty::intern(InferTy::Unknown), b_ty.clone()),
                        },
                    )
                    .collect();
                let mut ok = true;
                for (a, b) in arg_pairs.into_iter().chain(pin_pairs) {
                    ok &= self.eq_piece(&a, &b);
                }
                return ok;
            }
            // An interface EXPECTATION in a var-carrying pair is
            // an Implements GOAL, not an inert pair: rustc
            // registers the trait obligation and confirmation
            // unifies, which both proves the goal and BINDS the
            // expectation's variables (`int[] <: Iterable<Item =
            // ?R>` confirms through the `T[]` impl, pinning `?R
            // := int`). Fulfillment handles ground goals, var
            // goals via selection, and ambiguity by stalling.
            if let InferTy::Interface(name, args, pins) = expected.kind()
                && !matches!(actual.kind(), InferTy::InferVar { .. })
                && let Some(anchor) = self.obligation_anchor
            {
                let interface = baml_type::interned::InferInterface::new(
                    name.clone(),
                    args.clone(),
                    pins.clone(),
                );
                // A union is a subtype of an existential iff ALL
                // members are (spec: Variance rule 2.1) - and
                // only concrete types implement, so the goal
                // decomposes per member before registration.
                let goals: Vec<Ty> = match actual.kind() {
                    InferTy::Union(members) => members.to_vec(),
                    _ => vec![actual],
                };
                for goal in goals {
                    self.register_obligation(obligations::Obligation::implements(
                        goal,
                        interface.clone(),
                        anchor,
                        obligations::GoalPurpose::Coercion,
                    ));
                }
                return true;
            }
            self.journals
                .deferred_subs
                .push((actual, expected, self.obligation_anchor));
            true
        }
    }

    /// Solves every ESTABLISHMENT variable inside `ty` to the top type -
    /// the commitment a ground `unknown` demand makes on an empty
    /// container literal's slots. Ordinary inference vars are untouched.
    pub(super) fn commit_establishments_to_unknown(&mut self, ty: &Ty) {
        if !ty.has_infer() {
            return;
        }
        let resolved = self.table.shallow_resolve(ty);
        if let InferTy::InferVar { var, .. } = resolved.kind() {
            if self
                .table
                .unsolved_policy(*var)
                .is_some_and(unify::VarPolicy::absorbs_unknown)
            {
                self.table.solve(*var, Ty::intern(InferTy::Unknown));
            }
            return;
        }
        let mut children = Vec::new();
        baml_type::interned::for_each_child(resolved.kind(), |child| children.push(child.clone()));
        for child in children {
            self.commit_establishments_to_unknown(&child);
        }
    }

    /// One invariant piece of a decayed Sub: SEMANTIC equality. A ground
    /// pair asks the canonical oracle (`equivalent` reduces projections,
    /// expands aliases, normalizes unions - `(C as I).Item` IS `int` when
    /// the impl binds it); a variable-carrying pair unifies through the
    /// table. Structural table unification on ground pairs was a real
    /// bug: it judged `(IntStore as Store).Item[] </: int[]` and recorded
    /// a mismatch whose two sides FINALIZE to the same type - the first
    /// catch of the error-channel contract.
    pub(super) fn eq_piece(&mut self, a: &Ty, b: &Ty) -> bool {
        let mut a = self.table.resolve_completely(a);
        let mut b = self.table.resolve_completely(b);
        if !a.has_infer() && !b.has_infer() {
            return self.cached_equivalent(&a, &b);
        }
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        if !bare_var(&a) && !bare_var(&b) {
            a = self.expand_generic_aliases_deep(&a, 16);
            b = self.expand_generic_aliases_deep(&b, 16);
        }
        // A projection whose base still carries variables cannot relate
        // structurally - rustc keeps the pair as a lazy `Projection`
        // predicate and discharges it once inference progresses. The
        // deferred `Sub` residue is that ledger here: both directions
        // (this is Eq), re-examined at finish after resolution.
        if a.has_projection() || b.has_projection() {
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        // A union against a NON-union has no unification arm, and it cannot
        // grow one: `A | B ≡ C` does not entail `A ≡ C` (`true | false` is
        // `bool`). While a member carries a variable the union is the
        // spelling `union_of` deferred, so the exact equality is not yet
        // decidable — `[f(), g()]` joins two open members that resolution
        // makes identical. What IS entailed is CONTAINMENT of every member,
        // so relate those: that lands the bounds a demand point later needs
        // (`?T` of `f<T>()` reaching the other side's slot), without guessing
        // the equality. The pair itself defers both directions, and the
        // finish drain judges it against the canonical spelling.
        // Union-against-union keeps unifying positionally, which is what
        // determines a `T?` target's slot. A union against a BARE variable
        // is no such pair: equality entails exactly that the variable is the
        // union, so it unifies - rustc equates an invariant argument the
        // moment it relates (`Box<int | string> <: Box<?O>` solves `?O`
        // there, not at the fixpoint).
        let union_members = |ty: &Ty| match ty.kind() {
            InferTy::Union(members) => Some(members.to_vec()),
            _ => None,
        };
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        let one_sided = match (union_members(&a), union_members(&b)) {
            (Some(members), None) if !bare_var(&b) => Some((members, b.clone())),
            (None, Some(members)) if !bare_var(&a) => Some((members, a.clone())),
            _ => None,
        };
        if let Some((members, other)) = one_sided {
            for member in members {
                // Report-only: the deferred pair below is the judge, so a
                // failure here follows the anchorless-drop rule.
                let _ = self.sub(&member, &other);
            }
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        match self.table.unify(&a, &b) {
            Ok(()) => true,
            Err(unify::UnifyError {
                left,
                right,
                escaped: Some(param),
            }) => {
                // The variable side is `left` (the table's `bind` reports
                // the variable first); it takes the `Error` fill so the
                // failure does not cascade into an unresolved-type report.
                if let Some(at) = self.obligation_anchor {
                    self.report_scoped_type_escape(at, &param, &right, ScopedTypeEscapeKind::Value);
                }
                if let InferTy::InferVar { var, .. } = left.kind() {
                    self.refuse_with_error_fill(*var);
                }
                false
            }
            Err(unify::UnifyError { escaped: None, .. }) => false,
        }
    }

    /// rustc's universe check at a bound's deposit point: a variable minted
    /// outside a block may not be solved to a type mentioning a binding the
    /// block introduced (an outer `let xs = []` must not become `T[]`
    /// through a `push` inside the block). Reported at the current anchor
    /// (E0172); the variable takes the `Error` fill so the failure does not
    /// cascade into an unresolved-type report.
    pub(super) fn reject_scoped_escape_into_var(
        &mut self,
        var: baml_type::interned::InferVar,
        ty: &Ty,
    ) -> bool {
        let Some(param) = self.table.escaping_scoped_param(var, ty) else {
            return false;
        };
        match self.obligation_anchor {
            Some(at) => {
                self.report_scoped_type_escape(at, &param, ty, ScopedTypeEscapeKind::Inferred);
            }
            // Reached from a road with no anchor (a pattern walk, a bound
            // replay): the block that binds the parameter reports it when
            // it closes rather than filling `Error` in silence.
            None => self.journals.anchorless_escapes.push((param, ty.clone())),
        }
        self.refuse_with_error_fill(var);
        true
    }

    pub(super) fn cached_equivalent(&self, a: &Ty, b: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(a), ClosedTy::try_from(b)) {
            (Ok(a), Ok(b)) => self.canonical_cache.equivalent(&a, &b, &self.facts),
            // An OPEN operand: only shallow identity decides before
            // resolution — fail closed (a mismatch recorded mid-flight is
            // re-judged at finish on the finalized types).
            _ => a == b,
        }
    }

    pub(super) fn cached_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(sub), ClosedTy::try_from(sup)) {
            (Ok(sub), Ok(sup)) => self.canonical_cache.is_subtype(&sub, &sup, &self.facts),
            _ => sub == sup,
        }
    }

    /// A PROVABLE subtype verdict: ground on both sides and confirmed by this
    /// inference body's paired facts and canonical cache. Rigid or unresolved
    /// pairs are not provable, the conservative direction for coverage and
    /// claiming.
    pub(super) fn provable_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        if sub == sup {
            return true;
        }
        if sub.has_error() || sup.has_error() {
            return false;
        }
        let (Ok(sub), Ok(sup)) = (
            baml_type::interned::ClosedTy::try_from(sub),
            baml_type::interned::ClosedTy::try_from(sup),
        ) else {
            // Unresolved pairs are not provable — the conservative
            // direction for coverage and claiming.
            return false;
        };
        // Rigid variables go to the oracle too: its typevar arms are already
        // conservative (`T <: T`, `T <: unknown`, `never <: T` prove; a rigid
        // against an unrelated concrete does not - which is exactly the B-633
        // rule). The corpus pins the case this matters for: a synthetic effect
        // var IS covered by `throws unknown`.
        self.canonical_cache.is_subtype(&sub, &sup, &self.facts)
    }

    /// A union of members that may still contain inference variables. The
    /// canonical algebra consults the semantic oracle and REQUIRES
    /// var-free input (the normalizer's invariant), so a var-containing
    /// join stays syntactic until resolution - the S13 finalize pass
    /// re-canonicalizes once every variable is solved or ruled an error.
    pub(super) fn union_of(&mut self, members: &[Ty]) -> Ty {
        union_of_tys(&self.facts, members)
    }

    /// The control-flow join: a canonical union that PRESERVES literal
    /// freshness across the round-trip (the canonical algebra erases
    /// freshness as identity-irrelevant, but widening at the eventual
    /// binding site still needs it: `if c { 1 } else { 2 }` is the fresh
    /// `1 | 2`, widening to `int` at a binding - while `true | false`
    /// collapses to `bool` here, where freshness no longer matters).
    pub(super) fn join(&mut self, members: &[Ty]) -> Ty {
        // Collect literal witnesses by freshness (top-level members and
        // one union layer - the shapes arm joins produce). A value with
        // a RIGID witness stays rigid: TS's union-widening rule (a
        // union widens only when ALL constituents are widening
        // literals), and the same non-widening-witness preference
        // `try_solve_bounded_var` applies - one merge policy, two
        // sites.
        let mut fresh: Vec<Ty> = Vec::new();
        let mut regular: Vec<Ty> = Vec::new();
        let mut collect = |ty: &Ty| {
            if ty.is_fresh_literal() {
                fresh.push(ty.with_freshness(Freshness::Regular));
            } else {
                regular.push(ty.clone());
            }
        };
        for member in members {
            match member.kind() {
                InferTy::Union(inner) => inner.iter().for_each(&mut collect),
                _ => collect(member),
            }
        }
        let joined = self.union_of(members);
        if fresh.is_empty() {
            return joined;
        }
        let remark = |ty: &Ty| -> Ty {
            if fresh.contains(ty) && !regular.contains(ty) {
                ty.with_freshness(Freshness::Fresh)
            } else {
                ty.clone()
            }
        };
        match joined.kind() {
            InferTy::Union(joined_members) => {
                Ty::intern(InferTy::Union(joined_members.iter().map(remark).collect()))
            }
            _ => remark(&joined),
        }
    }

    pub(super) fn join_return_candidates(&mut self, candidates: &[Ty]) -> Ty {
        let mut candidates = candidates
            .iter()
            .filter(|candidate| !matches!(candidate.kind(), InferTy::Never));
        let Some(first) = candidates.next() else {
            return Ty::never();
        };
        let rest: Vec<_> = candidates.collect();
        if rest.iter().all(|candidate| *candidate == first) {
            return first.clone();
        }
        let mut members = Vec::with_capacity(rest.len() + 1);
        members.push(first.clone());
        members.extend(rest.into_iter().cloned());
        self.join(&members)
    }

    /// Fresh literals widen to their base (a primitive, or the enum of a
    /// variant) at binding sites and joins; a union of fresh literals widens member-wise and
    /// re-canonicalizes (`1 | 2` at a binding is `int`).
    pub(super) fn widen_fresh(&mut self, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Union(members) if members.iter().any(Ty::is_fresh_literal) => {
                let widened: Vec<Ty> = members.iter().map(widen_fresh_literal).collect();
                self.union_of(&widened)
            }
            _ => widen_fresh_literal(ty),
        }
    }
}
