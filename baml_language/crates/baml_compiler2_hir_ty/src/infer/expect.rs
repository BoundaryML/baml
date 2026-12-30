//! What an expectation says about containers, spreads and constructors.

use super::*;

impl<'db> InferenceContext<'db> {
    /// The expectation's SHAPE for aggregate-literal adoption: nominal
    /// aliases expanded through the oracle (fuel-bounded), so the
    /// recursive `baml.json.json` union answers structurally.
    pub(super) fn expectation_shape(&mut self, expected: &Expectation) -> Option<Ty> {
        let ty = expected.only_has_type()?.clone();
        Some(self.structurally_resolve(&ty))
    }

    /// The type an alias head denotes, for the tiers that need a type's
    /// SHAPE - the recursive `baml.json.json` union answers structurally.
    pub(super) fn expand_alias_ty(&self, ty: &Ty) -> Ty {
        crate::impls::expand_alias_head(ty, &self.facts)
    }

    /// Recursively expands `GenericTypeAlias` occurrences (bounded by `fuel`)
    /// so structural unification in `eq_piece` sees through transparent
    /// generic aliases without touching non-generic (potentially recursive)
    /// `TypeAlias` heads.
    pub(super) fn expand_generic_aliases_deep(&self, ty: &Ty, fuel: u8) -> Ty {
        if fuel == 0 {
            return ty.clone();
        }
        if matches!(ty.kind(), InferTy::GenericTypeAlias(..)) {
            let expanded = self.expand_alias_ty(ty);
            if expanded == *ty {
                return expanded;
            }
            return self.expand_generic_aliases_deep(&expanded, fuel - 1);
        }
        ty.map_children(|child| self.expand_generic_aliases_deep(child, fuel))
    }

    /// The sole concrete function type at a callback root: `ty` itself, or
    /// the unique function member nested through unions and type aliases.
    ///
    /// A lambda literal can use that signature even when the other union arms
    /// are non-callable values (`string | Callback`, for example). Multiple
    /// function arms remain ambiguous and provide no context. The traversal is
    /// fuel-bounded because recursive aliases are valid types but cannot offer
    /// a finite unique callback shape.
    pub(super) fn callback_root_fn(&mut self, ty: &Ty) -> Option<Ty> {
        fn collect(
            this: &mut InferenceContext<'_>,
            ty: &Ty,
            callback: &mut Option<Ty>,
            fuel: u8,
        ) -> bool {
            if fuel == 0 {
                return false;
            }
            let expanded = this.expand_alias_ty(ty);
            match expanded.kind() {
                InferTy::Function { .. } => {
                    if callback.is_some() {
                        return false;
                    }
                    *callback = Some(expanded);
                    true
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| collect(this, member, callback, fuel.saturating_sub(1)))
                }
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => false,
                _ => true,
            }
        }

        let mut callback = None;
        collect(self, ty, &mut callback, 16)
            .then_some(callback)
            .flatten()
    }

    /// The element an ARRAY literal adopts from its expectation: the
    /// expected list itself, or the UNIQUE list member of an expected
    /// union - expected-type propagation into aggregates (r-a's
    /// coercion to the expectation). Arrays are INVARIANT (spec:
    /// Variance), so this adoption is what makes `[1, 2, 3]` a
    /// `json[]` against the recursive `json` union; an ambiguous
    /// multi-list union adopts nothing and the literal synthesizes.
    pub(super) fn expected_list_element(&mut self, expected: &Expectation) -> Option<Ty> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::List(element) => Some(element.clone()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    pub(super) fn expected_tuple_elements(
        &mut self,
        expected: &Expectation,
        arity: usize,
    ) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Tuple(elements) if elements.len() == arity => Some(elements.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// The MAP literal's counterpart of `expected_list_element`.
    pub(super) fn expected_map_entry(&mut self, expected: &Expectation) -> Option<(Ty, Ty)> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// Types the operand of a `...operand` in a list or map literal and
    /// answers its type as written and its SHAPE: unsolved variables
    /// committed from their bounds, aliases expanded (a recursive alias
    /// exposes its root), unions normalized.
    ///
    /// The operand is typed exactly once, with no expectation. The literal's
    /// own expectation says nothing about the operand as a whole: the
    /// literal is a fresh container, so only the operand's element (or key
    /// and value) types meet it, in [`Self::check_spread_part`]. The throws
    /// and divergence of the operand flow as any subexpression's do.
    pub(super) fn spread_operand_shape(&mut self, body: &ExprBody, operand: ExprId) -> (Ty, Ty) {
        let ty = self.infer_expr(body, operand, &Expectation::None);
        // The operand's value is consumed here. An implicit unit it carries
        // is a `null` operand, which the shape test rejects by itself.
        self.take_units(operand);
        let shape = self.structurally_resolve(&ty);
        (ty, shape)
    }

    /// The element type a `...operand` contributes to a list literal, or
    /// `None` after reporting that the operand is statically no list.
    ///
    /// Only a type whose shape IS a list qualifies. A nullable list, a union
    /// with any other member (the `baml.json.json` union included),
    /// `unknown`, a map, a class, an interface existential, a type variable
    /// (a bound is an interface, never a list) and a variable inference has
    /// no list evidence for are all rejected: nothing is spread dynamically
    /// and `null` is never read as an empty list. `never` has no values, so
    /// it contributes nothing and is accepted as any diverging element is.
    pub(super) fn infer_list_spread(&mut self, body: &ExprBody, operand: ExprId) -> Option<Ty> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::List(element) => Some(element.clone()),
            InferTy::Never => Some(Ty::never()),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::List);
                None
            }
        }
    }

    /// The key and value types a `...operand` contributes to a map literal:
    /// the map counterpart of [`Self::infer_list_spread`], with the same
    /// rejections (a class instance is no map, and neither is a list).
    pub(super) fn infer_map_spread(
        &mut self,
        body: &ExprBody,
        operand: ExprId,
    ) -> Option<(Ty, Ty)> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
            InferTy::Never => Some((Ty::never(), Ty::never())),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::Map);
                None
            }
        }
    }

    /// Reports a spread operand that is statically no `container`. An
    /// operand whose own typing already failed stays quiet.
    pub(super) fn reject_spread_operand(
        &mut self,
        operand: ExprId,
        ty: Ty,
        shape: &Ty,
        container: SpreadContainer,
    ) {
        if ty.has_error() || shape.has_error() {
            return;
        }
        self.report(PendingDiag::InvalidSpreadOperand {
            expr: operand,
            ty,
            container,
        });
    }

    /// Checks one type a spread operand contributes (`part`: a list's
    /// element type, a map's key or value type) against the slot the
    /// literal's expectation gives it: the subtype check a plain element of
    /// that type gets. The mismatch is recorded at the operand and reads as
    /// a spread's, not as a mismatch of the operand's own type.
    pub(super) fn check_spread_part(
        &mut self,
        operand: ExprId,
        part: &Ty,
        expected: &Ty,
        container: SpreadContainer,
    ) -> bool {
        self.spread_sites.insert(operand, container);
        self.check_fits(operand, part, expected)
    }

    /// Whether `expected` gives `expr` a shape to build at: an aggregate
    /// literal needs a unique list/map arm, a lambda a callback arm. Any
    /// other expression takes the expectation as-is.
    pub(super) fn expectation_shapes(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
    ) -> bool {
        match &body.exprs[expr] {
            Expr::Array { .. } => self.expected_list_element(expected).is_some(),
            Expr::Map { .. } => self.expected_map_entry(expected).is_some(),
            Expr::Tuple { elements } => self
                .expected_tuple_elements(expected, elements.len())
                .is_some(),
            Expr::Lambda(_) => expected
                .only_has_type()
                .cloned()
                .map(|ty| self.structurally_resolve(&ty))
                .and_then(|ty| self.callback_root_fn(&ty))
                .is_some(),
            _ => true,
        }
    }

    /// The arguments a generic constructor's EXPECTED type gives its class:
    /// the unique arm naming the same class, found like the aggregate
    /// literals' arms. Class arguments are invariant, so that arm is the
    /// only instantiation the object can take there.
    pub(super) fn expected_class_args(
        &mut self,
        expected: &Expectation,
        head: &baml_type::DeclName,
    ) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Class(name, args) if name == head => Some(args.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// The instantiation that INFORMS a generic constructor's field values:
    /// each still-open slot takes the argument the expected type gives the
    /// same class. `Box {value: [1]}` returned as `Box<(int | string)[]>`
    /// then builds `[1]` at `(int | string)[]`, instead of committing it
    /// to `int[]` before the return relates `?T`. `None` when every slot
    /// is already determined or the expectation names no unique arm.
    pub(super) fn constructor_arg_hints(
        &mut self,
        expected: &Expectation,
        head: &baml_type::DeclName,
        instantiation: &[Ty],
    ) -> Option<Vec<Ty>> {
        let open: Vec<bool> = instantiation
            .iter()
            .map(|arg| self.table.resolve_completely(arg).has_infer())
            .collect();
        if !open.contains(&true) {
            return None;
        }
        let expected_args = self.expected_class_args(expected, head)?;
        (expected_args.len() == instantiation.len()).then(|| {
            instantiation
                .iter()
                .zip(expected_args)
                .zip(open)
                .map(|((arg, hint), open)| if open { hint } else { arg.clone() })
                .collect()
        })
    }

    /// Checks a constructor field value against its declared type at the
    /// object's `instantiation`. With `hints`, the value is first inferred
    /// against the declared type at the hinted arguments; this only
    /// INFORMS the value (its literals take their shape from it), while
    /// the check that constrains the open slots remains against the
    /// object's own instantiation.
    pub(super) fn check_object_field(
        &mut self,
        body: &ExprBody,
        value: ExprId,
        field_ty: &Ty,
        instantiation: &[Ty],
        hints: Option<&[Ty]>,
    ) {
        let declared = substitute_params(field_ty, instantiation);
        match hints {
            Some(hints) => {
                let hint = substitute_params(field_ty, hints);
                let ty = self.infer_expr_with_hint(body, value, Some(&hint));
                self.check_inferred(value, ty, &declared);
            }
            None => {
                self.check_expr(body, value, &declared);
            }
        }
    }

    /// The single arm of `ty` that `pick` accepts, looking through nested
    /// unions and type aliases. An optional `json` expectation is
    /// `baml.json.json | null`, so resolving only the outer union would
    /// leave the recursive JSON alias hiding its list and map arms. Two
    /// distinct accepted arms are ambiguous and give no context.
    ///
    /// Each instantiated alias application expands at most once per recursion
    /// path (with a finite depth backstop for non-regular cycles like
    /// `Bad<T> = Bad<T[]>`), so both sibling union arms and nested applications
    /// of the same generic alias with different arguments (e.g.
    /// `Opt<Opt<string[]>>`) are visited while cycles terminate cleanly.
    pub(super) fn unique_expected_arm<T>(
        &self,
        ty: &Ty,
        pick: impl Fn(&Ty) -> Option<T>,
        same: impl Fn(&T, &T) -> bool,
    ) -> Option<T> {
        const MAX_ALIAS_EXPAND_DEPTH: usize = 64;

        fn search<T>(
            this: &InferenceContext<'_>,
            ty: &Ty,
            pick: &impl Fn(&Ty) -> Option<T>,
            same: &impl Fn(&T, &T) -> bool,
            expanded: &mut Vec<Ty>,
            found: &mut Option<T>,
        ) -> bool {
            match ty.kind() {
                InferTy::TypeAlias(name) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::alias_def(&this.facts, name) {
                        Some(expansion) => search(
                            this,
                            &Ty::from_plain(&expansion),
                            pick,
                            same,
                            expanded,
                            found,
                        ),
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::GenericTypeAlias(name, args) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::generic_alias_template(
                        &this.facts,
                        name,
                    ) {
                        Some((params, body)) => {
                            let bindings: FxHashMap<baml_type::ParamTy, Ty> =
                                params.into_iter().zip(args.iter().cloned()).collect();
                            let expansion = Ty::from_plain(&body).substitute_bindings(&bindings);
                            search(this, &expansion, pick, same, expanded, found)
                        }
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| search(this, member, pick, same, expanded, found))
                }
                _ => match pick(ty) {
                    Some(arm) if found.as_ref().is_some_and(|prior| !same(prior, &arm)) => false,
                    Some(arm) => {
                        *found = Some(arm);
                        true
                    }
                    None => true,
                },
            }
        }

        let mut found = None;
        search(self, ty, &pick, &same, &mut Vec::new(), &mut found)
            .then_some(found)
            .flatten()
    }
}
