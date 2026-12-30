//! Solving bounded variables and deferred constraints at quiescence.

use super::*;

impl<'db> InferenceContext<'db> {
    /// The element a `for (let x in coll)` loop yields for a non-list
    /// collection: the projection `(coll as baml.iter.Iterable).Item`,
    /// so param-env bounds on a rigid `T` and `implements` blocks on
    /// classes both answer.
    ///
    /// The loop calls `iter` and `next`, so it throws what they throw: the
    /// projection `(coll as baml.iter.Iterable).Error`, recorded at the
    /// collection as a call records its callee's throws.
    pub(super) fn iteration_item(&mut self, collection: &Ty, at: ExprId) -> Ty {
        let Some(iterable_decl) =
            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable")
        else {
            return Ty::error();
        };
        let iterable =
            baml_type::interned::InferInterface::new(iterable_decl, Box::new([]), Box::new([]));
        let projection = |base: &Ty, member: &str| {
            Ty::intern(InferTy::AssociatedTypeProjection {
                base: base.clone(),
                interface: iterable.clone(),
                member: baml_type::Name::new(member),
            })
        };
        // As rustc's for-desugar is an `into_iter` CALL, the iterability
        // obligation registers against the collection: selection forces its
        // vars, and an unsatisfiable subject reports at the collection.
        self.register_obligation(obligations::Obligation::implements(
            collection.clone(),
            iterable.clone(),
            at,
            obligations::GoalPurpose::Coercion,
        ));
        let item = self.structurally_resolve(&projection(collection, "Item"));
        if item.has_projection() && !item.has_infer() {
            // Ground and irreducible. A collection that fails `Iterable` is
            // reported by the obligation, so its element is the error
            // sentinel and consumers stay quiet. One that satisfies the
            // bound keeps the projection AS the element (rustc's rigid
            // `<T as IntoIterator>::Item`): `lower_to_runtime` dispatches it
            // per receiver. An open collection is not judged here.
            let collection = self.table.resolve_completely(collection);
            if let Ok(collection) = ClosedTy::try_from(&collection) {
                let canonical = self.canonicalize_unions(&collection);
                if !self.cached_subtype(&canonical, &iterable.existential()) {
                    return Ty::error();
                }
            }
        }
        // A projection has one base. A loop over a union of collections runs
        // one member's `iter` and `next`, so it throws what any of them
        // throws: each member's own `Error`.
        for member in self.iterated_members(collection) {
            let error = self.structurally_resolve(&projection(&member, "Error"));
            self.record_throw(at, &error);
        }
        item
    }

    /// The collections a loop over `collection` may iterate: the members of
    /// a union, an alias of one expanded, else `collection` itself.
    pub(super) fn iterated_members(&mut self, collection: &Ty) -> Vec<Ty> {
        let resolved = self.table.resolve_completely(collection);
        let expanded = self.expand_alias_ty(&resolved);
        match expanded.kind() {
            InferTy::Union(members) => members
                .iter()
                .flat_map(|member| self.iterated_members(member))
                .collect(),
            _ => vec![resolved],
        }
    }

    /// Rebuilds `ty` with every union node in canonical form, bottom-up.
    /// Idempotent on already-canonical types; repairs the syntactic unions
    /// `union_of` built while a member still carried a variable.
    ///
    /// Presentation order: `null` moves LAST - the optional convention
    /// (`T?` reads `T | null`, the spec's own notation).
    pub(super) fn canonicalize_unions(&self, ty: &ClosedTy) -> ClosedTy {
        if !ty.as_ty().has_union() {
            return ty.clone();
        }
        if !matches!(ty.kind(), InferTy::Union(..)) {
            return ty.map_children(|child| self.canonicalize_unions(child));
        }
        let mut members: Vec<ClosedTy> = Vec::new();
        ty.for_each_child(|member| members.push(self.canonicalize_unions(member)));
        let canonical = if members.iter().any(|member| member.has_error()) {
            // Error-carrying unions clean up STRUCTURALLY only: the canonical
            // algebra treats the Error sentinel as compatible with
            // everything, so a container member like `!error[]` would MERGE
            // into `int[]` and vanish.
            let members: Vec<Ty> = members.into_iter().map(ClosedTy::into_ty).collect();
            syntactic_union(&members)
        } else {
            let joined = canonical_union_interned(&members, &self.facts);
            let InferTy::Union(members) = joined.kind() else {
                return joined;
            };
            let (mut ordered, nulls): (Vec<Ty>, Vec<Ty>) = members
                .iter()
                .cloned()
                .partition(|member| !matches!(member.kind(), InferTy::Null));
            ordered.extend(nulls);
            Ty::intern(InferTy::Union(ordered.into()))
        };
        ClosedTy::try_from(canonical)
            .unwrap_or_else(|_| unreachable!("a union of closed members is closed"))
    }

    /// Derives solutions from accumulated bounds, iterating because one
    /// resolution can make another class's bounds ground. Returns whether
    /// anything solved.
    pub(super) fn resolve_bounded_vars(&mut self, tier: SolveTier) -> bool {
        let mut any = false;
        loop {
            let mut progressed = false;
            for (var, bounds) in self.table.unsolved_bounded_vars() {
                if self.try_solve_bounded_var_at(var, &bounds, tier) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
            any = true;
        }
        any
    }

    /// One bounded class's resolution step at a demand point, which commits
    /// from whatever has accumulated. Returns whether the class was solved
    /// (or aliased).
    pub(super) fn try_solve_bounded_var(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        self.try_solve_bounded_var_at(var, bounds, SolveTier::GroundSubset)
    }

    /// One bounded class's resolution step - the shared core of the
    /// finish fixpoint and [`InferenceContext::structurally_resolve`].
    ///
    /// Only ground bounds decide. The eager tier solves only FULLY-ground
    /// classes: a sibling an open bound mentions may still be solvable, and
    /// committing now would decide from partial information. The
    /// ground-subset tier decides from the ground bounds and moves the open
    /// ones to the deferred residue for post-hoc verification, instead of
    /// blocking the class forever - an operator obligation's output may
    /// bound the very variable its operand waits on. It runs only when a
    /// whole finish round made no other progress, as rustc runs fallback
    /// only once fulfillment is quiescent.
    fn try_solve_bounded_var_at(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
        tier: SolveTier,
    ) -> bool {
        // A sibling's generalization step may have ALIASED this var into
        // a solved class since the caller collected its list; acting on
        // it again would union a second solution onto a Known root.
        if self.table.is_solved(var) {
            return false;
        }
        let (ground, open) = self.split_bounds(bounds);
        if tier == SolveTier::Ground && !(open.lowers.is_empty() && open.uppers.is_empty()) {
            return false;
        }
        let lowers = bound_tys(&ground.lowers);
        let uppers = bound_tys(&ground.uppers);
        if lowers.is_empty() && uppers.is_empty() {
            // GENERALIZATION (rustc's combine/generalize shape): a var whose
            // only information is one var-carrying lower (or several
            // identical ones) is an ALIAS of that lower. Solving it is
            // occurs-guarded union-find aliasing, not a premature meet, and
            // it is what lets impl SELECTION see the concrete head behind a
            // call argument (B-898: `?D` alias `Generate<?F>`). DISTINCT
            // var-carrying lowers stay deferred. No widening: a
            // var-carrying lower is never a top-level fresh literal.
            if open.uppers.is_empty()
                && let Some((first, rest)) = open.lowers.split_first()
                && rest.iter().all(|lower| lower.ty == first.ty)
            {
                return self.table.unify(&Ty::infer_var(var), &first.ty).is_ok();
            }
            return false;
        }
        let more_values_coming = !open.lowers.is_empty();
        self.journals
            .deferred_subs
            .extend(bound_pairs(&Ty::infer_var(var), open));
        let solution = if lowers.is_empty() {
            // No values flowed in: the upper bounds decide alone.
            match self.minimum_upper(&uppers) {
                Some(minimum) => minimum,
                None => return false,
            }
        } else {
            match self.lowers_join(&lowers, &uppers) {
                Some(maximum)
                    if uppers
                        .iter()
                        .all(|upper| self.cached_subtype(&maximum, upper)) =>
                {
                    // A value still on its way (an operator's result) need
                    // not be the literal seen so far, so a literal type
                    // stands for its base unless a demand says otherwise.
                    let base = more_values_coming
                        .then(|| self.widen_literals(&maximum))
                        .filter(|base| uppers.iter().all(|upper| self.cached_subtype(base, upper)));
                    base.unwrap_or(maximum)
                }
                // No join under the uppers: genuinely incompatible demands.
                // A monomorphic source with no initial type follows
                // first-demand order: the first ground demand wins, and later
                // incompatible ones report through the provisional re-check
                // at finalize. Other vars, such as call instantiations, stay
                // unsolved, and quiescence reports the contradiction
                // ([`InferenceContext::report_contradictory_bounds`]).
                _ if self
                    .table
                    .unsolved_policy(var)
                    .is_some_and(unify::VarPolicy::first_demand_commits) =>
                {
                    self.widen_fresh(&lowers[0])
                }
                _ => return false,
            }
        };
        // Every deposit was universe-checked when it was made, and every
        // open variable a deposit carried was lowered to this class's
        // universe then, so a block-scoped parameter reaches the solution
        // only through a bound whose own variable was decided after the
        // deposit (at its block's closing brace). That bound is the
        // escape, reported where it was deposited; the class takes the
        // `Error` fill so the failure does not cascade.
        if let Some(param) = self.table.escaping_scoped_param(var, &solution) {
            let offending = ground
                .lowers
                .iter()
                .chain(&ground.uppers)
                .find(|bound| self.table.escaping_scoped_param(var, &bound.ty).is_some())
                .cloned();
            match offending {
                Some(unify::Bound {
                    ty,
                    anchor: Some(at),
                }) => {
                    self.report_scoped_type_escape(at, &param, &ty, ScopedTypeEscapeKind::Inferred);
                }
                Some(unify::Bound { ty, anchor: None }) => {
                    self.journals.anchorless_escapes.push((param, ty));
                }
                None => self.journals.anchorless_escapes.push((param, solution)),
            }
            self.refuse_with_error_fill(var);
            return true;
        }
        self.table.solve(var, solution);
        true
    }

    /// `bounds` resolved through the table, as `(ground, open)`: those with
    /// no open variable left, and the rest.
    ///
    /// A TOP-TYPE upper is dropped: everything satisfies it, so it is no
    /// constraint and no EVIDENCE. The minimum-upper meet must not commit a
    /// class to `unknown` from a vacuous bound while real evidence is still
    /// en route (`reduce`'s `?E2` carries only the declared `throws unknown`
    /// check until the lambda's `never` lands).
    fn split_bounds(&mut self, bounds: &unify::VarBounds) -> (unify::VarBounds, unify::VarBounds) {
        let mut split = |bounds: &[unify::Bound]| -> (Vec<unify::Bound>, Vec<unify::Bound>) {
            bounds
                .iter()
                .map(|bound| unify::Bound {
                    ty: self.table.resolve_completely(&bound.ty),
                    anchor: bound.anchor,
                })
                .partition(|bound| !bound.ty.has_infer())
        };
        let (lowers, open_lowers) = split(&bounds.lowers);
        let (mut uppers, open_uppers) = split(&bounds.uppers);
        uppers.retain(|upper| !matches!(upper.ty.kind(), InferTy::Unknown));
        (
            unify::VarBounds { lowers, uppers },
            unify::VarBounds {
                lowers: open_lowers,
                uppers: open_uppers,
            },
        )
    }

    /// The meet of a class's ground upper bounds: the MINIMUM one, when it
    /// exists (BAML has no intersections, so incomparable uppers have no
    /// representable meet).
    pub(super) fn minimum_upper(&self, uppers: &[Ty]) -> Option<Ty> {
        uppers
            .iter()
            .find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            })
            .cloned()
    }

    /// Reports each value variable (a call instantiation or a hole) still
    /// unsolved at quiescence whose ground bounds contradict each other: its
    /// lower bounds have a join, and the join violates an upper bound, so
    /// no type satisfies both. Solving can never repair that (another lower
    /// only raises the join, another upper only adds a demand), and the
    /// variable is otherwise filled with `Error` at finalize, which every
    /// later check accepts: the program would pass with no report.
    ///
    /// The mismatch is the violated upper against the join, at the
    /// expression the upper was recorded with: the demand itself, or the
    /// value it reached as the bounds propagated. A bound carrying `Error`
    /// is the cascade of a failure already reported, and lowers with no
    /// common candidate (`pair(1, "hello")`) are an undecided join, not a
    /// contradiction; both are left alone.
    pub(super) fn report_contradictory_bounds(&mut self) {
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value) {
                continue;
            }
            let (ground, _) = self.split_bounds(&bounds);
            if ground.lowers.is_empty()
                || ground.uppers.is_empty()
                || ground
                    .lowers
                    .iter()
                    .chain(&ground.uppers)
                    .any(|bound| bound.ty.has_error())
            {
                continue;
            }
            let lowers = bound_tys(&ground.lowers);
            let uppers = bound_tys(&ground.uppers);
            let Some(join) = self.lowers_join(&lowers, &uppers) else {
                continue;
            };
            let Some(violated) = ground
                .uppers
                .iter()
                .find(|upper| !self.cached_subtype(&join, &upper.ty))
            else {
                continue;
            };
            let Some(anchor) = violated
                .anchor
                .or_else(|| ground.lowers.iter().find_map(|bound| bound.anchor))
                .or(self.body_root)
            else {
                continue;
            };
            self.diagnosed_infer_vars.insert(var);
            self.result
                .type_mismatches
                .entry(anchor)
                .or_insert((violated.ty.clone(), join));
        }
    }

    /// The JOIN of a class's ground lower bounds under its ground `uppers`,
    /// or `None` when the lowers have no common candidate (BAML forms no
    /// union join here). `lowers` must not be empty.
    pub(super) fn lowers_join(&mut self, lowers: &[Ty], uppers: &[Ty]) -> Option<Ty> {
        debug_assert!(!lowers.is_empty(), "a join needs a lower bound");
        // The MAXIMUM lower is the join when one exists, TS's
        // best-common-supertype. Raw candidates come first, so an exact
        // literal demand keeps the literal (`pair(three(), 3)` is `3`);
        // widening fresh literals is the RETRY when raw candidates have no
        // maximum (`pair(1, 2)` widens to `int`). The caller checks the
        // choice against every upper.
        let widened: Vec<Ty> = lowers.iter().map(|ty| self.widen_fresh(ty)).collect();
        let widening: Vec<bool> = lowers
            .iter()
            .zip(&widened)
            .map(|(lower, wide)| lower != wide)
            .collect();
        let maximum_of = |candidates: &[Ty]| -> Option<Ty> {
            let subsumes_all = |candidate: &&Ty| {
                candidates
                    .iter()
                    .all(|lower| self.cached_subtype(lower, candidate))
            };
            // Prefer a non-widening witness: the solution's
            // freshness decides binding-site widening later, and a
            // rigid `3` holding a fresh `3` must keep the demand
            // rigid.
            candidates
                .iter()
                .enumerate()
                .filter(|(index, _)| !widening[*index])
                .map(|(_, candidate)| candidate)
                .find(subsumes_all)
                .or_else(|| candidates.iter().find(subsumes_all))
                .cloned()
        };
        // An ALL-widening candidate set widens by DEFAULT (`push(1)` infers
        // `int[]`, and a fresh `100 | 999` join widens the same way); a
        // non-widening candidate anchors the raw literals instead. A default
        // never overrides an actual constraint: the call's expectation
        // reaches the var as an upper bound, so when the widened join
        // violates an upper, the raw literals get their turn instead of
        // manufacturing a conflict (`-> 42 { id(42) }` is `42`, not Error).
        if widening.iter().all(|&flag| flag) {
            maximum_of(&widened)
                .filter(|max| uppers.iter().all(|upper| self.cached_subtype(max, upper)))
                .or_else(|| maximum_of(lowers))
        } else {
            maximum_of(lowers).or_else(|| maximum_of(&widened))
        }
    }

    /// rustc's `structurally_resolve_type`: where the walk needs a
    /// type's STRUCTURE now (method receivers, field bases, index
    /// subjects), a still-unsolved head var is forced from the bounds
    /// it has accumulated SO FAR - the same ground decision the finish
    /// fixpoint applies. The structure point fixes the type, and a later
    /// conflicting bound becomes a mismatch rather than a wider join - the
    /// occurs-guarded ALIAS step included. A class with no evidence yet
    /// stays a var, and the caller's lookup misses.
    pub(super) fn structurally_resolve(&mut self, ty: &Ty) -> Ty {
        let mut resolved =
            self.resolve_structure_operand(ty, &mut rustc_hash::FxHashSet::default());
        // Two shapes demand every OCCURRING var, not only a head one. A
        // projection over an open base cannot reduce: it is no impl subject.
        // And a member access on a union resolves through the ONE interface
        // every arm shares, so the arm count IS the structure, and a demand
        // cannot wait for the finish fixpoint the way a relation can
        // (`eq_piece` defers instead).
        if resolved.has_infer() && (resolved.has_projection() || resolved.has_union()) {
            resolved = self.force_occurring_vars(&resolved);
        }
        // Left syntactic, a union lookup fails on arms that have proven
        // identical.
        if resolved.has_union() {
            resolved = self.deduped_unions(&resolved);
        }
        // rustc's `structurally_resolve_type` NORMALIZES as well as
        // resolving: a ground reducible projection is not structure -
        // `(T as Source).Item` coming back from a call IS `string`
        // wherever a consumer demands shape. Var-carrying projections
        // stay (the oracle's plain conversion erases inference vars);
        // they relate lazily through the deferred residue instead.
        if resolved.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&resolved)
        {
            // One spelling, one verdict: reduce over the canonical form.
            // Forcing can ground a syntactic union `union_of` deferred
            // while a member carried a variable, and the oracle reads the
            // spelling it is given - a member-identical union like
            // `list<int> | list<int>` must collapse before a projection
            // over it can reduce (B-1576).
            let canonical = self.canonicalize_unions(&closed);
            resolved = self
                .reduce_projections(&canonical, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        // Normalize the whole union/alias, not just an alias head: a member
        // can itself name a nullable union. The shared algebra expands
        // non-recursive aliases and flattens/deduplicates their unions;
        // recursive aliases expose their root while keeping back-edges named.
        // Recorded types retain their written names; only structure demands
        // use this spelling. Open/error types stay on the structural path.
        if matches!(
            resolved.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) | InferTy::Union(..)
        ) {
            if !resolved.has_error()
                && let Ok(closed) = ClosedTy::try_from(&resolved)
            {
                let normalized = self
                    .canonical_cache
                    .normalize(&closed, &self.facts)
                    .into_ty();
                // Keep a surviving source arm's metadata, including literal
                // freshness and callable parameter names nested in containers.
                // Consumers normalize its children when they demand structure.
                let restore_arm = |ty: &Ty| {
                    self.unique_expected_arm(
                        &resolved,
                        |arm| self.cached_equivalent(arm, ty).then(|| arm.clone()),
                        |a, b| match (a.kind(), b.kind()) {
                            _ if a.literal_base().is_some() && b.literal_base().is_some() => a == b,
                            (
                                InferTy::Function { params: a, .. },
                                InferTy::Function { params: b, .. },
                            ) => a.iter().map(|p| &p.name).eq(b.iter().map(|p| &p.name)),
                            _ => true,
                        },
                    )
                    .unwrap_or_else(|| ty.clone())
                };
                let normalized = match normalized.kind() {
                    InferTy::Union(members) => {
                        syntactic_union(&members.iter().map(restore_arm).collect::<Vec<_>>())
                    }
                    _ => restore_arm(&normalized),
                };
                return normalized;
            }
            return self.expand_alias_ty(&resolved);
        }
        resolved
    }

    /// Forces every inference var OCCURRING in `ty` from its
    /// accumulated bounds, to fixpoint (one solution can ground
    /// another's bounds) - the demand-point commitment shared by
    /// projection bases and match scrutinees, where deferral is
    /// impossible.
    pub(super) fn force_occurring_vars(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.table.resolve_completely(ty);
        loop {
            let mut vars = Vec::new();
            collect_infer_vars(&resolved, &mut vars);
            vars.sort_by_key(|var| var.index());
            vars.dedup();
            let mut progressed = false;
            for var in vars {
                let bounds = self.table.var_bounds(var);
                if self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            // A var pinned by an associated type of a not-yet-selected impl
            // (`Plan.with`'s `Output`/`Error`) has no bounds of its own:
            // only discharging the obligation that names it solves it, and
            // that may in turn expose vars bounds can force. rustc's
            // `structurally_resolve_type` selects pending obligations
            // where possible for the same reason. Selection is licensed by
            // a known head and stalls otherwise, so it is as sound here as
            // in the finish fixpoint.
            if !progressed && !self.discharge_obligations_once() {
                break;
            }
            resolved = self.table.resolve_completely(&resolved);
            if !resolved.has_infer() {
                break;
            }
        }
        resolved
    }

    /// The name of the parameter whose function type carries `effect` in
    /// throws position - the callback a synthetic effect param belongs to.
    pub(super) fn callback_param_for_effect(
        &mut self,
        effect: &baml_type::ParamTy,
    ) -> Option<baml_type::Name> {
        let function = self.owner_function()?;
        let data = baml_compiler2_hir::item_data::function_data(self.db, function);
        let param_tys = self.param_tys.clone();
        for (index, param_ty) in param_tys.iter().enumerate() {
            let resolved = self.table.resolve_completely(param_ty);
            let Some(callback) = self.callback_root_fn(&resolved) else {
                continue;
            };
            let InferTy::Function { throws, .. } = callback.kind() else {
                unreachable!("callback_root_fn returns a function type")
            };
            if matches!(throws.kind(), InferTy::TypeVar(p) if p == effect) {
                return data.params.get(index).map(|param| param.name.clone());
            }
        }
        None
    }

    /// Every local value name in the expression's lexical scope and its
    /// ancestors - the near-match candidate pool for shorthand suggestions.
    pub(super) fn local_binding_names_at(&self, expr: ExprId) -> Vec<baml_type::Name> {
        let mut names = Vec::new();
        let Some(scope) = self
            .metadata_key(expr)
            .and_then(|key| self.index.expression_scope(key))
        else {
            return names;
        };
        for ancestor in self.index.ancestor_scopes(scope) {
            let bindings = &self.index.scope_bindings[ancestor.index() as usize];
            names.extend(bindings.bindings.iter().map(|b| b.name.clone()));
            names.extend(
                bindings
                    .params
                    .iter()
                    .map(|(name, _)| baml_type::Name::new(name.as_str())),
            );
        }
        names
    }

    /// The failing bound of an ALMOST-matching blanket impl for an
    /// interface expectation - `None` when no impl's implementor shape
    /// matches the value, or every matching impl's bounds hold (the
    /// mismatch then has some other cause). Diagnostic refinement only;
    /// never consulted on a passing check.
    pub(super) fn first_failing_blanket_bound(
        &self,
        actual: &Ty,
        expected: &Ty,
    ) -> Option<baml_type::Ty> {
        if actual.has_infer() || expected.has_infer() {
            return None;
        }
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        crate::interfaces::first_failing_impl_bound(
            self.db,
            info.root,
            &rendered_plain(actual),
            &rendered_plain(expected),
            &crate::interfaces::normalized_alias_map(self.db, info.root).aliases,
            |a, b| baml_type::normalize::is_subtype(a, b, &self.facts),
        )
        .map(|(_param, bound, _actual_arg)| bound)
    }

    /// The pattern-reachability oracle over this scope: can `pat` and
    /// `member` share a value under some realization of the in-scope rigid
    /// params? `Yes`/`Unknown` = possible, `No` = provably dead. Trust a
    /// `No` only when both inputs pass `baml_type::unify::all_typevars_within`
    /// for this scope's frame.
    pub(super) fn pattern_overlap_verdict(
        &self,
        pat: &baml_type::Ty,
        member: &baml_type::Ty,
    ) -> baml_type::unify::Overlap {
        use baml_type::normalize::TypeContext as _;
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        let aliases = crate::interfaces::normalized_alias_map(self.db, info.root);
        let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
        let implements = |ty: &baml_type::Ty, iface: &baml_type::Interface| {
            self.facts.implements_interface(ty, iface)
        };
        baml_type::pattern_overlap::pattern_overlap(
            pat,
            member,
            &baml_type::pattern_overlap::PatternOverlapEnv {
                vars: self.lower.generic_params(),
                bounds: self.facts.bounds(),
                aliases,
                lang: self.lang(),
                enum_variants: &enum_variants,
                implements: &implements,
            },
        )
    }

    /// Re-drives bounds accumulated on classes DIRECT unification has since
    /// solved (`?U := Future<?T, ?E>` while `Future<null, never>` still sat
    /// in `?U`'s lower bounds - the map-lambda/`future.all` shape): binding
    /// a variable discharges its pending evidence by replaying each bound
    /// against the solution - rustc's fulfillment re-drive on inference
    /// progress - never by dropping it. Replay failures follow the
    /// anchorless-drop rule (the depositing site already checked itself).
    pub(super) fn replay_solved_class_bounds(&mut self) -> bool {
        let solved = self.table.take_solved_class_bounds();
        // A ledger entry is never empty, so every solved class replays.
        let progressed = !solved.is_empty();
        for (solution, bounds) in solved {
            for (actual, expected, anchor) in bound_pairs(&solution, bounds) {
                let _ = self.sub_at(anchor, &actual, &expected);
            }
        }
        progressed
    }

    /// [`InferenceContext::sub`] with the obligations and bounds it deposits
    /// anchored at `anchor`.
    pub(super) fn sub_at(&mut self, anchor: Option<ExprId>, actual: &Ty, expected: &Ty) -> bool {
        let saved_anchor = std::mem::replace(&mut self.obligation_anchor, anchor);
        let ok = self.sub(actual, expected);
        self.obligation_anchor = saved_anchor;
        ok
    }

    /// Re-drives the deferred `Sub` residue inside the finish fixpoint:
    /// a pair whose counterpart has since RESOLVED decomposes through
    /// `sub` again, landing bounds on the still-open side (`?E[] <= ?T`
    /// re-drives as `?E[] <= int[]` once `?T` solves, so `?E` picks up
    /// its upper). Pairs open on both sides wait for a later round;
    /// ground pairs retire; a pair `sub` re-defers unchanged is not
    /// progress. `finish` judges whatever remains at quiescence.
    pub(super) fn drain_deferred_subs(&mut self) -> bool {
        let deferred = std::mem::take(&mut self.journals.deferred_subs);
        let mut progressed = false;
        for (actual, expected, anchor) in deferred {
            // A pair deferred over a not-yet-canonical union becomes
            // decidable the moment its members ground out, so re-relate the
            // canonical spelling (see `deduped_unions`).
            let actual = self.deduped_unions(&actual);
            let expected = self.deduped_unions(&expected);
            if actual.has_infer() && expected.has_infer() {
                self.journals.deferred_subs.push((actual, expected, anchor));
                continue;
            }
            if !actual.has_infer() && !expected.has_infer() {
                // A failed post-hoc bound reports at the expr that
                // deposited it (check_expr's anchor rides the pair, and
                // a bound flushed from a class's ledger carries the
                // anchor it was deposited with): `let m = []; m = {}`
                // retires `map <: list` here, the only place both sides
                // are ground. A pair a pattern walk deposited has no
                // anchor and still drops. The quiescence tiering makes
                // a failure here reachable only for genuinely ill-typed
                // programs.
                if !self.cached_subtype(&actual, &expected)
                    && let Some(anchor) = anchor
                {
                    self.result
                        .type_mismatches
                        .entry(anchor)
                        .or_insert((expected, actual));
                }
                continue;
            }
            let before = self.journals.deferred_subs.len();
            let _ = self.sub_at(anchor, &actual, &expected);
            let re_deferred = self.journals.deferred_subs[before..]
                .iter()
                .any(|(a, e, _)| *a == actual && *e == expected);
            if !re_deferred {
                progressed = true;
            }
        }
        progressed
    }
}

fn bound_tys(bounds: &[unify::Bound]) -> Vec<Ty> {
    bounds.iter().map(|bound| bound.ty.clone()).collect()
}

/// The `Sub` pairs `bounds` state about `ty`, each with its deposit anchor:
/// every lower bound flows into it, and it flows into every upper bound.
fn bound_pairs(
    ty: &Ty,
    bounds: unify::VarBounds,
) -> impl Iterator<Item = (Ty, Ty, Option<ExprId>)> {
    let lowers = bounds
        .lowers
        .into_iter()
        .map(move |lower| (lower.ty, ty.clone(), lower.anchor));
    let uppers = bounds
        .uppers
        .into_iter()
        .map(move |upper| (ty.clone(), upper.ty, upper.anchor));
    lowers.chain(uppers)
}
