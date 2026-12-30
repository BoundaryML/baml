//! Interface resolution substrate (BEP-044): path→interface resolution and identity, the
//! transitive `requires` closure, associated-type binding lowering, and the generic
//! type-pattern matcher used by impl resolution. Relocated from TIR during the S17
//! retirement; the declaration lowering now rides `hir_ty`'s one `LowerCtx` road.
//!
//! Nominal subtyping is decided on the `impl_rules` substrate (`impl_data` /
//! `get_implements_block`), not here: `Class T <: Interface I` iff `T` has an `implements I`
//! block, and interface `A <: B` iff `B` is in `A`'s `requires` closure — there is no
//! shape-matching escape hatch.

mod impl_rules;

use baml_base::{Literal, Name};
use baml_compiler2_hir::contributions::Definition;
use baml_type::{
    DeclName, ParamTy, Ty,
    normalize::TypeContext as _,
    pattern_overlap::TypeVarBoundsMap,
    unify::{AliasEquivCtx, TypeBindings, contains_bound_typevar},
};
pub use impl_rules::*;
use rustc_hash::FxHashSet;

pub use crate::coherence::{CoherenceViolation, package_coherence_diagnostics};
use crate::{diagnostics::TirTypeError, lower::qualify_def};

pub type AssociatedBindings = Vec<(Name, Ty)>;
pub type InterfaceClosureEntry<'db> = (
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    Vec<Ty>,
    AssociatedBindings,
);
type InterfaceClosureQueueEntry<'db> = (
    baml_compiler2_hir::loc::InterfaceLoc<'db>,
    Vec<Ty>,
    AssociatedBindings,
    FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>>,
);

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

/// [`lower_expr_in`] at an explicit [`crate::lower::TypePosition`].
pub(crate) fn lower_expr_in_at(
    scope: &LowerScope<'_, '_>,
    expr: &baml_compiler2_ast::TypeExpr,
    position: crate::lower::TypePosition,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let id = builder.lower(expr);
    let (store, _spans) = builder.finish();
    lower_ref_in_at(scope, &store, id, position, diags)
}

// ── Interface generic-frame accessors (TIR's `interface_generic_env`) ──────

/// `Self` — the interface frame's universal slot 0.
pub(crate) fn interface_self_param(
    db: &dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
) -> ParamTy {
    crate::lower::interface_frame(db, iface_loc)
        .first()
        .cloned()
        .expect("interface frame starts with Self")
}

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

/// One binding per param mapping it to itself as a rigid var — the identity
/// substitution seed.
fn identity_bindings(generic_params: &[ParamTy]) -> TypeBindings {
    generic_params
        .iter()
        .map(|param| (param.clone(), Ty::TypeVar(param.clone())))
        .collect()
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

/// Every generic type alias visible to `pkg_id` (its own plus its dependency
/// closure's), mapped to `(generic_params, body)`.
#[salsa::tracked(returns(ref))]
pub fn package_resolved_generic_aliases(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)> {
    let mut aliases = std::collections::HashMap::new();
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        for alias in crate::layout::package_aliases(db, pkg) {
            let params = crate::layout::alias_generic_params(db, alias);
            if !params.is_empty() {
                aliases
                    .entry(crate::layout::alias_head(db, alias))
                    .or_insert_with(|| (params, crate::layout::alias_value(db, alias)));
            }
        }
    }
    aliases
}

/// The pre-normalized alias environment (non-generic + generic) consulted by
/// coherence and overlap unification.
#[derive(Debug, Clone, PartialEq)]
pub struct NormalizedAliasMap {
    pub aliases: std::collections::HashMap<DeclName, Ty>,
    pub generic_aliases: std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)>,
}

impl baml_type::unify::AliasMap for NormalizedAliasMap {
    fn get(&self, name: &DeclName) -> Option<&Ty> {
        self.aliases.get(name)
    }

    fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
        self.generic_aliases
            .get(name)
            .map(|(params, body)| (params.as_slice(), body))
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

/// [`package_resolved_aliases`] + [`package_resolved_generic_aliases`] with
/// every body folded toward the union canonical form the overlap machinery
/// assumes (see `baml_type::unify`).
#[salsa::tracked(returns(ref))]
pub fn normalized_alias_map(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
) -> NormalizedAliasMap {
    let mut aliases = package_resolved_aliases(db, pkg_id).clone();
    let mut generic_aliases = package_resolved_generic_aliases(db, pkg_id).clone();
    let enum_variants = |qtn: &DeclName| enum_variant_names(db, qtn);
    for body in aliases.values_mut() {
        *body = baml_type::unify::nf(body, &enum_variants);
    }
    for (_, body) in generic_aliases.values_mut() {
        *body = baml_type::unify::nf(body, &enum_variants);
    }
    NormalizedAliasMap {
        aliases,
        generic_aliases,
    }
}

// ── Relocated module body ──────────────────────────────────────────────────

struct InterfaceTypeAssocLowering<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &'a baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &'a [Ty],
    explicit_associated_bindings: &'a [baml_compiler2_hir::type_ref::AssociatedTypeBindingRef],
    /// The arena the explicit bindings' `ty` ids index — the *requiring* item's
    /// `type_refs` (the bindings are written at the `requires` site).
    binding_type_refs: &'a baml_compiler2_hir::type_ref::TypeRefStore,
    binding_pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    binding_namespace_path: &'a [Name],
    outer_bindings: &'a TypeBindings,
    /// The requiring interface as a constraint (its associated types pinned to the realized
    /// bindings), so an explicit binding `Item = Self.Item` resolves `Self.Item` onto it —
    /// collapsing to the realized value (or a symbolic projection when unpinned). `None` only if
    /// that interface's qtn can't be resolved.
    self_bound: Option<baml_type::Interface>,
}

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

/// An interface declaration resolved from a path: its `InterfaceLoc` plus its
/// fully qualified identity. Produced by [`resolve_path_to_interface_identity`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedInterface<'db> {
    pub loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    pub qtn: DeclName,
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

#[allow(clippy::too_many_arguments)]
fn lower_interface_associated_bindings<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &[Ty],
    self_ty: &Ty,
    // The arena the block bindings' `type_ref` ids index — the impl block's own
    // `type_refs` (the bindings are written in the block's source).
    binding_type_refs: &baml_compiler2_hir::type_ref::TypeRefStore,
    block_associated_bindings: &[baml_compiler2_hir::item_data::AssociatedTypeBindingData],
    binding_pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    binding_namespace_path: &[Name],
    generic_params: &[ParamTy],
    caller_bounds: &TypeVarBoundsMap,
    diagnostics: &mut Vec<TirTypeError>,
) -> Vec<(Name, Ty)> {
    // A binding value (impl-block source) resolves names in the impl's own scope; an
    // associated-type default (interface source) is lowered once — with a symbolic `Self` —
    // by `interface_associated_type_default` and realized here at the impl's `self_ty`.
    //
    // A later binding references an earlier sibling as `Self.Item` (bare names are banned):
    // `Self` lowers as a rigid type variable whose bound is the interface carrying the
    // *already-resolved* pins, so the projection collapses to the earlier witness at
    // lowering time. A residual symbolic `Self` substitutes to the for-type afterwards.
    let frame = crate::lower::interface_frame(db, iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(db, iface_loc);
    let iface_qtn = interface_loc_qtn(db, iface_loc);
    let mut value_scope = generic_params.to_vec();
    value_scope.push(self_param.clone());
    let mut value_bindings: TypeBindings = identity_bindings(generic_params);
    value_bindings.insert(self_param.clone(), self_ty.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();
    let default_bindings = baml_type::unify::bind_type_vars(&iface_params, interface_args);
    let self_var = Ty::TypeVar(self_param.clone());

    iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            let ty = if let Some(binding) = block_associated_bindings
                .iter()
                .find(|binding| binding.name == assoc.name)
                && let Some(type_ref) = binding.type_ref
            {
                let mut bounds = caller_bounds.clone();
                if let Some(qtn) = &iface_qtn {
                    bounds.insert(
                        self_param.clone(),
                        vec![baml_type::Interface::new(
                            qtn.clone(),
                            interface_args.into(),
                            resolved_pins.clone().into(),
                        )],
                    );
                }
                baml_type::unify::substitute_ty(
                    &lower_ref_in(
                        &LowerScope {
                            db,
                            package_items: binding_pkg_items,
                            ns_context: binding_namespace_path,
                            generic_params: &value_scope,
                            bounds: &bounds,
                            self_ty: Some(Ty::TypeVar(self_param.clone())),
                        },
                        binding_type_refs,
                        type_ref,
                        diagnostics,
                    ),
                    &value_bindings,
                )
            } else {
                // Fill the omitted default at the impl's receiver: `Self` is the for-type, so a
                // Self-referencing default (`type Items = Self.Item[]`) reduces through the impl.
                let (default, _diags) =
                    interface_associated_type_default(db, iface_loc, assoc.name.clone())?;
                let realized = realize_associated_default(
                    &default,
                    &iface_params,
                    interface_args,
                    &self_param,
                    self_ty,
                );
                baml_type::unify::substitute_ty(&realized, &default_bindings)
            };
            // A sibling reference (`type Items = Self.Item[]`) is a projection
            // over `Self`; the earlier witness is its value.
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, self_ty],
                iface_qtn.as_ref(),
                interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
}

pub(crate) fn complete_interface_associated_bindings_from_tys<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    iface: &baml_compiler2_hir::item_data::InterfaceData<'db>,
    interface_args: &[Ty],
    associated_bindings: &[(Name, Ty)],
    // When false, an unbound associated type is left absent rather than filled
    // with its declared default. Callers resolving through a *rigid* `Self` pass
    // false: the eventual implementor may override the default, so `Self.X` must
    // stay a symbolic projection instead of collapsing to the interface's default.
    fill_defaults: bool,
) -> Vec<(Name, Ty)> {
    let frame = crate::lower::interface_frame(db, iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(db, iface_loc);
    let iface_qtn = interface_loc_qtn(db, iface_loc);
    let bindings = baml_type::unify::bind_type_vars(&iface_params, interface_args);
    let self_var = Ty::TypeVar(self_param.clone());
    // The members resolved so far, in declaration order — a later member's
    // `Self.X` projection collapses through them.
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            if let Some((_, ty)) = associated_bindings
                .iter()
                .find(|(name, _)| name == &assoc.name)
            {
                let ty = baml_type::unify::substitute_ty(ty, &bindings);
                let ty = collapse_self_assoc_projections(
                    &ty,
                    &[&self_var],
                    iface_qtn.as_ref(),
                    interface_args,
                    &resolved_pins,
                );
                resolved_pins.push((assoc.name.clone(), ty.clone()));
                return Some((assoc.name.clone(), ty));
            }
            if !fill_defaults {
                return None;
            }
            // Fill the default eagerly at this interface realized on the receiver: `Self` is
            // that existential (its generic args plus the bindings resolved so far), so a
            // Self-referencing default (`type Items = Self.Item[]`) reduces against them. The
            // default is lowered once (symbolic `Self`) by the shared query.
            let (default, _diags) =
                interface_associated_type_default(db, iface_loc, assoc.name.clone())?;
            let self_ty = Ty::Interface(
                iface_qtn.clone()?,
                interface_args.into(),
                resolved_pins.clone().into(),
            );
            let realized = realize_associated_default(
                &default,
                &iface_params,
                interface_args,
                &self_param,
                &self_ty,
            );
            let ty = baml_type::unify::substitute_ty(&realized, &bindings);
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, &self_ty],
                iface_qtn.as_ref(),
                interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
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

    let scope = InterfaceDeclScope::new(db, iface_loc);
    let mut diagnostics = Vec::new();
    let lowered = lower_ref_in(&scope.ctx(), &iface.type_refs, default, &mut diagnostics);
    Some((lowered, diagnostics))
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

fn lower_interface_type_associated_bindings(
    ctx: &InterfaceTypeAssocLowering<'_, '_>,
    diagnostics: &mut Vec<TirTypeError>,
) -> Vec<(Name, Ty)> {
    let frame = crate::lower::interface_frame(ctx.db, ctx.iface_loc);
    let self_param = frame
        .first()
        .cloned()
        .expect("interface frame starts with Self");
    let iface_params = crate::lower::interface_declared_params(ctx.db, ctx.iface_loc);
    let mut bindings = baml_type::unify::bind_type_vars(&iface_params, ctx.interface_args);
    for (param, ty) in ctx.outer_bindings {
        bindings.entry(param.clone()).or_insert_with(|| ty.clone());
    }
    // The interface's declared parameter bounds, so a `T.member` projection in a
    // binding value or default resolves `T`'s declaring interface.
    let iface_bounds = interface_declared_param_bounds(ctx.db, ctx.iface_loc);
    let iface_qtn = interface_loc_qtn(ctx.db, ctx.iface_loc);
    let self_var = Ty::TypeVar(self_param.clone());
    // The members resolved so far, in declaration order — a later member's
    // `Self.X` projection collapses through them.
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    ctx.iface
        .associated_types
        .iter()
        .filter_map(|assoc| {
            if let Some(binding) = ctx
                .explicit_associated_bindings
                .iter()
                .find(|binding| binding.name == assoc.name)
            {
                // The binding value may project `Self.Assoc` onto the requiring interface (a
                // `requires I<Item = Self.Item>` clause), so lower it through a context that
                // resolves `Self`, then substitute the realized generics / associated types.
                let ty = if let Some(self_bound) = &ctx.self_bound {
                    let mut bounds = iface_bounds.clone();
                    bounds.insert(self_param.clone(), vec![self_bound.clone()]);
                    let mut generic_params: Vec<ParamTy> = bindings.keys().cloned().collect();
                    if !generic_params.contains(&self_param) {
                        generic_params.push(self_param.clone());
                    }
                    let scope = LowerScope {
                        db: ctx.db,
                        package_items: ctx.binding_pkg_items,
                        ns_context: ctx.binding_namespace_path,
                        generic_params: &generic_params,
                        bounds: &bounds,
                        self_ty: Some(Ty::TypeVar(self_param.clone())),
                    };
                    baml_type::unify::substitute_ty(
                        &lower_ref_in(&scope, ctx.binding_type_refs, binding.ty, diagnostics),
                        &bindings,
                    )
                } else {
                    let generic_params: Vec<_> = bindings.keys().cloned().collect();
                    baml_type::unify::substitute_ty(
                        &lower_ref_in(
                            &LowerScope {
                                db: ctx.db,
                                package_items: ctx.binding_pkg_items,
                                ns_context: ctx.binding_namespace_path,
                                generic_params: &generic_params,
                                bounds: &iface_bounds,
                                self_ty: None,
                            },
                            ctx.binding_type_refs,
                            binding.ty,
                            diagnostics,
                        ),
                        &bindings,
                    )
                };
                let ty = collapse_self_assoc_projections(
                    &ty,
                    &[&self_var],
                    iface_qtn.as_ref(),
                    ctx.interface_args,
                    &resolved_pins,
                );
                resolved_pins.push((assoc.name.clone(), ty.clone()));
                return Some((assoc.name.clone(), ty));
            }
            // Fill the omitted default eagerly at this interface realized on the receiver.
            let (default, _diags) =
                interface_associated_type_default(ctx.db, ctx.iface_loc, assoc.name.clone())?;
            let self_ty = Ty::Interface(
                iface_qtn.clone()?,
                ctx.interface_args.into(),
                resolved_pins.clone().into(),
            );
            let realized = realize_associated_default(
                &default,
                &iface_params,
                ctx.interface_args,
                &self_param,
                &self_ty,
            );
            let ty = baml_type::unify::substitute_ty(&realized, &bindings);
            let ty = collapse_self_assoc_projections(
                &ty,
                &[&self_var, &self_ty],
                iface_qtn.as_ref(),
                ctx.interface_args,
                &resolved_pins,
            );
            resolved_pins.push((assoc.name.clone(), ty.clone()));
            Some((assoc.name.clone(), ty))
        })
        .collect()
}

/// Outcome of matching a single `(pattern, concrete)` pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatternMatch {
    /// The pattern matched and recorded consistent variable bindings.
    Matched,
    /// The pattern provably does not match the concrete type.
    Mismatch,
    /// Alias expansion hit a cycle or safety limit before proving match or mismatch.
    Exhausted,
}

/// Outcome of matching one or more `(pattern, concrete)` pairs into a shared
/// binding set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternMatchResult {
    /// Every pair matched with a consistent binding set.
    Matched(TypeBindings),
    /// At least one pair provably failed to match.
    Mismatch,
    /// Alias expansion hit a cycle or safety limit before deciding the match.
    Exhausted,
}

/// Total alias expansions allowed across one pattern match or head unfold.
/// High enough for deep finite nesting (e.g. `Wrap^65<T>`) while bounding
/// guarded cycles (`Loop<T> = Loop<T>[]`).
pub(crate) const MAX_ALIAS_STEPS: usize = 512;

/// Unfold alias heads at the current structural position.
///
/// Tracks instantiated alias types in `head_active` for this head chain only
/// (fresh at every structural descent), catching exact cycles immediately while
/// allowing finite nested applications of the same alias (`Id<Id<T>>`), while
/// `steps` bounds total expansions across the whole match (stopping growing and
/// guarded cycles like `Bad<T> = Bad<T[]>` and `Loop<T> = Loop<T>[]`). Returns
/// `None` on cycle/budget exhaustion.
pub(super) fn expand_alias_head_for_match<'a>(
    ty: &'a Ty,
    aliases: &AliasEquivCtx<'_>,
    steps: &mut usize,
) -> Option<std::borrow::Cow<'a, Ty>> {
    if !matches!(ty, Ty::TypeAlias(_) | Ty::GenericTypeAlias(..)) {
        return Some(std::borrow::Cow::Borrowed(ty));
    }
    let mut current = ty.clone();
    let mut head_active: Vec<Ty> = Vec::new();
    loop {
        match &current {
            Ty::TypeAlias(qtn) => {
                let Some(next) = aliases.aliases.get(qtn) else {
                    break;
                };
                if head_active.contains(&current) || *steps == 0 {
                    return None;
                }
                *steps -= 1;
                let next = next.clone();
                head_active.push(std::mem::replace(&mut current, next));
            }
            Ty::GenericTypeAlias(qtn, args) => {
                let Some((params, body)) = aliases.aliases.get_generic(qtn) else {
                    break;
                };
                if params.len() != args.len() {
                    break;
                }
                if head_active.contains(&current) || *steps == 0 {
                    return None;
                }
                let expanded = crate::facts::bounded_substitute_ty(
                    params,
                    body,
                    args,
                    crate::facts::MAX_PLAIN_TY_NODES,
                )?;
                *steps -= 1;
                head_active.push(std::mem::replace(&mut current, expanded));
            }
            _ => break,
        }
    }
    Some(std::borrow::Cow::Owned(current))
}

/// Match several `(pattern, concrete)` pairs into one consistent set of
/// bindings, threading them across every pair — a `generic_param` that occurs
/// in more than one pattern must unify to the same type in all of them.
///
/// Distinguishes a proved mismatch from alias-expansion exhaustion so
/// coherence callers never refute an overlap on an exhausted expansion.
pub fn match_ty_patterns_checked(
    pairs: &[(&Ty, &Ty)],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
) -> PatternMatchResult {
    let mut bindings = TypeBindings::default();
    let mut steps = MAX_ALIAS_STEPS;
    for (pattern, concrete) in pairs {
        match match_ty_pattern_into(
            pattern,
            concrete,
            generic_params,
            aliases,
            &mut bindings,
            &mut steps,
        ) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => return PatternMatchResult::Mismatch,
            PatternMatch::Exhausted => return PatternMatchResult::Exhausted,
        }
    }
    PatternMatchResult::Matched(bindings)
}

/// Match several `(pattern, concrete)` pairs into one consistent set of
/// bindings, threading them across every pair — a `generic_param` that occurs
/// in more than one pattern must unify to the same type in all of them.
pub fn match_ty_patterns(
    pairs: &[(&Ty, &Ty)],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
) -> Option<TypeBindings> {
    match match_ty_patterns_checked(pairs, generic_params, aliases) {
        PatternMatchResult::Matched(bindings) => Some(bindings),
        PatternMatchResult::Mismatch | PatternMatchResult::Exhausted => None,
    }
}

fn match_ty_pattern_into(
    pattern: &Ty,
    concrete: &Ty,
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    steps: &mut usize,
) -> PatternMatch {
    // Expand the pattern's alias head first so nested generic aliases like
    // `Box<Id<T>>` unfold into their underlying type and bind `T` without
    // unnecessarily expanding the concrete side under a bare type variable.
    let Some(pattern) = expand_alias_head_for_match(pattern, aliases, steps) else {
        return PatternMatch::Exhausted;
    };
    let pattern = pattern.as_ref();

    if let Ty::TypeVar(name) = pattern
        && generic_params.contains(name)
    {
        return bind_type_var(name, concrete, bindings, aliases);
    }

    if !contains_bound_typevar(pattern, generic_params) && aliases.equivalent(pattern, concrete) {
        return PatternMatch::Matched;
    }

    // A pattern position whose type variables are all *already bound* is no longer a
    // pattern — substitute the bindings and compare normalized. On mismatch fall
    // through: structural matching may still succeed by re-binding positions to
    // equal values or unfolding deep aliases beyond `equivalent`'s head fuel.
    if contains_bound_typevar(pattern, generic_params) {
        let unbound =
            |param: &ParamTy| generic_params.contains(param) && !bindings.contains_key(param);
        if !baml_type_runtime::contains_typevar_where(pattern, &unbound) {
            let substituted = baml_type::unify::substitute_ty(pattern, bindings);
            if aliases.equivalent(&substituted, concrete) {
                return PatternMatch::Matched;
            }
        }
    }

    // The pattern has structure here, so unfold the concrete head before
    // structural comparison.
    let Some(concrete) = expand_alias_head_for_match(concrete, aliases, steps) else {
        return PatternMatch::Exhausted;
    };
    let concrete = concrete.as_ref();

    macro_rules! rec {
        ($p:expr, $c:expr) => {
            match_ty_pattern_into($p, $c, generic_params, aliases, bindings, steps)
        };
    }
    macro_rules! try_match {
        ($p:expr, $c:expr) => {
            match rec!($p, $c) {
                PatternMatch::Matched => {}
                other => return other,
            }
        };
    }

    match (pattern, concrete) {
        (Ty::Class(p_qtn, p_args), Ty::Class(c_qtn, c_args))
            if p_qtn == c_qtn && p_args.len() == c_args.len() =>
        {
            for (p, c) in p_args.iter().zip(c_args.iter()) {
                try_match!(p, c);
            }
            PatternMatch::Matched
        }
        (Ty::Interface(p_qtn, p_args, p_assoc), Ty::Interface(c_qtn, c_args, c_assoc))
            if p_qtn == c_qtn && p_args.len() == c_args.len() =>
        {
            for (p, c) in p_args.iter().zip(c_args.iter()) {
                try_match!(p, c);
            }
            for (name, concrete_ty) in c_assoc {
                let Some((_, pattern_ty)) = p_assoc.iter().find(|(p_name, _)| p_name == name)
                else {
                    return PatternMatch::Mismatch;
                };
                try_match!(pattern_ty, concrete_ty);
            }
            PatternMatch::Matched
        }
        (Ty::List(p), Ty::List(c)) => rec!(p, c),
        (Ty::Tuple(p), Ty::Tuple(c)) if p.len() == c.len() => {
            for (p, c) in p.iter().zip(c.iter()) {
                try_match!(p, c);
            }
            PatternMatch::Matched
        }
        (
            Ty::Map {
                key: pk, value: pv, ..
            },
            Ty::Map {
                key: ck, value: cv, ..
            },
        ) => {
            try_match!(pk, ck);
            rec!(pv, cv)
        }
        (Ty::Future(pv, pe), Ty::Future(cv, ce)) => {
            try_match!(pv, cv);
            rec!(pe, ce)
        }
        (Ty::Union(p_members), Ty::Union(c_members)) if p_members.len() == c_members.len() => {
            match_union_members(
                p_members,
                c_members,
                generic_params,
                aliases,
                bindings,
                steps,
            )
        }
        (Ty::Int, Ty::Literal(Literal::Int(_), _))
        | (Ty::Bigint, Ty::Literal(Literal::Bigint(_), _))
        | (Ty::Float, Ty::Literal(Literal::Float(_), _))
        | (Ty::String, Ty::Literal(Literal::String(_), _))
        | (Ty::Bool, Ty::Literal(Literal::Bool(_), _)) => PatternMatch::Matched,
        // An enum variant is a member of its enum's set, so a `for Side` impl (or a
        // blanket `for T`) applies to a `Side.Left` receiver.
        (Ty::Enum(p_qtn), Ty::EnumVariant(c_qtn, _)) if p_qtn == c_qtn => PatternMatch::Matched,
        (
            Ty::Function {
                params: p_params,
                ret: p_ret,
                throws: p_throws,
                ..
            },
            Ty::Function {
                params: c_params,
                ret: c_ret,
                throws: c_throws,
                ..
            },
        ) if p_params.len() == c_params.len()
            && p_params
                .iter()
                .zip(c_params.iter())
                .all(|(p, c)| p.mode == c.mode) =>
        {
            for (p, c) in p_params.iter().zip(c_params.iter()) {
                try_match!(&p.ty, &c.ty);
            }
            try_match!(p_ret, c_ret);
            rec!(p_throws, c_throws)
        }
        _ if aliases.equivalent(pattern, concrete) => PatternMatch::Matched,
        _ => PatternMatch::Mismatch,
    }
}

fn match_union_members(
    pattern_members: &[Ty],
    concrete_members: &[Ty],
    generic_params: &[ParamTy],
    aliases: &AliasEquivCtx<'_>,
    bindings: &mut TypeBindings,
    steps: &mut usize,
) -> PatternMatch {
    let Some((pattern_head, pattern_tail)) = pattern_members.split_first() else {
        return if concrete_members.is_empty() {
            PatternMatch::Matched
        } else {
            PatternMatch::Mismatch
        };
    };

    let mut saw_exhausted = false;
    for idx in 0..concrete_members.len() {
        let mut trial_bindings = bindings.clone();
        match match_ty_pattern_into(
            pattern_head,
            &concrete_members[idx],
            generic_params,
            aliases,
            &mut trial_bindings,
            steps,
        ) {
            PatternMatch::Matched => {}
            PatternMatch::Mismatch => continue,
            PatternMatch::Exhausted => {
                saw_exhausted = true;
                continue;
            }
        }

        let remaining: Vec<_> = concrete_members
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != idx)
            .map(|(_, m)| m.clone())
            .collect();
        match match_union_members(
            pattern_tail,
            &remaining,
            generic_params,
            aliases,
            &mut trial_bindings,
            steps,
        ) {
            PatternMatch::Matched => {
                *bindings = trial_bindings;
                return PatternMatch::Matched;
            }
            PatternMatch::Mismatch => {}
            PatternMatch::Exhausted => saw_exhausted = true,
        }
    }

    if saw_exhausted {
        PatternMatch::Exhausted
    } else {
        PatternMatch::Mismatch
    }
}

fn bind_type_var(
    param: &ParamTy,
    concrete: &Ty,
    bindings: &mut TypeBindings,
    aliases: &AliasEquivCtx<'_>,
) -> PatternMatch {
    match bindings.get(param) {
        Some(existing) if aliases.equivalent(existing, concrete) => PatternMatch::Matched,
        Some(_) => PatternMatch::Mismatch,
        None => {
            bindings.insert(param.clone(), concrete.clone());
            PatternMatch::Matched
        }
    }
}

/// Resolve a `TypeExprKind::Path` to an interface declaration and its fully
/// qualified identity. Returns `None` when the path doesn't resolve to an
/// interface. The paths resolved here are `requires` / `implements` targets —
/// constraint heads — and only the identity is consumed.
pub fn resolve_path_to_interface_identity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<ResolvedInterface<'db>> {
    let mut diagnostics = Vec::new();
    let ty = lower_expr_in_at(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: current_ns,
            generic_params: &[],
            bounds: &TypeVarBoundsMap::default(),
            self_ty: None,
        },
        target,
        crate::lower::TypePosition::ConstraintHead,
        &mut diagnostics,
    );
    resolved_interface_from_ty(db, ty)
}

/// The `TypeRef`-arena twin of [`resolve_path_to_interface_identity`], for
/// callers holding firewall data rather than an AST node.
pub fn resolve_ref_to_interface_identity<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<ResolvedInterface<'db>> {
    let qtn = resolve_ref_to_interface_name(db, store, target, pkg_items, current_ns)?;
    resolved_interface_from_ty(db, Ty::Interface(qtn, Box::new([]), Box::new([])))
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

/// Shared tail of the two `resolve_*_to_interface_identity` functions.
fn resolved_interface_from_ty(
    db: &dyn baml_compiler2_hir::Db,
    ty: Ty,
) -> Option<ResolvedInterface<'_>> {
    let Ty::Interface(qtn, _, _) = ty else {
        return None;
    };
    let pkg_id = qtn.root();
    let resolved_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let Definition::Interface(loc) = resolved_pkg_items.lookup_type(qtn.namespace(), qtn.name())?
    else {
        return None;
    };
    Some(ResolvedInterface { loc, qtn })
}

/// Resolve a `TypeRef`-arena entry to an interface declaration.
pub fn resolve_ref_to_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    resolve_ref_to_interface_identity(db, store, target, pkg_items, current_ns)
        .map(|resolved| resolved.loc)
}

/// If `root`'s transitive `requires` graph cycles back to `root`, return the name chain
/// `[root, …, root]` witnessing it; else `None`. The user-facing detector (E0118) for the
/// cycle that [`interface_closure_locs`] skips silently.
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
                    resolve_ref_to_interface(db, &iface.type_refs, p, pkg_items, &pkg.namespace_path)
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

/// Walk the transitive `extends` closure of `root_iface` and return every
/// interface in it (including `root_iface` itself), in BFS order. Cycles are
/// skipped silently — they are reported elsewhere (E0118).
pub fn interface_closure_locs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root_iface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    let mut out: Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> = Vec::new();
    let mut seen: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    let mut queue: std::collections::VecDeque<baml_compiler2_hir::loc::InterfaceLoc<'db>> =
        std::collections::VecDeque::new();
    queue.push_back(root_iface);
    while let Some(loc) = queue.pop_front() {
        if !seen.insert(loc) {
            continue;
        }
        out.push(loc);
        let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
        let parent_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
        for &parent in &iface.requires {
            if let Some(parent_loc) = resolve_ref_to_interface(
                db,
                &iface.type_refs,
                parent,
                parent_pkg_items,
                &pkg_info.namespace_path,
            ) {
                queue.push_back(parent_loc);
            }
        }
    }
    out
}

/// Every interface reachable from `roots` (each root plus its transitive
/// `requires` closure) that declares an associated type named `member`.
///
/// `roots` is a *conjunction* — the bounds of one type variable (`T extends A &
/// B`). Deduplication is shared across all of them, so a declarer two conjuncts
/// both reach through `requires` is counted **once**: that is one declarer, not
/// an ambiguity. Deduplicating per root and pooling afterwards is the bug this
/// exists to prevent.
///
/// Order is stable — roots in the order given, each root's closure in BFS order
/// — so a caller rendering these into a diagnostic gets a deterministic list.
pub fn interfaces_declaring_associated_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    roots: impl IntoIterator<Item = baml_compiler2_hir::loc::InterfaceLoc<'db>>,
    member: &Name,
) -> Vec<baml_compiler2_hir::loc::InterfaceLoc<'db>> {
    let mut out = Vec::new();
    let mut seen: FxHashSet<baml_compiler2_hir::loc::InterfaceLoc<'db>> = FxHashSet::default();
    for root in roots {
        for loc in interface_closure_locs(db, root) {
            if !seen.insert(loc) {
                continue;
            }
            if baml_compiler2_hir::item_data::interface_data(db, loc)
                .associated_types
                .iter()
                .any(|assoc| assoc.name == *member)
            {
                out.push(loc);
            }
        }
    }
    out
}

/// Walk the transitive `requires` closure of `root_iface`, carrying generic
/// arguments and associated type bindings for each interface in the closure.
pub fn interface_closure_locs_with_args_and_assoc<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root_iface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    root_args: &[Ty],
    root_associated_bindings: &[(Name, Ty)],
    // Whether to fill an unbound associated type with its declared default. Callers
    // resolving through a *rigid* `Self` pass false so an overridable associated type
    // stays a symbolic `(Self as I).X` projection.
    fill_associated_defaults: bool,
) -> Vec<InterfaceClosureEntry<'db>> {
    let mut out: Vec<InterfaceClosureEntry<'db>> = Vec::new();
    let mut seen: FxHashSet<InterfaceClosureEntry<'db>> = FxHashSet::default();
    let mut queue: std::collections::VecDeque<InterfaceClosureQueueEntry<'db>> =
        std::collections::VecDeque::new();
    queue.push_back((
        root_iface,
        root_args.to_vec(),
        root_associated_bindings.to_vec(),
        FxHashSet::default(),
    ));

    while let Some((loc, args, associated_bindings, ancestors)) = queue.pop_front() {
        if ancestors.contains(&loc) {
            continue;
        }
        let iface = baml_compiler2_hir::item_data::interface_data(db, loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, loc.file(db));
        let parent_pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
        let mut diags = Vec::new();
        let associated_bindings = complete_interface_associated_bindings_from_tys(
            db,
            loc,
            iface,
            &args,
            &associated_bindings,
            fill_associated_defaults,
        );
        if !seen.insert((loc, args.clone(), associated_bindings.clone())) {
            continue;
        }
        out.push((loc, args.clone(), associated_bindings.clone()));
        let mut child_ancestors = ancestors.clone();
        child_ancestors.insert(loc);

        // Only the declared params bind: associated types are projection-only
        // (`Self.X`), resolved through `self_bound`'s pins below, and a bare
        // assoc name in a parent argument is ban-illegal.
        let iface_params = crate::lower::interface_declared_params(db, loc);
        let bindings = baml_type::unify::bind_type_vars(&iface_params, &args);

        // This interface as a constraint (its associated types pinned to the realized
        // bindings) — so a required interface's `Item = Self.Item` resolves `Self.Item` here.
        let self_bound = interface_loc_qtn(db, loc).map(|qtn| {
            baml_type::Interface::new(qtn, args.clone().into(), associated_bindings.clone().into())
        });
        // The requiring interface's declared parameter bounds, so a `T.member`
        // projection in a parent's generic arguments resolves `T`'s declaring
        // interface.
        let iface_bounds = interface_declared_param_bounds(db, loc);

        for &parent in &iface.requires {
            let Some(parent_loc) = resolve_ref_to_interface(
                db,
                &iface.type_refs,
                parent,
                parent_pkg_items,
                &pkg_info.namespace_path,
            ) else {
                continue;
            };
            let parent_args = match &iface.type_refs[parent].kind {
                baml_compiler2_hir::type_ref::TypeRefKind::Path { generic_args, .. } => {
                    let mut arg_diags = Vec::new();
                    generic_args
                        .iter()
                        .map(|&arg| {
                            let generic_params: Vec<_> = bindings.keys().cloned().collect();
                            baml_type::unify::substitute_ty(
                                &lower_ref_in(
                                    &LowerScope {
                                        db,
                                        package_items: parent_pkg_items,
                                        ns_context: &pkg_info.namespace_path,
                                        generic_params: &generic_params,
                                        bounds: &iface_bounds,
                                        self_ty: None,
                                    },
                                    &iface.type_refs,
                                    arg,
                                    &mut arg_diags,
                                ),
                                &bindings,
                            )
                        })
                        .collect()
                }
                _ => Vec::new(),
            };
            let parent_iface = baml_compiler2_hir::item_data::interface_data(db, parent_loc);
            let (parent_explicit_assoc, parent_binding_ns): (
                &[baml_compiler2_hir::type_ref::AssociatedTypeBindingRef],
                &[Name],
            ) = match &iface.type_refs[parent].kind {
                baml_compiler2_hir::type_ref::TypeRefKind::Path {
                    associated_type_bindings,
                    ..
                } => (associated_type_bindings, &pkg_info.namespace_path),
                _ => (&[][..], &pkg_info.namespace_path),
            };
            let parent_assoc = lower_interface_type_associated_bindings(
                &InterfaceTypeAssocLowering {
                    db,
                    iface_loc: parent_loc,
                    iface: parent_iface,
                    interface_args: &parent_args,
                    explicit_associated_bindings: parent_explicit_assoc,
                    binding_type_refs: &iface.type_refs,
                    binding_pkg_items: parent_pkg_items,
                    binding_namespace_path: parent_binding_ns,
                    outer_bindings: &bindings,
                    self_bound: self_bound.clone(),
                },
                &mut diags,
            );
            queue.push_back((
                parent_loc,
                parent_args,
                parent_assoc,
                child_ancestors.clone(),
            ));
        }
    }

    out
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
            if let Some(Definition::Class(class)) = facts.definition_of(qtn) {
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
            if let Some(Definition::Interface(iface)) = facts.definition_of(qtn) {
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
        baml_type::LoweringTy::GenericTypeAlias(qtn, args) => {
            for arg in args {
                collect_type_generic_bound_errors(db, facts, arg, seen_aliases, errors);
            }
            if let Some(Definition::TypeAlias(alias)) = facts.definition_of(qtn) {
                let params = crate::lower::type_alias_generic_frame(db, alias);
                let declared = crate::lower::type_alias_generic_bounds(db, alias);
                check_head_args(db, facts, &params, &declared, args, errors);
            } else if let Some(crate::package_interface::ExportedType::TypeAlias {
                generic_params,
                generic_param_bounds,
                ..
            }) = crate::package_interface::mounted_type_row(db, qtn)
            {
                let declared = row_param_bounds(generic_params, generic_param_bounds);
                check_head_args(db, facts, generic_params, &declared, args, errors);
            }
        }
        _ => {}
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
            let iface_ty = facts.unfold_alias(iface_ty, 64);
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
/// projection, determining the declaring interface. `scope_bounds` is the
/// enclosing scope's PLAIN param env (a type variable base resolves through
/// it); `pkg` scopes equivalence and alias expansion.
///
/// The [`MemberNamespace::Type`] half of [`determine_member_interface`]: the
/// determination is shared, and only the product - a canonical projection
/// triple, or the interface's own pin for `member` - is namespace-specific.
pub fn lower_projection(
    db: &dyn baml_compiler2_hir::Db,
    viewer: baml_base::SourceRoot,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    base: Ty,
    explicit_interface: Option<Ty>,
    member: Name,
) -> ProjectionLowering {
    let (determination, mut diagnostics) = determine_member_interface(
        db,
        viewer,
        scope_bounds,
        &base,
        explicit_interface,
        &member,
        MemberNamespace::Type,
    );
    let ty = match determination {
        Determination::Determined(interface) => {
            if let Some((_, pinned)) = interface
                .associated_types
                .iter()
                .find(|(name, _)| *name == member)
            {
                pinned.clone()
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
                member,
                candidates: candidates.into_iter().map(|iface| iface.name).collect(),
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
    let base = facts.unfold_alias(base.clone(), 64);
    match &base {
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
        | Ty::GenericTypeAlias(..)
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
            Some(qualifier) => match concrete_realized_interface(db, facts, &base, &qualifier) {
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
            let result = resolve_through_roots(db, roots, member, undeclared, fill_defaults, ns);
            if let Determination::Ambiguous(mut candidates) = result {
                // A bound's `requires` closure can reach `baml.Concrete`
                // (`baml.ops.Add requires root.Concrete`); its `type` yields.
                crate::impls::demote_concrete_type_member(
                    facts.lang(),
                    member,
                    &mut candidates,
                    |iface| &iface.name,
                );
                // Root-wins across distinct roots (e.g. `Sub requires Base`
                // shadows `Base` when both have universal defaults), matching
                // value-receiver lookup in `method_resolution.rs`.
                if candidates.len() > 1 {
                    let subject_ty = crate::impls::interned_ty(subject);
                    let heads: Vec<baml_type::interned::InferInterface> = candidates
                        .iter()
                        .map(baml_type::interned::InferInterface::from_constraint)
                        .collect();
                    candidates.retain(|target| {
                        let target_inf =
                            baml_type::interned::InferInterface::from_constraint(target);
                        !heads.iter().any(|other| {
                            other.name != target_inf.name
                                && crate::impls::interface_requires(
                                    db,
                                    other,
                                    &target_inf,
                                    &subject_ty,
                                    8,
                                )
                        })
                    });
                }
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
            match realize_qualifier_through_roots(db, facts, &roots, &qualifier, fill_defaults) {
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

fn realize_qualifier_through_roots<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'db>,
    roots: &[baml_type::Interface],
    qualifier: &baml_type::Interface,
    fill_defaults: bool,
) -> Option<baml_type::Interface> {
    for root in roots {
        // A mounted interface has no `InterfaceLoc`, but its exported row is
        // still a complete root for qualifier proof. In particular, associated
        // binding lowering gives symbolic `Self` a progressively pinned mounted
        // bound; proving `(Self as dep.I).Item` from that bound must stay on the
        // loc-free requires surface rather than fall through to concrete impl
        // selection (which would re-enter the impl currently being built).
        if matches!(
            crate::package_interface::mounted_type_row(db, &root.name),
            Some(crate::package_interface::ExportedType::Interface { .. })
        ) {
            let subject = root.to_ty();
            for candidate in
                std::iter::once(root.clone()).chain(crate::impls::direct_requires_closure_plain(
                    db,
                    root,
                    &subject,
                    crate::impls::REQUIRES_CLOSURE_FUEL,
                ))
            {
                if candidate.name != qualifier.name {
                    continue;
                }
                let candidate =
                    complete_qualifier_candidate_associated_bindings(db, &candidate, fill_defaults);
                if written_qualifier_proven_by(facts, qualifier, &candidate) {
                    return Some(baml_type::Interface {
                        name: candidate.name,
                        generics: qualifier.generics.clone(),
                        associated_types: candidate.associated_types,
                    });
                }
            }
            continue;
        }
        let Some(root_loc) = projection_interface_loc(db, &root.name) else {
            continue;
        };
        for entry in interface_closure_locs_with_args_and_assoc(
            db,
            root_loc,
            &root.generics,
            &root.associated_types,
            fill_defaults,
        ) {
            let (loc, args, assoc) = entry;
            if let Some(qtn) = interface_loc_qtn(db, loc)
                && qtn == qualifier.name
            {
                let candidate = baml_type::Interface::new(qtn, args.into(), assoc.into());
                if written_qualifier_proven_by(facts, qualifier, &candidate) {
                    // The WRITTEN generics ride (they are equivalent to the
                    // candidate's, rigid vars included); the candidate
                    // supplies what the qualifier left unwritten.
                    return Some(baml_type::Interface {
                        name: candidate.name,
                        generics: qualifier.generics.clone(),
                        associated_types: candidate.associated_types,
                    });
                }
            }
        }
    }
    None
}

/// Fill an existential qualifier candidate's omitted associated defaults in
/// declaration order. Source-backed candidates use the ordinary declaration
/// helper; mounted candidates perform its loc-free twin from the exported row.
/// A later default may project through an earlier pin on symbolic `Self`, so
/// each completed member must be visible while the next one is realized.
///
/// Rigid roots deliberately pass `fill_defaults = false`; their eventual
/// implementor may override a declared default, so those candidates retain
/// only the pins written by the bound.
fn complete_qualifier_candidate_associated_bindings(
    db: &dyn baml_compiler2_hir::Db,
    candidate: &baml_type::Interface,
    fill_defaults: bool,
) -> baml_type::Interface {
    if !fill_defaults {
        return candidate.clone();
    }
    let Some(crate::package_interface::ExportedType::Interface {
        self_param,
        generic_params,
        associated_types,
        ..
    }) = crate::package_interface::mounted_type_row(db, &candidate.name)
    else {
        let Some(loc) = projection_interface_loc(db, &candidate.name) else {
            return candidate.clone();
        };
        let data = baml_compiler2_hir::item_data::interface_data(db, loc);
        return baml_type::Interface {
            name: candidate.name.clone(),
            generics: candidate.generics.clone(),
            associated_types: complete_interface_associated_bindings_from_tys(
                db,
                loc,
                data,
                &candidate.generics,
                &candidate.associated_types,
                true,
            )
            .into(),
        };
    };

    let generic_bindings = baml_type::unify::bind_type_vars(generic_params, &candidate.generics);
    let self_var = Ty::TypeVar(self_param.clone());
    let mut resolved_pins: Vec<(Name, Ty)> = Vec::new();

    for associated_type in associated_types {
        let self_ty = Ty::Interface(
            candidate.name.clone(),
            candidate.generics.clone(),
            resolved_pins.clone().into(),
        );
        let ty = if let Some((_, written)) = candidate
            .associated_types
            .iter()
            .find(|(name, _)| name == &associated_type.name)
        {
            baml_type::unify::substitute_ty(written, &generic_bindings)
        } else if let Some(default) = &associated_type.default {
            realize_associated_default(
                default,
                generic_params,
                &candidate.generics,
                self_param,
                &self_ty,
            )
        } else {
            continue;
        };
        let ty = collapse_self_assoc_projections(
            &ty,
            &[&self_var, &self_ty],
            Some(&candidate.name),
            &candidate.generics,
            &resolved_pins,
        );
        resolved_pins.push((associated_type.name.clone(), ty));
    }

    baml_type::Interface {
        name: candidate.name.clone(),
        generics: candidate.generics.clone(),
        associated_types: resolved_pins.into(),
    }
}

/// Every written qualifier constraint must be consistent with the
/// realization the roots prove; symbolic positions fail open.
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
        let subject = root.to_ty();
        if crate::package_interface::mounted_type_row(db, &root.name).is_some() {
            for inherited in crate::impls::direct_requires_closure_plain(
                db,
                &root,
                &subject,
                crate::impls::REQUIRES_CLOSURE_FUEL,
            ) {
                if interface_declares_member(db, &inherited.name, member, ns) {
                    push(&mut declarers, inherited);
                }
            }
            continue;
        }
        let Some(root_loc) = projection_interface_loc(db, &root.name) else {
            continue;
        };
        for (loc, args, assoc) in interface_closure_locs_with_args_and_assoc(
            db,
            root_loc,
            &root.generics,
            &root.associated_types,
            fill_defaults,
        ) {
            if !interface_declares_member_at(db, loc, member, ns) {
                continue;
            }
            let Some(qtn) = interface_loc_qtn(db, loc) else {
                continue;
            };
            push(
                &mut declarers,
                baml_type::Interface::new(qtn, args.into(), assoc.into()),
            );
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
    for interface in crate::impls::impl_views_for_type(db, viewer, base, |name| {
        interface_declares_member(db, name, member, ns)
    }) {
        if interface_declares_member(db, &interface.name, member, ns)
            && !declarers.contains(&interface)
        {
            declarers.push(interface);
        }
    }
    if declarers.len() > 1 {
        let heads: Vec<baml_type::interned::InferInterface> = declarers
            .iter()
            .map(|iface| {
                baml_type::interned::InferInterface::new(
                    iface.name.clone(),
                    iface
                        .generics
                        .iter()
                        .map(baml_type::interned::Ty::from_plain)
                        .collect(),
                    Box::new([]),
                )
            })
            .collect();
        let keep: Vec<bool> = heads
            .iter()
            .map(|head| {
                !heads.iter().any(|other| {
                    other.name != head.name
                        && crate::impls::interface_requires(db, other, head, &interned, 8)
                })
            })
            .collect();
        declarers = declarers
            .into_iter()
            .zip(keep)
            .filter_map(|(declarer, keep)| keep.then_some(declarer))
            .collect();
    }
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
/// does — plus the impl's realization of the associated types the qualifier
/// left unwritten.
fn concrete_realized_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    facts: &crate::facts::Facts<'db>,
    base: &Ty,
    qualifier: &baml_type::Interface,
) -> Option<baml_type::Interface> {
    let interned = crate::impls::try_interned_ty(base)?;
    let goal = baml_type::interned::InferInterface::from_constraint(qualifier);
    let resolved = match crate::impls::resolve_implementation(
        db,
        crate::impls::RigidBounds::Judge(facts),
        &interned,
        &goal,
    )? {
        crate::impls::ResolvedImplementation::Explicit(resolved) => resolved,
        crate::impls::ResolvedImplementation::DefaultImpl(_)
        | crate::impls::ResolvedImplementation::DerivedTupleCompare => {
            return Some(qualifier.clone());
        }
    };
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
    match crate::facts::definition_of(db, qtn)? {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn qtn(namespace: &[&str], name: &str) -> DeclName {
        crate::test_heads::new(
            Name::new("user"),
            namespace.iter().map(|part| Name::new(*part)).collect(),
            Name::new(name),
        )
    }

    fn class(namespace: &[&str], name: &str, args: Vec<Ty>) -> Ty {
        Ty::Class(qtn(namespace, name), args.into())
    }

    fn interface(name: &str, args: Vec<Ty>) -> Ty {
        Ty::Interface(qtn(&[], name), args.into(), Box::new([]))
    }

    fn int() -> Ty {
        Ty::Int
    }

    fn string() -> Ty {
        Ty::String
    }

    fn type_var(name: &str) -> Ty {
        Ty::TypeVar(param(name))
    }

    fn param(name: &str) -> ParamTy {
        ParamTy::new(0, Name::new(name))
    }

    #[test]
    fn match_ty_pattern_rejects_repeated_type_var_conflict() {
        let pattern = class(&[], "Pair", vec![type_var("T"), type_var("T")]);
        let good = class(&[], "Pair", vec![int(), int()]);
        let bad = class(&[], "Pair", vec![int(), string()]);
        let params = vec![param("T")];

        assert!(
            match_ty_patterns(
                &[(&pattern, &good)],
                &params,
                &crate::test_heads::no_aliases()
            )
            .is_some()
        );
        assert!(
            match_ty_patterns(
                &[(&pattern, &bad)],
                &params,
                &crate::test_heads::no_aliases()
            )
            .is_none()
        );
    }

    #[test]
    fn match_ty_pattern_matches_enum_variant_against_enum() {
        let side = Ty::Enum(qtn(&[], "Side"));
        let side_left = Ty::EnumVariant(qtn(&[], "Side"), Name::new("Left"));
        let other = Ty::EnumVariant(qtn(&[], "Coin"), Name::new("Heads"));
        let aliases: std::collections::HashMap<DeclName, Ty> = std::collections::HashMap::default();

        assert!(
            match_ty_patterns(
                &[(&side, &side_left)],
                &[],
                &crate::test_heads::alias_ctx(&aliases)
            )
            .is_some(),
            "`Side.Left` should match a `for Side` pattern",
        );
        assert!(
            match_ty_patterns(
                &[(&side, &other)],
                &[],
                &crate::test_heads::alias_ctx(&aliases)
            )
            .is_none(),
            "a variant of a *different* enum must not match",
        );
    }

    #[test]
    fn match_ty_pattern_handles_nested_interface_args() {
        let pattern = interface("Container", vec![Ty::List(Box::new(type_var("T")))]);
        let actual = interface("Container", vec![Ty::List(Box::new(int()))]);
        let params = vec![param("T")];

        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::no_aliases(),
        )
        .expect("nested list arg should bind T");
        assert_eq!(bindings.get(&param("T")), Some(&int()));
    }

    #[test]
    fn contains_bound_typevar_checks_interface_associated_bindings() {
        let ty = Ty::Interface(
            qtn(&[], "Source"),
            Box::new([]),
            Box::new([(Name::new("Item"), Ty::List(Box::new(type_var("T"))))]),
        );

        assert!(contains_bound_typevar(&ty, &[param("T")]));
        assert!(!contains_bound_typevar(&ty, &[param("U")]));
    }

    #[test]
    fn match_ty_pattern_uses_full_qualified_type_names() {
        let pattern = class(&["alpha"], "Thing", vec![]);
        let same_short_name = class(&["beta"], "Thing", vec![]);

        assert!(
            match_ty_patterns(
                &[(&pattern, &same_short_name)],
                &[],
                &crate::test_heads::no_aliases()
            )
            .is_none(),
            "same short name in different namespaces must not match"
        );
    }

    #[test]
    fn match_ty_pattern_unions_are_order_insensitive_with_bindings() {
        let pattern = Ty::Union(Box::new([type_var("T"), string()]));
        let actual = Ty::Union(Box::new([string(), int()]));
        let params = vec![param("T")];

        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::no_aliases(),
        )
        .expect("union members should be matched by type, not position");
        assert_eq!(bindings.get(&param("T")), Some(&int()));
    }

    #[derive(Default)]
    struct TestAliasMap {
        aliases: std::collections::HashMap<DeclName, Ty>,
        generic: std::collections::HashMap<DeclName, (Vec<ParamTy>, Ty)>,
    }

    impl baml_type::unify::AliasMap for TestAliasMap {
        fn get(&self, name: &DeclName) -> Option<&Ty> {
            self.aliases.get(name)
        }

        fn get_generic(&self, name: &DeclName) -> Option<(&[ParamTy], &Ty)> {
            self.generic
                .get(name)
                .map(|(params, body)| (params.as_slice(), body))
        }
    }

    #[test]
    fn match_ty_pattern_expands_nested_generic_alias_in_pattern_and_concrete() {
        let mut aliases = TestAliasMap::default();
        let id_qtn = qtn(&[], "Id");
        let wrap_qtn = qtn(&[], "Wrap");
        let int_list_qtn = qtn(&[], "IntList");
        aliases
            .generic
            .insert(id_qtn.clone(), (vec![param("T")], type_var("T")));
        aliases.generic.insert(
            wrap_qtn.clone(),
            (vec![param("T")], Ty::List(Box::new(type_var("T")))),
        );
        aliases
            .aliases
            .insert(int_list_qtn.clone(), Ty::List(Box::new(int())));

        let pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(
                id_qtn.clone(),
                Box::new([type_var("T")]),
            )],
        );
        let actual = class(&[], "Box", vec![int()]);
        let params = vec![param("T")];
        let bindings = match_ty_patterns(
            &[(&pattern, &actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        )
        .expect("nested generic alias in pattern should expand and bind T");
        assert_eq!(bindings.get(&param("T")), Some(&int()));

        let double_id_pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(
                id_qtn.clone(),
                Box::new([Ty::GenericTypeAlias(id_qtn, Box::new([type_var("T")]))]),
            )],
        );
        let PatternMatchResult::Matched(double_bindings) = match_ty_patterns_checked(
            &[(&double_id_pattern, &actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        ) else {
            panic!("Box<Id<Id<T>>> should match Box<int> without tripping head cycle guard");
        };
        assert_eq!(double_bindings.get(&param("T")), Some(&int()));

        let wrap_pattern = class(
            &[],
            "Box",
            vec![Ty::GenericTypeAlias(wrap_qtn, Box::new([type_var("T")]))],
        );
        let alias_actual = class(&[], "Box", vec![Ty::TypeAlias(int_list_qtn)]);
        let wrap_bindings = match_ty_patterns(
            &[(&wrap_pattern, &alias_actual)],
            &params,
            &crate::test_heads::alias_ctx(&aliases),
        )
        .expect("nested generic alias in pattern should match nested alias in concrete");
        assert_eq!(wrap_bindings.get(&param("T")), Some(&int()));
    }

    #[test]
    fn match_ty_pattern_handles_65_nested_wrap_aliases() {
        let mut aliases = TestAliasMap::default();
        let wrap_qtn = qtn(&[], "Wrap");
        aliases.generic.insert(
            wrap_qtn.clone(),
            (vec![param("T")], Ty::List(Box::new(type_var("T")))),
        );
        let nest = |mut ty: Ty, n: usize, f: fn(Ty) -> Ty| {
            for _ in 0..n {
                ty = f(ty);
            }
            ty
        };
        let mut nested_wrap = type_var("T");
        for _ in 0..65 {
            nested_wrap = Ty::GenericTypeAlias(wrap_qtn.clone(), Box::new([nested_wrap]));
        }
        let pattern = class(&[], "Box", vec![nested_wrap]);
        let actual = class(&[], "Box", vec![nest(int(), 65, |t| Ty::List(Box::new(t)))]);
        let shorter = class(&[], "Box", vec![nest(int(), 64, |t| Ty::List(Box::new(t)))]);
        let ctx = crate::test_heads::alias_ctx(&aliases);
        let params = [param("T")];

        let PatternMatchResult::Matched(bindings) =
            match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx)
        else {
            panic!("expected Box<Wrap^65<T>> to match 65 list layers");
        };
        assert_eq!(bindings.get(&param("T")), Some(&int()));
        assert_eq!(
            match_ty_patterns_checked(&[(&pattern, &shorter)], &params, &ctx),
            PatternMatchResult::Mismatch
        );
    }

    #[test]
    fn match_ty_pattern_terminates_on_cyclic_generic_alias() {
        let mut aliases = TestAliasMap::default();
        let (loop_qtn, bad_qtn) = (qtn(&[], "Loop"), qtn(&[], "Bad"));
        aliases.generic.insert(
            loop_qtn.clone(),
            (
                vec![param("T")],
                Ty::List(Box::new(Ty::GenericTypeAlias(
                    loop_qtn.clone(),
                    Box::new([type_var("T")]),
                ))),
            ),
        );
        aliases.generic.insert(
            bad_qtn.clone(),
            (
                vec![param("T")],
                Ty::GenericTypeAlias(
                    bad_qtn.clone(),
                    Box::new([Ty::List(Box::new(type_var("T")))]),
                ),
            ),
        );
        let ctx = crate::test_heads::alias_ctx(&aliases);
        let params = [param("T")];
        let pattern = Ty::GenericTypeAlias(loop_qtn.clone(), Box::new([type_var("T")]));
        let actual = Ty::GenericTypeAlias(loop_qtn, Box::new([int()]));
        assert_eq!(
            match_ty_patterns_checked(&[(&pattern, &actual)], &params, &ctx),
            PatternMatchResult::Exhausted
        );
        assert!(match_ty_patterns(&[(&pattern, &actual)], &params, &ctx).is_none());

        let bad_pattern = Ty::GenericTypeAlias(bad_qtn, Box::new([type_var("T")]));
        assert_eq!(
            match_ty_patterns_checked(&[(&bad_pattern, &int())], &params, &ctx),
            PatternMatchResult::Exhausted
        );
    }
}
