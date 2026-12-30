//! Solving bounded variables and deferred constraints at quiescence.

use super::*;

impl<'db> InferenceContext<'db> {
    /// The element a `for (let x in coll)` loop yields for a non-list
    /// collection: the projection `(coll as baml.iter.Iterable).Item`,
    /// reduced through the oracle - r-a's for-loop shape (the element IS
    /// `<C as IntoIterator>::Item`, resolved by trait solving; here the
    /// I5 projection candidate order, so param-env bounds on a rigid `T`
    /// and `implements` blocks on classes both answer). A projection the
    /// oracle cannot determine stays the error sentinel: iteration over
    /// a type with no `Iterable` evidence has no element type.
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
        // rustc's for-desugar is an `into_iter` CALL: the iterability
        // obligation registers against the collection (selection
        // forces its vars; an unsatisfiable subject records the
        // mismatch at the collection expression), and the element is
        // the Item projection - resolved through the same structure
        // demand receivers use, deferred while vars remain like any
        // other projection.
        self.register_obligation(obligations::Obligation::implements(
            collection.clone(),
            iterable.clone(),
            at,
            obligations::GoalPurpose::Coercion,
        ));
        let existential = iterable.existential();
        let error = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Error"),
        });
        let projection = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Item"),
        });
        let reduced = self.structurally_resolve(&projection);
        if reduced.has_projection() && !reduced.has_infer() {
            // Ground and irreducible. Two legitimate outcomes, split by
            // the SAME verdict the finalize filter applies to the
            // obligation's mismatch (one spelling, one verdict - B-1576):
            // a collection that fails `Iterable` reports E0006, so its
            // element is the DIAGNOSED error sentinel and consumers
            // suppress cascades (rustc's guaranteed-error discipline). A
            // collection that satisfies the bound keeps the projection AS
            // the element - rustc's rigid `<T as IntoIterator>::Item`,
            // which `lower_to_runtime` carries for per-receiver dispatch;
            // erasing it to an error rejected legal generic and union
            // collections without any diagnostic (the shipped abort).
            // Judge only a CLOSED collection (an open one defers to later
            // resolution, as before), and canonicalize only under that
            // gate: the semantic join is meaningless on open input, and
            // running it first was a latent ICE.
            let collection = self.table.resolve_completely(collection);
            if let Ok(collection) = ClosedTy::try_from(&collection) {
                let canonical = self.canonicalize_unions(&collection);
                if !self.cached_subtype(&canonical, &existential) {
                    return Ty::error();
                }
            }
        }
        // A projection has one base. A loop over a union of collections runs
        // one member's `iter` and `next`, so it throws what any of them
        // throws: each member's own `Error`.
        let members = self.iterated_members(collection);
        if members.len() > 1 {
            for member in members {
                let error = Ty::intern(InferTy::AssociatedTypeProjection {
                    base: member,
                    interface: iterable.clone(),
                    member: baml_type::Name::new("Error"),
                });
                let error = self.structurally_resolve(&error);
                self.record_throw(at, &error);
            }
        } else {
            let error = self.structurally_resolve(&error);
            self.record_throw(at, &error);
        }
        reduced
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
    /// (`T?` reads `T | null`, the spec's own notation). The shared
    /// canonical sort is an internal detail load-bearing for the TIR-era
    /// tier snapshots, so the convention applies at this crate's result
    /// boundary; it folds into the shared algebra at cutover (S16).
    pub(super) fn canonicalize_unions(&self, ty: &ClosedTy) -> ClosedTy {
        match ty.kind() {
            InferTy::Union(..) => {
                let mut members: Vec<ClosedTy> = Vec::new();
                ty.for_each_child(|member| members.push(self.canonicalize_unions(member)));
                // Error-carrying unions clean up STRUCTURALLY only:
                // the canonical algebra's equivalence treats the Error
                // sentinel as bidirectionally compatible (checking's
                // cascade suppression), so a container member like
                // `!error[]` would MERGE into `int[]` and vanish.
                // rustc's discipline is the opposite for identity -
                // `InferTy::Error` equals only itself in canonical
                // forms; compat lives in the relate layer alone.
                // Until the shared algebra splits those roles (S16,
                // when TIR stops consuming it), flatten/dedup/collapse
                // here and skip absorption.
                if members.iter().any(|member| member.has_error()) {
                    let raw: Vec<Ty> = members
                        .iter()
                        .map(|member| member.as_ty().clone())
                        .collect();
                    return ClosedTy::try_from(syntactic_union(&raw)).unwrap_or_else(|_| {
                        unreachable!("a syntactic union of closed members is closed")
                    });
                }
                let joined = canonical_union_interned(&members, &self.facts);
                match joined.kind() {
                    InferTy::Union(members) => {
                        let (mut ordered, nulls): (Vec<Ty>, Vec<Ty>) = members
                            .iter()
                            .cloned()
                            .partition(|member| !matches!(member.kind(), InferTy::Null));
                        ordered.extend(nulls);
                        ClosedTy::try_from(Ty::intern(InferTy::Union(ordered.into())))
                            .unwrap_or_else(|_| {
                                unreachable!(
                                    "reordering a closed union's members preserves closedness"
                                )
                            })
                    }
                    _ => joined,
                }
            }
            _ => ty.map_children(|child| self.canonicalize_unions(child)),
        }
    }

    /// Derives solutions from accumulated bounds, iterating because one
    /// resolution can make another class's bounds ground. Returns whether
    /// anything solved.
    pub(super) fn resolve_bounded_vars(&mut self, tier: SolveTier) -> bool {
        let mut any = false;
        loop {
            let mut progressed = false;
            for (var, bounds) in self.table.unsolved_bounded_vars() {
                if self.try_solve_bounded_var_tiered(var, &bounds, tier) {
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

    /// The tier gate in front of [`InferenceContext::try_solve_bounded_var`]:
    /// the eager tier solves only FULLY-ground classes; a class with
    /// var-carrying bounds waits, because a sibling those bounds mention
    /// may still be solvable and committing now would decide from partial
    /// information (rustc runs type-variable fallback only once
    /// fulfillment is quiescent; stalled obligations re-run instead of
    /// forcing). The ground-subset tier is that fallback: it runs only
    /// when a whole finish round made no other progress, where it remains
    /// the operator-deadlock breaker.
    pub(super) fn try_solve_bounded_var_tiered(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
        tier: SolveTier,
    ) -> bool {
        if tier == SolveTier::Ground {
            let fully_ground = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .all(|bound| !self.table.resolve_completely(&bound.ty).has_infer());
            if !fully_ground {
                return false;
            }
        }
        self.try_solve_bounded_var(var, bounds)
    }

    /// One bounded class's resolution step - the shared core of the
    /// finish fixpoint and [`InferenceContext::structurally_resolve`].
    /// Bounds must be ground to decide; the GROUND SUBSET decides (the
    /// obligation-deadlock rule): bounds still carrying variables move
    /// to the deferred residue for post-hoc verification instead of
    /// blocking the class forever - an operator obligation's output may
    /// bound the very variable its operand waits on. Returns whether
    /// the class was solved (or aliased).
    pub(super) fn try_solve_bounded_var(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        // A sibling's generalization step may have ALIASED this var into
        // a solved class since the caller collected its list; acting on
        // it again would union a second solution onto a Known root.
        if self.table.is_solved(var) {
            return false;
        }
        let (lower_bounds, deferred_lowers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .lowers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            .partition(|bound| !bound.ty.has_infer());
        let (upper_bounds, deferred_uppers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .uppers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            // A TOP-TYPE upper is no constraint (everything satisfies
            // it) and therefore no EVIDENCE: the minimum-upper meet must
            // not commit a class to `unknown` from a vacuous bound while
            // real evidence is still en route (`reduce`'s ?E2 carries
            // only the declared `throws unknown` check when the lambda's
            // `never` has not landed yet). Informative uppers keep the
            // meet (B-898's `?D <= Generate<int>` solves the class).
            .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
            .partition(|bound| !bound.ty.has_infer());
        let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
        let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
        if lowers.is_empty() && uppers.is_empty() {
            // GENERALIZATION (rustc's combine/generalize shape):
            // a var whose only information is one var-carrying
            // lower (or several identical ones) and no uppers is
            // an ALIAS of that lower - solving it is
            // occurs-guarded union-find aliasing, not a
            // premature meet, and it is what lets impl SELECTION
            // see the concrete head behind a call argument
            // (B-898: `?D` alias `Generate<?F>`). DISTINCT
            // var-carrying lowers stay deferred - that is the
            // operator-deadlock rule, untouched. Runs in the
            // finish fixpoint and at STRUCTURE points: rustc unifies
            // the pair the moment the argument checks, so a structure
            // demand commits the alias the same way - a later
            // conflicting bound is a mismatch, not a join.
            if deferred_uppers.is_empty()
                && let Some((first, rest)) = deferred_lowers.split_first()
                && rest.iter().all(|lower| lower.ty == first.ty)
            {
                // No widening here: this tier is occurs-guarded
                // ALIASING, not a meet, and a deferred (var-carrying)
                // lower can never be a top-level fresh literal anyway.
                let alias = first.ty.clone();
                if self.table.unify(&Ty::infer_var(var), &alias).is_ok() {
                    return true;
                }
            }
            return false;
        }
        let var_ty = Ty::infer_var(var);
        for deferred in deferred_lowers {
            self.journals
                .deferred_subs
                .push((deferred.ty, var_ty.clone(), deferred.anchor));
        }
        for deferred in deferred_uppers {
            self.journals
                .deferred_subs
                .push((var_ty.clone(), deferred.ty, deferred.anchor));
        }
        let solution = if lowers.is_empty() {
            // No values flowed in: the MINIMUM upper is the meet
            // when one exists (BAML has no intersections, so
            // incomparable uppers have no representable meet -
            // unresolved, erased at finalize).
            let minimum = uppers.iter().find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            });
            match minimum {
                Some(minimum) => minimum.clone(),
                None => return false,
            }
        } else {
            match self.lowers_join(&lowers, &uppers) {
                Some(maximum)
                    if uppers
                        .iter()
                        .all(|upper| self.cached_subtype(&maximum, upper)) =>
                {
                    maximum
                }
                _ => {
                    // No join under the uppers: genuinely incompatible
                    // demands. A monomorphic source with no initial type
                    // follows first-demand order: the first ground demand
                    // wins so later incompatible demands report through the
                    // provisional re-check at finalize. Other vars, such as
                    // call instantiations, stay unsolved, and quiescence
                    // reports the contradiction
                    // ([`InferenceContext::report_contradictory_bounds`]).
                    if self
                        .table
                        .unsolved_policy(var)
                        .is_some_and(unify::VarPolicy::first_demand_commits)
                    {
                        lowers
                            .first()
                            .map(|lower| self.widen_fresh(lower))
                            .unwrap_or_else(Ty::error)
                    } else {
                        return false;
                    }
                }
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
            let offending = lower_bounds
                .iter()
                .chain(upper_bounds.iter())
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
            let ground = |table: &mut unify::InferenceTable, bounds: &[unify::Bound]| {
                bounds
                    .iter()
                    .map(|bound| unify::Bound {
                        ty: table.resolve_completely(&bound.ty),
                        anchor: bound.anchor,
                    })
                    .filter(|bound| !bound.ty.has_infer())
                    .collect::<Vec<_>>()
            };
            let lower_bounds = ground(&mut self.table, &bounds.lowers);
            let upper_bounds: Vec<unify::Bound> = ground(&mut self.table, &bounds.uppers)
                .into_iter()
                .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
                .collect();
            if lower_bounds.is_empty()
                || upper_bounds.is_empty()
                || lower_bounds
                    .iter()
                    .chain(&upper_bounds)
                    .any(|bound| bound.ty.has_error())
            {
                continue;
            }
            let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let Some(join) = self.lowers_join(&lowers, &uppers) else {
                continue;
            };
            let Some(violated) = upper_bounds
                .iter()
                .find(|upper| !self.cached_subtype(&join, &upper.ty))
            else {
                continue;
            };
            let Some(anchor) = violated
                .anchor
                .or_else(|| lower_bounds.iter().find_map(|bound| bound.anchor))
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
        // The MAXIMUM lower is the join when one exists - the
        // mirror of the uppers' minimum-meet rule, TS's
        // best-common-supertype. Raw candidates first, so an
        // exact literal demand keeps the literal (`pair(three(),
        // 3)` is `3`); ruling 1's fresh widening is the RETRY
        // when raw candidates have no maximum (`pair(1, 2)`
        // widens to `int`), never a way to lose one. Still no
        // maximum means the lowers have no common candidate. The
        // caller checks the choice against every upper.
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
        // An ALL-widening candidate set widens by DEFAULT
        // (ruling 1's generation-site rule: `push(1)` infers
        // `int[]`, and a fresh `100 | 999` join widens the same
        // way); a non-widening candidate anchors the raw literals
        // instead (`pair(three(), 3)` keeps `3`) - TS's split
        // exactly. A default never overrides an actual
        // constraint: the call's expectation reaches the var as
        // an upper bound (r-a's check_call_arguments unifies
        // expected_output with formal_output BEFORE the args
        // commit, expr.rs:1987; rustc applies literal fallback
        // only to otherwise-unconstrained vars), so when the
        // widened join violates an upper, the raw literals get
        // their turn instead of manufacturing a conflict
        // (`-> 42 { id(42) }` is `42`, not Error).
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
    /// fixpoint applies, mirroring rustc's resolve-vars-then-demand-
    /// structure order. Committing early is rustc's semantics: the
    /// structure point fixes the type, and a later conflicting bound
    /// becomes a mismatch rather than a wider join - the occurs-guarded
    /// ALIAS tier included (rustc unifies `?T := Vec<?w>` the moment the
    /// argument checks; the structure demand commits the same way). A
    /// class with no evidence yet stays a var; the caller's lookup then
    /// misses as before (the "type annotations needed" family, S17's
    /// diagnostic).
    pub(super) fn structurally_resolve(&mut self, ty: &Ty) -> Ty {
        let mut resolved =
            self.resolve_structure_operand(ty, &mut rustc_hash::FxHashSet::default());
        // A projection blocked behind inference vars cannot PROBE (a
        // projection is no impl subject) - the base must resolve before
        // the oracle can reduce. Force the occurring vars from their
        // accumulated bounds: the same demand-point commitment head
        // vars get (rustc would have unified them already). Commits draw
        // on EVIDENCE - lowers, aliasing, informative uppers; top-type
        // uppers are filtered in the solve itself, so a vacuous
        // declared-throws check cannot decide an effect class here.
        if resolved.has_infer() && resolved.has_projection() {
            resolved = self.force_occurring_vars(&resolved);
        }
        // A member access on a union resolves through the ONE interface every
        // arm shares, so the arm count IS the structure here — and a demand
        // cannot wait for the finish fixpoint the way a relation can
        // (`eq_piece` defers instead). Commit the occurring variables from
        // their bounds, the same demand-point commitment a projection base
        // gets, and relate the canonical spelling. Left syntactic, the lookup
        // fails on arms that would have proven identical, stays silent
        // because the type still carries variables, and finalizes `Error`
        // into a well-typed program.
        if resolved.has_union() {
            resolved = self.deduped_unions(&resolved);
            if resolved.has_infer() {
                resolved = self.force_occurring_vars(&resolved);
                resolved = self.deduped_unions(&resolved);
            }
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
    /// impossible (rustc orders around this by running projection
    /// selection and match usefulness after inference; a one-pass walk
    /// commits at the demand instead).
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

    /// The pattern-reachability oracle over this scope (TIR's
    /// `pattern_overlap_verdict`, its inputs rebuilt from the hir world):
    /// can `pat` and `member` share a value under some realization of the
    /// in-scope rigid params? `Yes`/`Unknown` = possible, `No` = provably
    /// dead. Trust a `No` only when both inputs pass
    /// `baml_type::unify::all_typevars_within` for this scope's frame.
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
        let pkg = info.root;
        let aliases = self.overlap_alias_map();
        crate::interfaces::first_failing_impl_bound(
            self.db,
            pkg,
            &rendered_plain(actual),
            &rendered_plain(expected),
            aliases,
            |a, b| baml_type::normalize::is_subtype(a, b, &self.facts),
        )
        .map(|(_param, bound, _actual_arg)| bound)
    }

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

    /// The oracle's alias input: every alias visible to the body's package
    /// (own plus dependency closure), bodies pre-folded to `nf`'s canonical
    /// union form - see `baml_type::unify` for why raw bodies mis-decide
    /// alias-obscured unions at invariant positions.
    pub(super) fn overlap_alias_map(
        &self,
    ) -> &std::collections::HashMap<baml_type::DeclName, baml_type::Ty> {
        self.overlap_aliases.get_or_init(|| {
            use baml_compiler2_hir::contributions::Definition;
            use baml_type::normalize::TypeContext as _;
            let mut aliases = std::collections::HashMap::new();
            let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
            let pkg = info.root;
            let mut packages = vec![pkg];
            packages.extend(baml_compiler2_hir::package::package_dependency_closure(
                self.db, pkg,
            ));
            for pkg_id in packages {
                let items = baml_compiler2_hir::package::package_items(self.db, pkg_id);
                for ns in items.namespaces.values() {
                    for (name, def) in &ns.types {
                        let Definition::TypeAlias(loc) = def else {
                            continue;
                        };
                        let def_info = baml_compiler2_hir::file_package::file_package(
                            self.db,
                            loc.file(self.db),
                        );
                        let qtn = baml_type::DeclName::in_root(
                            def_info.root,
                            def_info.namespace_path,
                            name.clone(),
                        );
                        aliases
                            .entry(qtn)
                            .or_insert_with(|| crate::lower::type_alias_value(self.db, *loc));
                    }
                }
            }
            let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
            for body in aliases.values_mut() {
                *body = baml_type::unify::nf(body, &enum_variants);
            }
            aliases
        })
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
        let mut progressed = false;
        for (solution, bounds) in solved {
            for lower in bounds.lowers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, lower.anchor);
                let _ = self.sub(&lower.ty, &solution);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
            for upper in bounds.uppers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, upper.anchor);
                let _ = self.sub(&solution, &upper.ty);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
        }
        progressed
    }

    /// Re-drives the deferred `Sub` residue inside the finish fixpoint:
    /// a pair whose counterpart has since RESOLVED decomposes through
    /// `sub` again, landing bounds on the still-open side (`?E[] <= ?T`
    /// re-drives as `?E[] <= int[]` once `?T` solves, so `?E` picks up
    /// its upper). Pairs open on both sides wait for a later round;
    /// ground pairs retire; a pair `sub` re-defers unchanged is not
    /// progress. Whatever remains at quiescence is conservatively
    /// dropped (S17 diagnostics and I4 obligations take over).
    pub(super) fn drain_deferred_subs(&mut self) -> bool {
        let deferred = std::mem::take(&mut self.journals.deferred_subs);
        let mut progressed = false;
        for (actual, expected, anchor) in deferred {
            // A pair deferred over a not-yet-canonical union becomes
            // decidable the moment its members ground out, so re-relate the
            // canonical spelling (see `canonical_if_ground`).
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
            let saved_anchor = std::mem::replace(&mut self.obligation_anchor, anchor);
            let before = self.journals.deferred_subs.len();
            let _ = self.sub(&actual, &expected);
            self.obligation_anchor = saved_anchor;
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
