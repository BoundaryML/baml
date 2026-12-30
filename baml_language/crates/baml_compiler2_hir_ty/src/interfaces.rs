//! Interface resolution substrate (BEP-044): path→interface resolution and identity, the
//! transitive `requires` closure and associated-type binding lowering.
//!
//! Nominal subtyping is decided by the impl registry ([`crate::impls`]), not here:
//! `Class T <: Interface I` iff `T` has an `implements I` block, and interface `A <: B` iff `B` is in `A`'s `requires` closure — there is no
//! shape-matching escape hatch.

mod impl_rules;
mod self_reference;

use baml_base::Name;
use baml_compiler2_hir::{contributions::Definition, loc::DeclRef};
use baml_type::{DeclName, ParamTy, Ty, pattern_overlap::TypeVarBoundsMap, unify::TypeBindings};
pub use impl_rules::*;
use rustc_hash::FxHashSet;
pub use self_reference::{CyclicSelfReferences, cyclic_self_references};

pub use crate::coherence::{CoherenceViolation, ConflictingImpl, package_coherence_diagnostics};
use crate::{diagnostics::TirTypeError, lower::qualify_def};

pub type AssociatedBindings = Vec<(Name, Ty)>;
// ── The one lowering seam ──────────────────────────────────────────────────
//
// TIR's `ScopeCtx` + `lower_type_ref` pair, re-expressed over hir_ty's
// `LowerCtx`: same inputs (items view, namespace, rigid params, plain bounds,
// optional plain `Self`), lowering through the ONE declaration road and
// converting at the boundary. Diagnostics come off the ctx sink in the shared
// vocabulary.

pub(crate) struct LowerScope<'a, 'db> {
    pub db: &'db dyn baml_compiler2_hir::Db,
    pub package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    pub ns_context: &'a [Name],
    pub generic_params: &'a [ParamTy],
    pub bounds: &'a TypeVarBoundsMap,
    pub self_ty: Option<Ty>,
}

fn scope_ctx<'db>(scope: &LowerScope<'_, 'db>) -> crate::lower::LowerCtx<'db> {
    crate::lower::lower_ctx_for_package(scope.db, scope.package_items, scope.ns_context.to_vec())
        .with_frame(scope.generic_params.to_vec())
        .with_bounds(scope.bounds.clone())
        .with_self_ty(scope.self_ty.clone())
}

pub(crate) fn lower_ref_in(
    scope: &LowerScope<'_, '_>,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    lower_ref_in_at(
        scope,
        store,
        id,
        crate::lower::TypePosition::Existential,
        diags,
    )
}

/// [`lower_ref_in`] at an explicit [`crate::lower::TypePosition`] - for
/// constraint heads (bounds, `implements`/`requires` targets), which pin
/// only what they write.
pub(crate) fn lower_ref_in_at(
    scope: &LowerScope<'_, '_>,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    position: crate::lower::TypePosition,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    let ctx = scope_ctx(scope);
    let (lowered, lowering_diagnostics) =
        ctx.lower_type_ref_at_with_diagnostics(store, id, position);
    diags.extend(
        lowering_diagnostics
            .into_iter()
            .map(|diag| crate::lower::lowering_diag_error(&diag.kind)),
    );
    crate::lower::reject_holes(&lowered)
}

// ── Interface generic-frame accessors (TIR's `interface_generic_env`) ──────

/// Collapse `Self.X` projections through the pins resolved so far — the
/// projection-only counterpart of the old associated frame-slot
/// substitution (associated types are not frame slots; a sibling reference
/// in a binding value or realized default is a projection over `Self`).
/// Only projections whose base IS this interface's `Self` — the symbolic
/// param or the realized receiver — collapse; foreign bases keep theirs.
/// The qualifier must match at its GENERICS too, not just its name: `Self`
/// may implement the same interface at several instantiations, and a
/// written `(Self as I<float>).X` inside an `I<int>` realization names the
/// OTHER instantiation's member — its pin belongs to the resolver, never to
/// this realization's pin list. (A projection's spelled qualifier always
/// carries its instantiation — `projection_interface_for` reads it off the
/// bound or the existential — and every caller collapses a type already
/// substituted at the realization's args, so equality is exact here.)
pub(crate) fn collapse_self_assoc_projections(
    ty: &Ty,
    self_tys: &[&Ty],
    iface: Option<&DeclName>,
    iface_args: &[Ty],
    pins: &[(Name, Ty)],
) -> Ty {
    let Some(iface) = iface else {
        return ty.clone();
    };
    if pins.is_empty() {
        return ty.clone();
    }
    baml_type::unify::rewrite_ty(ty, &mut |node| {
        if let Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = node
            && &interface.name == iface
            && interface.generics.len() == iface_args.len()
            && interface.generics.iter().eq(iface_args)
            && self_tys.iter().any(|s| *s == base.as_ref())
            && let Some((_, pin)) = pins.iter().find(|(name, _)| name == member)
        {
            Some(pin.clone())
        } else {
            None
        }
    })
}

pub(crate) fn append_params(parent: &[ParamTy], names: &[Name]) -> Vec<ParamTy> {
    let mut params = parent.to_vec();
    ParamTy::extend_frame(&mut params, names);
    params
}

/// The interface's declared-parameter bounds (`interface I<T extends B>`),
/// keyed by the declared `ParamTy`s — TIR's `interface_generic_param_bounds`.
/// Only interface-shaped bounds contribute; lowering errors are the
/// declaration's own diagnostics, dropped here.
///
/// A bound may project through another parameter's (`U extends Foo<T.Item>`)
/// or through `Self`'s (`U extends Foo<Self.Out>`), so each is lowered in the
/// interface's scope: the projection's qualifying interface is found among
/// the bounds the scope declares.
pub fn interface_declared_param_bounds(
    db: &dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
) -> TypeVarBoundsMap {
    let data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let frame = crate::lower::interface_frame(db, iface_loc);
    let declared = crate::lower::interface_declared_params(db, iface_loc);
    let ctx = crate::lower::lower_ctx_for_file(db, iface_loc.file(db))
        .with_frame(frame)
        .with_bounds(crate::lower::interface_scope_bounds(db, iface_loc));
    let mut bounds = TypeVarBoundsMap::default();
    for (param, declared) in declared.iter().zip(data.generic_params.iter()) {
        let constraints: Vec<_> = declared
            .bounds
            .iter()
            .filter_map(|&id| {
                crate::lower::reject_holes(&ctx.lower_type_ref_at(
                    &data.type_refs,
                    id,
                    crate::lower::TypePosition::ConstraintHead,
                ))
                .as_interface()
            })
            .collect();
        if !constraints.is_empty() {
            bounds.insert(param.clone(), constraints);
        }
    }
    bounds
}

// ── Package-level alias environments (TIR's `package_resolved_aliases` /
// `normalized_alias_map`) ──────────────────────────────────────────────────

/// Every type alias visible to `pkg_id` (its own plus its dependency
/// closure's), resolved to its one-level value through the `hir_ty` road,
/// whichever lane each package is served from ([`package_declared_aliases`]).
#[salsa::tracked(returns(ref))]
pub fn package_resolved_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> std::collections::HashMap<DeclName, Ty> {
    let mut aliases = std::collections::HashMap::new();
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        package_declared_aliases(db, pkg, &mut aliases);
    }
    aliases
}

/// The aliases `pkg` declares, whichever lane serves it — the one
/// declaration enumerator ([`crate::layout::package_aliases`]): a source
/// package's alias items, a served package's exported alias rows. The
/// one-shot oracle [`crate::facts::uncached_alias_def`] answers by the same
/// two lanes; an environment that read only one would judge an alias it
/// cannot see as an opaque head, and the overlap engine's verdict on an
/// opaque head is "disjoint" — a fails-open coherence hole.
pub(crate) fn package_declared_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg: baml_base::SourceRoot,
    out: &mut std::collections::HashMap<DeclName, Ty>,
) {
    for alias in crate::layout::package_aliases(db, pkg) {
        if crate::layout::alias_generic_params(db, alias).is_empty() {
            out.entry(crate::layout::alias_head(db, alias))
                .or_insert_with(|| crate::layout::alias_value(db, alias));
        }
    }
}

/// Resolve an enum's full variant-name set (for `nf`'s complete-variant
/// folding), or `None` if `qtn` is not an enum.
pub fn enum_variant_names(
    db: &dyn baml_compiler2_hir::Db,
    enum_qtn: &DeclName,
) -> Option<Vec<Name>> {
    crate::facts::uncached_enum_variants(db, enum_qtn)
}

/// [`package_resolved_aliases`] with every body folded toward the union
/// canonical form the overlap machinery assumes (see `baml_type::unify`).
#[salsa::tracked(returns(ref))]
pub fn normalized_alias_map(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> std::collections::HashMap<DeclName, Ty> {
    let mut aliases = package_resolved_aliases(db, pkg_id).clone();
    let enum_variants = |qtn: &DeclName| enum_variant_names(db, qtn);
    for body in aliases.values_mut() {
        *body = baml_type::unify::nf(body, &enum_variants);
    }
    aliases
}

// ── Relocated module body ──────────────────────────────────────────────────

/// Where an interface implementation rule was written: in a class body, or out-of-body.
/// Diagnostic metadata ONLY — it MUST NOT drive resolution/dispatch/coherence. A simple
/// `implement I for C` on a concrete class is merged onto `C` for resolution, but is written
/// out-of-body, so its origin is `OutOfBody` (letting out-of-body-only rules like E0126 fire).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterfaceImplOrigin {
    /// `implements I { … }` written in the class body.
    InBodyClass { class_qtn: DeclName },
    /// `implement<…> I for <for_target>` — any out-of-body impl (concrete class, generic, or
    /// non-class target).
    OutOfBody,
}

/// Whether `arg` (already [normalized](baml_type::normalize::TypeContext::normalize)) implements
/// the interface `bound`. A bound is an *implements* relation, never the subset `is_subtype`: only
/// concrete types implement interfaces, so a union/existential that passes a subtype check is not
/// an implementor. A concrete type implements `bound` through its impls; a bounded type variable
/// or associated-type projection is filled by a concrete type satisfying its own carried bound, so
/// it satisfies `bound` iff one of those bounds is, or transitively requires, `bound`. An error
/// sentinel is treated as satisfying it (its own diagnostic covers it — no cascade).
pub fn normalized_arg_implements_bound(
    ctx: &impl baml_type::normalize::TypeContext,
    arg: &Ty,
    bound: &baml_type::Interface,
) -> bool {
    let carried_bounds = match arg {
        Ty::Error => return true,
        Ty::TypeVar(name) => ctx.type_var_bound(name),
        Ty::AssociatedTypeProjection {
            interface, member, ..
        } => ctx.associated_type_bound(interface, member.clone()),
        // A concrete argument implements the bound directly through its impls.
        _ => return ctx.implements_interface(arg, bound),
    };
    carried_bounds.iter().any(|have| {
        carried_bound_satisfies(ctx, have, bound) || ctx.interface_requires(have, bound)
    }) || ctx.implements_interface(arg, bound)
}

/// Whether a bound `have` carried by a type variable (or projection) discharges a
/// required `bound`: same interface, equivalent generics, and `have` pins every
/// associated type `bound` pins (it may pin more, never conflict).
pub(crate) fn carried_bound_satisfies(
    ctx: &impl baml_type::normalize::TypeContext,
    have: &baml_type::Interface,
    bound: &baml_type::Interface,
) -> bool {
    have.name == bound.name
        && have.generics.len() == bound.generics.len()
        && have
            .generics
            .iter()
            .zip(&bound.generics)
            .all(|(h, b)| ctx.equivalent(h, b))
        && bound.associated_types.iter().all(|(bound_name, bound_ty)| {
            have.associated_types.iter().any(|(have_name, have_ty)| {
                have_name == bound_name && ctx.equivalent(have_ty, bound_ty)
            })
        })
}

/// The names of the associated types `block`'s interface declares, in order.
pub(crate) fn impl_declared_associated_types<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Vec<Name> {
    crate::impls::lower_impl_head(db, block)
        .interface
        .and_then(|interface| crate::lower::interface_assoc_meta(db, &interface.name))
        .map(|meta| {
            meta.associated_types
                .into_iter()
                .map(|(name, _)| name)
                .collect()
        })
        .unwrap_or_default()
}

/// The associated type `name` of `block`'s interface, as the block binds it or
/// else by the declared default, with `Self` the block's for-target. `None`
/// when there is neither.
///
/// A projection on a concrete type stays a projection, the block's own members
/// included: `Self.Item` lowers to `(Target as I).Item`, for
/// [`crate::impl_bindings`] to follow. Where lowering has to know what one
/// stands for, to judge a claim about it or to find who declares `Y` in
/// `Self.X.Y`, it asks for that one member. So a binding reads the ones it
/// depends on and no others, which would look like a cycle when they need it.
pub(crate) fn lower_impl_associated_binding<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'db>,
    name: &Name,
    diagnostics: &mut Vec<TirTypeError>,
) -> Option<Ty> {
    let crate::impls::ImplHead { for_ty, interface } = crate::impls::lower_impl_head(db, block);
    let interface = interface?;
    let crate::lower::InterfaceAssocMeta {
        self_param,
        generic_params: interface_params,
        associated_types: declared,
    } = crate::lower::interface_assoc_meta(db, &interface.name)?;
    let (_, default) = declared.iter().find(|(declared, _)| declared == name)?;
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let Some(type_ref) = data
        .associated_type_bindings
        .iter()
        .find(|binding| binding.name == *name)
        .and_then(|binding| binding.type_ref)
    else {
        return default.as_ref().map(|default| {
            realize_associated_default(
                default,
                &interface_params,
                &interface.generics,
                &self_param,
                &for_ty,
            )
        });
    };

    let header = baml_type::Interface {
        associated_types: Box::default(),
        ..interface
    };
    let frame = crate::lower::impl_frame(db, block);
    let bounds = crate::lower::impl_generic_bounds(db, block);
    let ctx = crate::lower::lower_ctx_for_file(db, block.file(db)).keeping_concrete_projections();
    let ctx = if matches!(for_ty, Ty::TypeVar(_)) {
        let self_block = crate::facts::SelfBlock {
            self_param: self_param.clone(),
            interface: header,
            block,
        };
        blanket_self_ctx(ctx, frame, bounds, &declared, self_block)
    } else {
        ctx.with_frame(frame)
            .with_bounds(bounds)
            .with_self_ty(Some(for_ty.clone()))
            .with_impl_target(Some(header))
    };
    let (lowered, errors) = ctx.lower_type_ref_with_diagnostics(&data.type_refs, type_ref);
    diagnostics.extend(
        errors
            .into_iter()
            .map(|error| crate::lower::lowering_diag_error(&error.kind)),
    );
    Some(baml_type::unify::substitute_ty(
        &crate::lower::reject_holes(&lowered),
        &TypeBindings::from_iter([(self_param, for_ty)]),
    ))
}

/// `ctx` for a binding of a block whose target is one of its own parameters.
///
/// `Self` is a parameter beside that one, because the two do not have the same
/// members: in `implement<T extends K> I for T`, `T.X` is `K`'s and `Self.X`
/// is `I`'s. Its bound says of each associated type only that it is what the
/// block binds; [`crate::facts::SelfBlock`] answers what that is.
fn blanket_self_ctx<'db>(
    ctx: crate::lower::LowerCtx<'db>,
    mut frame: Vec<ParamTy>,
    mut bounds: TypeVarBoundsMap,
    declared: &[(Name, Option<Ty>)],
    self_block: crate::facts::SelfBlock<'db>,
) -> crate::lower::LowerCtx<'db> {
    let self_param = &self_block.self_param;
    let self_var = Ty::TypeVar(self_param.clone());
    let members = declared
        .iter()
        .map(|(member, _)| {
            let projection = Ty::AssociatedTypeProjection {
                base: Box::new(self_var.clone()),
                interface: Box::new(self_block.interface.clone()),
                member: member.clone(),
            };
            (member.clone(), projection)
        })
        .collect();
    let bound = baml_type::Interface {
        associated_types: members,
        ..self_block.interface.clone()
    };
    bounds.insert(self_param.clone(), vec![bound]);
    frame.push(self_param.clone());
    ctx.with_frame(frame)
        .with_bounds(bounds)
        .with_self_ty(Some(self_var))
        .with_self_block(self_block)
}

/// Owned ingredients for lowering a type written inside an interface's own
/// declaration: the interface's generic parameters as rigid type variables and
/// a symbolic `Self` — a rigid `Self` type variable bounded by this interface
/// at those parameters — so `Self.member` lowers to a projection over the
/// symbolic `Self` instead of erroring for want of a receiver.
///
/// The one scope recipe behind [`interface_associated_type_default`],
/// [`resolve_interface_fields`], and [`resolve_interface_required_methods`].
struct InterfaceDeclScope<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns: Vec<Name>,
    /// `Self` followed by the interface's declared generic parameters.
    generics: Vec<ParamTy>,
    /// The interface's declared bounds plus the `Self` bound.
    bounds: TypeVarBoundsMap,
    self_param: ParamTy,
}

impl<'db> InterfaceDeclScope<'db> {
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    ) -> Self {
        let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, iface_loc.file(db));
        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);

        // `Self` plus the declared params: the frame's universal prefix,
        // without the associated-type slots that follow it.
        let generics = {
            let frame = crate::lower::interface_frame(db, iface_loc);
            let declared_len = crate::lower::interface_declared_params(db, iface_loc).len();
            frame[..=declared_len].to_vec()
        };
        let self_param = generics
            .first()
            .cloned()
            .expect("interface frame starts with Self");
        let self_constraint = baml_type::Interface::new(
            qualify_def(db, Definition::Interface(iface_loc), &iface.name),
            generics[1..]
                .iter()
                .map(|p| Ty::TypeVar(p.clone()))
                .collect(),
            Box::new([]),
        );
        let mut bounds = interface_declared_param_bounds(db, iface_loc);
        bounds.insert(self_param.clone(), vec![self_constraint]);

        Self {
            db,
            pkg_items,
            ns: pkg_info.namespace_path,
            generics,
            bounds,
            self_param,
        }
    }

    /// A lowering scope over this interface's own generics and bounds.
    fn ctx(&self) -> LowerScope<'_, 'db> {
        self.ctx_with(&self.generics, &self.bounds)
    }

    /// A lowering scope with extended generics/bounds (a method's own
    /// parameters appended); both must contain this scope's entries.
    fn ctx_with<'a>(
        &'a self,
        generics: &'a [ParamTy],
        bounds: &'a TypeVarBoundsMap,
    ) -> LowerScope<'a, 'db> {
        LowerScope {
            db: self.db,
            package_items: self.pkg_items,
            ns_context: &self.ns,
            generic_params: generics,
            bounds,
            self_ty: Some(Ty::TypeVar(self.self_param.clone())),
        }
    }
}

/// An associated type's `default` type, lowered ONCE against the interface's own scope.
///
/// The default is lowered with the interface's generic parameters as rigid type variables
/// and a symbolic `Self` — a rigid `Self` type variable bounded by this interface at those
/// parameters — so a Self-referencing default (`type Items = Self.Item[]`) lowers to a
/// projection over that symbolic `Self` instead of erroring for want of a receiver. A
/// referencing site realizes the default by substituting its own `Self` and the interface's
/// actual generic arguments into the returned type (see [`realize_associated_default`]).
///
/// The lowering diagnostics travel with the type so the interface-declaration checker
/// surfaces them exactly once; every referencing site reuses the type and drops the
/// diagnostics. `None` when the associated type has no default.
#[allow(clippy::needless_pass_by_value)]
#[salsa::tracked(returns(clone))]
pub fn interface_associated_type_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    name: Name,
) -> Option<(Ty, Vec<TirTypeError>)> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let assoc = iface.associated_types.iter().find(|a| a.name == name)?;
    let default = assoc.default?;
    if cyclic_self_references(db, iface_loc)
        .defaults
        .contains(&name)
    {
        return Some((Ty::Error, Vec::new()));
    }

    let scope = InterfaceDeclScope::new(db, iface_loc);
    let mut diagnostics = Vec::new();
    let (lowered, errors) = scope_ctx(&scope.ctx())
        .keeping_concrete_projections()
        .lower_type_ref_with_diagnostics(&iface.type_refs, default);
    diagnostics.extend(
        errors
            .into_iter()
            .map(|error| crate::lower::lowering_diag_error(&error.kind)),
    );
    Some((crate::lower::reject_holes(&lowered), diagnostics))
}

/// What is wrong with the default of the associated type `name`, for the
/// declaration checker.
///
/// [`interface_associated_type_default`] leaves a projection on a concrete
/// type in place, so that reading a default never reads an `implements`
/// block. What such a projection claims about its type
/// (`(C as I<A = string>).A`) is then only settled where a block takes the
/// default, and never for a default that no block takes. Here the default is
/// lowered with those projections resolved, which reports the claim at the
/// declaration.
pub fn interface_associated_type_default_errors<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    name: &Name,
) -> Vec<TirTypeError> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let Some(default) = iface
        .associated_types
        .iter()
        .find(|assoc| assoc.name == *name)
        .and_then(|assoc| assoc.default)
    else {
        return Vec::new();
    };
    if cyclic_self_references(db, iface_loc)
        .defaults
        .contains(name)
    {
        return Vec::new();
    }
    let scope = InterfaceDeclScope::new(db, iface_loc);
    let (_, errors) =
        scope_ctx(&scope.ctx()).lower_type_ref_with_diagnostics(&iface.type_refs, default);
    errors
        .into_iter()
        .map(|error| crate::lower::lowering_diag_error(&error.kind))
        .collect()
}

/// An interface's declared fields with their types resolved against the
/// interface's own scope (symbolic `Self`, rigid generic parameters). The
/// interface analogue of [`crate::lower::resolve_class_fields`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInterfaceFields {
    /// (field name, resolved type)
    pub fields: Vec<(Name, Ty)>,
    /// Type lowering diagnostics: (error, span of the type annotation).
    pub diagnostics: Vec<(TirTypeError, text_size::TextRange)>,
}

/// Resolve an interface's declared field types in its own scope.
#[salsa::tracked(returns(ref))]
pub fn resolve_interface_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> ResolvedInterfaceFields {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let iface_spans = baml_compiler2_hir::item_data::interface_source_map(db, iface_loc);
    let scope = InterfaceDeclScope::new(db, iface_loc);

    let mut fields = Vec::new();
    let mut diagnostics = Vec::new();
    for field in &iface.fields {
        let mut field_diags = Vec::new();
        let ty = lower_ref_in(
            &scope.ctx(),
            &iface.type_refs,
            field.type_ref,
            &mut field_diags,
        );
        let span = iface_spans.type_refs.span(field.type_ref);
        diagnostics.extend(field_diags.into_iter().map(|d| (d, span)));
        fields.push((field.name.clone(), ty));
    }

    ResolvedInterfaceFields {
        fields,
        diagnostics,
    }
}

/// A required interface method's declaration-site resolved signature.
///
/// `function_ty` keeps `Self` symbolic — the rigid `Self` type variable
/// bounded by the declaring interface — exactly as written; an impl-site
/// consumer realizes it by substituting a receiver (the conformance checker
/// does this via its own path). A required method with no written `throws`
/// clause carries `throws unknown` in `function_ty` — required signatures
/// have no body to infer from, and the conformance checker shares that
/// convention (see `signature::lower_signature`'s `Missing` slot handling).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedInterfaceMethod {
    pub name: Name,
    /// The full `Ty::Function` (params with names/modes, return, declared throws).
    pub function_ty: Ty,
    /// The method's own generic parameters with their resolved interface
    /// bounds — the same shape as [`ImplData::generic_params`]. Excludes the
    /// interface's parameters and `Self`.
    pub generic_params: Vec<(ParamTy, Vec<baml_type::Interface>)>,
    /// Span-free lowering diagnostics; the declaration checker surfaces its
    /// own copies, these travel with the surface for completeness.
    pub diagnostics: Vec<TirTypeError>,
}

/// Resolve every *required* method signature of an interface at its
/// declaration site, in declaration order (parallel to
/// `InterfaceData::required_methods`, whose entries carry the docstrings and
/// whose source map carries the name spans).
///
/// Default methods are ordinary `FunctionLoc`s — their resolved signatures
/// come from [`crate::lower::function_signature`] instead.
#[salsa::tracked(returns(ref))]
pub fn resolve_interface_required_methods<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<ResolvedInterfaceMethod> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let scope = InterfaceDeclScope::new(db, iface_loc);

    iface
        .required_methods
        .iter()
        .map(|sig| {
            let mut diagnostics = Vec::new();
            let spec = InterfaceMethodSpec::from_required(iface, sig);

            // The method's own generics join the interface's for lowering;
            // its bounds resolve in the *interface* scope (a method-level
            // bound may reference the interface's parameters).
            let method_generics = append_params(&scope.generics, &spec.generic_param_names());
            let own_params = &method_generics[scope.generics.len()..];
            let bounds = crate::lower::lower_generic_bounds_fixpoint(
                db,
                iface_loc.file(db),
                &method_generics,
                own_params,
                spec.generic_bounds(),
                spec.bound_store(),
                scope.bounds.clone(),
            );
            let mut generic_params = Vec::new();
            for (param, data) in own_params.iter().zip(spec.generic_bounds()) {
                let ifaces = lower_generic_param_interface_bounds(
                    db,
                    spec.bound_store(),
                    &data.bounds,
                    scope.pkg_items,
                    &scope.ns,
                    &method_generics,
                    &bounds,
                    &mut diagnostics,
                );
                generic_params.push((param.clone(), ifaces));
            }

            let function_ty =
                spec.to_function_ty(&scope.ctx_with(&method_generics, &bounds), &mut diagnostics);

            ResolvedInterfaceMethod {
                name: sig.name.clone(),
                function_ty,
                generic_params,
                diagnostics,
            }
        })
        .collect()
}

/// Realize an interface associated type's default (from [`interface_associated_type_default`])
/// at a concrete receiver: substitute `self_ty` for the symbolic `Self` and `interface_args`
/// for the interface's `generic_params`.
pub fn realize_associated_default(
    default: &Ty,
    generic_params: &[ParamTy],
    interface_args: &[Ty],
    self_param: &ParamTy,
    self_ty: &Ty,
) -> Ty {
    let mut bindings = baml_type::unify::bind_type_vars(generic_params, interface_args);
    bindings.insert(self_param.clone(), self_ty.clone());
    baml_type::unify::substitute_ty(default, &bindings)
}

/// The interface a written reference NAMES, whichever lane declares it —
/// the head alone, with no source item required. `None` when the reference
/// does not lower to an interface.
pub fn resolve_ref_to_interface_name(
    db: &dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    current_ns: &[Name],
) -> Option<DeclName> {
    let mut diagnostics = Vec::new();
    let ty = lower_ref_in_at(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: current_ns,
            generic_params: &[],
            bounds: &TypeVarBoundsMap::default(),
            self_ty: None,
        },
        store,
        target,
        crate::lower::TypePosition::ConstraintHead,
        &mut diagnostics,
    );
    match ty {
        Ty::Interface(qtn, ..) => Some(qtn),
        _ => None,
    }
}

/// If `root`'s transitive `requires` graph cycles back to `root`, return the name chain
/// `[root, …, root]` witnessing it; else `None`. The user-facing detector (E0118) for the
/// cycle that a `requires` closure walk skips silently.
pub fn interface_requires_cycle<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Option<Vec<Name>> {
    let iface_name = |loc: baml_compiler2_hir::loc::InterfaceLoc<'db>| -> Name {
        baml_compiler2_hir::item_data::interface_data(db, loc)
            .name
            .clone()
    };
    let required_locs =
        |loc: baml_compiler2_hir::loc::InterfaceLoc<'db>| -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
            let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
            let pkg = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
            let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
            iface
                .requires
                .iter()
                .filter_map(|&p| {
                    let head = resolve_ref_to_interface_name(
                        db, &iface.type_refs, p, pkg_items, &pkg.namespace_path,
                    )?;
                    // A served interface cannot require one of this package.
                    match crate::layout::interface_ref_of(db, &head)? {
                        DeclRef::Source(loc) => Some(loc),
                        DeclRef::External(_) => None,
                    }
                })
                .collect()
        };
    let root_name = iface_name(root);
    // Frontier item: (interface to expand, the name chain from `root` to it).
    let mut frontier: Vec<(baml_compiler2_hir::loc::InterfaceLoc<'db>, Vec<Name>)> =
        required_locs(root)
            .into_iter()
            .map(|p| (p, vec![root_name.clone(), iface_name(p)]))
            .collect();
    let mut visited: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    while let Some((loc, chain)) = frontier.pop() {
        if loc == root {
            return Some(chain);
        }
        if !visited.insert(loc) {
            continue;
        }
        for p in required_locs(loc) {
            let mut next = chain.clone();
            next.push(iface_name(p));
            frontier.push((p, next));
        }
    }
    None
}

// ── Written-type well-formedness: generic-argument bounds ──────────────────
//
// rustc's wfcheck for ADT instantiations in signatures, adapted to the
// declaration walks: every `Class`/`Interface` head inside a WRITTEN type
// must supply arguments satisfying the head's declared bounds. Judged with
// the *implements* relation (never subset `is_subtype`) via
// [`normalized_arg_implements_bound`]; a bounded type variable in the
// enclosing scope discharges through its own carried bounds.

/// Every generic-argument bound violation inside the written type `ty`.
/// `scope_bounds` is the enclosing scope's param env (a `Box<T>` argument
/// that is itself a bounded var judges through it). Aliases expand
/// cycle-guarded; a cyclic alias is its own diagnostic elsewhere.
pub fn type_generic_bound_errors(
    db: &dyn baml_compiler2_hir::Db,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    ty: &baml_type::LoweringTy,
) -> Vec<TirTypeError> {
    let facts = crate::facts::Facts::judging(db, scope_bounds.clone());
    let mut errors = Vec::new();
    let mut seen_aliases = FxHashSet::default();
    collect_type_generic_bound_errors(db, &facts, ty, &mut seen_aliases, &mut errors);
    errors
}

fn collect_type_generic_bound_errors<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'db>,
    ty: &baml_type::LoweringTy,
    seen_aliases: &mut FxHashSet<DeclName>,
    errors: &mut Vec<TirTypeError>,
) {
    use baml_type::normalize::TypeContext as _;
    match ty {
        baml_type::LoweringTy::Class(qtn, args) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            // The head's declared bounds: its source declaration's, or its
            // served package's row's, which carries them the same way.
            if let Some(Definition::Class(class)) = facts.source_definition_of(qtn) {
                let params = crate::lower::class_generic_frame(db, class);
                let declared = crate::lower::class_generic_bounds(db, class);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(class) = crate::extern_loc::mounted_class_loc(db, qtn) {
                let row = crate::extern_loc::extern_class_row(db, class);
                let declared = row_param_bounds(row.generic_params, row.generic_param_bounds);
                check_head_args(db, facts, row.generic_params, &declared, args, errors);
            }
        }
        baml_type::LoweringTy::Interface(qtn, args, pins) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            for (_, pin) in pins {
                collect_type_generic_bound_errors(db, facts, pin, seen_aliases, errors);
            }
            if let Some(Definition::Interface(iface)) = facts.source_definition_of(qtn) {
                let params = crate::lower::interface_declared_params(db, iface);
                let declared = interface_declared_param_bounds(db, iface);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(iface) = crate::extern_loc::mounted_interface_loc(db, qtn) {
                let row = crate::extern_loc::extern_interface_row(db, iface);
                let declared = row_param_bounds(row.generic_params, row.param_bounds);
                check_head_args(db, facts, row.generic_params, &declared, args, errors);
            }
        }
        baml_type::LoweringTy::List(inner) => {
            collect_type_generic_bound_errors(db, facts, inner, seen_aliases, errors);
        }
        baml_type::LoweringTy::Map { key, value, .. } => {
            collect_type_generic_bound_errors(db, facts, key, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, value, seen_aliases, errors);
        }
        baml_type::LoweringTy::Union(members) | baml_type::LoweringTy::Tuple(members) => {
            for member in members {
                collect_type_generic_bound_errors(db, facts, member, seen_aliases, errors);
            }
        }
        baml_type::LoweringTy::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for param in params {
                collect_type_generic_bound_errors(db, facts, &param.ty, seen_aliases, errors);
            }
            collect_type_generic_bound_errors(db, facts, ret, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, throws, seen_aliases, errors);
        }
        baml_type::LoweringTy::Future(value, error) => {
            collect_type_generic_bound_errors(db, facts, value, seen_aliases, errors);
            collect_type_generic_bound_errors(db, facts, error, seen_aliases, errors);
        }
        baml_type::LoweringTy::TypeAlias(qtn) => {
            if !seen_aliases.insert(qtn.clone()) {
                return;
            }
            if let Some(expanded) = facts.alias_def(qtn) {
                // Alias definitions are finalized facts; the walk's lowering
                // vocabulary is the wider member, so the upcast is zero-cost.
                collect_type_generic_bound_errors(
                    db,
                    facts,
                    expanded.as_lowering_ty(),
                    seen_aliases,
                    errors,
                );
            }
            seen_aliases.remove(qtn);
        }
        _ => {}
    }
}

/// The arguments of one use of the alias `alias` against the bounds the
/// alias declares on its parameters, and the arguments themselves as
/// written.
pub fn alias_use_bound_errors(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    alias: &DeclName,
    args: &[baml_type::LoweringTy],
) -> Vec<TirTypeError> {
    let mut errors = Vec::new();
    check_alias_args(db, facts, alias, args, &mut errors);
    // The arguments are checked as written here. Once the alias is replaced
    // by its body an argument may be gone from the type, or left only under a
    // projection: `Out<Holder<Needs<Bad>>>` with `type Out<T> = T.Item`.
    for arg in args {
        collect_type_generic_bound_errors(db, facts, arg, &mut FxHashSet::default(), &mut errors);
    }
    errors
}

fn check_alias_args(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    alias: &DeclName,
    args: &[baml_type::LoweringTy],
    errors: &mut Vec<TirTypeError>,
) {
    if let Some(Definition::TypeAlias(alias)) = facts.source_definition_of(alias) {
        let params = crate::lower::type_alias_generic_frame(db, alias);
        let declared = crate::lower::type_alias_generic_bounds(db, alias);
        check_head_args(db, facts, &params, &declared, args, errors);
    } else if let Some(crate::package_interface::ExportedType::TypeAlias {
        generic_params,
        generic_param_bounds,
        ..
    }) = crate::package_interface::mounted_type_row(db, alias)
    {
        let declared = row_param_bounds(generic_params, generic_param_bounds);
        check_head_args(db, facts, generic_params, &declared, args, errors);
    }
}

/// A served row's per-parameter bounds in the walk's keyed form. The row
/// carries one bound list per parameter, in parameter order; import refuses
/// a row whose lists do not pair (`validate_row_identities`).
fn row_param_bounds(
    params: &[ParamTy],
    bounds: &[Vec<baml_type::Interface>],
) -> rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>> {
    params.iter().cloned().zip(bounds.iter().cloned()).collect()
}

/// One head's arguments against its declared bounds: each conjunct is a
/// separate requirement, reported independently. Bounds may reference
/// sibling params (`class Pair<A, B extends Container<A>>`), so the
/// head's own bindings substitute through them first.
fn check_head_args(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    params: &[ParamTy],
    declared: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    args: &[baml_type::LoweringTy],
    errors: &mut Vec<TirTypeError>,
) {
    use baml_type::normalize::TypeContext as _;
    if params.is_empty() || args.is_empty() {
        return;
    }
    // A hole-carrying argument is judged after instantiation, not here: only
    // closed arguments are bound-checked, and only they contribute to the
    // sibling-bound substitution environment. (The vacuous pass the retired
    // lossy materialization gave holes, now decided by the narrowing instead
    // of by walking an inert sentinel.)
    let closed: Vec<Option<Ty>> = args.iter().map(|arg| Ty::try_from(arg).ok()).collect();
    let (closed_params, closed_args): (Vec<ParamTy>, Vec<Ty>) = params
        .iter()
        .zip(&closed)
        .filter_map(|(param, arg)| Some((param.clone(), arg.clone()?)))
        .unzip();
    let bindings = baml_type::unify::bind_type_vars(&closed_params, &closed_args);
    for (index, param) in params.iter().enumerate() {
        let Some(actual) = closed.get(index).and_then(Option::as_ref) else {
            continue;
        };
        for bound in declared.get(param).into_iter().flatten() {
            let bound_ty = baml_type::unify::substitute_ty(&bound.to_ty(), &bindings);
            let bound_ty = facts.normalize(&bound_ty);
            let Some(bound) = bound_ty.as_interface() else {
                continue;
            };
            let arg = facts.normalize(actual);
            let admissible = crate::impls::has_unconditional_default(
                db,
                &baml_type::interned::InferInterface::from_constraint(&bound),
            ) || (crate::impls::is_compare_interface(db, &bound.name)
                && normalized_arg_implements_bound(facts, &arg, &bound))
                || arg.is_concrete()
                || matches!(
                    arg,
                    Ty::TypeVar(..) | Ty::AssociatedTypeProjection { .. } | Ty::Error
                );
            if !admissible {
                errors.push(TirTypeError::BoundedTypeArgNotConcrete {
                    arg: actual.clone(),
                    bound: Box::new([bound]),
                });
            } else if !normalized_arg_implements_bound(facts, &arg, &bound) {
                errors.push(TirTypeError::TypeMismatch {
                    expected: bound.to_ty(),
                    got: actual.clone(),
                });
            }
        }
    }
}

// ── Item projection determination (lowering) ───────────────────────────────
//
// TIR's `builder::associated_projection`, on hir_ty's substrate: lowering a
// written `base.member` / `(base as I).member` determines the declaring
// interface so the canonical triple is self-describing. The mechanism is
// fixed by the base's KIND - a type variable searches its bound
// conjunction's `requires`-closures, an interface existential its own, a
// concrete type its visible impls, a chained projection the inner member's
// declared bound. An explicit qualifier narrows the search to its QTN and
// must be proven; when the determined interface already pins `member`, the
// projection collapses to the pin (opportunistic - realization is the
// oracle's job).
//
// Determination is NAMESPACE-BLIND: which interface declares a member is
// fixed by the base, never by what the member is. [`MemberNamespace`]
// therefore parameterizes only the declaration oracle and the result the
// caller builds - rustc's shape, where `(Self type, trait ref, item)` is one
// concept and the item's namespace picks between a `ProjectionTy` and an
// associated-fn `DefId`.

/// Which namespace an item projection resolves its member in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberNamespace {
    /// Associated types - `(T as I).Assoc`, written in type position.
    Type,
    /// Fields and methods, `self`-less interface statics included -
    /// `(T as I).item`, written in value position.
    Value,
}

/// What an interface declares under a name in [`MemberNamespace::Value`].
/// The two kinds share the namespace but not the access shape (a field read
/// dispatches virtually on a receiver; a method may be called with `Self`
/// written instead), so the kind rides along with the determination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueMemberKind {
    Field,
    Method,
}

/// What an interface declares under a name, across both namespaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InterfaceMemberKind {
    AssociatedType,
    Value(ValueMemberKind),
}

/// The result of lowering a projection: the resolved plain [`Ty`] - the
/// canonical triple when the interface is determined, otherwise `Ty::Error`
/// - plus the diagnostics the caller surfaces.
pub struct ProjectionLowering {
    pub ty: Ty,
    pub diagnostics: Vec<TirTypeError>,
}

/// The outcome of resolving which interface declares a projection's member.
///
/// Public because both namespaces consume it: the type namespace maps it to
/// a `Ty` in [`lower_projection`], the value namespace to a resolved item.
/// The variants carry no namespace-specific wording - each caller phrases
/// its own diagnostics, since "no associated type `X`" and "no method `x`"
/// are the same determination reported two ways.
pub enum Determination {
    Determined(baml_type::Interface),
    Undeclared {
        container: crate::diagnostics::AssocContainer,
    },
    Ambiguous(Vec<baml_type::Interface>),
    SubjectDoesNotImplementQualifier {
        subject: Ty,
        qualifier: baml_type::Interface,
    },
    InvalidBase,
    Poisoned,
}

/// Whether `ty` already carries an upstream error, so a projection over it
/// must not emit a fresh diagnostic. `unknown` is a real type and no
/// interface: a qualifier spelling it is reported like any other.
fn projection_poisoned(ty: &Ty) -> bool {
    matches!(ty, Ty::Error)
}

/// Determine which interface declares `member` for `base`, in `ns` - the
/// namespace-blind core both item-projection roads share. `scope_bounds` is
/// the enclosing scope's PLAIN param env (a type variable base resolves
/// through it).
///
/// A written `explicit_interface` that is not an interface at all is rejected
/// here, so callers never have to re-check the qualifier: the returned
/// [`Determination::Poisoned`] carries the diagnostic (or none, when the
/// qualifier was already an error type and must not double-report).
pub fn determine_member_interface(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    base: &Ty,
    explicit_interface: Option<Ty>,
    member: &Name,
    ns: MemberNamespace,
) -> (Determination, Vec<TirTypeError>) {
    let facts = crate::facts::Facts::with_bounds(db, viewer, scope_bounds.clone());
    determine_member_interface_with_facts(db, viewer, &facts, base, explicit_interface, member, ns)
}

/// [`determine_member_interface`] against an ALREADY-BUILT fact oracle. A
/// caller that holds one (inference does) reuses it rather than rebuilding
/// the param env per projection. `viewer` is the asking package: the impls
/// that can declare the member are the ones it can see.
pub fn determine_member_interface_with_facts(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    base: &Ty,
    explicit_interface: Option<Ty>,
    member: &Name,
    ns: MemberNamespace,
) -> (Determination, Vec<TirTypeError>) {
    let explicit = match explicit_interface {
        None => None,
        Some(iface_ty) => {
            let iface_ty = facts.unfold_alias(iface_ty);
            match iface_ty.as_interface() {
                Some(interface) => Some(interface),
                None if projection_poisoned(&iface_ty) => {
                    return (Determination::Poisoned, Vec::new());
                }
                None => {
                    return (
                        Determination::Poisoned,
                        vec![TirTypeError::NonInterfaceProjectionQualifier],
                    );
                }
            }
        }
    };
    (
        determine_interface(db, viewer, facts, base, explicit, member, ns),
        Vec::new(),
    )
}

/// Lower `base.member` or `(base as explicit).member` to its canonical
/// projection, determining the declaring interface. `facts` is the enclosing
/// scope's (a type variable base resolves through its param env).
///
/// The [`MemberNamespace::Type`] half of [`determine_member_interface`]: the
/// determination is shared, and only the product - a canonical projection
/// triple, or the interface's own pin for `member` - is namespace-specific.
pub fn lower_projection(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    base: Ty,
    explicit_interface: Option<&Ty>,
    member: Name,
    concrete_projections: crate::lower::ConcreteProjections,
) -> ProjectionLowering {
    // Associated types written on a concrete type's qualifier are a claim
    // about what its block binds. Where bindings are not to be read, the
    // block is found by its header and the claim stays on the projection for
    // whoever follows it ([`crate::impl_bindings`]).
    let deferred_pins = match concrete_projections {
        crate::lower::ConcreteProjections::Resolve => None,
        crate::lower::ConcreteProjections::Keep => explicit_interface
            .and_then(|qualifier| facts.unfold_alias(qualifier.clone()).as_interface())
            .filter(|qualifier| {
                !qualifier.associated_types.is_empty()
                    && !matches!(
                        facts.unfold_alias(base.clone()),
                        Ty::TypeVar(_) | Ty::Interface(..) | Ty::AssociatedTypeProjection { .. }
                    )
            }),
    };
    let header = deferred_pins.as_ref().map(|qualifier| {
        Ty::Interface(
            qualifier.name.clone(),
            qualifier.generics.clone(),
            Box::default(),
        )
    });
    let explicit_interface = header.as_ref().or(explicit_interface);
    let determine = |base: &Ty| {
        determine_member_interface_with_facts(
            db,
            viewer,
            facts,
            base,
            explicit_interface.cloned(),
            &member,
            MemberNamespace::Type,
        )
    };
    let (mut determination, mut diagnostics) = determine(&base);
    // `Q.A.B` with `Q.A` left as a projection: the bound `A` declares may not
    // say which interface has `B`, while the type `Q.A` stands for does.
    if matches!(base, Ty::AssociatedTypeProjection { .. })
        && !matches!(determination, Determination::Determined(_))
    {
        let value = crate::impls::reduce_closed_projections(
            facts,
            &crate::impls::interned_ty(&base),
            crate::infer::PROJECTION_FINALIZE_FUEL,
        );
        if let Ok(value) = baml_type::interned::ClosedTy::try_from(&value)
            && let value = value.to_plain()
            && value != base
        {
            (determination, diagnostics) = determine(&value);
        }
    }
    let ty = match determination {
        Determination::Determined(interface) => {
            if let Some(qualifier) = deferred_pins {
                Ty::AssociatedTypeProjection {
                    base: Box::new(base),
                    interface: Box::new(qualifier),
                    member,
                }
            } else if let Some((_, pinned)) = interface
                .associated_types
                .iter()
                .find(|(name, _)| *name == member)
            {
                pinned.clone()
            } else if concrete_projections == crate::lower::ConcreteProjections::Resolve
                && !matches!(
                    facts.unfold_alias(base.clone()),
                    Ty::TypeVar(_) | Ty::Interface(..) | Ty::AssociatedTypeProjection { .. }
                )
                && let baml_type::normalize::ProjectionStep::Reduced(value) =
                    baml_type::normalize::TypeContext::project(facts, &base, &interface, &member, 1)
            {
                value
            } else {
                Ty::AssociatedTypeProjection {
                    base: Box::new(base),
                    interface: Box::new(interface),
                    member,
                }
            }
        }
        Determination::Undeclared { container } => {
            diagnostics.push(TirTypeError::UnknownAssociatedType { member, container });
            Ty::Error
        }
        Determination::Ambiguous(candidates) => {
            diagnostics.push(TirTypeError::AmbiguousAssociatedTypeProjection {
                base,
                member,
                candidates: candidates
                    .into_iter()
                    .map(|interface| {
                        Ty::Interface(interface.name, interface.generics, Box::new([]))
                    })
                    .collect(),
            });
            Ty::Error
        }
        Determination::SubjectDoesNotImplementQualifier { subject, qualifier } => {
            diagnostics.push(TirTypeError::TypeDoesNotImplementInterface {
                value_type: subject,
                interface: qualifier.to_ty(),
            });
            Ty::Error
        }
        // A subject that can declare no associated type at all (a primitive,
        // a container, a function type): the member is unknown for it.
        Determination::InvalidBase => {
            diagnostics.push(TirTypeError::UnknownAssociatedType {
                member,
                container: crate::diagnostics::AssocContainer::Ty(base),
            });
            Ty::Error
        }
        // An already-poisoned subject was reported where it was lowered.
        Determination::Poisoned => Ty::Error,
    };
    ProjectionLowering { ty, diagnostics }
}

fn determine_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    base: &Ty,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    // An explicit qualifier must declare `member` DIRECTLY: `requires` is a
    // bound, not inheritance.
    if let Some(qualifier) = &explicit
        && !interface_declares_member(db, &qualifier.name, member, ns)
    {
        return Determination::Undeclared {
            container: AssocContainer::Interface(qualifier.name.clone()),
        };
    }
    let base = facts.unfold_alias(base.clone());
    let rigid = matches!(base, Ty::TypeVar(..) | Ty::AssociatedTypeProjection { .. });
    let determination = match &base {
        Ty::Interface(qtn, args, assoc) => {
            let root = baml_type::Interface::new(qtn.clone(), args.clone(), assoc.clone());
            let undeclared = AssocContainer::Interface(root.name.clone());
            let mut roots = vec![root];
            append_default_roots(db, viewer, &mut roots);
            resolve_via_roots(
                db, viewer, facts, roots, explicit, member, undeclared, &base, true, ns,
            )
        }
        Ty::TypeVar(param) => {
            use baml_type::normalize::TypeContext as _;
            let mut bounds = facts.type_var_bound(param);
            let undeclared = bounds.first().map_or_else(
                || AssocContainer::TypeVar(param.name().clone()),
                |bound| AssocContainer::Interface(bound.name.clone()),
            );
            append_default_roots(db, viewer, &mut bounds);
            if bounds.is_empty() {
                match explicit {
                    Some(qualifier) => Determination::SubjectDoesNotImplementQualifier {
                        subject: base.clone(),
                        qualifier,
                    },
                    None => Determination::Undeclared {
                        container: AssocContainer::TypeVar(param.name().clone()),
                    },
                }
            } else {
                resolve_via_roots(
                    db, viewer, facts, bounds, explicit, member, undeclared, &base, false, ns,
                )
            }
        }
        Ty::Class(..)
        | Ty::Enum(..)
        | Ty::TypeAlias(..)
        | Ty::List(..)
        | Ty::Map { .. }
        | Ty::Tuple(..)
        | Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::Unknown
        | Ty::Union(..)
        | Ty::Function { .. }
        | Ty::Future(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::EnumVariant(..) => match explicit {
            None => determine_concrete(db, viewer, facts, &base, member, ns),
            Some(qualifier) => match concrete_realized_interface(db, &base, &qualifier, ns) {
                Some(realized) => Determination::Determined(realized),
                None => Determination::SubjectDoesNotImplementQualifier {
                    subject: base.clone(),
                    qualifier,
                },
            },
        },
        Ty::AssociatedTypeProjection {
            base: inner_base,
            interface: inner_interface,
            member: inner_member,
            ..
        } => {
            let root = crate::impls::realized_assoc_bound_plain(
                db,
                inner_interface,
                inner_base,
                inner_member,
            )
            .and_then(|bound| bound.as_interface());
            let container = root.as_ref().map_or_else(
                || AssocContainer::Ty(base.clone()),
                |root| AssocContainer::Interface(root.name.clone()),
            );
            let mut roots = root.into_iter().collect();
            append_default_roots(db, viewer, &mut roots);
            resolve_via_roots(
                db, viewer, facts, roots, explicit, member, container, &base, false, ns,
            )
        }
        Ty::Error => Determination::Poisoned,
        Ty::Never => match explicit {
            Some(qualifier) => Determination::SubjectDoesNotImplementQualifier {
                subject: base.clone(),
                qualifier,
            },
            None => Determination::InvalidBase,
        },
    };
    match determination {
        Determination::Determined(interface)
            if rigid
                && !interface
                    .associated_types
                    .iter()
                    .any(|(name, _)| name == member) =>
        {
            Determination::Determined(without_default_pins(db, interface, &base))
        }
        determination => determination,
    }
}

/// `interface`, as `subject` implements it, without the pins that only restate
/// a declared default.
///
/// A `requires` edge arrives with its defaults filled in. On the qualifier of
/// a projection of some other member such a pin says nothing the projection
/// needs, and one that mentions `Self` would never equal what the implementor
/// binds.
fn without_default_pins(
    db: &dyn baml_compiler2_hir::Db,
    interface: baml_type::Interface,
    subject: &Ty,
) -> baml_type::Interface {
    let pins = &interface.associated_types;
    let written = pins
        .iter()
        .filter(|(name, ty)| {
            let others = baml_type::Interface {
                name: interface.name.clone(),
                generics: interface.generics.clone(),
                associated_types: pins
                    .iter()
                    .filter(|(other, _)| other != name)
                    .cloned()
                    .collect(),
            };
            !elaborated_root(db, &others, subject, true)
                .iter()
                .filter(|given| given.name == others.name && given.generics == others.generics)
                .flat_map(|given| &given.associated_types)
                .any(|(default_name, default)| default_name == name && default == ty)
        })
        .cloned()
        .collect();
    baml_type::Interface {
        associated_types: written,
        ..interface
    }
}

fn append_default_roots(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    roots: &mut Vec<baml_type::Interface>,
) {
    for interface in crate::impls::direct_default_impl_roots(db, viewer) {
        let interface =
            baml_type::Interface::try_from(&interface).expect("default interface roots are closed");
        if !roots.contains(&interface) {
            roots.push(interface);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_via_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    roots: Vec<baml_type::Interface>,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    subject: &Ty,
    // An existential root denotes one complete instantiation, so its
    // closure view fills defaulted members; a RIGID root (a bound, a
    // chained projection's declared bound) leaves them unpinned - the
    // implementor may override.
    fill_defaults: bool,
    ns: MemberNamespace,
) -> Determination {
    match explicit {
        None => {
            let result =
                resolve_through_roots(db, roots, subject, member, undeclared, fill_defaults, ns);
            if let Determination::Ambiguous(mut candidates) = result {
                // A bound's `requires` closure can reach `baml.Concrete`
                // (`baml.ops.Add requires root.Concrete`); its `type` yields.
                crate::impls::demote_concrete_type_member(
                    facts.lang(),
                    member,
                    &mut candidates,
                    |iface| &iface.name,
                );
                // Root-wins across distinct declarers (e.g. `Sub requires Base`
                // shadows `Base` when both have universal defaults), matching
                // value-receiver lookup in `method_resolution.rs`.
                drop_required_declarers(db, &crate::impls::interned_ty(subject), &mut candidates);
                if candidates.len() == 1 {
                    Determination::Determined(candidates.remove(0))
                } else {
                    Determination::Ambiguous(candidates)
                }
            } else {
                result
            }
        }
        Some(qualifier) => {
            match realize_qualifier_through_roots(
                db,
                facts,
                &roots,
                subject,
                &qualifier,
                fill_defaults,
            ) {
                Some(realized) => Determination::Determined(realized),
                None if crate::impls::has_unconditional_default(
                    db,
                    &baml_type::interned::InferInterface::from_constraint(&qualifier),
                ) =>
                {
                    Determination::Determined(qualifier)
                }
                None => Determination::SubjectDoesNotImplementQualifier {
                    subject: subject.clone(),
                    qualifier,
                },
            }
        }
    }
}

/// Drop every declarer another one requires: the most-derived interface
/// shadows what it builds on. Only heads and arguments are compared — a
/// `requires` clause's pins are written over its own `Self`, so they need not
/// be spelled the way the declarer's are.
fn drop_required_declarers(
    db: &dyn baml_compiler2_hir::Db,
    subject: &baml_type::interned::Ty,
    declarers: &mut Vec<baml_type::Interface>,
) {
    if declarers.len() < 2 {
        return;
    }
    let heads: Vec<baml_type::interned::InferInterface> = declarers
        .iter()
        .map(|declarer| {
            baml_type::interned::InferInterface::new(
                declarer.name.clone(),
                declarer
                    .generics
                    .iter()
                    .map(baml_type::interned::Ty::from_plain)
                    .collect(),
                Box::new([]),
            )
        })
        .collect();
    let mut required = heads.iter().map(|head| {
        heads.iter().any(|other| {
            other.name != head.name && crate::impls::interface_requires(db, other, head, subject)
        })
    });
    declarers.retain(|_| !required.next().expect("one verdict per declarer"));
}

/// Every interface the bound `root` gives `subject`: `root` itself, then its
/// `requires` closure realized for `subject`, whichever package declares each
/// one. A pin written as a projection through any of them that pins the member
/// (`requires Base<Item = Self.Item>` under `Sub<Item = int>`, or a default
/// `type Items = Self.Item[]` over a required `Item`) reads as that pin.
///
/// A required interface also gives the declared default of every member its
/// clause leaves unpinned: `requires Base` promises `Base` as it is written.
/// `fill_defaults` does the same for `root` itself. A rigid root passes
/// `false`, because whoever implements it may override a default there.
fn elaborated_root(
    db: &dyn baml_compiler2_hir::Db,
    root: &baml_type::Interface,
    subject: &Ty,
    fill_defaults: bool,
) -> Vec<baml_type::Interface> {
    // Pins are collapsed only once every interface is known: a default may
    // project through what its interface requires, as a `requires` pin does
    // through what requires it.
    let root_view = if fill_defaults {
        with_associated_defaults(db, root.clone(), subject)
    } else {
        root.clone()
    };
    let given: Vec<baml_type::Interface> = std::iter::once(root_view)
        .chain(
            crate::impls::direct_requires_closure_plain(db, root, subject)
                .into_iter()
                .map(|required| with_associated_defaults(db, required, subject)),
        )
        .collect();
    let mut out: Vec<baml_type::Interface> = Vec::new();
    for interface in &given {
        let collapse = |ty: &Ty| collapse_through_given(ty, subject, &given, &mut Vec::new());
        let interface = baml_type::Interface {
            name: interface.name.clone(),
            generics: interface.generics.iter().map(collapse).collect(),
            associated_types: interface
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), collapse(ty)))
                .collect(),
        };
        if !out.contains(&interface) {
            out.push(interface);
        }
    }
    out
}

/// `ty` with every projection of `subject` through a `given` interface read as
/// that interface's pin, itself read the same way. `open` holds the pins being
/// read: one written in terms of itself stays a projection.
fn collapse_through_given<'a>(
    ty: &Ty,
    subject: &Ty,
    given: &'a [baml_type::Interface],
    open: &mut Vec<&'a Ty>,
) -> Ty {
    baml_type::unify::rewrite_ty(ty, &mut |node| {
        let Ty::AssociatedTypeProjection {
            base,
            interface,
            member,
            ..
        } = node
        else {
            return None;
        };
        if !spells_subject(base, subject) {
            return None;
        }
        let (_, pin) = given
            .iter()
            .filter(|have| have.name == interface.name && have.generics == interface.generics)
            .flat_map(|have| &have.associated_types)
            .find(|(name, _)| name == member)?;
        if open.iter().any(|reading| std::ptr::eq(*reading, pin)) {
            return None;
        }
        open.push(pin);
        let collapsed = collapse_through_given(pin, subject, given, open);
        open.pop();
        Some(collapsed)
    })
}

/// The defaults that complete a written `interface` which pins only `written`,
/// over its symbolic `Self`: what each reads from another default, its own
/// interface's or a required one's, is filled in, so `type Items = Self.Item[]`
/// over a required `type Item = int` is `int[]`. A `written` member stays a
/// projection of `Self`, for the caller's pin to answer.
pub(crate) fn existential_defaults(
    db: &dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    meta: &crate::lower::InterfaceAssocMeta,
    written: &[Name],
) -> Vec<(Name, Ty)> {
    let self_ty = Ty::TypeVar(meta.self_param.clone());
    let bare = baml_type::Interface::new(
        interface.clone(),
        meta.generic_params
            .iter()
            .cloned()
            .map(Ty::TypeVar)
            .collect(),
        Box::new([]),
    );
    let pins: Vec<(Name, Ty)> = written
        .iter()
        .map(|member| {
            let projection = Ty::AssociatedTypeProjection {
                base: Box::new(self_ty.clone()),
                interface: Box::new(bare.clone()),
                member: member.clone(),
            };
            (member.clone(), projection)
        })
        .collect();
    let root = baml_type::Interface {
        associated_types: pins.into(),
        ..bare
    };
    elaborated_root(db, &root, &self_ty, true)
        .swap_remove(0)
        .associated_types
        .into_vec()
}

/// Whether `base` is `subject`, or the same existential with fewer pins:
/// lowering `I` fills its defaults one by one, each realized over the pins
/// before it, so `I`'s own pins project from such a spelling of `I`.
fn spells_subject(base: &Ty, subject: &Ty) -> bool {
    match (base, subject) {
        (Ty::Interface(name, args, pins), Ty::Interface(of, of_args, of_pins)) => {
            name == of && args == of_args && pins.iter().all(|pin| of_pins.contains(pin))
        }
        _ => base == subject,
    }
}

/// `interface` with the declared default of every associated type it leaves
/// unpinned, realized at `subject`.
fn with_associated_defaults(
    db: &dyn baml_compiler2_hir::Db,
    interface: baml_type::Interface,
    subject: &Ty,
) -> baml_type::Interface {
    let Some(declaration) = crate::layout::interface_ref_of(db, &interface.name) else {
        return interface;
    };
    let decls = crate::layout::interface_assoc_decls(db, declaration);
    let associated_types = decls
        .members
        .into_iter()
        .filter_map(|(name, default)| {
            let written = interface
                .associated_types
                .iter()
                .find(|(pinned, _)| *pinned == name)
                .map(|(_, ty)| ty.clone());
            let ty = written.or_else(|| {
                default.map(|default| {
                    realize_associated_default(
                        &default,
                        &decls.params,
                        &interface.generics,
                        &decls.self_param,
                        subject,
                    )
                })
            })?;
            Some((name, ty))
        })
        .collect();
    baml_type::Interface {
        associated_types,
        ..interface
    }
}

/// The view of the written `qualifier` that `subject`'s `roots` prove.
fn realize_qualifier_through_roots(
    db: &dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'_>,
    roots: &[baml_type::Interface],
    subject: &Ty,
    qualifier: &baml_type::Interface,
    fill_defaults: bool,
) -> Option<baml_type::Interface> {
    roots
        .iter()
        .flat_map(|root| elaborated_root(db, root, subject, fill_defaults))
        .find(|candidate| {
            candidate.name == qualifier.name
                && written_qualifier_proven_by(facts, qualifier, candidate)
        })
        // The WRITTEN generics ride (they are equivalent to the candidate's,
        // rigid vars included); the candidate supplies what the qualifier
        // left unwritten.
        .map(|candidate| baml_type::Interface {
            name: candidate.name,
            generics: qualifier.generics.clone(),
            associated_types: candidate.associated_types,
        })
}

/// Whether a bound-closure `candidate` PROVES the written qualifier: every
/// written position must be equivalent — a rigid type variable is equivalent
/// to itself and to nothing else — and written associated pins must match.
/// Nothing fails open: a symbolic position either proves rigidly or the
/// qualifier is unproven and the caller reports it.
fn written_qualifier_proven_by(
    facts: &crate::facts::Facts<'_>,
    written: &baml_type::Interface,
    candidate: &baml_type::Interface,
) -> bool {
    let equivalent = |a: &Ty, b: &Ty| baml_type::normalize::equivalent(a, b, facts);
    if written.generics.len() != candidate.generics.len() {
        return false;
    }
    if !written
        .generics
        .iter()
        .zip(&candidate.generics)
        .all(|(written, real)| equivalent(written, real))
    {
        return false;
    }
    written.associated_types.iter().all(|(name, written_ty)| {
        candidate
            .associated_types
            .iter()
            .any(|(real_name, real_ty)| real_name == name && equivalent(written_ty, real_ty))
    })
}

/// Unqualified: search every root - a root that declares `member` directly
/// shadows its own closure (the stdlib's `Iterator requires
/// Iterable<Item = Self.Item>` pinning idiom depends on it); declarers
/// dedupe by realized identity across the pool.
fn resolve_through_roots(
    db: &dyn baml_compiler2_hir::Db,
    roots: Vec<baml_type::Interface>,
    subject: &Ty,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    fill_defaults: bool,
    ns: MemberNamespace,
) -> Determination {
    let mut declarers: Vec<baml_type::Interface> = Vec::new();
    let push = |declarers: &mut Vec<baml_type::Interface>, interface: baml_type::Interface| {
        if !declarers.contains(&interface) {
            declarers.push(interface);
        }
    };
    for root in roots {
        if interface_declares_member(db, &root.name, member, ns) {
            push(&mut declarers, root);
            continue;
        }
        for inherited in elaborated_root(db, &root, subject, fill_defaults) {
            if interface_declares_member(db, &inherited.name, member, ns) {
                push(&mut declarers, inherited);
            }
        }
    }
    match declarers.len() {
        0 => Determination::Undeclared {
            container: undeclared,
        },
        1 => Determination::Determined(declarers.pop().expect("length checked")),
        _ => Determination::Ambiguous(declarers),
    }
}

/// A concrete base's projection through its visible impls, requires-aware
/// root-wins across declarers (the most-derived interface shadows one it
/// transitively requires, mirroring the symbolic road).
fn determine_concrete<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'db>,
    base: &Ty,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    let Some(interned) = crate::impls::try_interned_ty(base) else {
        return Determination::Poisoned;
    };
    let mut declarers: Vec<baml_type::Interface> = Vec::new();
    let declares = |name: &DeclName| interface_declares_member(db, name, member, ns);
    let implemented = match ns {
        MemberNamespace::Type => crate::impls::impl_headers_for_type(db, viewer, base, declares),
        MemberNamespace::Value => crate::impls::impl_views_for_type(db, viewer, base, declares),
    };
    for interface in implemented {
        if interface_declares_member(db, &interface.name, member, ns)
            && !declarers.contains(&interface)
        {
            declarers.push(interface);
        }
    }
    drop_required_declarers(db, &interned, &mut declarers);
    // `baml.Concrete` declares `type` for every concrete type; any other
    // interface declaring the name keeps it (`Kinded.type()` on an
    // implementor stays `Kinded`'s).
    crate::impls::demote_concrete_type_member(facts.lang(), member, &mut declarers, |iface| {
        &iface.name
    });
    match declarers.len() {
        0 => Determination::Undeclared {
            container: match base {
                Ty::Class(qtn, ..) => AssocContainer::Class(qtn.clone()),
                Ty::Enum(qtn, ..) => AssocContainer::Enum(qtn.clone()),
                _ => AssocContainer::Ty(base.clone()),
            },
        },
        1 => Determination::Determined(declarers.pop().expect("length checked")),
        _ => Determination::Ambiguous(declarers),
    }
}

/// A concrete base's view of the WRITTEN qualifier, proven — not selected.
///
/// The qualifier is a GOAL for the impl oracle: `resolve_impl` matches it
/// with rustc's placeholder discipline, so a rigid type variable in a written
/// argument unifies only with an impl's own parameter (a blanket
/// `implements<U> Conv<U> for Multi` proves `(Multi as Conv<T>)`), never with
/// ground structure (`implements Conv<int> for Multi` does NOT prove it — the
/// claim must hold for every possible `T`). Written associated-type pins are
/// enforced by the same match, fail-closed.
///
/// The returned interface carries the WRITTEN generics — symbolic arguments
/// stay symbolic, ride the instantiation frame as their `TypeArgRef` slots,
/// and resolve per realized argument at runtime, exactly as a typevar `Self`
/// does — plus, for a value member, whose type may mention them, the impl's
/// realization of the associated types the qualifier left unwritten.
fn concrete_realized_interface(
    db: &dyn baml_compiler2_hir::Db,
    base: &Ty,
    qualifier: &baml_type::Interface,
    ns: MemberNamespace,
) -> Option<baml_type::Interface> {
    let interned = crate::impls::try_interned_ty(base)?;
    let goal = baml_type::interned::InferInterface::from_constraint(qualifier);
    let resolved = match crate::impls::resolve_implementation(db, &interned, &goal)? {
        crate::impls::ResolvedImplementation::Explicit(resolved) => resolved,
        crate::impls::ResolvedImplementation::DefaultImpl(_)
        | crate::impls::ResolvedImplementation::DerivedTupleCompare => {
            return Some(qualifier.clone());
        }
    };
    match ns {
        // The match proved the written pins; the rest are the block's
        // bindings, which are not needed to name the interface.
        MemberNamespace::Type => return Some(qualifier.clone()),
        MemberNamespace::Value => {}
    }
    let view = resolved.implemented_view(db, &interned);
    let view = baml_type::Interface::try_from(&view)
        .unwrap_or_else(|_| unreachable!("realized view of a closed base is closed"));
    Some(baml_type::Interface {
        name: view.name,
        generics: qualifier.generics.clone(),
        associated_types: view.associated_types,
    })
}

/// Whether `qtn` declares `member` in `ns` — [`interface_declared_kind`]
/// collapsed to a `bool`, for callers that only need existence.
pub fn interface_declares_member(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    if let Some(row @ crate::package_interface::ExportedType::Interface { .. }) =
        crate::package_interface::mounted_type_row(db, qtn)
    {
        return mounted_declares_member(row, member, ns);
    }
    projection_interface_loc(db, qtn)
        .is_some_and(|loc| interface_declares_member_at(db, loc, member, ns))
}

fn interface_declares_member_at(
    db: &dyn baml_compiler2_hir::Db,
    loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    let data = baml_compiler2_hir::item_data::interface_data(db, loc);
    match ns {
        MemberNamespace::Type => data
            .associated_types
            .iter()
            .any(|assoc| &assoc.name == member),
        MemberNamespace::Value => source_declared_value_kind(db, data, member).is_some(),
    }
}

/// The value-namespace kind an interface declares `name` as, reading a
/// SOURCE interface's span-free data. Fields win the tie because a field and
/// a method cannot share a name (the HIR rejects that at declaration), so the
/// order is a formality that keeps the scan single-pass.
fn source_declared_value_kind(
    db: &dyn baml_compiler2_hir::Db,
    data: &baml_compiler2_hir::item_data::InterfaceData<'_>,
    name: &Name,
) -> Option<ValueMemberKind> {
    if data.fields.iter().any(|field| field.name == *name) {
        return Some(ValueMemberKind::Field);
    }
    data.methods
        .iter()
        .any(|&method| baml_compiler2_hir::item_data::function_data(db, method).name == *name)
        .then_some(ValueMemberKind::Method)
}

/// The same question against a MOUNTED package row, which splits what source
/// keeps in one `methods` list into required and defaulted halves.
fn mounted_declares_member(
    row: &crate::package_interface::ExportedType,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    mounted_declared_kind(row, member, ns).is_some()
}

/// The mounted-row twin of [`source_declared_value_kind`], generalized over
/// both namespaces so [`interface_declared_kind`] can answer either from one
/// row lookup. Returns `None` for a non-interface row.
fn mounted_declared_kind(
    row: &crate::package_interface::ExportedType,
    member: &Name,
    ns: MemberNamespace,
) -> Option<InterfaceMemberKind> {
    let crate::package_interface::ExportedType::Interface {
        associated_types,
        fields,
        required_methods,
        default_methods,
        ..
    } = row
    else {
        return None;
    };
    match ns {
        MemberNamespace::Type => associated_types
            .iter()
            .any(|assoc| assoc.name == *member)
            .then_some(InterfaceMemberKind::AssociatedType),
        MemberNamespace::Value => {
            if fields.iter().any(|(field, ..)| field == member) {
                return Some(InterfaceMemberKind::Value(ValueMemberKind::Field));
            }
            required_methods
                .iter()
                .chain(default_methods)
                .any(|method| method.name == *member)
                .then_some(InterfaceMemberKind::Value(ValueMemberKind::Method))
        }
    }
}

/// What `qtn` declares under `name` in `ns`, mounted rows and source alike -
/// the one declaration oracle both namespaces read. [`interface_declares_member`]
/// is this collapsed to a `bool`; callers that must tell a field from a method
/// (a virtual field read dispatches differently from a call, and the ambiguity
/// diagnostics word themselves differently) ask here instead.
pub fn interface_declared_kind(
    db: &dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
    name: &Name,
    ns: MemberNamespace,
) -> Option<InterfaceMemberKind> {
    if let Some(row @ crate::package_interface::ExportedType::Interface { .. }) =
        crate::package_interface::mounted_type_row(db, qtn)
    {
        return mounted_declared_kind(row, name, ns);
    }
    let loc = projection_interface_loc(db, qtn)?;
    let data = baml_compiler2_hir::item_data::interface_data(db, loc);
    match ns {
        MemberNamespace::Type => data
            .associated_types
            .iter()
            .any(|assoc| &assoc.name == name)
            .then_some(InterfaceMemberKind::AssociatedType),
        MemberNamespace::Value => {
            source_declared_value_kind(db, data, name).map(InterfaceMemberKind::Value)
        }
    }
}

fn projection_interface_loc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    qtn: &DeclName,
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    match crate::facts::source_definition_of(db, qtn)? {
        Definition::Interface(loc) => Some(loc),
        _ => None,
    }
}

/// The interface a WRITTEN projection-base names without determining
/// `member` - the invalid interface-as-base spelling (Rust's E0223). The
/// one interface-headed base that CAN resolve is an alias of a fully-pinned
/// existential whose spelling pins `member`; that shape passes (`None`).
pub fn interface_base_without_member_pin(
    db: &dyn baml_compiler2_hir::Db,
    base_ty: &Ty,
    member: &Name,
) -> Option<DeclName> {
    use baml_type::normalize::TypeContext as _;
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let mut seen: FxHashSet<DeclName> = FxHashSet::default();
    let mut current = base_ty.clone();
    loop {
        match current {
            Ty::Interface(qtn, _, pins) => {
                return (!pins.iter().any(|(name, _)| name == member)).then_some(qtn);
            }
            Ty::TypeAlias(qtn) => {
                if !seen.insert(qtn.clone()) {
                    return None;
                }
                current = facts.alias_def(&qtn)?;
            }
            _ => return None,
        }
    }
}
