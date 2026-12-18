//! The engine's fact oracle: a [`TypeContext`] implementation backed by
//! HIR's item data, consulted by every subtype/equivalence/canonicalization
//! query. Facts are FAIL-SAFE per the trait's contract: an unanswerable
//! question returns the conservative answer, never a guess.
//!
//! Alias definitions (lazy, cycle-guarded by the normalizer's mu-binders),
//! enum variant sets (complete-set collapse), and the interface facts
//! (`implements_interface`, `interface_requires`, bounds, projections) -
//! all LIVE since I1/I2/I5, backed by the impl registry and the scope's
//! param env.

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
    db: &'db dyn baml_compiler2_hir::Db,
    /// The order of the package whose compilation asks, which a type this
    /// context normalizes is written in. `None` only for a context that
    /// judges and writes nothing ([`Facts::judging`]).
    written: Option<ByPackage<&'db WrittenPackageOrder>>,
    /// The current scope's param env (I2): each rigid variable's declared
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

    pub(crate) fn db(&self) -> &'db dyn baml_compiler2_hir::Db {
        self.db
    }

    /// The bound that `interface` declares for its associated type `assoc`
    /// (`type assoc extends J`), realized at the interface's arguments and with
    /// `self_ty` for `Self`.
    pub(crate) fn associated_type_bound_for(
        &self,
        self_ty: &Ty,
        interface: &Interface,
        assoc: &Name,
    ) -> Vec<Interface> {
        crate::impls::realized_assoc_bound_plain(self.db, interface, self_ty, assoc)
            .and_then(|bound| bound.as_interface())
            .map(|bound| {
                // The bound was lowered without the pins of the interface it is
                // realized at, so a projection of a pinned member can be left in
                // it (`Producer<(Self as Parser).Item>`). Those become their
                // pins first, and the rest is normalized.
                let collapse = |ty: &baml_type::Ty| {
                    let collapsed = crate::interfaces::collapse_self_assoc_projections(
                        ty,
                        &[self_ty],
                        Some(&interface.name),
                        &interface.generics,
                        &interface.associated_types,
                    );
                    baml_type::normalize::normalize(&collapsed, self)
                };
                Interface {
                    name: bound.name,
                    generics: bound.generics.iter().map(collapse).collect(),
                    associated_types: bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), collapse(ty)))
                        .collect(),
                }
            })
            .into_iter()
            .collect()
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
/// retaining the result in a memo. One-shot
/// fact-poor contexts use this directly; repeated scans use a cached context.
pub(crate) fn uncached_alias_def(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> Option<Ty> {
    if let Some(Definition::TypeAlias(alias)) = definition_of(db, name) {
        return Some(crate::lower::type_alias_value(db, alias));
    }
    match crate::package_interface::mounted_type_row(db, name) {
        // A package exports an alias as it is written. A reference by name
        // stands for it as a type (`crate::lower::type_alias_value`).
        Some(crate::package_interface::ExportedType::TypeAlias { resolved, .. }) => {
            Some(crate::lower::interface_as_type(db, resolved))
        }
        _ => None,
    }
}

/// Resolves enum variants without retaining the result in a memo. One-shot
/// fact-poor contexts use this directly; repeated scans use a cached context.
pub(crate) fn uncached_enum_variants(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<Vec<Name>> {
    if let Some(Definition::Enum(enum_loc)) = definition_of(db, name) {
        return Some(
            baml_compiler2_hir::item_data::enum_data(db, enum_loc)
                .variants
                .iter()
                .map(|variant| variant.name.clone())
                .collect(),
        );
    }
    match crate::package_interface::mounted_type_row(db, name) {
        Some(crate::package_interface::ExportedType::Enum { variants, .. }) => {
            Some(variants.clone())
        }
        _ => None,
    }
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

    // -- Interface facts (I1: the impl registry answers; bounds and
    // projections stay conservative until I2/I5) ------------------------------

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
            8,
        )
    }

    fn associated_type_bound(&self, interface: &Interface, assoc: Name) -> Vec<Interface> {
        // `Self` stays symbolic (the trait's contract: the oracle is a function
        // of the reference, not an implementor).
        let symbolic_self = Ty::TypeVar(ParamTy::new(0, Name::new("Self")));
        self.associated_type_bound_for(&symbolic_self, interface, &assoc)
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
        // fuel across the reduction chain (the TIR-side precedent).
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
        // What is known of a type that stands for others is its bounds: a
        // parameter's, or those its interface declares for an associated type
        // (`type X extends Iterable<Item = int>`). A projection that gets
        // here is one that did not reduce.
        let rigid_bounds = match base {
            Ty::TypeVar(param) => Some(self.type_var_bound(param)),
            Ty::AssociatedTypeProjection {
                base: of,
                interface: declaring,
                member: associated,
            } => Some(self.associated_type_bound_for(of, declaring, associated)),
            _ => None,
        };
        if let Some(bounds) = rigid_bounds {
            let base_interned = crate::impls::interned_ty(base);
            let mut candidates: Vec<baml_type::interned::Ty> = Vec::new();
            for bound in bounds {
                let have = InferInterface::from_constraint(&bound);
                for head in crate::impls::requires_heads(self.db, &have, &base_interned, 8) {
                    if !crate::impls::head_matches(&head, &target, &eq) {
                        continue;
                    }
                    // Param-env pins ONLY (rustc's projection discipline
                    // for a param base): the declared default belongs to
                    // impl selection - an impl may override it - so an
                    // unpinned member stays a rigid projection, resolved
                    // per-receiver at runtime.
                    let value = head
                        .associated_types
                        .iter()
                        .find(|(name, _)| name == member)
                        .map(|(_, ty)| ty.clone());
                    // Identity dedup (hash-consing makes handle equality
                    // structural identity): merging by relate-equivalence
                    // let compatible-but-distinct candidates collapse into
                    // a forced pick; distinct spellings now stay distinct
                    // and disagree into Opaque, the ambiguity disposition.
                    if let Some(value) = value
                        && !candidates.contains(&value)
                    {
                        candidates.push(value);
                    }
                }
            }
            // Such a type reaches no impl, so its bounds decide alone.
            return match candidates.as_slice() {
                [only] => match baml_type::interned::ClosedTy::try_from(only) {
                    Ok(only) => ProjectionStep::Reduced(only.to_plain()),
                    // An open candidate cannot reduce — fail closed.
                    Err(_) => ProjectionStep::Opaque,
                },
                _ => ProjectionStep::Opaque,
            };
        }
        if let Ty::Interface(name, args, pins) = base {
            if let Some((_, pin)) = pins.iter().find(|(pin_name, _)| pin_name == member) {
                return ProjectionStep::Reduced(pin.clone());
            }
            // An existential fixes an omitted defaulted member to the
            // default, with `Self` = the base itself (so a
            // Self-referencing default resolves against the base's pins).
            let base_target = InferInterface::new(
                name.clone(),
                args.iter()
                    .map(crate::impls::interned_ty)
                    .collect::<Vec<_>>()
                    .into_boxed_slice(),
                pins.iter()
                    .map(|(pin_name, ty)| (pin_name.clone(), crate::impls::interned_ty(ty)))
                    .collect(),
            );
            let Some(base_interned) = crate::impls::try_interned_ty(base) else {
                return ProjectionStep::Opaque;
            };
            // A pin inherited through the requires closure (`interface Child
            // requires Parent<Item = int>`; the projection asks for
            // `Parent.Item` on a `Child` existential): elaborate the base's
            // closure and read the matching heads' pins — rustc's supertrait
            // elaboration, after the base's own reference and before its
            // declared default. Same discipline as the rigid-var branch: the
            // closure keeps heads with different pins, so all matching heads
            // vote — one agreed value reduces, a disagreement stays an
            // opaque projection (never the declared default, which the
            // conflicting requirements have both overridden).
            let mut inherited = Vec::new();
            for head in crate::impls::requires_heads(self.db, &base_target, &base_interned, 8) {
                if !crate::impls::head_matches(&head, &target, &eq) {
                    continue;
                }
                if let Some((_, ty)) = head
                    .associated_types
                    .iter()
                    .find(|(name, _)| name == member)
                    && !inherited
                        .iter()
                        .any(|have| crate::impls::eq_admitted(have, ty, &eq))
                {
                    inherited.push(ty.clone());
                }
            }
            match inherited.as_slice() {
                [only] => {
                    // Fail closed, as the other answers here do: an open
                    // candidate cannot reduce.
                    return match baml_type::interned::ClosedTy::try_from(only) {
                        Ok(only) => ProjectionStep::Reduced(only.to_plain()),
                        Err(_) => ProjectionStep::Opaque,
                    };
                }
                [] => {}
                _ => return ProjectionStep::Opaque,
            }
            if let Some(default) =
                crate::impls::realized_assoc_default(self.db, &base_target, &base_interned, member)
            {
                return match baml_type::interned::ClosedTy::try_from(&default) {
                    Ok(default) => ProjectionStep::Reduced(default.to_plain()),
                    Err(_) => ProjectionStep::Opaque,
                };
            }
            return ProjectionStep::Opaque;
        }
        let Some(base_interned) = crate::impls::try_interned_ty(base) else {
            return ProjectionStep::Opaque;
        };
        if let Some(resolved) = crate::impls::resolve_impl(self.db, &base_interned, &target)
            && let Some(pin) =
                crate::impls::resolved_pin(self.db, &resolved, &base_interned, member)
        {
            return match baml_type::interned::ClosedTy::try_from(&pin) {
                Ok(pin) => ProjectionStep::Reduced(pin.to_plain()),
                Err(_) => ProjectionStep::Opaque,
            };
        }
        ProjectionStep::Opaque
    }
}
