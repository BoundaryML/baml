//! Interfaces (BEP-044): what a written path names, the associated types and
//! fields a declaration gives, the declared bounds a written type must meet, and
//! which interface a projection's member belongs to. `impl_rules` checks the
//! `implements` blocks; [`crate::impls`] selects among them.

mod impl_rules;
mod self_reference;

use std::collections::HashMap;

use baml_base::Name;
use baml_compiler2_hir::{
    contributions::Definition,
    loc::{DeclRef, ImplLoc, InterfaceLoc},
};
use baml_type::{DeclName, ParamTy, Ty, pattern_overlap::TypeVarBoundsMap, unify::TypeBindings};
pub use impl_rules::*;
use rustc_hash::FxHashSet;
pub use self_reference::{CyclicSelfReferences, cyclic_self_references};

pub use crate::coherence::{CoherenceViolation, package_coherence_diagnostics};
use crate::{diagnostics::TirTypeError, lower::TypePosition};

/// Lower one written reference where every hole is an error, and report what is
/// wrong with it.
pub(crate) fn lower_reporting(
    ctx: &crate::lower::LowerCtx<'_>,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    id: baml_compiler2_hir::type_ref::TypeRefId,
    position: TypePosition,
    diags: &mut Vec<TirTypeError>,
) -> Ty {
    let (lowered, diagnostics) = ctx.lower_type_ref_at_with_diagnostics(store, id, position);
    diags.extend(diagnostics.into_iter().map(|diag| diag.error));
    crate::lower::reject_holes(&lowered)
}

/// Collapse `Self.X` projections through the pins resolved so far: a sibling
/// reference in a binding value or realized default is a projection over `Self`.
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
    iface: &DeclName,
    iface_args: &[Ty],
    pins: &[(Name, Ty)],
) -> Ty {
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

// ── Package-level alias environments ───────────────────────────────────────

/// The aliases without parameters that a package sees, its own and its
/// dependency closure's, each mapped to the type it stands for. A use of an
/// alias with parameters is replaced by its body where it is written
/// ([`crate::alias`]), so no type names one.
///
/// A served package's exported rows count like a source package's items: an
/// environment that read only one lane would judge an alias it cannot see as
/// an opaque head, which the overlap engine takes to be disjoint from
/// everything — a coherence hole.
#[salsa::tracked(returns(ref))]
pub fn package_resolved_aliases(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> HashMap<DeclName, Ty> {
    let mut aliases = HashMap::new();
    let dependencies = baml_compiler2_hir::package::package_dependency_closure(db, package);
    for &package in std::iter::once(&package).chain(dependencies) {
        for alias in crate::layout::package_aliases(db, package) {
            if crate::layout::alias_generic_params(db, alias).is_empty() {
                aliases
                    .entry(crate::layout::alias_head(db, alias))
                    .or_insert_with(|| crate::layout::alias_value(db, alias));
            }
        }
    }
    aliases
}

/// [`package_resolved_aliases`] with every body folded toward the union
/// canonical form the overlap machinery assumes (see `baml_type::unify`).
#[salsa::tracked(returns(ref))]
pub fn normalized_alias_map(
    db: &dyn baml_compiler2_hir::Db,
    package: baml_base::SourceRoot,
) -> HashMap<DeclName, Ty> {
    let enum_variants = |name: &DeclName| crate::facts::uncached_enum_variants(db, name);
    package_resolved_aliases(db, package)
        .iter()
        .map(|(name, body)| (name.clone(), baml_type::unify::nf(body, &enum_variants)))
        .collect()
}

/// Whether `arg` (already [normalized](baml_type::normalize::TypeContext::normalize)) implements
/// the interface `bound`. A bound is an *implements* relation, never the subset `is_subtype`: only
/// concrete types implement interfaces, so a union/existential that passes a subtype check is not
/// an implementor. A concrete type implements `bound` through its impls; a bounded type variable
/// or associated-type projection is filled by a concrete type satisfying its own carried bound, so
/// it satisfies `bound` iff one of those bounds is, or transitively requires, `bound`. An error
/// sentinel is treated as satisfying it (its own diagnostic covers it — no cascade).
pub(crate) fn normalized_arg_implements_bound(
    ctx: &crate::facts::Facts<'_>,
    arg: &Ty,
    bound: &baml_type::Interface,
) -> bool {
    use baml_type::normalize::TypeContext as _;
    let carried_bounds = match arg {
        Ty::Error => return true,
        Ty::TypeVar(name) => ctx.type_var_bound(name),
        Ty::AssociatedTypeProjection {
            interface, member, ..
        } => ctx.associated_type_bound(interface, member.clone()),
        // A concrete argument implements the bound directly through its impls.
        _ => return ctx.implements_interface(arg, bound),
    };
    carried_bounds
        .iter()
        .any(|have| carried_bound_entails(ctx, arg, have, bound))
        || ctx.implements_interface(arg, bound)
}

/// Whether `subject`, a type variable or projection that carries the bound
/// `have`, meets `bound` through it: directly, or through what `have`
/// requires of `subject`.
pub(crate) fn carried_bound_entails(
    ctx: &crate::facts::Facts<'_>,
    subject: &Ty,
    have: &baml_type::Interface,
    bound: &baml_type::Interface,
) -> bool {
    realized_requires_closure(ctx.db, have, subject, &|head| *head == bound.name)
        .iter()
        .any(|have| carried_bound_satisfies(ctx, have, bound))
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
    block: ImplLoc<'db>,
) -> Vec<Name> {
    crate::impls::lower_impl_head(db, block)
        .interface
        .and_then(|interface| crate::layout::interface_ref_of(db, &interface.name))
        .map(|interface| crate::layout::interface_assoc_names(db, interface))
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
    block: ImplLoc<'db>,
    name: &Name,
    diagnostics: &mut Vec<TirTypeError>,
) -> Option<Ty> {
    let crate::impls::ImplHead { for_ty, interface } = crate::impls::lower_impl_head(db, block);
    let interface = interface?;
    let declared = crate::layout::interface_ref_of(db, &interface.name)?;
    let decls = crate::layout::interface_assoc_decls(db, declared);
    let (_, default) = decls.members.iter().find(|(declared, _)| declared == name)?;
    let data = baml_compiler2_hir::item_data::impl_block_data(db, block);
    let Some(type_ref) = data
        .associated_type_bindings
        .iter()
        .find(|binding| binding.name == *name)
        .and_then(|binding| binding.type_ref)
    else {
        return Some(realize_associated_default(
            default.as_ref()?,
            &decls.params,
            &interface.generics,
            &decls.self_param,
            &for_ty,
        ));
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
            self_param: decls.self_param.clone(),
            interface: header,
            block,
        };
        blanket_self_ctx(ctx, frame, bounds, &decls, self_block)
    } else {
        ctx.with_frame(frame)
            .with_bounds(bounds)
            .with_self_ty(Some(for_ty.clone()))
            .with_impl_target(Some(header))
    };
    let lowered = lower_reporting(
        &ctx,
        &data.type_refs,
        type_ref,
        TypePosition::Existential,
        diagnostics,
    );
    Some(baml_type::unify::substitute_ty(
        &lowered,
        &TypeBindings::from_iter([(decls.self_param, for_ty)]),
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
    decls: &crate::layout::InterfaceAssocDecls,
    self_block: crate::facts::SelfBlock<'db>,
) -> crate::lower::LowerCtx<'db> {
    let self_param = &self_block.self_param;
    let self_var = Ty::TypeVar(self_param.clone());
    let members = decls
        .members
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
    frame.push(self_param.clone());
    bounds.insert(
        self_param.clone(),
        vec![baml_type::Interface {
            associated_types: members,
            ..self_block.interface.clone()
        }],
    );
    ctx.with_frame(frame)
        .with_bounds(bounds)
        .with_self_ty(Some(self_var))
        .with_self_block(self_block)
}

/// `interface` with its omitted associated types filled from their defaults:
/// the one type an existential spelling it denotes. `Self` in a default is
/// that existential, with the members before it: each member is resolved
/// against those, so `type Items = Self.Item[]` reads the `Item` already found.
/// A member with neither a written type nor a default is left out.
fn complete_associated_types(
    db: &dyn baml_compiler2_hir::Db,
    interface: baml_type::Interface,
) -> baml_type::Interface {
    let Some(declared) = crate::layout::interface_ref_of(db, &interface.name) else {
        return interface;
    };
    let decls = crate::layout::interface_assoc_decls(db, declared);
    let baml_type::Interface {
        name,
        generics,
        associated_types: written,
    } = interface;
    let self_var = Ty::TypeVar(decls.self_param.clone());
    let mut resolved: Vec<(Name, Ty)> = Vec::new();
    for (member, default) in &decls.members {
        let self_ty = Ty::Interface(name.clone(), generics.clone(), resolved.clone().into());
        let written = written.iter().find(|(name, _)| name == member);
        let ty = match (written, default) {
            (Some((_, ty)), _) => ty.clone(),
            (None, Some(default)) => realize_associated_default(
                default,
                &decls.params,
                &generics,
                &decls.self_param,
                &self_ty,
            ),
            (None, None) => continue,
        };
        let ty = collapse_self_assoc_projections(
            &ty,
            &[&self_var, &self_ty],
            &name,
            &generics,
            &resolved,
        );
        resolved.push((member.clone(), ty));
    }
    baml_type::Interface {
        name,
        generics,
        associated_types: resolved.into(),
    }
}

/// The type `ty`, the right-hand side of an alias, stands for where the alias
/// is used as a type: an interface there is an existential
/// ([`complete_associated_types`]).
pub(crate) fn alias_body_as_type(db: &dyn baml_compiler2_hir::Db, ty: &Ty) -> Ty {
    match ty.as_interface() {
        Some(interface) => complete_associated_types(db, interface).to_ty(),
        None => ty.clone(),
    }
}

/// `root` and the interfaces it requires on the way to one `target` accepts,
/// realized for `subject`, a type known to implement `root` with the pins
/// `root` writes.
///
/// An existential subject denotes one complete instantiation, so each
/// interface is completed with its defaults. A rigid subject (a bound's type
/// parameter) leaves the omitted members out: the implementor may override a
/// default.
fn realized_requires_closure(
    db: &dyn baml_compiler2_hir::Db,
    root: &baml_type::Interface,
    subject: &Ty,
    target: &dyn Fn(&DeclName) -> bool,
) -> Vec<baml_type::Interface> {
    let mut closure: Vec<baml_type::Interface> = Vec::new();
    let required = crate::impls::requires_leading_to(db, root, subject, target);
    for interface in std::iter::once(root.clone()).chain(required) {
        // `requires Parent<Item = Self.Item>` reads the pin off an interface
        // that comes before `Parent` here.
        let interface = closure.iter().fold(interface, |interface, known| {
            interface.map_tys(|ty| {
                collapse_self_assoc_projections(
                    ty,
                    &[subject],
                    &known.name,
                    &known.generics,
                    &known.associated_types,
                )
            })
        });
        let interface = if matches!(subject, Ty::Interface(..)) {
            complete_associated_types(db, interface)
        } else {
            interface
        };
        if !closure.contains(&interface) {
            closure.push(interface);
        }
    }
    closure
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
/// A projection on a concrete type stays in place, so that reading a default never reads
/// an `implements` block.
///
/// The interface-declaration checker reports what is wrong with it. `None` when the
/// associated type has no default.
#[allow(clippy::needless_pass_by_value)]
#[salsa::tracked(returns(clone))]
pub fn interface_associated_type_default<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    name: Name,
) -> Option<Ty> {
    let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    let assoc = iface.associated_types.iter().find(|a| a.name == name)?;
    let default = assoc.default?;
    if cyclic_self_references(db, iface_loc)
        .defaults
        .contains(&name)
    {
        return Some(Ty::Error);
    }

    let lowered = crate::lower::interface_lower_ctx(db, iface_loc)
        .keeping_concrete_projections()
        .lower_type_ref(&iface.type_refs, default);
    Some(crate::lower::reject_holes(&lowered))
}

/// An interface's declared fields with their types lowered in the interface's
/// own scope (symbolic `Self`, rigid generic parameters). The interface
/// analogue of [`crate::lower::resolve_class_fields`]; what is wrong with a
/// written type is [`crate::lower::interface_lowering_diagnostics`]' to report.
#[salsa::tracked(returns(ref))]
pub fn resolve_interface_fields<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    interface: InterfaceLoc<'db>,
) -> Vec<(Name, Ty)> {
    let data = baml_compiler2_hir::item_data::interface_data(db, interface);
    let ctx = crate::lower::interface_lower_ctx(db, interface);
    data.fields
        .iter()
        .map(|field| {
            let lowered = ctx.lower_type_ref(&data.type_refs, field.type_ref);
            (field.name.clone(), crate::lower::reject_holes(&lowered))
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

/// The interface a written path names as a constraint head, when it is one
/// declared in source.
pub fn resolve_path_to_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    target: &baml_compiler2_ast::TypeExpr,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<InterfaceLoc<'db>> {
    let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
    let target = builder.lower(target);
    let (store, _spans) = builder.finish();
    resolve_ref_to_interface(db, &store, target, pkg_items, current_ns)
}

/// The interface a written reference NAMES, whichever lane declares it —
/// the head alone, through the aliases it goes by. Its arguments are not
/// looked at: what they mean can depend on this very answer.
pub fn resolve_ref_to_interface_name(
    db: &dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &baml_compiler2_hir::package::PackageItems<'_>,
    current_ns: &[Name],
) -> Option<DeclName> {
    use baml_compiler2_hir::contributions::Definition;

    use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

    let baml_compiler2_hir::type_ref::TypeRefKind::Path {
        path, generic_args, ..
    } = &store.get(target).kind
    else {
        return None;
    };
    let ctx = crate::lower::lower_ctx_for_package(db, pkg_items, current_ns.to_vec());
    let head = ctx.type_path_head(path.origin(), path.segments());
    let mut alias = match ctx.resolve_type(head, path.segments())? {
        ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
            return Some(crate::lower::interface_qualified_name(db, interface));
        }
        ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
            crate::layout::alias_head(db, DeclRef::Source(alias))
        }
        ResolvedTypeDefinition::Exported(exported) => match exported {
            ExportedType::Interface { qtn, .. } => return Some(qtn.clone()),
            ExportedType::TypeAlias { qtn, .. } => qtn.clone(),
            _ => return None,
        },
        ResolvedTypeDefinition::Source(_) => return None,
    };
    // A right-hand side names another alias only where that one is recursive.
    let mut read: Vec<DeclName> = Vec::new();
    while !read.contains(&alias) {
        let template = crate::alias::alias_template(
            db,
            &alias,
            crate::lower::ConcreteProjections::default(),
        )?;
        match template.body {
            Ty::Interface(name, ..) => return Some(name),
            // `type Id<T> = T` names what its argument does.
            Ty::TypeVar(param) => {
                let index = template.params.iter().position(|other| *other == param)?;
                let argument = *generic_args.get(index)?;
                return resolve_ref_to_interface_name(db, store, argument, pkg_items, current_ns);
            }
            Ty::TypeAlias(next) => read.push(std::mem::replace(&mut alias, next)),
            _ => return None,
        }
    }
    None
}

/// [`resolve_ref_to_interface_name`], for an interface declared in source.
pub fn resolve_ref_to_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    target: baml_compiler2_hir::type_ref::TypeRefId,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    current_ns: &[Name],
) -> Option<InterfaceLoc<'db>> {
    let name = resolve_ref_to_interface_name(db, store, target, pkg_items, current_ns)?;
    match crate::layout::interface_ref_of(db, &name)? {
        DeclRef::Source(interface) => Some(interface),
        DeclRef::External(_) => None,
    }
}

/// If `root`'s transitive `requires` graph cycles back to `root`, return the name chain
/// `[root, …, root]` witnessing it; else `None`. The user-facing detector (E0118) for the
/// cycle that [`crate::layout::interface_requires_closure`] skips silently.
pub fn interface_requires_cycle<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Option<Vec<Name>> {
    let iface_name = |loc: baml_compiler2_hir::loc::InterfaceLoc<'db>| -> Name {
        baml_compiler2_hir::item_data::interface_data(db, loc)
            .name
            .clone()
    };
    let required_locs = |loc| {
        crate::layout::interface_requires_heads(db, DeclRef::Source(loc))
            .into_iter()
            .filter_map(|head| match crate::layout::interface_ref_of(db, head)? {
                DeclRef::Source(interface) => Some(interface),
                DeclRef::External(_) => None,
            })
            .collect::<Vec<_>>()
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

/// The interfaces that declare the associated type `T.member` can mean, for a
/// `T` bounded by `roots`: every declarer among the roots and what they
/// require, except one that another declarer requires (`Iterator requires
/// Iterable<Item = Self.Item>` makes `T.Item` the `Iterator`'s).
///
/// Order is stable: roots in the order given, each root's closure in BFS order.
pub fn interfaces_declaring_associated_type<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    roots: impl IntoIterator<Item = baml_compiler2_hir::loc::InterfaceLoc<'db>>,
    member: &Name,
) -> Vec<DeclName> {
    let closure_of = |interface| crate::layout::interface_requires_closure(db, interface);
    let mut declarers = Vec::new();
    for root in roots {
        for interface in closure_of(baml_compiler2_hir::loc::DeclRef::Source(root)) {
            let name = crate::layout::interface_head(db, interface);
            if !declarers.iter().any(|(known, _)| *known == interface)
                && interface_declares_member(db, &name, member, MemberNamespace::Type)
            {
                declarers.push((interface, name));
            }
        }
    }
    declarers
        .iter()
        .filter(|(interface, _)| {
            !declarers
                .iter()
                .any(|(other, _)| other != interface && closure_of(*other).contains(interface))
        })
        .map(|(_, name)| name.clone())
        .collect()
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
    let mut walk = GenericBoundWalk::new(facts);
    walk.visit(ty);
    walk.errors
}

/// The arguments of one use of the alias `alias` against the bounds the
/// alias declares on its parameters, and the arguments themselves as
/// written.
pub(crate) fn alias_use_bound_errors(
    facts: crate::facts::Facts<'_>,
    alias: &DeclName,
    args: &[baml_type::LoweringTy],
) -> Vec<TirTypeError> {
    let mut walk = GenericBoundWalk::new(facts);
    walk.check_head_args(alias, args, None);
    // The arguments are checked as written here. Once the alias is replaced
    // by its body an argument may be gone from the type, or left only under a
    // projection: `Out<Holder<Needs<Bad>>>` with `type Out<T> = T.Item`.
    walk.visit_all(args);
    walk.errors
}

/// [`type_generic_bound_errors`] for the `interface<args>` that `self_ty`
/// implements: its parameters' bounds may name `Self`.
pub(crate) fn implemented_interface_bound_errors(
    db: &dyn baml_compiler2_hir::Db,
    scope_bounds: &rustc_hash::FxHashMap<ParamTy, Vec<baml_type::Interface>>,
    interface: &DeclName,
    args: &[Ty],
    self_binding: (ParamTy, Ty),
) -> Vec<TirTypeError> {
    let facts = crate::facts::Facts::judging(db, scope_bounds.clone());
    let mut walk = GenericBoundWalk::new(facts);
    let args: Vec<baml_type::LoweringTy> = args
        .iter()
        .map(|arg| arg.as_lowering_ty().clone())
        .collect();
    walk.visit_all(&args);
    walk.check_head_args(interface, &args, Some(self_binding));
    walk.errors
}

struct GenericBoundWalk<'db> {
    facts: crate::facts::Facts<'db>,
    /// The aliases whose bodies the walk is inside.
    open_aliases: FxHashSet<DeclName>,
    errors: Vec<TirTypeError>,
}

impl<'db> GenericBoundWalk<'db> {
    fn new(facts: crate::facts::Facts<'db>) -> GenericBoundWalk<'db> {
        GenericBoundWalk {
            facts,
            open_aliases: FxHashSet::default(),
            errors: Vec::new(),
        }
    }

    fn visit(&mut self, ty: &baml_type::LoweringTy) {
        use baml_type::{LoweringTy, normalize::TypeContext as _};
        match ty {
            LoweringTy::Class(name, args) => {
                self.visit_all(args);
                self.check_head_args(name, args, None);
            }
            LoweringTy::Interface(name, args, pins) => {
                self.visit_all(args);
                self.visit_all(pins.iter().map(|(_, pin)| pin));
                self.check_head_args(name, args, None);
            }
            LoweringTy::List(inner) => self.visit(inner),
            LoweringTy::Map { key, value, .. } => self.visit_all([&**key, &**value]),
            LoweringTy::Union(members) | LoweringTy::Tuple(members) => self.visit_all(members),
            LoweringTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                self.visit_all(params.iter().map(|param| &param.ty));
                self.visit_all([&**ret, &**throws]);
            }
            LoweringTy::Future(value, error) => self.visit_all([&**value, &**error]),
            LoweringTy::TypeAlias(name) if self.open_aliases.insert(name.clone()) => {
                if let Some(expanded) = self.facts.alias_def(name) {
                    self.visit(expanded.as_lowering_ty());
                }
                self.open_aliases.remove(name);
            }
            _ => {}
        }
    }

    fn visit_all<'t>(&mut self, types: impl IntoIterator<Item = &'t baml_type::LoweringTy>) {
        for ty in types {
            self.visit(ty);
        }
    }

    /// The arguments written for `head` against its declared bounds: each
    /// conjunct is a separate requirement, reported independently. A bound that
    /// names an interface's `Self` is judged where a type implements it
    /// (`self_binding`), and any other reference relies on that.
    fn check_head_args(
        &mut self,
        head: &DeclName,
        args: &[baml_type::LoweringTy],
        self_binding: Option<(ParamTy, Ty)>,
    ) {
        use baml_type::normalize::TypeContext as _;
        if args.is_empty() {
            return;
        }
        let facts = &self.facts;
        let db = facts.db;
        let declared = declared_param_bounds(db, head);
        // A hole-carrying argument is judged after instantiation, not here: only
        // closed arguments are bound-checked, and only they contribute to the
        // sibling-bound substitution environment.
        let closed: Vec<(&ParamTy, &[baml_type::Interface], Ty)> = declared
            .iter()
            .zip(args)
            .filter_map(|((param, bounds), arg)| {
                Some((param, bounds.as_slice(), Ty::try_from(arg).ok()?))
            })
            .collect();
        let names_self = |bound: &Ty| {
            let own_self = Ty::TypeVar(ParamTy::new(0, Name::new("Self")));
            baml_type::contains_ty_where(bound, &|node| *node == own_self)
        };
        let self_known = self_binding.is_some();
        // Bounds may reference sibling params (`class Pair<A, B extends Container<A>>`).
        let bindings: TypeBindings = closed
            .iter()
            .map(|(param, _, arg)| ((*param).clone(), arg.clone()))
            .chain(self_binding)
            .collect();
        for (_, bounds, actual) in &closed {
            let arg = facts.normalize(actual);
            for bound in *bounds {
                let bound = bound.to_ty();
                if !self_known && names_self(&bound) {
                    continue;
                }
                let bound = baml_type::unify::substitute_ty(&bound, &bindings);
                let Some(bound) = facts.normalize(&bound).as_interface() else {
                    continue;
                };
                let implements = normalized_arg_implements_bound(facts, &arg, &bound);
                let admissible = arg.is_concrete()
                    || matches!(
                        arg,
                        Ty::TypeVar(..) | Ty::AssociatedTypeProjection { .. } | Ty::Error
                    )
                    || crate::impls::has_unconditional_default(
                        db,
                        &baml_type::interned::InferInterface::from_constraint(&bound),
                    )
                    || (crate::impls::is_compare_interface(db, &bound.name) && implements);
                if !admissible {
                    self.errors.push(TirTypeError::BoundedTypeArgNotConcrete {
                        arg: actual.clone(),
                        bound: Box::new([bound]),
                    });
                } else if !implements {
                    self.errors.push(TirTypeError::TypeMismatch {
                        expected: bound.to_ty(),
                        got: actual.clone(),
                    });
                }
            }
        }
    }
}

/// The parameters `head` declares, each with its bounds, wherever the class,
/// interface or alias is declared.
fn declared_param_bounds(
    db: &dyn baml_compiler2_hir::Db,
    head: &DeclName,
) -> Vec<(ParamTy, Vec<baml_type::Interface>)> {
    use crate::package_interface::ExportedType;
    match crate::package_interface::mounted_type_row(db, head) {
        Some(
            ExportedType::Class {
                generic_params,
                generic_param_bounds: bounds,
                ..
            }
            | ExportedType::Interface {
                generic_params,
                param_bounds: bounds,
                ..
            }
            | ExportedType::TypeAlias {
                generic_params,
                generic_param_bounds: bounds,
                ..
            },
        ) => {
            return generic_params
                .iter()
                .cloned()
                .zip(bounds.iter().cloned())
                .collect();
        }
        Some(ExportedType::Enum { .. }) | None => {}
    }
    let (params, mut bounds) = match crate::facts::definition_of(db, head) {
        Some(Definition::Class(class)) => (
            crate::lower::class_generic_frame(db, class),
            crate::lower::class_generic_bounds(db, class),
        ),
        Some(Definition::Interface(interface)) => (
            crate::lower::interface_declared_params(db, interface),
            crate::lower::interface_scope_bounds(db, interface),
        ),
        Some(Definition::TypeAlias(alias)) => (
            crate::lower::type_alias_generic_frame(db, alias),
            crate::lower::type_alias_generic_bounds(db, alias),
        ),
        _ => return Vec::new(),
    };
    params
        .into_iter()
        .map(|param| {
            let declared = bounds.remove(&param).unwrap_or_default();
            (param, declared)
        })
        .collect()
}

// ── Item projection determination (lowering) ───────────────────────────────
//
// Lowering a written `base.member` / `(base as I).member` determines the declaring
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
    determine_member_interface_with_facts(viewer, &facts, base, explicit_interface, member, ns)
}

/// [`determine_member_interface`] against an ALREADY-BUILT fact oracle. A
/// caller that holds one (inference does) reuses it rather than rebuilding
/// the param env per projection. `viewer` is the asking package: the impls
/// that can declare the member are the ones it can see.
pub fn determine_member_interface_with_facts(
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
                // `unknown` is a real type and no interface: it is reported
                // like any other qualifier that names none.
                None if matches!(iface_ty, Ty::Error) => {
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
        determine_interface(viewer, facts, base, explicit, member, ns),
        Vec::new(),
    )
}

/// Lower `base.member` or `(base as explicit).member` to its canonical
/// projection, determining the declaring interface. `facts` is the enclosing
/// scope's (a type variable base resolves through its bounds).
///
/// The [`MemberNamespace::Type`] half of [`determine_member_interface`]: the
/// determination is shared, and only the product - a canonical projection
/// triple, or the interface's own pin for `member` - is namespace-specific.
pub fn lower_projection(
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
                // The other pins are facts about `base`, not part of which
                // member this is.
                Ty::AssociatedTypeProjection {
                    base: Box::new(base),
                    interface: Box::new(baml_type::Interface {
                        associated_types: Box::new([]),
                        ..interface
                    }),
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

fn determine_interface(
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    base: &Ty,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    let db = facts.db;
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
    match &base {
        Ty::Interface(qtn, args, assoc) => {
            let root = baml_type::Interface::new(qtn.clone(), args.clone(), assoc.clone());
            let undeclared = AssocContainer::Interface(root.name.clone());
            let mut roots = vec![root];
            append_default_roots(db, viewer, &mut roots);
            resolve_via_roots(facts, roots, explicit, member, undeclared, &base, ns)
        }
        Ty::TypeVar(param) => {
            use baml_type::normalize::TypeContext as _;
            let mut bounds = facts.type_var_bound(param);
            let undeclared = bounds.first().map_or_else(
                || AssocContainer::TypeVar(param.name().clone()),
                |bound| AssocContainer::Interface(bound.name.clone()),
            );
            append_default_roots(db, viewer, &mut bounds);
            resolve_via_roots(facts, bounds, explicit, member, undeclared, &base, ns)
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
            None => determine_concrete(viewer, facts, &base, member, ns),
            Some(qualifier) => match concrete_realized_interface(facts, &base, &qualifier, ns) {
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
            resolve_via_roots(facts, roots, explicit, member, container, &base, ns)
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
fn resolve_via_roots(
    facts: &crate::facts::Facts<'_>,
    roots: Vec<baml_type::Interface>,
    explicit: Option<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    subject: &Ty,
    ns: MemberNamespace,
) -> Determination {
    let db = facts.db;
    match explicit {
        None => resolve_through_roots(facts, roots, member, undeclared, subject, ns),
        Some(qualifier) => {
            match realize_qualifier_through_roots(facts, &roots, &qualifier, subject) {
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

/// `qualifier` as one of `roots` proves it: every written position equivalent
/// to the root's (a type parameter only to itself) and every written pin
/// present. The written generics ride; the proof supplies the pins the
/// qualifier left out.
fn realize_qualifier_through_roots(
    facts: &crate::facts::Facts<'_>,
    roots: &[baml_type::Interface],
    qualifier: &baml_type::Interface,
    subject: &Ty,
) -> Option<baml_type::Interface> {
    let db = facts.db;
    let proof = roots
        .iter()
        .flat_map(|root| {
            realized_requires_closure(db, root, subject, &|head| *head == qualifier.name)
        })
        .find(|candidate| carried_bound_satisfies(facts, candidate, qualifier))?;
    Some(baml_type::Interface {
        name: proof.name,
        generics: qualifier.generics.clone(),
        associated_types: proof.associated_types,
    })
}

/// Unqualified: search every root - a root that declares `member` directly
/// shadows its own closure (the stdlib's `Iterator requires
/// Iterable<Item = Self.Item>` pinning idiom depends on it); declarers
/// dedupe by realized identity across the pool.
fn resolve_through_roots(
    facts: &crate::facts::Facts<'_>,
    roots: Vec<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    subject: &Ty,
    ns: MemberNamespace,
) -> Determination {
    let db = facts.db;
    let mut declarers: Vec<baml_type::Interface> = Vec::new();
    let push = |declarers: &mut Vec<baml_type::Interface>, interface: baml_type::Interface| {
        if !declarers.contains(&interface) {
            declarers.push(interface);
        }
    };
    let declares = |head: &DeclName| interface_declares_member(db, head, member, ns);
    for root in roots {
        if declares(&root.name) {
            push(&mut declarers, root);
            continue;
        }
        for interface in realized_requires_closure(db, &root, subject, &declares) {
            if declares(&interface.name) {
                push(&mut declarers, interface);
            }
        }
    }
    choose_declarer(facts, declarers, member, undeclared, subject)
}

/// The interface `member` belongs to among those declaring it for `subject`:
/// one that another declarer requires is shadowed by it, and `baml.Concrete`'s
/// `type` yields to any other (`Kinded.type()` on an implementor stays
/// `Kinded`'s).
fn choose_declarer(
    facts: &crate::facts::Facts<'_>,
    mut declarers: Vec<baml_type::Interface>,
    member: &Name,
    undeclared: crate::diagnostics::AssocContainer,
    subject: &Ty,
) -> Determination {
    let db = facts.db;
    let concrete = |declarer: &baml_type::Interface| {
        crate::impls::is_concrete_type_member(facts.lang(), &declarer.name, member)
    };
    if !declarers.iter().all(concrete) {
        declarers.retain(|declarer| !concrete(declarer));
    }
    if declarers.len() > 1 {
        let subject = crate::impls::interned_ty(subject);
        // Pins are facts about the subject, not part of what is declared.
        let heads: Vec<baml_type::interned::InferInterface> = declarers
            .iter()
            .map(|declarer| {
                baml_type::interned::InferInterface::from_constraint(&baml_type::Interface {
                    associated_types: Box::new([]),
                    ..declarer.clone()
                })
            })
            .collect();
        let mut shadowed = heads.iter().map(|head| {
            heads.iter().any(|other| {
                other.name != head.name
                    && crate::impls::interface_requires(db, other, head, &subject)
            })
        });
        declarers.retain(|_| !shadowed.next().expect("one head per declarer"));
    }
    match declarers.len() {
        0 => Determination::Undeclared {
            container: undeclared,
        },
        1 => Determination::Determined(declarers.pop().expect("length checked")),
        _ => Determination::Ambiguous(declarers),
    }
}

/// A concrete base's projection through its visible impls.
fn determine_concrete(
    viewer: baml_base::SourceRoot,
    facts: &crate::facts::Facts<'_>,
    base: &Ty,
    member: &Name,
    ns: MemberNamespace,
) -> Determination {
    use crate::diagnostics::AssocContainer;
    let db = facts.db;
    if crate::impls::try_interned_ty(base).is_none() {
        return Determination::Poisoned;
    }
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
    let undeclared = match base {
        Ty::Class(name, ..) => AssocContainer::Class(name.clone()),
        Ty::Enum(name, ..) => AssocContainer::Enum(name.clone()),
        _ => AssocContainer::Ty(base.clone()),
    };
    choose_declarer(facts, declarers, member, undeclared, base)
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
    facts: &crate::facts::Facts<'_>,
    base: &Ty,
    qualifier: &baml_type::Interface,
    ns: MemberNamespace,
) -> Option<baml_type::Interface> {
    let db = facts.db;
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

/// Whether `interface` declares `member` itself, not through `requires`.
pub fn interface_declares_member(
    db: &dyn baml_compiler2_hir::Db,
    interface: &DeclName,
    member: &Name,
    ns: MemberNamespace,
) -> bool {
    crate::layout::interface_ref_of(db, interface).is_some_and(|interface| match ns {
        MemberNamespace::Type => crate::layout::interface_has_assoc(db, interface, member),
        MemberNamespace::Value => crate::layout::interface_member(db, interface, member).is_some(),
    })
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
