//! The engine's fact oracle: a [`TypeContext`] implementation backed by
//! HIR's item data, consulted by every subtype/equivalence/canonicalization
//! query. Facts are FAIL-SAFE per the trait's contract: an unanswerable
//! question returns the conservative answer, never a guess.
//!
//! Alias definitions (lazy, cycle-guarded by the normalizer's mu-binders),
//! enum variant sets (complete-set collapse), and the interface facts
//! (`implements_interface`, `interface_requires`, bounds, projections),
//! backed by the impl registry and the scope's param env.

use baml_base::SourceRoot;
use baml_compiler2_hir::{
    contributions::Definition,
    package::{WrittenPackageOrder, lang_roots, written_package_order},
};
use baml_type::{
    DeclName, Interface, Name, ParamTy, Ty,
    interned::InferInterface,
    normalize::{
        ByPackage, ProjectionStep, TypeContext, WellKnownHead, WrittenOrder, well_known_decl,
    },
};

use crate::layout;

type GenericAliasTemplateCache =
    std::cell::RefCell<rustc_hash::FxHashMap<DeclName, Option<(Vec<ParamTy>, Ty)>>>;

pub struct Facts<'db> {
    pub(crate) db: &'db dyn baml_compiler2_hir::Db,
    /// The order of the package whose compilation asks, which a type this
    /// context normalizes is written in. `None` only for a context that
    /// judges and writes nothing ([`Facts::judging`]).
    written: Option<ByPackage<&'db WrittenPackageOrder>>,
    /// The current scope's param env: each rigid variable's declared
    /// bound conjunction, as plain constraints (the trait's vocabulary).
    bounds: rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    /// Canonicalization asks for the same recursive alias and enum facts many
    /// times inside one body. Cache the owned plain rows at the oracle boundary
    /// instead of repeatedly materializing them from interned compiler data.
    generic_alias_templates: GenericAliasTemplateCache,
    enum_variants: std::cell::RefCell<rustc_hash::FxHashMap<DeclName, Option<Vec<Name>>>>,
}

impl<'db> Facts<'db> {
    /// The facts as `owner`'s compilation sees them, outside any generic
    /// scope.
    pub fn new(db: &'db dyn baml_compiler2_hir::Db, owner: SourceRoot) -> Facts<'db> {
        Facts::with_bounds(db, owner, rustc_hash::FxHashMap::default())
    }

    /// The facts as `owner`'s compilation sees them, in a scope with
    /// `bounds`.
    pub fn with_bounds(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: SourceRoot,
        bounds: rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    ) -> Facts<'db> {
        Facts {
            written: Some(ByPackage(written_package_order(db, owner))),
            ..Facts::judging(db, bounds)
        }
    }

    /// The facts for a judgment that writes nothing: is this a subtype, are
    /// these equal, which impl applies. A type it normalizes has its unions
    /// in session order, so nothing it returns may reach an artifact, a
    /// rendering, or anything else that outlives the session.
    pub fn judging(
        db: &'db dyn baml_compiler2_hir::Db,
        bounds: rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    ) -> Facts<'db> {
        Facts {
            db,
            written: None,
            bounds,
            generic_alias_templates: std::cell::RefCell::new(rustc_hash::FxHashMap::default()),
            enum_variants: std::cell::RefCell::new(rustc_hash::FxHashMap::default()),
        }
    }

    /// `ty` with a top-level alias chain followed to its target, at most
    /// `fuel` steps (a cyclic, unknown, or size-budget-exceeding alias stays as
    /// written).
    pub(crate) fn unfold_alias(&self, mut ty: Ty, fuel: usize) -> Ty {
        for _ in 0..fuel {
            match &ty {
                Ty::TypeAlias(name) => match self.alias_def(name) {
                    Some(target) => ty = target,
                    None => break,
                },
                Ty::GenericTypeAlias(name, args) => match self.generic_alias_template(name) {
                    Some((params, body)) => {
                        match bounded_substitute_ty(&params, &body, args, MAX_PLAIN_TY_NODES) {
                            Some(target) => ty = target,
                            None => break,
                        }
                    }
                    None => break,
                },
                _ => break,
            }
        }
        ty
    }

    /// Bound one more rigid parameter: a body's `let type T extends I = …`
    /// binding, which enters the env where its statement runs.
    pub fn add_bounds(&mut self, param: ParamTy, bounds: Vec<Interface>) {
        self.bounds.insert(param, bounds);
    }

    /// The scope's param env verbatim - the overlap oracle's `bounds` input
    /// shares this shape (`TypeVarBoundsMap`).
    pub fn bounds(&self) -> &rustc_hash::FxHashMap<ParamTy, Vec<Interface>> {
        &self.bounds
    }

    /// Where the language packages are installed.
    pub fn lang(&self) -> baml_base::LangRoots {
        lang_roots(self.db)
    }

    /// Resolves a qualified name back to its definition through the owning
    /// package's canonical HIR items.
    pub fn definition_of(&self, name: &DeclName) -> Option<Definition<'db>> {
        definition_of(self.db, name)
    }
}

/// The source definition a qualified type name points at, if its package is
/// served from source and declares the item.
///
/// A root served from its interface answers `None` outright: it has no
/// files, so it has no declarations of this kind. Its declarations are its
/// ROWS, read through the `extern_loc` row reads — one lane for every
/// consumer.
pub fn definition_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<Definition<'db>> {
    if baml_compiler2_hir::package::is_served_from_interface(db, name.root()) {
        return None;
    }
    baml_compiler2_hir::package::package_items(db, name.root())
        .lookup_type(name.namespace(), name.name())
}

/// Resolves a generic type alias's `(generic_params, body)` without caching.
pub(crate) fn uncached_generic_alias_template(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<(Vec<ParamTy>, Ty)> {
    let alias = layout::alias_ref_of(db, name)?;
    Some((
        layout::alias_generic_params(db, alias),
        layout::alias_value(db, alias),
    ))
}

/// The template that unfolding the alias `name` instantiates. A generic alias
/// on a cycle has none: it is an error at its declaration (E0068), and
/// unfolding one instantiation of it only reaches the next.
pub(crate) fn unfoldable_alias_template(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<(Vec<ParamTy>, Ty)> {
    let template = uncached_generic_alias_template(db, name)?;
    let on_cycle = !template.0.is_empty()
        && crate::lower::package_alias_cycles(db, name.root())
            .binary_search(name)
            .is_ok();
    (!on_cycle).then_some(template)
}

/// Hard node-count ceiling when materializing a plain [`Ty`] through generic
/// alias substitution. Guards against exponential doubling chains like
/// `Ai<T> = A(i-1)<(T, T)>` exhausting memory in the compiler.
pub(crate) const MAX_PLAIN_TY_NODES: usize = 16_384;

/// Substitutes `params -> args` into `body`, taking the size of the result from
/// `remaining`; `None` as soon as that runs out.
fn bounded_substitute_into(
    params: &[ParamTy],
    body: &Ty,
    args: &[Ty],
    remaining: &mut usize,
) -> Option<Ty> {
    let mut left = Some(*remaining);
    let substituted = baml_type::unify::rewrite_ty(body, &mut |node| {
        let arg = match node {
            Ty::TypeVar(var) => params
                .iter()
                .position(|param| param == var)
                .and_then(|index| args.get(index)),
            _ => None,
        };
        left = left.and_then(|left| left.checked_sub(arg.map_or(1, node_count)));
        // Out of budget: stop descending, the result is dropped.
        if left.is_none() {
            return Some(Ty::Never);
        }
        arg.cloned()
    });
    *remaining = left?;
    Some(substituted)
}

pub(crate) fn node_count(ty: &Ty) -> usize {
    let mut count = 1;
    ty.visit_children(&mut |child| count += node_count(child));
    count
}

/// Substitute `params -> args` into `body`, returning `None` if the resulting
/// plain [`Ty`] tree would exceed `max_nodes` nodes.
pub(crate) fn bounded_substitute_ty(
    params: &[ParamTy],
    body: &Ty,
    args: &[Ty],
    max_nodes: usize,
) -> Option<Ty> {
    let mut remaining = max_nodes;
    bounded_substitute_into(params, body, args, &mut remaining)
}

/// Resolves a generic type alias application `name<args..>` by substituting
/// `params -> args` into its body, without caching. Returns `None` if the
/// alias is unknown or the substituted type would exceed `MAX_PLAIN_TY_NODES`.
pub fn uncached_generic_alias_def(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
    args: &[Ty],
) -> Option<Ty> {
    let (params, body) = unfoldable_alias_template(db, name)?;
    bounded_substitute_ty(&params, &body, args, MAX_PLAIN_TY_NODES)
}

/// Recursively expands every `Ty::GenericTypeAlias` application in `ty`
/// (cycle-guarded along the active expansion path and bounded by
/// `MAX_PLAIN_TY_NODES`) so the result can be narrowed into
/// [`baml_type::RuntimeTy`].
pub fn expand_generic_aliases(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Ty {
    fn go(
        db: &dyn baml_compiler2_hir::Db,
        ty: &Ty,
        active: &mut Vec<DeclName>,
        remaining_budget: &mut usize,
    ) -> Ty {
        baml_type::unify::rewrite_ty(ty, &mut |node| {
            if let Ty::GenericTypeAlias(name, args) = node {
                if active.contains(name) || *remaining_budget == 0 {
                    return None;
                }
                // Expand arguments before pushing `name` so nested applications
                // like `Id<Id<int>>` expand all layers without tripping the
                // cycle guard on `name`.
                let expanded_args: Vec<Ty> = args
                    .iter()
                    .map(|a| go(db, a, active, remaining_budget))
                    .collect();
                let (params, body) = unfoldable_alias_template(db, name)?;
                let Some(expanded) =
                    bounded_substitute_into(&params, &body, &expanded_args, remaining_budget)
                else {
                    *remaining_budget = 0;
                    return None;
                };
                active.push(name.clone());
                let result = go(db, &expanded, active, remaining_budget);
                active.pop();
                return Some(result);
            }
            None
        })
    }
    let mut remaining_budget = MAX_PLAIN_TY_NODES;
    go(db, ty, &mut Vec::new(), &mut remaining_budget)
}

/// Resolves enum variants without retaining the result in a memo. One-shot
/// fact-poor contexts use this directly; repeated scans use a cached context.
pub(crate) fn uncached_enum_variants(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<Vec<Name>> {
    Some(layout::enum_variants(db, layout::enum_ref_of(db, name)?))
}

impl TypeContext for Facts<'_> {
    fn head_order(&self) -> Option<&dyn WrittenOrder<DeclName>> {
        self.written
            .as_ref()
            .map(|order| order as &dyn WrittenOrder<DeclName>)
    }

    fn well_known(&self, head: WellKnownHead) -> Option<DeclName> {
        well_known_decl(lang_roots(self.db), head)
    }

    fn alias_def(&self, name: &DeclName) -> Option<Ty> {
        Some(layout::alias_value(
            self.db,
            layout::alias_ref_of(self.db, name)?,
        ))
    }

    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, Ty)> {
        if let Some(cached) = self.generic_alias_templates.borrow().get(name) {
            return cached.clone();
        }
        let resolved = unfoldable_alias_template(self.db, name);
        self.generic_alias_templates
            .borrow_mut()
            .insert(name.clone(), resolved.clone());
        resolved
    }

    fn enum_variants(&self, name: &DeclName) -> Option<Vec<Name>> {
        if let Some(cached) = self.enum_variants.borrow().get(name) {
            return cached.clone();
        }
        let resolved = uncached_enum_variants(self.db, name);
        self.enum_variants
            .borrow_mut()
            .insert(name.clone(), resolved.clone());
        resolved
    }

    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        let concrete = crate::impls::interned_ty(concrete);
        let target = InferInterface::from_constraint(interface);
        crate::impls::implements_interface(self.db, self, &concrete, &target)
    }

    fn interface_has_unconditional_default(&self, interface: &Interface) -> bool {
        let target = InferInterface::from_constraint(interface);
        crate::impls::has_unconditional_default(self.db, &target)
    }

    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface> {
        self.bounds.get(param).cloned().unwrap_or_default()
    }

    fn interface_requires(&self, sub: &Interface, sup: &Interface) -> bool {
        let sub = InferInterface::from_constraint(sub);
        // No better subject at this fact boundary: `Self` in `sub`'s
        // requires targets realizes as the existential itself (rustc's
        // `dyn A: B` elaboration).
        let subject = sub.existential();
        crate::impls::interface_requires(
            self.db,
            &sub,
            &InferInterface::from_constraint(sup),
            &subject,
        )
    }

    fn associated_type_bound(&self, interface: &Interface, assoc: Name) -> Vec<Interface> {
        // The declared `type assoc extends J`, realized at the qualifier's
        // args with `Self` left symbolic (the trait's contract: the oracle
        // is a function of the reference, not an implementor) - rustc's
        // `explicit_item_bounds` instantiated.
        let symbolic_self = Ty::TypeVar(ParamTy::new(0, Name::new("Self")));
        crate::impls::realized_assoc_bound_plain(self.db, interface, &symbolic_self, &assoc)
            .and_then(|bound| bound.as_interface())
            .map(|bound| {
                // Reduce sibling-pin projections the substitution left behind
                // (`Producer<(Self as Parser).Item>` with `Item` pinned on the
                // qualifier -> the pin): TIR re-lowered the bound with the
                // realized pins in scope, so its callers always saw the
                // collapsed form; hir_ty realizes a once-lowered form by
                // substitution, so collapse here at the oracle boundary — the
                // qualifier's own pins first (the declared bound's projection
                // rides the pinless declaration ref, which `project` cannot
                // answer from a bare symbolic `Self`), then normalize.
                let collapse = |ty: &baml_type::Ty| {
                    let collapsed = crate::interfaces::collapse_self_assoc_projections(
                        ty,
                        &[&symbolic_self],
                        &interface.name,
                        &interface.generics,
                        &interface.associated_types,
                    );
                    baml_type::normalize::normalize(&collapsed, self)
                };
                bound.map_tys(collapse)
            })
            .into_iter()
            .collect()
    }

    /// Single-step projection reduction, in rustc's `project.rs` candidate
    /// order: param-env candidates first (the qualifier's own pin, then a
    /// rigid var's carried bounds elaborated through the `requires`
    /// closure - several DISAGREEING candidates are an ambiguity and stay
    /// Opaque, never pick-first), then the base's own reference (an
    /// existential's pin or its interface's default), then impl candidates
    /// (the registry; binding-else-default inside `resolved_pin`). An
    /// unpinned member of a written reference realizes its declared
    /// DEFAULT - the spec's fill-at-reference rule, deliberately broader
    /// than rustc (documented at `realized_assoc_default`).
    fn project(
        &self,
        base: &Ty,
        interface: &Interface,
        member: &Name,
        // Single-step: the canonical `from_ty` walk decrements its own
        // fuel across the reduction chain.
        _fuel: u32,
    ) -> ProjectionStep {
        if let Some((_, pin)) = interface
            .associated_types
            .iter()
            .find(|(name, _)| name == member)
        {
            return ProjectionStep::Reduced(pin.clone());
        }
        let target = InferInterface::from_constraint(interface);
        let eq = crate::impls::AliasOnlyFacts::new(self.db);
        let unfolded_base;
        let base = if matches!(base, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) {
            unfolded_base = self.unfold_alias(base.clone(), 64);
            &unfolded_base
        } else {
            base
        };
        let base_interned = crate::impls::interned_ty(base);
        // An open answer cannot reduce: fail closed.
        let step = |value: Option<baml_type::interned::Ty>| match value
            .map(|value| baml_type::interned::ClosedTy::try_from(&value))
        {
            Some(Ok(value)) => ProjectionStep::Reduced(value.to_plain()),
            _ => ProjectionStep::Opaque,
        };
        // What a type parameter or an existential is known to implement: its
        // bounds, or the interface it names.
        let named = base.as_interface();
        let known = match base {
            Ty::TypeVar(param) => Some(self.type_var_bound(param)),
            _ => named.clone().map(|named| vec![named]),
        };
        if let Some(known) = known {
            // The pins the matching heads of the `requires` closure write
            // (rustc's supertrait elaboration). They all vote: one agreed
            // value reduces, a disagreement stays an opaque projection.
            let mut pins: Vec<baml_type::interned::Ty> = Vec::new();
            for root in &known {
                let root = InferInterface::from_constraint(root);
                for head in crate::impls::requires_heads(self.db, &root, &base_interned) {
                    if crate::impls::head_matches(&head, &target, &eq)
                        && let Some((_, pin)) = head
                            .associated_types
                            .iter()
                            .find(|(name, _)| name == member)
                        && !pins
                            .iter()
                            .any(|have| crate::impls::eq_admitted(have, pin, &eq))
                    {
                        pins.push(pin.clone());
                    }
                }
            }
            if !pins.is_empty() {
                return step(<[_; 1]>::try_from(pins).ok().map(|[pin]| pin));
            }
            // An existential fixes the defaults of the interface it names,
            // with itself as `Self`. A bound and a required interface do not:
            // the implementor may bind the member otherwise.
            return step(
                named
                    .map(|named| InferInterface::from_constraint(&named))
                    .filter(|named| crate::impls::head_matches(named, &target, &eq))
                    .and_then(|named| {
                        crate::impls::realized_assoc_default(
                            self.db,
                            &named,
                            &base_interned,
                            member,
                        )
                    }),
            );
        }
        match impl_pin(self.db, base.clone(), interface.clone(), member.clone()) {
            Some(value) => ProjectionStep::Reduced(value),
            None => ProjectionStep::Opaque,
        }
    }
}

/// What the implementation of `interface` for `base` gives for `member`.
///
/// A member can be defined by itself: selecting the implementation of
/// `Conv<Self.Out>` in `type Out = (Self as Conv<Self.Out>).R` takes `Out`. Such
/// a member has no value. Reaching the same question again is a cycle of this
/// query; a definition that asks a larger one each time stops at
/// [`MAX_PROJECTION_NESTING`].
#[allow(clippy::needless_pass_by_value)]
#[salsa::tracked(
    returns(clone),
    cycle_initial = |_db, _id, _base, _interface, _member| None,
    cycle_fn = |_db, _cycle, _last, _value, _base, _interface, _member| None,
)]
fn impl_pin(
    db: &dyn baml_compiler2_hir::Db,
    base: Ty,
    interface: Interface,
    member: Name,
) -> Option<Ty> {
    let nesting = interface.generics.iter().map(projection_nesting).max();
    if nesting.unwrap_or(0).max(projection_nesting(&base)) > MAX_PROJECTION_NESTING {
        return None;
    }
    let base = crate::impls::interned_ty(&base);
    let target = InferInterface::from_constraint(&interface);
    let resolved = crate::impls::resolve_impl(db, &base, &target)?;
    let value = crate::impls::resolved_pin(db, resolved.facts, &resolved.bindings, &base, &member)?;
    let value = baml_type::interned::ClosedTy::try_from(&value).ok()?;
    Some(value.to_plain())
}

const MAX_PROJECTION_NESTING: usize = 8;

/// How many projections contain one another in `ty`.
fn projection_nesting(ty: &Ty) -> usize {
    let mut deepest = 0;
    ty.visit_children(&mut |child| deepest = deepest.max(projection_nesting(child)));
    deepest + usize::from(matches!(ty, Ty::AssociatedTypeProjection { .. }))
}
