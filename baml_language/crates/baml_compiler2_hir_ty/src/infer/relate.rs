//! Relating types: `sub`, `eq_piece`, unions and joins.

use baml_type::normalize::{FunctionInterfaceKind, function_interface_kind_decl};

use super::{
    ClosedTy, ExprId, Freshness, InferInterface, InferTy, InferenceContext, ScopedTypeEscapeKind,
    Ty, function_param_pairs, obligations, unify, union_of_tys, widen_fresh_literal,
};

fn is_infer_var(ty: &Ty) -> bool {
    matches!(ty.kind(), InferTy::InferVar { .. })
}

/// Whether `source` and `target` share a head CONSTRUCTOR: the gate for
/// relating a value to one structured member of a union target. Functions
/// and interfaces need only the shape that lets [`InferenceContext::sub`]
/// relate them piecewise; whether the pieces fit is its verdict.
fn same_head_constructor(source: &Ty, target: &Ty) -> bool {
    match (source.kind(), target.kind()) {
        (InferTy::Interface(a, a_args, _), InferTy::Interface(b, b_args, _)) => {
            a == b && a_args.len() == b_args.len()
        }
        (
            InferTy::Function {
                kind: a_kind,
                params: a_params,
                lends: a_lends,
                ..
            },
            InferTy::Function {
                kind: b_kind,
                params: b_params,
                lends: b_lends,
                ..
            },
        ) => {
            a_kind <= b_kind
                && a_lends == b_lends
                && function_param_pairs(a_params, b_params).is_some()
        }
        _ => unify::invariant_child_pairs(source, target).is_some(),
    }
}

/// The members of a union, or the type itself.
pub(super) fn top_members(ty: &Ty) -> &[Ty] {
    match ty.kind() {
        InferTy::Union(members) => members,
        _ => std::slice::from_ref(ty),
    }
}

/// The one candidate that shares `source`'s head constructor. Several are
/// ambiguous, and a relation must not guess between them.
fn unique_home(source: &Ty, candidates: impl Iterator<Item = Ty>) -> Option<Ty> {
    only(candidates.filter(|candidate| same_head_constructor(source, candidate)))
}

/// What `items` yields when that is exactly one thing.
fn only<T>(mut items: impl Iterator<Item = T>) -> Option<T> {
    let item = items.next()?;
    items.next().is_none().then_some(item)
}

impl InferenceContext<'_> {
    /// `Sub(actual, expected)`, discharged eagerly: invariant same-heads
    /// decay to `Eq`; function types relate contra/co; var-headed pairs
    /// deposit bounds; ground pairs ask the canonical oracle; the
    /// irreducible residue defers to finish. Returns `false` on a DEFINITE
    /// mismatch (callers record it); undecided is `true`.
    pub(super) fn sub(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let actual = self.table.shallow_resolve(actual);
        let expected = self.table.shallow_resolve(expected);
        let (mut actual, mut expected) = (
            self.normalized_operand(&actual, &expected),
            self.normalized_operand(&expected, &actual),
        );
        // Interned identity first: it is a pointer compare, and re-spelling a
        // union is a deep walk. Only a pair that is NOT already identical can
        // need the canonical spelling.
        if actual == expected {
            return true;
        }
        // The sentinel relates to everything, and the open classes on the
        // other side are tainted by it: the evidence that would have
        // determined them was the error (`InferenceTable::taint_vars_in`).
        if actual.has_error() {
            self.table.taint_vars_in(&expected);
            return true;
        }
        if expected.has_error() {
            self.table.taint_vars_in(&actual);
            return true;
        }
        // Relate through the canonical spelling of a union whose members
        // resolution has since ground out (see `deduped_unions`). In a ground
        // pair only a union HEAD can matter, since it picks the arm below: the
        // oracle canonicalizes the nested ones itself.
        let open = actual.has_infer() || expected.has_infer();
        let respell = |ty: &Ty| {
            if open {
                ty.has_union()
            } else {
                matches!(ty.kind(), InferTy::Union(..))
            }
        };
        if respell(&actual) {
            actual = self.deduped_unions(&actual);
        }
        if respell(&expected) {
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
        if matches!(expected.kind(), InferTy::Unknown) && !is_infer_var(&actual) {
            self.commit_establishments_to_unknown(&actual);
            return true;
        }
        match (actual.kind(), expected.kind()) {
            // A variable flowing into a context: upper bound. A value
            // flowing into a variable: lower bound. (Var-var records on
            // both sides; resolution sees through whichever solves first.)
            (InferTy::InferVar { var: a, .. }, InferTy::InferVar { var: b, .. }) => {
                self.deposit_upper(*a, &expected) && self.deposit_lower(*b, &actual)
            }
            (InferTy::InferVar { var, .. }, _) => self.deposit_upper(*var, &expected),
            (_, InferTy::InferVar { var, .. }) => self.deposit_lower(*var, &actual),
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
                let mut ok = true;
                for member in members {
                    ok &= self.sub(member, &expected);
                }
                ok
            }
            (_, InferTy::Union(members)) if expected.has_infer() => {
                self.sub_into_open_union(&actual, &expected, members)
            }
            // A var-carrying value flowing into a GROUND union can use a
            // single structurally compatible arm as context. This is the
            // optional-callback case: a function can only inhabit the
            // function arm of `Callback | null`, so that arm may determine
            // its generic slots. Multiple compatible arms remain ambiguous
            // and stay deferred (`Fn<int> | Fn<string>` must not guess).
            (_, InferTy::Union(members)) if actual.has_infer() => {
                let arms = members.iter().map(|member| self.expand_alias_ty(member));
                if let Some(arm) = unique_home(&actual, arms) {
                    return self.sub(&actual, &arm);
                }
                self.defer_sub(&actual, &expected);
                true
            }
            // Function types: `a_kind <= b_kind`, `a_lends == b_lends`,
            // `Mut` params invariant (`eq_piece`), non-`Mut` params contravariant,
            // `lends mut` return invariant else covariant, throws covariant.
            (
                InferTy::Function {
                    kind: a_kind,
                    params: a_params,
                    ret: a_ret,
                    lends: a_lends,
                    throws: a_throws,
                },
                InferTy::Function {
                    kind: b_kind,
                    params: b_params,
                    ret: b_ret,
                    lends: b_lends,
                    throws: b_throws,
                },
            ) => {
                if a_kind > b_kind || a_lends != b_lends {
                    return false;
                }
                let Some(param_pairs) = function_param_pairs(a_params, b_params) else {
                    return self.sub_residue(&actual, &expected);
                };
                let mut ok = true;
                for (b, a, ownership) in param_pairs {
                    if ownership == baml_type::ParamOwnership::Mut {
                        ok &= self.eq_piece(&b, &a);
                    } else {
                        ok &= self.sub(&b, &a);
                    }
                }
                if a_lends.as_ref().is_some_and(|l| l.ret_mut) {
                    ok &= self.eq_piece(a_ret, b_ret);
                } else {
                    ok &= self.sub(a_ret, b_ret);
                }
                ok &= self.sub(a_throws, b_throws);
                ok
            }
            // `reflect.AnyFunction` / `SharedFunction` / `MutFunction` / `OnceFunction`
            // are compiler-derived for concrete function values, with covariant
            // `Returns` / `Throws` pins.
            (
                InferTy::Function {
                    kind: actual_kind,
                    ret: actual_ret,
                    throws: actual_throws,
                    ..
                },
                InferTy::Interface(name, _, expected_pins),
            ) if function_interface_kind_decl(self.lang(), name).is_some() => {
                let expected_kind =
                    function_interface_kind_decl(self.lang(), name).expect("checked above");
                if matches!(expected_kind, FunctionInterfaceKind::Exact(ek) if *actual_kind != ek) {
                    return false;
                }
                let mut ok = true;
                for (pin, expected_pin) in expected_pins {
                    let actual_pin = match pin.as_str() {
                        "Returns" => actual_ret,
                        "Throws" => actual_throws,
                        _ => continue,
                    };
                    ok &= self.sub(actual_pin, expected_pin);
                }
                ok
            }
            // Function-interface subtyping:
            // `SharedFunction` / `MutFunction` / `OnceFunction` each `<: AnyFunction`
            // (and `<:` themselves) with covariant pins, and are pairwise disjoint.
            (InferTy::Interface(a_name, _, a_pins), InferTy::Interface(b_name, _, b_pins))
                if function_interface_kind_decl(self.lang(), a_name).is_some()
                    && function_interface_kind_decl(self.lang(), b_name).is_some() =>
            {
                let a_k = function_interface_kind_decl(self.lang(), a_name).expect("checked above");
                let b_k = function_interface_kind_decl(self.lang(), b_name).expect("checked above");
                if !(b_k == FunctionInterfaceKind::Any || a_k == b_k) {
                    return false;
                }
                let unwritten = Ty::intern(InferTy::Unknown);
                let mut ok = true;
                for (pin, b_pin) in b_pins {
                    let a_pin = a_pins
                        .iter()
                        .find_map(|(name, ty)| (name == pin).then_some(ty))
                        .unwrap_or(&unwritten);
                    ok &= self.sub(a_pin, b_pin);
                }
                ok
            }
            _ => {
                // Invariant constructors: Sub decays to Eq of the pieces.
                let Some(pairs) = unify::invariant_child_pairs(&actual, &expected) else {
                    return self.sub_residue(&actual, &expected);
                };
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
        }
    }

    /// One side of a `Sub` pair, spelled so that structure can relate.
    fn normalized_operand(&self, ty: &Ty, other: &Ty) -> Ty {
        let ty = match (ty.kind(), other.kind()) {
            // An alias is the type it names, so it unfolds where the
            // structural rules must see through it: against a function type
            // (`let f: StringCallback = identity`), and in a pair with
            // variables to infer. A bare variable opposite keeps the alias
            // name as its bound, and a ground pair keeps it for diagnostics.
            (InferTy::TypeAlias(..), against)
                if matches!(against, InferTy::Function { .. })
                    || !is_infer_var(other) && (ty.has_infer() || other.has_infer()) =>
            {
                self.expand_alias_ty(ty)
            }
            _ => ty.clone(),
        };
        // Normalize-then-relate (rustc's FnCtxt normalize-before-unify): a
        // GROUND projection the oracle can already determine reduces before
        // the pair is related, so `(Iterator<Item = int> as Iterable).Item[]`
        // meets `int[]`. VAR-CARRYING projections must not enter the
        // reduction (the oracle speaks the plain algebra, whose conversion
        // erases inference vars); they relate as lazy predicates through the
        // deferred residue (`eq_piece`).
        if ty.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&ty)
        {
            return self.reduce_projections(&closed).into_ty();
        }
        ty
    }

    /// Records `ty` as a context `var` flows into; `false` when a
    /// block-scoped parameter would escape through it.
    fn deposit_upper(&mut self, var: baml_type::interned::InferVar, ty: &Ty) -> bool {
        if self.reject_scoped_escape_into_var(var, ty) {
            return false;
        }
        self.table
            .add_upper_bound(var, ty.clone(), self.obligation_anchor);
        true
    }

    /// Records `ty` as a value flowing into `var`; `false` when a
    /// block-scoped parameter would escape through it.
    fn deposit_lower(&mut self, var: baml_type::interned::InferVar, ty: &Ty) -> bool {
        if self.reject_scoped_escape_into_var(var, ty) {
            return false;
        }
        self.table
            .add_lower_bound(var, ty.clone(), self.obligation_anchor);
        true
    }

    /// Leaves a pair that cannot be decided yet to the finish fixpoint.
    fn defer_sub(&mut self, actual: &Ty, expected: &Ty) {
        self.journals.deferred_subs.push((
            actual.clone(),
            expected.clone(),
            self.obligation_anchor,
        ));
    }

    /// [`Self::defer_sub`] for an equality: both directions.
    fn defer_eq(&mut self, a: &Ty, b: &Ty) {
        self.defer_sub(a, b);
        self.defer_sub(b, a);
    }

    /// A var-carrying union TARGET: TypeScript's `inferToMultipleTypes`, the
    /// union-position inference rule (`int | null <: ?R | null` must conclude
    /// `?R := int`; BAML's `R?` is a bare union, so no constructor exists for
    /// plain unification to match on). Source constituents the target already
    /// admits drop; then:
    /// - exactly ONE naked variable in the target takes the whole remaining
    ///   source as a lower bound (the ordinary var arm);
    /// - no naked variable, and a structurally-matching target constituent
    ///   for each remaining member that is the only one and no other
    ///   member's: each relates to its own (`int[] <: ?R[] | null` solves
    ///   through the list pair);
    /// - anything else - several naked variables, no unique home - defers.
    ///   Forced answers only; TS likewise refuses to partition a source
    ///   across several naked variables.
    fn sub_into_open_union(&mut self, actual: &Ty, expected: &Ty, members: &[Ty]) -> bool {
        let sources = top_members(actual);
        let (naked, targets): (Vec<Ty>, Vec<Ty>) = members.iter().cloned().partition(is_infer_var);
        if naked.is_empty() {
            let (open, closed): (Vec<Ty>, Vec<Ty>) =
                targets.iter().cloned().partition(Ty::has_infer);
            let mut closed_union: Option<Ty> = None;
            let remainder: Vec<&Ty> = sources
                .iter()
                .filter(|source| {
                    if targets.contains(source) {
                        return false;
                    }
                    if source.has_infer() {
                        return true;
                    }
                    if closed
                        .iter()
                        .any(|target| self.cached_subtype(source, target))
                    {
                        return false;
                    }
                    closed.len() < 2
                        || !self.cached_subtype(
                            source,
                            closed_union.get_or_insert_with(|| self.union_of(&closed)),
                        )
                })
                .collect();
            // Each remaining member has one place to go, and no other member
            // goes there. Members that share a home wait: only one of them
            // may decide its variables, and nothing says which.
            let homes: Option<Vec<(Ty, Ty)>> = remainder
                .into_iter()
                .map(|source| {
                    let source = self.expand_alias_ty(source);
                    let targets = open.iter().map(|target| self.expand_alias_ty(target));
                    let home = unique_home(&source, targets)?;
                    Some((source, home))
                })
                .collect();
            if let Some(homes) = homes
                && homes
                    .iter()
                    .enumerate()
                    .all(|(i, (_, home))| homes[..i].iter().all(|(_, taken)| taken != home))
            {
                let mut ok = true;
                for (source, home) in &homes {
                    ok &= self.sub(source, home);
                }
                return ok;
            }
        } else {
            // The variable would swallow a constituent the target only
            // spells differently, so these match through aliases.
            let expanded_targets: Vec<Ty> = targets
                .iter()
                .map(|target| self.expand_alias_ty(target))
                .collect();
            let remainder: Vec<Ty> = sources
                .iter()
                .filter(|source| {
                    !targets.contains(source)
                        && !expanded_targets.contains(&self.expand_alias_ty(source))
                })
                .cloned()
                .collect();
            if remainder.is_empty() {
                return true;
            }
            if let [var] = naked.as_slice() {
                // `join`, not `union_of`: the remainder flows on as a
                // LOWER BOUND, and the canonical algebra would erase
                // literal freshness - `fmu_pick(7, 0)` must leave
                // `?R`'s lowers fresh so they widen and agree.
                let source = self.join(&remainder);
                return self.sub(&source, var);
            }
        }
        self.defer_sub(actual, expected);
        true
    }

    /// The pair no structural arm decided: ground on both sides, one
    /// oracle verdict; otherwise invariant identity for a same-interface
    /// pair, an Implements goal for an interface expectation, or the
    /// deferred residue.
    fn sub_residue(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let actual = self.table.resolve_completely(actual);
        let expected = self.table.resolve_completely(expected);
        if !actual.has_infer() && !expected.has_infer() {
            return self.cached_subtype(&actual, &expected);
        }
        // A SAME-INTERFACE pair with variables: identity is INVARIANT (args
        // positional, pins by name) - rustc unifies `dyn Trait<X>` against
        // `Trait<?R>` directly. Requires-closure upcasts between DIFFERENT
        // interfaces keep the oracle/obligation road; a requested pin the
        // actual side lacks falls through (the fill-at-reference default is
        // the oracle's business).
        if let (
            InferTy::Interface(a_name, a_args, a_pins),
            InferTy::Interface(b_name, b_args, b_pins),
        ) = (actual.kind(), expected.kind())
            && a_name == b_name
            && a_args.len() == b_args.len()
        {
            let written = |pin: &baml_type::Name| {
                a_pins
                    .iter()
                    .find_map(|(a_pin, ty)| (a_pin == pin).then_some(ty))
            };
            if b_pins.iter().all(|(pin, _)| written(pin).is_some()) {
                let mut ok = true;
                for (a, b) in a_args.iter().zip(b_args) {
                    ok &= self.eq_piece(a, b);
                }
                for (pin, b) in b_pins {
                    if let Some(a) = written(pin) {
                        ok &= self.eq_piece(a, b);
                    }
                }
                return ok;
            }
        }
        // An interface EXPECTATION in a var-carrying pair is an Implements
        // GOAL, not an inert pair: rustc registers the trait obligation and
        // confirmation unifies, which both proves the goal and BINDS the
        // expectation's variables (`int[] <: Iterable<Item = ?R>` confirms
        // through the `T[]` impl, pinning `?R := int`). Fulfillment handles
        // ground goals, var goals via selection, and ambiguity by stalling.
        if let Some(interface) = InferInterface::of_ty(&expected)
            && let Some(anchor) = self.obligation_anchor
        {
            // A union is a subtype of an existential iff ALL members are
            // (spec: Variance rule 2.1) - and only concrete types implement,
            // so the goal decomposes per member before registration.
            for goal in top_members(&actual) {
                self.register_obligation(obligations::Obligation::implements(
                    goal.clone(),
                    interface.clone(),
                    anchor,
                    obligations::GoalPurpose::Coercion,
                ));
            }
            return true;
        }
        self.defer_sub(&actual, &expected);
        true
    }

    /// Solves every ESTABLISHMENT variable inside `ty` to the top type -
    /// the commitment a ground `unknown` demand makes on an empty
    /// container literal's slots. Ordinary inference vars are untouched.
    fn commit_establishments_to_unknown(&mut self, ty: &Ty) {
        for root in self.table.open_roots_in(ty) {
            if self
                .table
                .unsolved_policy(root)
                .is_some_and(unify::VarPolicy::absorbs_unknown)
            {
                self.table.solve(root, Ty::intern(InferTy::Unknown));
            }
        }
    }

    /// One invariant piece of a decayed Sub: SEMANTIC equality. A ground
    /// pair asks the canonical oracle (`equivalent` reduces projections,
    /// expands aliases, normalizes unions - `(C as I).Item` IS `int` when
    /// the impl binds it), since a structural verdict on it could record a
    /// mismatch whose two sides finalize to the same type. A pair carrying
    /// variables descends, so that every ground piece in it gets the same
    /// verdict, down to the variables the table solves.
    pub(super) fn eq_piece(&mut self, a: &Ty, b: &Ty) -> bool {
        let mut a = self.table.resolve_completely(a);
        let mut b = self.table.resolve_completely(b);
        if !a.has_infer() && !b.has_infer() {
            return self.cached_equivalent(&a, &b);
        }
        if !is_infer_var(&a) && !is_infer_var(&b) {
            a = self.expand_alias_ty(&a);
            b = self.expand_alias_ty(&b);
            if let Some(pairs) = unify::equal_child_pairs(&a, &b) {
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                return ok;
            }
        }
        // A projection whose base still carries variables cannot relate
        // structurally - rustc keeps the pair as a lazy `Projection`
        // predicate and discharges it once inference progresses. The
        // deferred `Sub` residue is that ledger here, re-examined at finish
        // after resolution.
        if a.has_projection() || b.has_projection() {
            self.defer_eq(&a, &b);
            return true;
        }
        // A union against a BARE variable falls through: equality entails
        // exactly that the variable is the union, so it unifies - rustc
        // equates an invariant argument the moment it relates
        // (`Box<int | string> <: Box<?O>` solves `?O` there, not at the
        // fixpoint).
        let is_union = |ty: &Ty| matches!(ty.kind(), InferTy::Union(_));
        if (is_union(&a) || is_union(&b)) && !is_infer_var(&a) && !is_infer_var(&b) {
            return self.eq_unions(&a, &b);
        }
        let Err(error) = self.table.unify(&a, &b) else {
            return true;
        };
        if let Some(param) = &error.escaped {
            // The variable side is `left` (the table's `bind` reports the
            // variable first); it takes the `Error` fill so the failure does
            // not cascade into an unresolved-type report.
            if let Some(at) = self.obligation_anchor {
                self.report_scoped_type_escape(
                    at,
                    param,
                    &error.right,
                    ScopedTypeEscapeKind::Value,
                );
            }
            if let InferTy::InferVar { var, .. } = error.left.kind() {
                self.refuse_with_error_fill(*var);
            }
        }
        false
    }

    /// [`Self::eq_piece`] for a pair with a union on either side. A union is
    /// a set, so the members both sides have are out of the question, and
    /// each remaining one pairs with the other side's: with its only fit where
    /// it is that one's only fit too, else by position (which determines the
    /// slot of a `T?`).
    ///
    /// Sides of unequal size have no pairing, and cannot grow one:
    /// `A | B ≡ C` does not entail `A ≡ C` (`true | false` is `bool`). While
    /// a member carries a variable the union is the spelling `union_of`
    /// deferred, so the equality is not yet decidable - `[f(), g()]` joins
    /// two open members that resolution makes identical. What IS entailed is
    /// CONTAINMENT of every member, so relate those: that lands the bounds a
    /// demand point later needs (`?T` of `f<T>()` reaching the other side's
    /// slot), without guessing the equality. The pair itself defers both
    /// directions, and the finish drain judges it against the canonical
    /// spelling.
    fn eq_unions(&mut self, a: &Ty, b: &Ty) -> bool {
        // An alias of a union stands for the members it names.
        let flat = |ty: &Ty| -> Vec<Ty> {
            top_members(ty)
                .iter()
                .flat_map(|member| top_members(&self.expand_alias_ty(member)).to_vec())
                .collect()
        };
        let (a_flat, b_flat) = (flat(a), flat(b));
        let (mut a_rest, mut b_rest) = self.unshared_members(&a_flat, &b_flat);
        if a_rest.len() != b_rest.len() {
            // Report-only: the deferred pair is the judge, so a failure here
            // follows the anchorless-drop rule.
            let (a, b) = (self.union_of(&a_flat), self.union_of(&b_flat));
            for member in &a_rest {
                let _ = self.sub(member, &b);
            }
            for member in &b_rest {
                let _ = self.sub(member, &a);
            }
            self.defer_eq(&a, &b);
            return true;
        }
        let forced: Vec<(Ty, Ty)> = a_rest
            .iter()
            .filter_map(|member| {
                let home = only(b_rest.iter().filter(|home| self.may_equal(member, home)))?;
                only(a_rest.iter().filter(|other| self.may_equal(other, home)))?;
                Some((member.clone(), home.clone()))
            })
            .collect();
        a_rest.retain(|member| forced.iter().all(|(paired, _)| paired != member));
        b_rest.retain(|member| forced.iter().all(|(_, paired)| paired != member));
        let mut ok = true;
        for (member, home) in forced.into_iter().chain(a_rest.into_iter().zip(b_rest)) {
            ok &= self.eq_piece(&member, &home);
        }
        ok
    }

    /// The members of each side the other side has none equivalent to.
    fn unshared_members(&self, a: &[Ty], b: &[Ty]) -> (Vec<Ty>, Vec<Ty>) {
        let unshared = |members: &[Ty], others: &[Ty]| -> Vec<Ty> {
            members
                .iter()
                .filter(|member| {
                    !others
                        .iter()
                        .any(|other| self.cached_equivalent(member, other))
                })
                .cloned()
                .collect()
        };
        (unshared(a, b), unshared(b, a))
    }

    /// Whether two types share a constructor and no decided piece of them
    /// differs, so that solving the open ones may make them equal.
    fn may_equal(&self, a: &Ty, b: &Ty) -> bool {
        unify::equal_child_pairs(&self.expand_alias_ty(a), &self.expand_alias_ty(b)).is_some_and(
            |pairs| {
                pairs
                    .iter()
                    .all(|(a, b)| a.has_infer() || b.has_infer() || self.cached_equivalent(a, b))
            },
        )
    }

    /// rustc's universe check at a bound's deposit point: a variable minted
    /// outside a block may not be solved to a type mentioning a binding the
    /// block introduced (an outer `let xs = []` must not become `T[]`
    /// through a `push` inside the block). Reported at the current anchor
    /// (E0172); the variable takes the `Error` fill so the failure does not
    /// cascade into an unresolved-type report.
    fn reject_scoped_escape_into_var(
        &mut self,
        var: baml_type::interned::InferVar,
        ty: &Ty,
    ) -> bool {
        let Some(param) = self.table.escaping_scoped_param(var, ty) else {
            return false;
        };
        self.refuse_scoped_escape(var, param, ty, self.obligation_anchor);
        true
    }

    /// Reports `ty` carrying `param` out of its block into `var`'s class,
    /// and fills the class with `Error`.
    pub(super) fn refuse_scoped_escape(
        &mut self,
        var: baml_type::interned::InferVar,
        param: baml_type::ParamTy,
        ty: &Ty,
        anchor: Option<ExprId>,
    ) {
        match anchor {
            Some(at) => {
                self.report_scoped_type_escape(at, &param, ty, ScopedTypeEscapeKind::Inferred);
            }
            // Reached from a road with no anchor (a pattern walk, a bound
            // replay): the block that binds the parameter reports it when
            // it closes rather than filling `Error` in silence.
            None => self.journals.anchorless_escapes.push((param, ty.clone())),
        }
        self.refuse_with_error_fill(var);
    }

    pub(super) fn cached_equivalent(&self, a: &Ty, b: &Ty) -> bool {
        match (ClosedTy::try_from(a), ClosedTy::try_from(b)) {
            (Ok(a), Ok(b)) => self.canonical_cache.equivalent(&a, &b, &self.facts),
            // An OPEN operand: only shallow identity decides before
            // resolution — fail closed (a mismatch recorded mid-flight is
            // re-judged at finish on the finalized types).
            _ => a == b,
        }
    }

    pub(super) fn cached_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        if sub == sup {
            return true;
        }
        let (Ok(sub), Ok(sup)) = (ClosedTy::try_from(sub), ClosedTy::try_from(sup)) else {
            return false;
        };
        let pair = (sub, sup);
        if let Some(&verdict) = self.subtype_verdicts.borrow().get(&pair) {
            return verdict;
        }
        let verdict = self
            .canonical_cache
            .is_subtype(&pair.0, &pair.1, &self.facts);
        self.subtype_verdicts.borrow_mut().insert(pair, verdict);
        verdict
    }

    /// [`Self::cached_subtype`] as a PROOF, for coverage and claiming: the
    /// `Error` sentinel relates to everything but proves nothing. Rigid
    /// variables do go to the oracle, whose typevar arms are already
    /// conservative (`T <: T`, `T <: unknown`, `never <: T` prove; a rigid
    /// against an unrelated concrete does not - the B-633 rule).
    pub(super) fn provable_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        sub == sup || (!sub.has_error() && !sup.has_error() && self.cached_subtype(sub, sup))
    }

    /// A union of members that may still contain inference variables. The
    /// canonical algebra consults the semantic oracle and REQUIRES
    /// var-free input (the normalizer's invariant), so a var-containing
    /// join stays syntactic until resolution - the finalize pass
    /// re-canonicalizes once every variable is solved or ruled an error.
    pub(super) fn union_of(&self, members: &[Ty]) -> Ty {
        union_of_tys(&self.facts, members)
    }

    /// The control-flow join: a canonical union that PRESERVES literal
    /// freshness across the round-trip (the canonical algebra erases
    /// freshness as identity-irrelevant, but widening at the eventual
    /// binding site still needs it: `if c { 1 } else { 2 }` is the fresh
    /// `1 | 2`, widening to `int` at a binding - while `true | false`
    /// collapses to `bool` here, where freshness no longer matters).
    pub(super) fn join(&self, members: &[Ty]) -> Ty {
        // Collect literal witnesses by freshness (top-level members and
        // one union layer - the shapes arm joins produce). A value with
        // a RIGID witness stays rigid: TS's union-widening rule (a
        // union widens only when ALL constituents are widening
        // literals), and the same non-widening-witness preference
        // `lowers_join` applies - one merge policy, two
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
            top_members(member).iter().for_each(&mut collect);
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

    pub(super) fn join_return_candidates(&self, candidates: &[Ty]) -> Ty {
        let members: Vec<Ty> = candidates
            .iter()
            .filter(|candidate| !matches!(candidate.kind(), InferTy::Never))
            .cloned()
            .collect();
        match members.split_first() {
            None => Ty::never(),
            Some((first, rest)) if rest.iter().all(|candidate| candidate == first) => first.clone(),
            Some(_) => self.join(&members),
        }
    }

    /// `ty` with its literal members, fresh or not, widened to their bases,
    /// seen through an alias; `ty` itself when it has none.
    pub(super) fn widen_literals(&self, ty: &Ty) -> Ty {
        let expanded = self.expand_alias_ty(ty);
        let widened = self.widen_members(&expanded, Ty::widen_literal);
        if widened == expanded {
            ty.clone()
        } else {
            widened
        }
    }

    /// Fresh literals widen to their base (a primitive, or the enum of a
    /// variant) at binding sites and joins; a union of fresh literals widens
    /// member-wise and re-canonicalizes (`1 | 2` at a binding is `int`).
    pub(super) fn widen_fresh(&self, ty: &Ty) -> Ty {
        self.widen_members(ty, widen_fresh_literal)
    }

    fn widen_members(&self, ty: &Ty, widen: impl Fn(&Ty) -> Ty) -> Ty {
        let members = top_members(ty);
        let widened: Vec<Ty> = members.iter().map(widen).collect();
        if widened == members {
            ty.clone()
        } else {
            self.union_of(&widened)
        }
    }
}
