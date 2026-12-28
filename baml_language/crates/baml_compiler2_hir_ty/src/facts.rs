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

type GenericAliasTemplateCache =
    std::cell::RefCell<rustc_hash::FxHashMap<DeclName, Option<(Vec<ParamTy>, Ty)>>>;

pub struct Facts<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    /// The order of the package whose compilation asks, which a type this
    /// context normalizes is written in. `None` only for a context that
    /// judges and writes nothing ([`Facts::judging`]).
    written: Option<ByPackage<&'db WrittenPackageOrder>>,
    /// The current scope's param env (I2): each rigid variable's declared
    /// bound conjunction, as plain constraints (the trait's vocabulary).
    bounds: rustc_hash::FxHashMap<ParamTy, Vec<Interface>>,
    /// Canonicalization asks for the same recursive alias and enum facts many
    /// times inside one body. Cache the owned plain rows at the oracle boundary
    /// instead of repeatedly materializing them from interned compiler data.
    alias_defs: std::cell::RefCell<rustc_hash::FxHashMap<DeclName, Option<Ty>>>,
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
            alias_defs: std::cell::RefCell::new(rustc_hash::FxHashMap::default()),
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

/// Resolves an alias without retaining the result in a memo. One-shot
/// fact-poor contexts use this directly; repeated scans use a cached context.
pub(crate) fn uncached_alias_def(db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> Option<Ty> {
    if let Some(Definition::TypeAlias(alias)) = definition_of(db, name) {
        return Some(crate::lower::type_alias_value(db, alias));
    }
    match crate::package_interface::mounted_type_row(db, name) {
        Some(crate::package_interface::ExportedType::TypeAlias { resolved, .. }) => {
            Some(resolved.clone())
        }
        _ => None,
    }
}

/// Resolves a generic type alias's `(generic_params, body)` without caching.
pub(crate) fn uncached_generic_alias_template(
    db: &dyn baml_compiler2_hir::Db,
    name: &DeclName,
) -> Option<(Vec<ParamTy>, Ty)> {
    if let Some(Definition::TypeAlias(alias)) = definition_of(db, name) {
        let params = crate::lower::type_alias_generic_frame(db, alias);
        let body = crate::lower::type_alias_value(db, alias);
        return Some((params, body));
    }
    match crate::package_interface::mounted_type_row(db, name) {
        Some(crate::package_interface::ExportedType::TypeAlias {
            generic_params,
            resolved,
            ..
        }) => Some((generic_params.clone(), resolved.clone())),
        _ => None,
    }
}

/// Hard node-count ceiling when materializing a plain [`Ty`] through generic
/// alias substitution. Guards against exponential doubling chains like
/// `Ai<T> = A(i-1)<(T, T)>` exhausting memory in the compiler.
pub(crate) const MAX_PLAIN_TY_NODES: usize = 16_384;

/// Single-pass bounded substitution of `params -> args` into `body`,
/// decrementing `remaining` per node and returning `None` as soon as the budget
/// runs out. Passing `params = &[]` acts as a bounded clone for `TypeVar` hits.
fn bounded_substitute_into(
    params: &[ParamTy],
    body: &Ty,
    args: &[Ty],
    remaining: &mut usize,
) -> Option<Ty> {
    if let Ty::TypeVar(var) = body
        && let Some(idx) = params.iter().position(|p| p == var)
        && let Some(arg) = args.get(idx)
    {
        return bounded_substitute_into(&[], arg, &[], remaining);
    }
    *remaining = remaining.checked_sub(1)?;
    let rec_slice = |xs: &[Ty], rem: &mut usize| -> Option<Box<[Ty]>> {
        xs.iter()
            .map(|t| bounded_substitute_into(params, t, args, rem))
            .collect()
    };
    let rec_assoc = |xs: &[(Name, Ty)], rem: &mut usize| -> Option<Box<[(Name, Ty)]>> {
        xs.iter()
            .map(|(n, t)| Some((n.clone(), bounded_substitute_into(params, t, args, rem)?)))
            .collect()
    };
    Some(match body {
        Ty::List(inner) => Ty::List(Box::new(bounded_substitute_into(
            params, inner, args, remaining,
        )?)),
        Ty::Map { key, value } => Ty::Map {
            key: Box::new(bounded_substitute_into(params, key, args, remaining)?),
            value: Box::new(bounded_substitute_into(params, value, args, remaining)?),
        },
        Ty::Future(v, e) => Ty::Future(
            Box::new(bounded_substitute_into(params, v, args, remaining)?),
            Box::new(bounded_substitute_into(params, e, args, remaining)?),
        ),
        Ty::Class(n, xs) => Ty::Class(n.clone(), rec_slice(xs, remaining)?),
        Ty::GenericTypeAlias(n, xs) => Ty::GenericTypeAlias(n.clone(), rec_slice(xs, remaining)?),
        Ty::Tuple(xs) => Ty::Tuple(rec_slice(xs, remaining)?),
        Ty::Union(xs) => {
            let members = rec_slice(xs, remaining)?;
            if params.is_empty() {
                Ty::Union(members)
            } else {
                baml_type::unify::normalize_union_members(members)
            }
        }
        Ty::Interface(n, xs, assoc) => Ty::Interface(
            n.clone(),
            rec_slice(xs, remaining)?,
            rec_assoc(assoc, remaining)?,
        ),
        Ty::Function {
            params: fp,
            ret,
            throws,
        } => Ty::Function {
            params: fp
                .iter()
                .map(|p| {
                    Some(baml_type::FunctionParamTy {
                        name: p.name.clone(),
                        ty: bounded_substitute_into(params, &p.ty, args, remaining)?,
                        mode: p.mode,
                    })
                })
                .collect::<Option<_>>()?,
            ret: Box::new(bounded_substitute_into(params, ret, args, remaining)?),
            throws: Box::new(bounded_substitute_into(params, throws, args, remaining)?),
        },
        Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => Ty::AssociatedTypeProjection {
            base: Box::new(bounded_substitute_into(params, base, args, remaining)?),
            interface: Box::new(Interface {
                name: interface.name.clone(),
                generics: rec_slice(&interface.generics, remaining)?,
                associated_types: rec_assoc(&interface.associated_types, remaining)?,
            }),
            member: member.clone(),
        },
        _ => body.clone(),
    })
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
    let (params, body) = uncached_generic_alias_template(db, name)?;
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
                let (params, body) = uncached_generic_alias_template(db, name)?;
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

    fn generic_alias_template(&self, name: &DeclName) -> Option<(Vec<ParamTy>, Ty)> {
        if let Some(cached) = self.generic_alias_templates.borrow().get(name) {
            return cached.clone();
        }
        let resolved = uncached_generic_alias_template(self.db, name);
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

    // -- Interface facts (I1: the impl registry answers; bounds and
    // projections stay conservative until I2/I5) ------------------------------

    fn implements_interface(&self, concrete: &Ty, interface: &Interface) -> bool {
        let concrete = crate::impls::interned_ty(concrete);
        let target = InferInterface::from_constraint(interface);
        if let Some(eligible) =
            crate::impls::conditional_structural_verdict(self.db, self, &concrete, &target)
        {
            return eligible;
        }
        crate::impls::implements_interface(self.db, &concrete, &target)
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
        let base = if matches!(base, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) {
            unfolded_base = self.unfold_alias(base.clone(), 64);
            &unfolded_base
        } else {
            base
        };
        // A rigid projection base (`(T as Ser).S`) answers from its
        // associated type's declared bound realized at the base's own
        // qualifier (rustc's alias-bound candidates): with `type S extends
        // Sub<Error = Self.Error>`, `((T as Ser).S as Sub).Error` reduces to
        // `(T as Ser).Error`.
        if let Ty::AssociatedTypeProjection {
            base: qualifier,
            interface: declaring,
            member: assoc,
        } = base
        {
            let Some(bound) =
                crate::impls::realized_assoc_bound_plain(self.db, declaring, qualifier, assoc)
            else {
                return ProjectionStep::Opaque;
            };
            let Some(bound) = bound.as_interface() else {
                return ProjectionStep::Opaque;
            };
            let base_interned = crate::impls::interned_ty(base);
            let have = InferInterface::from_constraint(&bound);
            let mut candidates: Vec<baml_type::interned::Ty> = Vec::new();
            for head in crate::impls::requires_heads(self.db, &have, &base_interned, 8) {
                if !crate::impls::head_matches(&head, &target, &eq) {
                    continue;
                }
                if let Some((_, value)) = head
                    .associated_types
                    .iter()
                    .find(|(name, _)| name == member)
                    && !candidates.contains(value)
                {
                    candidates.push(value.clone());
                }
            }
            return match candidates.as_slice() {
                [only] => match baml_type::interned::ClosedTy::try_from(only) {
                    Ok(only) => ProjectionStep::Reduced(only.to_plain()),
                    Err(_) => ProjectionStep::Opaque,
                },
                _ => ProjectionStep::Opaque,
            };
        }
        if let Ty::TypeVar(param) = base {
            let base_interned = crate::impls::interned_ty(base);
            let mut candidates: Vec<baml_type::interned::Ty> = Vec::new();
            for bound in self.type_var_bound(param) {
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
            // A rigid var reaches no impl, so the param env decides alone.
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
