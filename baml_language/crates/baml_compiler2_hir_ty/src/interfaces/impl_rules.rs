use std::collections::HashMap;

use baml_base::{Name, Span};
use baml_compiler2_hir::{contributions::Definition, loc::DeclRef, package::lang_roots};
use baml_type::{
    DeclName, ParamTy, Ty,
    normalize::TypeContext,
    pattern_overlap::TypeVarBoundsMap,
    unify::{TypeBindings, substitute_ty},
};

use super::{
    InterfaceImplOrigin, LowerScope, lower_associated_bindings, lower_ref_in, lower_ref_in_at,
    normalized_arg_implements_bound, resolve_ref_to_interface_name,
};
use crate::{
    callable::{callable_signature, callable_throws_of, callable_user_generic_params},
    diagnostics::TirTypeError,
    extern_loc::{FunctionRef, InterfaceRef},
    layout,
    lower::qualify_def,
};

/// Fully-resolved data for one `implements` block, keyed by its stable
/// [`ImplLoc`](baml_compiler2_hir::loc::ImplLoc).
///
/// Every impl — in-body or out-of-body — normalizes to the same *free* shape
/// here: an in-body `implements I {…}` inside `class C<T>` resolves exactly as
/// `implement<T> I for C<T>`. The in-body/out-of-body distinction survives only
/// as `origin`, which is diagnostic metadata and MUST NOT drive resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplData<'db> {
    /// The implemented interface's resolved head identity.
    pub interface: InterfaceRef<'db>,
    /// The interface's generic input args (`<int>` in `Container<int>`).
    pub interface_args: Box<[Ty]>,
    /// The resolved implementor pattern (may carry `Ty::TypeVar`s).
    pub for_ty_pattern: Ty,
    /// Generic params with their interface bounds (BEP-044).
    pub generic_params: Vec<(ParamTy, Vec<baml_type::Interface>)>,
    /// Diagnostics produced while resolving this impl, each paired with the
    /// span-free [`ImplDiagnosticLocation`] it originated from. Never dropped.
    pub diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
    /// The impl body's own method overrides, as stable function ids.
    pub methods: Vec<baml_compiler2_hir::loc::FunctionLoc<'db>>,
    /// Interface associated-type bindings supplied by this impl body
    /// (`type Item = int`), resolved.
    pub associated_types: Vec<(Name, Ty)>,
    /// Interface-field → class-field links declared in the block.
    pub field_links: Vec<(Name, Name)>,
    /// In-body vs out-of-body provenance. Diagnostic metadata ONLY.
    pub origin: InterfaceImplOrigin,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for ImplData<'_> {}

/// Where in an `implements` block a diagnostic originated. Span-free
/// (Salsa-stable); check.rs maps it to a source range via [`impl_data_source_map`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImplDiagnosticLocation {
    /// The interface-target type expr (`implement <here> for T`). Also covers
    /// associated-type bindings, which are part of the interface reference.
    InterfaceTarget,
    /// The for-target type expr (`implement I for <here>`). Absent for in-body
    /// impls; falls back to the block.
    ForTarget,
    /// A generic bound (`<T extends <here>>`). Bounds carry no source span, so
    /// this resolves to the whole-block span.
    Bound,
    /// An override method in the block, by name — resolved via
    /// [`ImplDataSourceMap::method_spans`] to the span of *every* override with
    /// that name. Falls back to the whole block.
    Method(Name),
    /// The interface-field side of a `field as class_field` link, by
    /// interface-field name.
    InterfaceFieldLink(Name),
    /// The class-field side of a `field as class_field` link, by class-field name.
    ClassFieldLink(Name),
    /// A `type Name = …` associated-type binding in the block, by binding name.
    AssociatedBinding(Name),
}

/// Spans for an `implements` block, split out of [`ImplData`] for Salsa
/// early-cutoff (semantic resolution must not re-run on whitespace edits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplDataSourceMap {
    /// The span coherence attributes a conflict to: the interface-target span
    /// for in-body impls, the whole-block span for out-of-body impls.
    pub impl_span: Span,
    /// Span of the interface-target type expr (`implement <here> for T`).
    pub interface_target_span: Span,
    /// Span of the for-target type expr; `None` for in-body impls.
    pub for_target_span: Option<Span>,
    /// Override-method name → the span of *every* override with that name.
    pub method_spans: HashMap<Name, Vec<Span>>,
    /// Interface-field name → the span of the interface-field side of *every*
    /// `field as class_field` link with that name.
    pub interface_field_link_spans: HashMap<Name, Vec<Span>>,
    /// Class-field name → the span of the class-field side of *every* link.
    pub class_field_link_spans: HashMap<Name, Vec<Span>>,
    /// Associated-binding name → the name span of *every* `type Name = …` binding.
    pub associated_binding_spans: HashMap<Name, Vec<Span>>,
}

/// The qualified name of a source interface loc (head identity for building a
/// `Ty::Interface`). Always `Some` for a genuine loc; the `Option` shape is kept
/// for its many callers.
pub fn interface_loc_qtn<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'db>,
) -> Option<DeclName> {
    let data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
    Some(qualify_def(
        db,
        Definition::Interface(iface_loc),
        &data.name,
    ))
}

/// Why [`impl_data`] could not produce an [`ImplData`].
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub enum ImplDataError {
    /// The implements target does not name an interface. The diagnostics
    /// lowered before the failure ride along so check.rs still surfaces them.
    InterfaceUnresolved {
        diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
    },
    /// The impl block, its class, or the interface declaration was missing from
    /// the item tree (internal invariant).
    Malformed,
    /// The impl header references its own resolution: **concrete projections in
    /// an impl header are illegal** (the salsa cycle converges here).
    CyclicHeader,
}

/// Lower one generic param's bounds to its interface constraints, pushing both
/// the lowering diagnostics and the non-interface-bound (E0142) diagnostics
/// into `diags`. `store` is the arena the bound ids index (the declaring item's
/// `type_refs`); `generic_param_names` are the in-scope type-var names so a
/// bound naming a sibling param doesn't read as an unresolved type.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lower_generic_param_interface_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    store: &baml_compiler2_hir::type_ref::TypeRefStore,
    bounds: &[baml_compiler2_hir::type_ref::TypeRefId],
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns: &[Name],
    generic_param_names: &[ParamTy],
    scope_bounds: &TypeVarBoundsMap,
    diags: &mut Vec<TirTypeError>,
) -> Vec<baml_type::Interface> {
    let mut ifaces = Vec::new();
    for &bound in bounds {
        let scope = LowerScope {
            db,
            package_items: pkg_items,
            ns_context: ns,
            generic_params: generic_param_names,
            bounds: scope_bounds,
            self_ty: None,
        };
        let ty = lower_ref_in_at(
            &scope,
            store,
            bound,
            crate::lower::TypePosition::ConstraintHead,
            diags,
        );
        match ty {
            // BEP-062: `reflect.AnyFunction` is legal only as a value type; as a
            // bound it is rejected and contributes no constraint.
            Ty::Interface(qtn, ..)
                if qtn.is_lang_root_type(
                    lang_roots(db),
                    baml_base::LangPackage::Reflect,
                    "AnyFunction",
                ) =>
            {
                diags.push(TirTypeError::BuiltinInterfaceNotABound { interface: qtn });
            }
            Ty::Interface(qtn, generics, assoc) => {
                ifaces.push(baml_type::Interface {
                    name: qtn,
                    generics,
                    associated_types: assoc,
                });
            }
            // Already diagnosed by lowering the bound expression itself.
            Ty::Error | Ty::Unknown => {}
            // BEP-044 requires bounds to be interfaces (E0142).
            other => diags.push(TirTypeError::GenericBoundNotInterface { bound: other }),
        }
    }
    ifaces
}

/// The fallback for a self-referential [`impl_data`] computation.
fn impl_data_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Result<ImplData<'db>, ImplDataError> {
    Err(ImplDataError::CyclicHeader)
}

/// Resolve one `implements` block to its [`ImplData`]. All of this impl's
/// diagnostics are owned here — in [`ImplData::diagnostics`] on success, or the
/// `InterfaceUnresolved` payload on failure — and surfaced at the impl's span
/// by check.rs.
#[salsa::tracked(returns(ref), cycle_result = impl_data_cycle_result)]
pub fn impl_data<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Result<ImplData<'db>, ImplDataError> {
    use baml_compiler2_hir::item_data::{function_data, impl_block_data};

    if matches!(
        crate::impls::impl_facts(db, impl_loc),
        crate::impls::ImplHeaderResolution::Cyclic
    ) {
        return Err(ImplDataError::CyclicHeader);
    }

    let file = impl_loc.file(db);
    let block = impl_block_data(db, impl_loc);

    let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
    let ns = &pkg_info.namespace_path;

    // Both spellings arrive in one shape: an in-body block carries its class's
    // generics and the class as its for-target. Provenance decides only the
    // origin, which the out-of-body-only gates read.
    let (for_target, generics) = (&block.for_target, &block.generics);
    let names: Vec<Name> = generics.iter().map(|g| g.name.clone()).collect();
    let generic_param_names = crate::lower::impl_frame(db, impl_loc);
    let mut bound_diags = Vec::new();
    // `implements<T, T> …` — a duplicate impl generic is a declaration error.
    for (idx, name) in names.iter().enumerate() {
        if names[..idx].contains(name) {
            bound_diags.push(TirTypeError::DuplicateGenericParam { name: name.clone() });
        }
    }
    let converged_bounds = crate::lower::impl_generic_bounds(db, impl_loc);
    let generic_params: Vec<_> = generics
        .iter()
        .zip(generic_param_names.iter())
        .map(|(g, param)| {
            let ifaces = lower_generic_param_interface_bounds(
                db,
                &block.type_refs,
                &g.bounds,
                pkg_items,
                ns,
                &generic_param_names,
                &converged_bounds,
                &mut bound_diags,
            );
            (param.clone(), ifaces)
        })
        .collect();
    let bounds = generic_params.iter().cloned().collect();
    let mut for_target_diags = Vec::new();
    let for_ty = lower_ref_in(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: ns,
            generic_params: &generic_param_names,
            bounds: &bounds,
            self_ty: None,
        },
        &block.type_refs,
        *for_target,
        &mut for_target_diags,
    );
    let origin = match block.origin {
        baml_compiler2_ast::ImplOrigin::OutOfBody => InterfaceImplOrigin::OutOfBody,
        baml_compiler2_ast::ImplOrigin::InBody => match &for_ty {
            Ty::Class(class_qtn, _) => InterfaceImplOrigin::InBodyClass {
                class_qtn: class_qtn.clone(),
            },
            // The class the block is written in did not resolve to a class
            // type (its name is shadowed or malformed); nothing in-body
            // applies.
            _ => InterfaceImplOrigin::OutOfBody,
        },
    };
    let for_ty_pattern = for_ty;

    let mut interface_target_diags = Vec::new();
    let bounds = generic_params.iter().cloned().collect();
    // The target is a constraint head: it pins only its written inline bindings.
    let lowered_interface = lower_ref_in_at(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: ns,
            generic_params: &generic_param_names,
            bounds: &bounds,
            self_ty: None,
        },
        &block.type_refs,
        block.interface_target,
        crate::lower::TypePosition::ConstraintHead,
        &mut interface_target_diags,
    );
    let interface_args = if let Ty::Interface(_, args, _) = &lowered_interface {
        args.clone()
    } else {
        Box::new([])
    };

    // Resolve the interface head to its declaration *after* lowering, so a bad
    // interface target still surfaces its diagnostics.
    let resolved_interface =
        resolve_ref_to_interface_name(db, &block.type_refs, block.interface_target, pkg_items, ns)
            .and_then(|head| Some((layout::interface_ref_of(db, &head)?, head)));
    let Some((interface, iface_qtn)) = resolved_interface else {
        let head_diags: Vec<_> = match &lowered_interface {
            Ty::Class(qtn, ..) | Ty::Enum(qtn, ..) => vec![(
                TirTypeError::ImplTargetNotInterface {
                    name: qtn.name().clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            )],
            _ => interface_target_diags
                .into_iter()
                .map(|e| (e, ImplDiagnosticLocation::InterfaceTarget))
                .collect(),
        };
        let diagnostics = head_diags
            .into_iter()
            .chain(
                for_target_diags
                    .into_iter()
                    .map(|e| (e, ImplDiagnosticLocation::ForTarget)),
            )
            .chain(
                bound_diags
                    .into_iter()
                    .map(|e| (e, ImplDiagnosticLocation::Bound)),
            )
            .collect();
        return Err(ImplDataError::InterfaceUnresolved { diagnostics });
    };
    let iface_fields = layout::interface_field_names(db, interface);
    let iface_methods = layout::interface_method_names(db, interface);
    let iface_assoc_types = layout::interface_assoc_decls(db, interface).members;
    let in_class_only = layout::interface_in_class_only(db, interface);

    let mut assoc_diags = Vec::new();
    // The impl's own generic bounds, so a `T.member` projection in a binding value
    // (`type Item = T.Elem`) resolves through the impl generic's declared bound.
    let impl_bounds: TypeVarBoundsMap = generic_params.iter().cloned().collect();
    let associated_types = lower_associated_bindings(
        &LowerScope {
            db,
            package_items: pkg_items,
            ns_context: ns,
            generic_params: &generic_param_names,
            bounds: &impl_bounds,
            self_ty: None,
        },
        interface,
        &interface_args,
        &for_ty_pattern,
        &block.type_refs,
        &block.associated_type_bindings,
        &mut assoc_diags,
    );

    // Conformance, computed alongside lowering: E0126/E0113/E0115 plus field-link
    // and associated-binding hygiene. (Signature conformance is phase 5.)
    let mut conformance_diags: Vec<(TirTypeError, ImplDiagnosticLocation)> = Vec::new();
    // BEP-062 (E0153): `reflect.AnyFunction`'s conformance is compiler-derived;
    // a written impl is rejected outright.
    if iface_qtn.is_lang_root_type(
        lang_roots(db),
        baml_base::LangPackage::Reflect,
        "AnyFunction",
    ) {
        conformance_diags.push((
            TirTypeError::BuiltinInterfaceNotImplementable {
                interface: iface_qtn.clone(),
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }
    if matches!(origin, InterfaceImplOrigin::OutOfBody)
        && (in_class_only || !iface_fields.is_empty())
    {
        conformance_diags.push((
            TirTypeError::OutOfBodyImplementsInClassOnlyInterface {
                interface: iface_qtn.clone(),
                in_class_only,
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }
    if matches!(origin, InterfaceImplOrigin::InBodyClass { .. })
        && crate::layout::cleanup_interface_head(db).as_ref() == Some(&iface_qtn)
        && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
    {
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        if class_data.rust_type.is_some() {
            conformance_diags.push((
                TirTypeError::RustClassImplementsCleanup {
                    class_name: class_data.name.clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        }
    }
    let override_names: Vec<&Name> = block
        .methods
        .iter()
        .map(|loc| &function_data(db, *loc).name)
        .collect();
    // E0113: a required method the impl neither provides nor the interface defaults.
    for required in layout::interface_bodyless_method_names(db, interface) {
        if !override_names.contains(&&required) {
            conformance_diags.push((
                TirTypeError::MissingInterfaceMethod {
                    interface: iface_qtn.clone(),
                    method: required,
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        }
    }
    // E0115: an override matching no required or default method. Reported
    // once per name.
    for (idx, &name) in override_names.iter().enumerate() {
        if override_names[..idx].contains(&name) {
            continue;
        }
        if !iface_methods.contains(name) {
            conformance_diags.push((
                TirTypeError::UnknownInterfaceMember {
                    interface: iface_qtn.clone(),
                    member: name.clone(),
                },
                ImplDiagnosticLocation::Method(name.clone()),
            ));
        }
    }
    // Field-side conformance, in-body class impls only.
    if let InterfaceImplOrigin::InBodyClass { class_qtn } = &origin
        && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
        && (!block.field_links.is_empty() || !iface_fields.is_empty())
    {
        let class_fields = crate::lower::resolve_class_fields(db, class);
        let is_iface_field = |name: &Name| iface_fields.contains(name);
        let is_class_field = |name: &Name| class_fields.iter().any(|(n, _)| n == name);

        // Interface-field side of each link, deduped by interface-field name.
        // E0130: linked more than once. E0128: unknown interface field.
        for (idx, link) in block.field_links.iter().enumerate() {
            let iface_field = &link.interface_field;
            if block.field_links[..idx]
                .iter()
                .any(|l| l.interface_field == *iface_field)
            {
                continue;
            }
            if block.field_links[idx + 1..]
                .iter()
                .any(|l| l.interface_field == *iface_field)
            {
                conformance_diags.push((
                    TirTypeError::DuplicateInterfaceFieldLink {
                        interface: iface_qtn.clone(),
                        field: iface_field.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceFieldLink(iface_field.clone()),
                ));
            }
            if !is_iface_field(iface_field) {
                conformance_diags.push((
                    TirTypeError::UnknownInterfaceFieldLink {
                        interface: iface_qtn.clone(),
                        field: iface_field.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceFieldLink(iface_field.clone()),
                ));
            }
        }
        // Class-field side (E0129), only for links whose interface field is
        // valid; deduped by class-field name among eligible links.
        for (idx, link) in block.field_links.iter().enumerate() {
            if !is_iface_field(&link.interface_field) {
                continue;
            }
            let class_field = &link.class_field;
            if block.field_links[..idx]
                .iter()
                .any(|l| l.class_field == *class_field && is_iface_field(&l.interface_field))
            {
                continue;
            }
            if !is_class_field(class_field) {
                conformance_diags.push((
                    TirTypeError::UnknownClassFieldInInterfaceLink {
                        class: class_qtn.name().clone(),
                        interface: iface_qtn.clone(),
                        field: class_field.clone(),
                    },
                    ImplDiagnosticLocation::ClassFieldLink(class_field.clone()),
                ));
            }
        }
        // E0124: every interface field must be covered by a same-named class
        // field or an explicit link.
        for iface_field in &iface_fields {
            let linked = block
                .field_links
                .iter()
                .any(|fl| fl.interface_field == *iface_field);
            if !linked && !is_class_field(iface_field) {
                conformance_diags.push((
                    TirTypeError::MissingInterfaceField {
                        interface: iface_qtn.clone(),
                        field: iface_field.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
        }
    }

    // Associated-type binding hygiene, name-based.
    let is_assoc = |name: &Name| iface_assoc_types.iter().any(|(assoc, _)| assoc == name);
    for (idx, binding) in block.associated_type_bindings.iter().enumerate() {
        if block.associated_type_bindings[..idx]
            .iter()
            .any(|b| b.name == binding.name)
        {
            continue;
        }
        // Duplicate: the same associated type is bound by a later sibling too.
        if block.associated_type_bindings[idx + 1..]
            .iter()
            .any(|b| b.name == binding.name)
        {
            conformance_diags.push((
                TirTypeError::DuplicateAssociatedTypeBinding {
                    interface: iface_qtn.clone(),
                    name: binding.name.clone(),
                },
                ImplDiagnosticLocation::AssociatedBinding(binding.name.clone()),
            ));
        }
        // Unknown: names no associated type of the interface.
        if !is_assoc(&binding.name) {
            conformance_diags.push((
                TirTypeError::UnknownAssociatedTypeBinding {
                    interface: iface_qtn.clone(),
                    name: binding.name.clone(),
                },
                ImplDiagnosticLocation::AssociatedBinding(binding.name.clone()),
            ));
        }
    }
    // Missing: an associated type with no default and no binding.
    // BEP-104: `default implements` forbids associated types outright in v1
    // (both abstract and defaulted, since projection/default-impl tables do
    // not synthesize associated-type bindings for universal defaults).
    for (assoc, default) in &iface_assoc_types {
        if block.is_default {
            conformance_diags.push((
                TirTypeError::DefaultImplAbstractAssociatedType {
                    interface: iface_qtn.clone(),
                    name: assoc.clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        } else if default.is_none()
            && !block
                .associated_type_bindings
                .iter()
                .any(|b| b.name == *assoc)
        {
            conformance_diags.push((
                TirTypeError::MissingImplAssociatedTypeBinding {
                    interface: iface_qtn.clone(),
                    name: assoc.clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        }
    }
    // Bindings written on the `implements` target are rejected — the
    // block's `type Name = …` is the only binding site.
    if let baml_compiler2_hir::type_ref::TypeRefKind::Path {
        associated_type_bindings,
        ..
    } = &block.type_refs[block.interface_target].kind
        && !associated_type_bindings.is_empty()
    {
        conformance_diags.push((
            TirTypeError::AssociatedTypeBindingsOnImplementsTarget {
                interface: iface_qtn,
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }

    // Tag each diagnostic with its origin. Deterministic order for stable output.
    let diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)> = interface_target_diags
        .into_iter()
        .map(|e| (e, ImplDiagnosticLocation::InterfaceTarget))
        .chain(
            assoc_diags
                .into_iter()
                .map(|e| (e, ImplDiagnosticLocation::InterfaceTarget)),
        )
        .chain(conformance_diags)
        .chain(
            for_target_diags
                .into_iter()
                .map(|e| (e, ImplDiagnosticLocation::ForTarget)),
        )
        .chain(
            bound_diags
                .into_iter()
                .map(|e| (e, ImplDiagnosticLocation::Bound)),
        )
        .collect();

    let methods = block.methods.clone();
    let field_links = block
        .field_links
        .iter()
        .map(|fl| (fl.interface_field.clone(), fl.class_field.clone()))
        .collect();

    Ok(ImplData {
        interface,
        interface_args,
        for_ty_pattern,
        generic_params,
        diagnostics,
        methods,
        associated_types,
        field_links,
        origin,
    })
}

/// Span sidecar for [`impl_data`] (early-cutoff split).
#[salsa::tracked(returns(ref))]
pub fn impl_data_source_map<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> ImplDataSourceMap {
    use baml_compiler2_hir::item_data::{
        function_data, function_source_map, impl_block_data, impl_block_source_map,
    };

    let file_id = impl_loc.file(db).file_id(db);
    let block = impl_block_data(db, impl_loc);
    let spans = impl_block_source_map(db, impl_loc);
    let interface_target_range = spans.type_refs.span(block.interface_target);
    // In-body impls attribute to the interface-target span; out-of-body to the
    // whole block span (an in-body block's for-target is the class, written
    // nowhere in the block).
    let (impl_range, for_target_span) = match block.origin {
        baml_compiler2_ast::ImplOrigin::InBody => (interface_target_range, None),
        baml_compiler2_ast::ImplOrigin::OutOfBody => (
            spans.span,
            Some(Span::new(file_id, spans.type_refs.span(block.for_target))),
        ),
    };
    // Group all override spans by name so a same-named duplicate marks every occurrence.
    let mut method_spans: HashMap<Name, Vec<Span>> = HashMap::new();
    for &func_loc in &block.methods {
        method_spans
            .entry(function_data(db, func_loc).name.clone())
            .or_default()
            .push(Span::new(file_id, function_source_map(db, func_loc).span));
    }
    // Group each field link's endpoint spans by name.
    let mut interface_field_link_spans: HashMap<Name, Vec<Span>> = HashMap::new();
    let mut class_field_link_spans: HashMap<Name, Vec<Span>> = HashMap::new();
    for (link, link_spans) in block.field_links.iter().zip(&spans.field_links) {
        interface_field_link_spans
            .entry(link.interface_field.clone())
            .or_default()
            .push(Span::new(file_id, link_spans.interface_field_span));
        class_field_link_spans
            .entry(link.class_field.clone())
            .or_default()
            .push(Span::new(file_id, link_spans.class_field_span));
    }
    // Group each `type Name = …` binding's name span by name.
    let mut associated_binding_spans: HashMap<Name, Vec<Span>> = HashMap::new();
    for (binding, binding_spans) in block
        .associated_type_bindings
        .iter()
        .zip(&spans.associated_type_bindings)
    {
        associated_binding_spans
            .entry(binding.name.clone())
            .or_default()
            .push(Span::new(file_id, binding_spans.name_span));
    }
    ImplDataSourceMap {
        impl_span: Span::new(file_id, impl_range),
        interface_target_span: Span::new(file_id, interface_target_range),
        for_target_span,
        method_spans,
        interface_field_link_spans,
        class_field_link_spans,
        associated_binding_spans,
    }
}

// ── The normalized interface-method signature (TIR's `InterfaceMethodSpec`) ──

/// One type slot in a method signature — a written type, or one of the two
/// slots the declaration leaves implicit.
#[derive(Debug, Clone, Copy)]
enum SigTypeRef {
    Id(baml_compiler2_hir::type_ref::TypeRefId),
    /// The `self` receiver, desugared to `self: Self` — lowers as the `Self` path.
    SelfReceiver,
    /// No written type — lowers to `unknown`.
    Missing,
}

struct InterfaceMethodParam {
    name: Name,
    ty: SigTypeRef,
}

/// A normalized interface-method signature: default and required methods both
/// reduce to this so one builder produces the `Ty::Function`.
pub(crate) struct InterfaceMethodSpec<'db> {
    /// The arena every signature slot indexes: the elaborated store for a
    /// default method, the interface's own store for a required one.
    sig_refs: &'db baml_compiler2_hir::type_ref::TypeRefStore,
    /// The arena the `generics` bound ids index (the declaration store).
    bound_refs: &'db baml_compiler2_hir::type_ref::TypeRefStore,
    args: Vec<InterfaceMethodParam>,
    kwargs: Vec<InterfaceMethodParam>,
    return_type: SigTypeRef,
    throws: SigTypeRef,
    /// Method generic params with their interface-bound *conjunction*.
    generics: Vec<baml_compiler2_hir::item_data::GenericParamData>,
}

impl<'db> InterfaceMethodSpec<'db> {
    pub(crate) fn from_default(
        db: &'db dyn baml_compiler2_hir::Db,
        func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    ) -> Self {
        let sig = baml_compiler2_hir::item_data::elaborated_function_data(db, func_loc);
        let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
        let (args, kwargs) = split_params(sig.params.iter().map(|p| {
            // The implicit `self` receiver: name "self" with no declared type
            // (elaboration synthesizes a `Missing` node for it).
            let is_self = p.name.as_str() == "self"
                && matches!(
                    sig.type_refs[p.type_ref].kind,
                    baml_compiler2_hir::type_ref::TypeRefKind::Missing
                );
            (
                is_self,
                p.has_default,
                p.name.clone(),
                SigTypeRef::Id(p.type_ref),
            )
        }));
        // `user_generic_params` is the elaborated view of the same declaration
        // order `generic_params` lowers, so the two stay parallel.
        let generics = func_data.generic_params.clone();
        Self {
            sig_refs: &sig.type_refs,
            bound_refs: &func_data.type_refs,
            args,
            kwargs,
            return_type: sig.return_type.map_or(SigTypeRef::Missing, SigTypeRef::Id),
            throws: sig.throws.map_or(SigTypeRef::Missing, SigTypeRef::Id),
            generics,
        }
    }

    pub(crate) fn from_required(
        iface_data: &'db baml_compiler2_hir::item_data::InterfaceData<'db>,
        sig: &baml_compiler2_hir::item_data::InterfaceMethodSigData,
    ) -> Self {
        let (args, kwargs) = split_params(sig.params.iter().map(|p| {
            let is_self = p.name.as_str() == "self" && p.type_ref.is_none();
            let ty = p.type_ref.map_or(SigTypeRef::Missing, SigTypeRef::Id);
            (is_self, p.has_default, p.name.clone(), ty)
        }));
        let generics = sig.generic_params.clone();
        Self {
            sig_refs: &iface_data.type_refs,
            bound_refs: &iface_data.type_refs,
            args,
            kwargs,
            return_type: sig.return_type.map_or(SigTypeRef::Missing, SigTypeRef::Id),
            throws: sig.throws.map_or(SigTypeRef::Missing, SigTypeRef::Id),
            generics,
        }
    }

    pub(crate) fn generic_param_names(&self) -> Vec<Name> {
        self.generics.iter().map(|g| g.name.clone()).collect()
    }

    pub(crate) fn generic_bounds(&self) -> &[baml_compiler2_hir::item_data::GenericParamData] {
        &self.generics
    }

    pub(crate) fn bound_store(&self) -> &'db baml_compiler2_hir::type_ref::TypeRefStore {
        self.bound_refs
    }

    /// Lower this normalized signature to a `Ty::Function` through `scope`
    /// (which resolves `Self`, `Self.Assoc`, and the in-scope generics). Still
    /// a template over its free type variables.
    pub(crate) fn to_function_ty(
        &self,
        scope: &LowerScope<'_, '_>,
        diags: &mut Vec<TirTypeError>,
    ) -> Ty {
        // The two implicit slots, synthesized into a scratch arena so they
        // lower through the same road as written types.
        let mut scratch = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
        let self_id = scratch.alloc_synthetic(baml_compiler2_hir::type_ref::TypeRefKind::Path {
            path: baml_base::Path::bare(Name::new("Self")),
            generic_args: Box::new([]),
            associated_type_bindings: Box::new([]),
        });
        let unknown_id =
            scratch.alloc_synthetic(baml_compiler2_hir::type_ref::TypeRefKind::Missing);
        let (scratch_store, _) = scratch.finish();
        let lower = |slot: SigTypeRef, diags: &mut Vec<TirTypeError>| match slot {
            SigTypeRef::Id(id) => lower_ref_in(scope, self.sig_refs, id, diags),
            SigTypeRef::SelfReceiver => lower_ref_in(scope, &scratch_store, self_id, diags),
            SigTypeRef::Missing => lower_ref_in(scope, &scratch_store, unknown_id, diags),
        };

        let params = self
            .args
            .iter()
            .map(|p| (p, baml_type::FunctionParamMode::Required))
            .chain(
                self.kwargs
                    .iter()
                    .map(|p| (p, baml_type::FunctionParamMode::Optional)),
            )
            .map(|(p, mode)| baml_type::FunctionParamTy {
                name: Some(p.name.clone()),
                ty: lower(p.ty, diags),
                mode,
            })
            .collect();
        Ty::Function {
            params,
            ret: Box::new(lower(self.return_type, diags)),
            throws: Box::new(lower(self.throws, diags)),
        }
    }
}

/// Split `(is_self, has_default, name, ty)` tuples into positional args and
/// keyword/optional kwargs. The `self` receiver desugars to `self: Self`.
fn split_params(
    params: impl Iterator<Item = (bool, bool, Name, SigTypeRef)>,
) -> (Vec<InterfaceMethodParam>, Vec<InterfaceMethodParam>) {
    let mut args = Vec::new();
    let mut kwargs = Vec::new();
    for (is_self, has_default, name, ty) in params {
        let ty = if is_self {
            SigTypeRef::SelfReceiver
        } else {
            ty
        };
        let param = InterfaceMethodParam { name, ty };
        if has_default {
            kwargs.push(param);
        } else {
            args.push(param);
        }
    }
    (args, kwargs)
}

/// A method spec's generic parameters paired with their lowered interface-bound
/// *conjunction* (declaration order), for comparing an override's bounds
/// against the interface method's. A non-interface / unresolved conjunct is
/// dropped (already diagnosed at its own declaration).
fn method_generic_bound_interfaces(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
    scope_generics: &[ParamTy],
    owner_bounds: &TypeVarBoundsMap,
    spec: &InterfaceMethodSpec<'_>,
) -> Vec<(Name, Vec<baml_type::Interface>)> {
    let own_count = spec.generic_bounds().len();
    let own_start = scope_generics.len().saturating_sub(own_count);
    let own_params = &scope_generics[own_start..];
    let converged = crate::lower::lower_generic_bounds_fixpoint(
        db,
        file,
        scope_generics,
        own_params,
        spec.generic_bounds(),
        spec.bound_store(),
        owner_bounds.clone(),
    );
    own_params
        .iter()
        .zip(spec.generic_bounds())
        .map(|(param, declared)| {
            (
                declared.name.clone(),
                converged.get(param).cloned().unwrap_or_default(),
            )
        })
        .collect()
}

/// The RFC-2451 covered-rule outcome for an out-of-body impl.
enum OrphanOutcome {
    Ok,
    UncoveredParam(Name),
    NoLocalType,
}

/// The E0139 diagnostic for an out-of-body impl that [`orphan_check`] rejects.
fn orphan_violation(
    current_package: baml_base::SourceRoot,
    iface_qtn: &DeclName,
    for_ty: &Ty,
    iface_args: &[Ty],
) -> Option<(TirTypeError, ImplDiagnosticLocation)> {
    let uncovered_param = match orphan_check(current_package, iface_qtn, for_ty, iface_args) {
        OrphanOutcome::Ok => return None,
        OrphanOutcome::UncoveredParam(name) => Some(name),
        OrphanOutcome::NoLocalType => None,
    };
    Some((
        TirTypeError::ImplViolatesOrphanRule {
            interface: iface_qtn.clone(),
            uncovered_param,
        },
        ImplDiagnosticLocation::InterfaceTarget,
    ))
}

/// RFC-2451 "covered" rule (BEP-044): an out-of-body impl of a foreign
/// interface is allowed only if — scanning `[T, args..]` left to right — a type
/// local to `current_package` appears before any *uncovered* type parameter.
fn orphan_check(
    current_package: baml_base::SourceRoot,
    iface_qtn: &DeclName,
    for_ty: &Ty,
    iface_args: &[Ty],
) -> OrphanOutcome {
    if iface_qtn.root() == current_package {
        return OrphanOutcome::Ok;
    }
    for input in std::iter::once(for_ty).chain(iface_args.iter()) {
        match input {
            Ty::Class(tn, ..) | Ty::Enum(tn, ..) if tn.root() == current_package => {
                return OrphanOutcome::Ok;
            }
            Ty::TypeVar(param) => {
                return OrphanOutcome::UncoveredParam(param.name().clone());
            }
            _ => {}
        }
    }
    OrphanOutcome::NoLocalType
}

/// Realize an interface-scoped type (a method signature or a `requires`-clause
/// interface) through `lower`, treating `Self` as a *rigid type variable* bound
/// to `self_bound` — the interface being implemented — and substituting
/// `Self -> receiver` (plus `bindings`) *last*. Unqualified `Self.member`
/// therefore lowers to a symbolic `(Self as I).member` projection and only
/// collapses to the receiver's realization *after* substitution.
#[expect(clippy::too_many_arguments)]
fn realize_with_symbolic_self<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    package_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    ns_context: &[Name],
    base_generics: &[ParamTy],
    self_param: &ParamTy,
    base_bounds: &TypeVarBoundsMap,
    self_bound: &baml_type::Interface,
    receiver: &Ty,
    bindings: &TypeBindings,
    lower: impl FnOnce(&LowerScope<'_, 'db>) -> Ty,
) -> Ty {
    // `Self` joins the in-scope generics with the implemented interface as its
    // bound, so a `Self.member` projection resolves through that bound's closure.
    let mut generics = base_generics.to_vec();
    if !generics.contains(self_param) {
        generics.push(self_param.clone());
    }
    let mut bounds = base_bounds.clone();
    bounds.insert(self_param.clone(), vec![self_bound.clone()]);
    let lowered = lower(&LowerScope {
        db,
        package_items,
        ns_context,
        generic_params: &generics,
        bounds: &bounds,
        self_ty: Some(Ty::TypeVar(self_param.clone())),
    });
    // Substitute the receiver for `Self` last: `(Self as I).member` becomes
    // `(receiver as I).member`, which `normalize` reduces against the receiver's impl.
    let mut substitution = bindings.clone();
    substitution.insert(self_param.clone(), receiver.clone());
    substitute_ty(&lowered, &substitution)
}

/// Phase-5 signature/type conformance for one `implements` block. Runs strictly
/// downstream of [`impl_data`] + associated-type resolution, so the canonical
/// type algebra is fully determined here. It validates that field and method
/// *types* match the interface's declared types (E0116 / E0120); the name-based
/// membership checks live in [`impl_data`].
#[salsa::tracked(returns(ref))]
pub fn validate_impl_signatures<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Vec<(TirTypeError, ImplDiagnosticLocation)> {
    use baml_compiler2_hir::item_data::{function_data, impl_block_data};

    let mut diags = Vec::new();
    let file = impl_loc.file(db);
    let block = impl_block_data(db, impl_loc);
    let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
    let current_package = pkg_info.root;
    let pkg_id = pkg_info.root;
    let data = match impl_data(db, impl_loc).as_ref() {
        Ok(data) => data,
        // A cyclic header can't carry its own diagnostic — re-detect and
        // surface it here so the user's impl doesn't silently vanish.
        Err(ImplDataError::CyclicHeader) => {
            return vec![(
                TirTypeError::CyclicImplHeader,
                ImplDiagnosticLocation::ForTarget,
            )];
        }
        // `impl_data`'s own diagnostics say why there is no header to judge.
        Err(ImplDataError::InterfaceUnresolved { .. } | ImplDataError::Malformed) => {
            return diags;
        }
    };
    let iface_qtn = layout::interface_head(db, data.interface);
    // The implemented interface at the header's args. Its associated types stay
    // unpinned: a signature naming one keeps it as `(X as I).Item`.
    let implemented =
        baml_type::Interface::new(iface_qtn.clone(), data.interface_args.clone(), Box::new([]));

    // The canonical algebra context: hir_ty's fact oracle carrying the impl's
    // own param env (TIR's `GlobalTypeContext` role).
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let bounds: TypeVarBoundsMap = data.generic_params.iter().cloned().collect();
    let ctx = crate::facts::Facts::with_bounds(
        db,
        impl_loc.file(db).source_root(db),
        bounds.clone().into_iter().collect(),
    );

    // The interface's declared types are written over its own frame; these
    // realize them at this impl: its args, and `Self` = the for-type.
    let iface_decls = layout::interface_assoc_decls(db, data.interface);
    let mut iface_bindings =
        baml_type::unify::bind_type_vars(&iface_decls.params, &data.interface_args);
    iface_bindings.insert(iface_decls.self_param.clone(), data.for_ty_pattern.clone());

    // ── E0116: field-type conformance (in-body impls). ──
    if matches!(data.origin, InterfaceImplOrigin::InBodyClass { .. })
        && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
    {
        for (index, iface_field) in layout::interface_field_names(db, data.interface)
            .iter()
            .enumerate()
        {
            // The satisfying class field: explicit link, else same name. Absent → E0124.
            let class_field_name = block
                .field_links
                .iter()
                .find(|fl| fl.interface_field == *iface_field)
                .map_or(iface_field, |fl| &fl.class_field);
            let Some((_, class_field_ty)) = crate::lower::resolve_class_fields(db, class)
                .iter()
                .find(|(name, _)| name == class_field_name)
            else {
                continue;
            };
            let declared = layout::interface_field_ty(db, data.interface, index)
                .unwrap_or_else(|| unreachable!("a declared field has a type"));
            let declared = substitute_ty(&declared, &iface_bindings);
            // Field types are invariant — the class field must be the same type.
            if !baml_type::normalize::equivalent(&declared, class_field_ty, &ctx) {
                diags.push((
                    TirTypeError::InterfaceFieldTypeMismatch {
                        interface: iface_qtn.clone(),
                        field: iface_field.clone(),
                        expected: declared,
                        got: class_field_ty.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
        }
    }

    // ── Impl-header gates (out-of-body only). ──
    if matches!(data.origin, InterfaceImplOrigin::OutOfBody) {
        // E0138: the for-target must be a single concrete impl subject. The
        // verdict comes from the header's ONE validity decision
        // (`impl_facts`), which also withholds the facts — so an impl this
        // diagnostic rejects is invisible to every consumer, and coherence
        // cannot re-derive concreteness on a different spelling and disagree.
        //
        // E0135: every declared generic param must be determined by the
        // for-type or interface args. The list comes from the same decision,
        // which also POISONS the impl — an undetermined param means the impl
        // resolves nowhere, so the diagnostic and the unresolvability can
        // never drift.
        match crate::impls::impl_facts(db, impl_loc) {
            crate::impls::ImplHeaderResolution::NotImplementor { target, .. } => diags.push((
                TirTypeError::ImplTargetNotConcrete {
                    target: target.clone(),
                },
                ImplDiagnosticLocation::ForTarget,
            )),
            crate::impls::ImplHeaderResolution::Poisoned { unconstrained } => {
                diags.extend(unconstrained.iter().map(|name| {
                    (
                        TirTypeError::UnconstrainedImplTypeParam { name: name.clone() },
                        ImplDiagnosticLocation::Bound,
                    )
                }));
            }
            _ => {}
        }
        if block.is_default {
            // BEP-104 Rule 1: owner-only (orphan rule).
            if iface_qtn.root() != current_package {
                diags.push((
                    TirTypeError::DefaultImplOrphan {
                        interface: iface_qtn.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
            // BEP-104 Rule 3: unconditional universal target (`<T> I for T`).
            if !data.interface_args.is_empty() {
                diags.push((
                    TirTypeError::InvalidDefaultImplTarget {
                        interface: iface_qtn.clone(),
                        reason: "generic interfaces cannot have a `default implements`".to_string(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            } else if data.generic_params.len() != 1 {
                diags.push((
                    TirTypeError::InvalidDefaultImplTarget {
                        interface: iface_qtn.clone(),
                        reason: "`default implements` must declare a single type parameter `<T>`"
                            .to_string(),
                    },
                    ImplDiagnosticLocation::ForTarget,
                ));
            } else if !data.generic_params[0].1.is_empty() {
                diags.push((
                    TirTypeError::InvalidDefaultImplTarget {
                        interface: iface_qtn.clone(),
                        reason:
                            "type parameter on `default implements` cannot have `extends` bounds"
                                .to_string(),
                    },
                    ImplDiagnosticLocation::Bound,
                ));
            } else if !matches!(
                &data.for_ty_pattern,
                Ty::TypeVar(p) if *p == data.generic_params[0].0
            ) {
                diags.push((
                    TirTypeError::InvalidDefaultImplTarget {
                        interface: iface_qtn.clone(),
                        reason:
                            "`default implements` target must be the bare type parameter `for T`"
                                .to_string(),
                    },
                    ImplDiagnosticLocation::ForTarget,
                ));
            }
        } else {
            // E0139: orphan rule (RFC-2451 covered).
            diags.extend(orphan_violation(
                current_package,
                &iface_qtn,
                &data.for_ty_pattern,
                &data.interface_args,
            ));
        }
    }

    // ── E0120: method-signature conformance. An override conforms iff its
    // lowered `Ty::Function` is a subtype of the interface method's realized
    // one. `Self` = for-type on both sides; the interface's generics bind to
    // `interface_args`. ──
    let impl_generic_names: Vec<ParamTy> =
        data.generic_params.iter().map(|(n, _)| n.clone()).collect();
    let check = OverrideCheck {
        db,
        ctx: &ctx,
        pkg_items,
        namespace: &pkg_info.namespace_path,
        impl_generic_names: &impl_generic_names,
        self_param: &iface_decls.self_param,
        bounds: &bounds,
        implemented: &implemented,
        for_ty: &data.for_ty_pattern,
        iface_bindings: &iface_bindings,
    };
    for &method_loc in &data.methods {
        let method_name = &function_data(db, method_loc).name;
        // An unknown member is E0115 (impl_data).
        if let Some(iface_method) = layout::interface_method(db, data.interface, method_name) {
            check.check(&mut diags, method_loc, iface_method);
        }
    }

    // ── E0125: the for-type must implement each interface the implemented one
    // `requires`. A for-type that did not lower is already diagnosed. ──
    if !baml_type::contains_error(&data.for_ty_pattern) {
        for required in crate::impls::owed_requires(db, &implemented, &data.for_ty_pattern) {
            // Reduce any `Self.member` projection in the realized obligation so
            // the associated pins below are concrete.
            let required = baml_type::normalize::normalize(&required.to_ty(), &ctx);
            // An ill-formed clause realizes to an obligation carrying the
            // error sentinel — a cascade off an error already reported at the
            // interface declaration.
            if baml_type::contains_error(&required) {
                continue;
            }
            let Some(required) = required.as_interface() else {
                continue;
            };
            if !crate::impls::implements_interface_in_env(db, &ctx, &data.for_ty_pattern, &required)
            {
                diags.push((
                    TirTypeError::MissingRequiredInterface {
                        interface: iface_qtn.clone(),
                        required,
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
        }
    }

    diags.extend(associated_binding_violations(
        &ctx,
        &block.associated_type_bindings,
        &iface_qtn,
        &data.interface_args,
        &data.associated_types,
    ));
    diags
}

/// Associated-type binding bound satisfaction: an explicit `type Name = V`
/// binding must *implement* the interface's declared bound for `Name`.
fn associated_binding_violations(
    ctx: &crate::facts::Facts<'_>,
    bindings: &[baml_compiler2_hir::item_data::AssociatedTypeBindingData],
    interface: &DeclName,
    generics: &[Ty],
    pins: &[(Name, Ty)],
) -> Vec<(TirTypeError, ImplDiagnosticLocation)> {
    let target_iface = baml_type::Interface {
        name: interface.clone(),
        generics: generics.into(),
        associated_types: pins.into(),
    };
    let mut diags = Vec::new();
    for binding in bindings {
        let Some((_, binding_ty)) = pins.iter().find(|(n, _)| *n == binding.name) else {
            continue;
        };
        let normalized = baml_type::normalize::normalize(binding_ty, ctx);
        for bound in ctx.associated_type_bound(&target_iface, binding.name.clone()) {
            if !normalized_arg_implements_bound(ctx, &normalized, &bound) {
                diags.push((
                    TirTypeError::AssociatedTypeBindingViolatesBound {
                        interface: interface.clone(),
                        name: binding.name.clone(),
                        binding: binding_ty.clone(),
                        bound,
                    },
                    ImplDiagnosticLocation::AssociatedBinding(binding.name.clone()),
                ));
            }
        }
    }
    diags
}

/// The frame one impl's method overrides are checked in: the impl's own
/// generics and bounds, and the realized interface it implements.
struct OverrideCheck<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    ctx: &'a crate::facts::Facts<'db>,
    pkg_items: &'db baml_compiler2_hir::package::PackageItems<'db>,
    namespace: &'a [Name],
    impl_generic_names: &'a [ParamTy],
    self_param: &'a ParamTy,
    bounds: &'a TypeVarBoundsMap,
    /// The implemented interface at the impl's args, unpinned.
    implemented: &'a baml_type::Interface,
    for_ty: &'a Ty,
    /// The interface's own frame (`Self` included) at this impl.
    iface_bindings: &'a TypeBindings,
}

impl<'db> OverrideCheck<'_, 'db> {
    /// Check one override against the interface method it targets: E0120 (its
    /// function type must be a subtype of the interface method's, with the same
    /// generic arity) and E0276 (it may not add a generic bound the interface
    /// method does not declare).
    fn check(
        &self,
        diags: &mut Vec<(TirTypeError, ImplDiagnosticLocation)>,
        method_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
        iface_method: FunctionRef<'db>,
    ) {
        let method_name = &baml_compiler2_hir::item_data::function_data(self.db, method_loc).name;
        // The override's function type: Self = for-type; impl + method generics
        // in scope. Its declared throws is replaced by the effective throws.
        let impl_spec = InterfaceMethodSpec::from_default(self.db, method_loc);
        let impl_scope_generics =
            super::append_params(self.impl_generic_names, &impl_spec.generic_param_names());
        let impl_method_params = &impl_scope_generics[self.impl_generic_names.len()..];
        let mut impl_fn = realize_with_symbolic_self(
            self.db,
            self.pkg_items,
            self.namespace,
            &impl_scope_generics,
            self.self_param,
            self.bounds,
            self.implemented,
            self.for_ty,
            &TypeBindings::default(),
            |scope| impl_spec.to_function_ty(scope, &mut Vec::new()),
        );
        if let Ty::Function { throws, .. } = &mut impl_fn {
            **throws = crate::callable::callable_throws(self.db, method_loc).0;
        }

        let iface_method_params = callable_user_generic_params(self.db, iface_method);
        let method_generic_arity_matches = impl_method_params.len() == iface_method_params.len();
        let mut iface_method_bindings = self.iface_bindings.clone();
        if method_generic_arity_matches {
            iface_method_bindings.extend(iface_method_params.iter().zip(impl_method_params).map(
                |((iface_param, _), impl_param)| {
                    (iface_param.clone(), Ty::TypeVar(impl_param.clone()))
                },
            ));
        }
        let iface_fn = substitute_ty(
            &interface_method_fn_ty(self.db, iface_method),
            &iface_method_bindings,
        );
        if !method_generic_arity_matches
            || !baml_type::normalize::is_subtype(&impl_fn, &iface_fn, self.ctx)
        {
            diags.push((
                TirTypeError::InterfaceMethodSignatureMismatch {
                    interface: self.implemented.name.clone(),
                    method: method_name.clone(),
                    expected: iface_fn,
                    got: impl_fn,
                },
                ImplDiagnosticLocation::Method(method_name.clone()),
            ));
        }

        // Checked positionally: each override bound must be entailed by the
        // interface method's bound at the same position.
        let impl_bounds = method_generic_bound_interfaces(
            self.db,
            method_loc.file(self.db),
            &impl_scope_generics,
            self.bounds,
            &impl_spec,
        );
        for (i, (param, impl_conjunction)) in impl_bounds.iter().enumerate() {
            let iface_conjunction: Vec<baml_type::Interface> = iface_method_params
                .get(i)
                .into_iter()
                .flat_map(|(_, bounds)| bounds)
                .map(|bound| bound.map_tys(|ty| substitute_ty(ty, &iface_method_bindings)))
                .collect();
            for impl_bound in impl_conjunction {
                let entailed = iface_conjunction.iter().any(|iface_bound| {
                    super::carried_bound_satisfies(self.ctx, iface_bound, impl_bound)
                        || self.ctx.interface_requires(iface_bound, impl_bound)
                });
                if !entailed {
                    diags.push((
                        TirTypeError::InterfaceMethodAddsGenericBound {
                            interface: self.implemented.name.clone(),
                            method: method_name.clone(),
                            param: param.clone(),
                            bound: impl_bound.clone(),
                        },
                        ImplDiagnosticLocation::Method(method_name.clone()),
                    ));
                }
            }
        }
    }
}

/// The function type an interface method declares, over the interface's frame
/// plus the method's own generics.
fn interface_method_fn_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    method: FunctionRef<'db>,
) -> Ty {
    let signature = callable_signature(db, method);
    // Exported rows already carry ground projections reduced.
    let reduce = |ty: &Ty| crate::impls::reduce_ground_projections_plain(db, ty, 8);
    let throws = match method {
        // An interface method must write its `throws`; one that does not is
        // reported at its declaration.
        DeclRef::Source(function)
            if baml_compiler2_hir::item_data::function_data(db, function)
                .throws
                .is_none() =>
        {
            Ty::error()
        }
        DeclRef::Source(_) | DeclRef::External(_) => callable_throws_of(db, method).clone(),
    };
    let (required, optional): (Vec<_>, Vec<_>) = signature
        .params
        .iter()
        .partition(|param| param.mode == baml_type::FunctionParamMode::Required);
    let function = Ty::Function {
        params: required
            .into_iter()
            .chain(optional)
            .map(|param| baml_type::FunctionParamTy {
                name: param.name.clone(),
                ty: reduce(&param.ty),
                mode: param.mode,
            })
            .collect(),
        ret: Box::new(reduce(&signature.return_type)),
        throws: Box::new(throws),
    };
    // An override is not handed the effect a caller infers for a callback with
    // no `throws`, so the callback is compared as one that never throws. This
    // is lenient: an override that accepts only such callbacks conforms too,
    // although a caller may pass one that throws.
    let effects: TypeBindings = signature
        .generic_params
        .iter()
        .filter(|param| baml_type::is_synthetic_effect_param(param.name()))
        .map(|param| (param.clone(), Ty::never()))
        .collect();
    substitute_ty(&function, &effects)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn qtn(pkg: &str, name: &str) -> DeclName {
        crate::test_heads::new(Name::new(pkg), Vec::new(), Name::new(name))
    }

    fn local_class(package: &str, name: &str) -> Ty {
        Ty::Class(qtn(package, name), Box::new([]))
    }

    #[test]
    fn orphan_local_interface_is_ok() {
        assert!(matches!(
            orphan_check(
                crate::test_heads::root("me"),
                &qtn("me", "I"),
                &local_class("dep", "C"),
                &[]
            ),
            OrphanOutcome::Ok
        ));
    }

    #[test]
    fn orphan_foreign_interface_local_for_type_is_ok() {
        assert!(matches!(
            orphan_check(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &local_class("me", "C"),
                &[]
            ),
            OrphanOutcome::Ok
        ));
    }

    #[test]
    fn orphan_foreign_interface_no_local_type_is_violation() {
        assert!(matches!(
            orphan_check(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &local_class("dep", "C"),
                &[]
            ),
            OrphanOutcome::NoLocalType
        ));
    }

    #[test]
    fn orphan_uncovered_param_before_local_type_is_violation() {
        // `implement<T> dep.I<me.C> for T`: the bare param precedes the
        // first local type (RFC-2451's covered rule).
        assert!(matches!(
            orphan_check(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &Ty::type_var("T"),
                &[local_class("me", "C")]
            ),
            OrphanOutcome::UncoveredParam(_)
        ));
    }

    #[test]
    fn orphan_local_type_in_interface_args_is_ok() {
        // `implement dep.I<me.C> for int`: the local type may appear in the
        // interface args, not only the for-type.
        assert!(matches!(
            orphan_check(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &Ty::int(),
                &[local_class("me", "C")]
            ),
            OrphanOutcome::Ok
        ));
    }

    #[test]
    fn coherence_detects_overlap_through_nested_generic_alias_in_impl_pattern() {
        let (db, root) = crate::test_heads::make_test_db(
            r#"
type Id<T> = T
class Box<T> { value: T }
interface Ready {}
interface Marker {}
implement<T> Ready for Box<Id<T>> {}
implement<T extends Ready> Marker for T {}
implement Marker for Box<int> {}
"#,
        );
        let violations = crate::coherence::package_coherence_diagnostics(&db, root);
        assert_eq!(violations.len(), 1, "expected overlap, got {violations:?}");
        assert!(!violations[0].indeterminate);
    }

    #[test]
    fn coherence_detects_overlap_through_65_nested_wrap_aliases_and_lookup_reports_exhausted() {
        let mut wrap65_t = String::from("T");
        let mut int_lists65 = String::from("int");
        for _ in 0..65 {
            wrap65_t = format!("Wrap<{wrap65_t}>");
            int_lists65.push_str("[]");
        }
        let source = format!(
            r#"
type Wrap<T> = T[]
type Loop<T> = Loop<T>[]
type Bad<T> = Bad<T[]>
class Box<T> {{ value: T }}
interface Ready {{}}
interface Marker {{}}
interface CyclicIface {{}}
interface BadIface {{}}
interface CyclicMarker {{}}
implement<T> Ready for Box<{wrap65_t}> {{}}
implement<T extends Ready> Marker for T {{}}
implement Marker for Box<{int_lists65}> {{}}
implement<T> CyclicIface for Loop<T> {{}}
implement<T> BadIface for Box<Bad<T>> {{}}
implement<T extends BadIface> CyclicMarker for T {{}}
implement CyclicMarker for Box<int> {{}}
"#
        );
        let (db, root) = crate::test_heads::make_test_db(&source);
        let violations = crate::coherence::package_coherence_diagnostics(&db, root);
        assert_eq!(
            violations.len(),
            2,
            "expected Wrap^65 definite overlap + Box<Bad<T>> exhausted-bound indeterminate overlap, got {violations:?}"
        );
        assert!(!violations[0].indeterminate);
        assert!(violations[1].indeterminate);

        let loop_int = Ty::GenericTypeAlias(
            DeclName::in_root(root, Vec::new(), Name::new("Loop")),
            Box::new([Ty::Int]),
        );
        let cyclic_iface = baml_type::Interface::new(
            DeclName::in_root(root, Vec::new(), Name::new("CyclicIface")),
            Box::new([]),
            Box::new([]),
        );
        assert!(matches!(
            crate::impls::resolve_impl_checked(
                &db,
                &crate::impls::interned_ty(&loop_int),
                &baml_type::interned::InferInterface::from_constraint(&cyclic_iface),
            ),
            crate::impls::ImplResolution::Exhausted
        ));
    }
}
