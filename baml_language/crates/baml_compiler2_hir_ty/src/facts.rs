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

/// The `implements` block that `Self` stands for in one of its own bindings,
/// where the block's target is one of its parameters
/// (`implement<T> I for T`). No search among the blocks finds such a block by
/// its target, so what it binds is asked of it directly.
#[derive(Clone)]
pub(crate) struct SelfBlock<'db> {
    pub(crate) self_param: ParamTy,
    /// What the block implements, with no associated types written on it.
    pub(crate) interface: Interface,
    pub(crate) block: baml_compiler2_hir::loc::ImplLoc<'db>,
}

pub struct Facts<'db> {
    pub(crate) db: &'db dyn baml_compiler2_hir::Db,
    /// The order of the package whose compilation asks, which a type this
    /// context normalizes is written in. `None` only for a context that
    /// judges and writes nothing ([`Facts::judging`]).
    written: Option<ByPackage<&'db WrittenPackageOrder>>,
    /// The current scope's param env: each rigid variable's declared
    /// bound conjunction, as plain constraints (the trait's vocabulary).
    bounds: rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    self_block: Option<SelfBlock<'db>>,
    /// Canonicalization asks for the same recursive alias and enum facts many
    /// times inside one body. Cache the owned plain rows at the oracle boundary
    /// instead of repeatedly materializing them from interned compiler data.
    alias_defs: std::cell::RefCell<rustc_hash::FxHashMap<DeclName, Option<Ty>>>,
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
            self_block: None,
            alias_defs: std::cell::RefCell::new(rustc_hash::FxHashMap::default()),
            enum_variants: std::cell::RefCell::new(rustc_hash::FxHashMap::default()),
        }
    }

    /// See [`SelfBlock`].
    #[must_use]
    pub(crate) fn with_self_block(mut self, self_block: Option<SelfBlock<'db>>) -> Facts<'db> {
        self.self_block = self_block;
        self
    }

    /// `ty` with a top-level alias chain followed to its target
    /// ([`unfold_alias_with`]).
    pub(crate) fn unfold_alias(&self, ty: Ty) -> Ty {
        unfold_alias_with(ty, |name| self.alias_def(name))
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

/// `ty` with a top-level alias chain followed to its target. A chain that
/// returns to an alias it has read names no type (E0068 at the declaration),
/// and stops there; an unknown alias stays as written.
pub(crate) fn unfold_alias_with(mut ty: Ty, alias_def: impl Fn(&DeclName) -> Option<Ty>) -> Ty {
    let mut seen: Vec<DeclName> = Vec::new();
    while let Ty::TypeAlias(name) = &ty
        && !seen.contains(name)
        && let Some(target) = alias_def(name)
    {
        seen.push(name.clone());
        ty = target;
    }
    ty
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

/// The type a reference to the alias `name` stands for, resolved without
/// retaining the result in a memo. One-shot fact-poor contexts use this
/// directly; repeated scans use a cached context.
pub(crate) fn uncached_alias_def(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> Option<Ty> {
    Some(layout::alias_value(db, layout::alias_ref_of(db, name)?))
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
        if let Some(cached) = self.alias_defs.borrow().get(name) {
            return cached.clone();
        }
        let resolved = uncached_alias_def(self.db, name);
        self.alias_defs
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
        let rigid = crate::impls::RigidBounds::Judge(self);
        crate::impls::resolve_implementation(self.db, rigid, &concrete, &target).is_some()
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
                // qualifier -> the pin): the qualifier's own pins first (the
                // declared bound's projection rides the pinless declaration
                // ref, which `project` cannot answer from a bare symbolic
                // `Self`), then normalize.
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
    /// (the registry, through `resolved_pin`). An unpinned member of a
    /// written reference realizes its declared DEFAULT - the spec's
    /// fill-at-reference rule, deliberately broader than rustc (documented
    /// at `realized_assoc_default`).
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
        let base = if matches!(base, Ty::TypeAlias(_)) {
            unfolded_base = self.unfold_alias(base.clone());
            &unfolded_base
        } else {
            base
        };
        if let Ty::TypeVar(param) = base
            && let Some(own) = &self.self_block
            && own.self_param == *param
            && own.interface.name == interface.name
            && own.interface.generics == interface.generics
        {
            return match &crate::impl_bindings::impl_associated_type(
                self.db,
                own.block,
                member.clone(),
            )
            .ty
            {
                Some(ty) => ProjectionStep::Reduced(ty.to_plain()),
                None => ProjectionStep::Opaque,
            };
        }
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
        step(
            crate::impls::resolve_impl(self.db, &base_interned, &target)
                .and_then(|resolved| crate::impls::resolved_pin(self.db, &resolved, member)),
        )
    }
}
