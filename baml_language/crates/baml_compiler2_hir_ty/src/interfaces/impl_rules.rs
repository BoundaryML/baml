use std::collections::HashMap;

use baml_base::{Name, Span};
use baml_compiler2_hir::{contributions::Definition, package::lang_roots};
use baml_type::{
    DeclName, ParamTy, Ty,
    normalize::TypeContext,
    pattern_overlap::TypeVarBoundsMap,
    unify::{TypeBindings, substitute_ty},
};
use baml_type_runtime::contains_typevar;

use super::{
    InterfaceImplOrigin, LowerScope, PatternMatchResult, interface_declared_param_bounds,
    lower_interface_associated_bindings, lower_ref_in, lower_ref_in_at, match_ty_patterns,
    match_ty_patterns_checked, normalized_arg_implements_bound, resolve_ref_to_interface,
};
use crate::{diagnostics::TirTypeError, impls::package_impl_locs, lower::qualify_def};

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
    pub interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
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

/// The qualified name of a resolved interface loc (head identity for building a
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

    // Resolve the interface head to its loc *after* lowering, so a bad interface
    // target still surfaces its diagnostics.
    let Some(iface_loc) =
        resolve_ref_to_interface(db, &block.type_refs, block.interface_target, pkg_items, ns)
    else {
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
    let iface_data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);

    let mut assoc_diags = Vec::new();
    // The impl's own generic bounds, so a `T.member` projection in a binding value
    // (`type Item = T.Elem`) resolves through the impl generic's declared bound.
    let impl_bounds: TypeVarBoundsMap = generic_params.iter().cloned().collect();
    let associated_types = lower_interface_associated_bindings(
        db,
        iface_loc,
        iface_data,
        &interface_args,
        &for_ty_pattern,
        &block.type_refs,
        &block.associated_type_bindings,
        pkg_items,
        ns,
        &generic_param_names,
        &impl_bounds,
        &mut assoc_diags,
    );

    // Conformance, computed alongside lowering: E0126/E0113/E0115 plus field-link
    // and associated-binding hygiene. (Signature conformance is phase 5.)
    let mut conformance_diags: Vec<(TirTypeError, ImplDiagnosticLocation)> = Vec::new();
    if let Some(iface_qtn) = interface_loc_qtn(db, iface_loc) {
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
            && (iface_data.in_class_only || !iface_data.fields.is_empty())
        {
            conformance_diags.push((
                TirTypeError::OutOfBodyImplementsInClassOnlyInterface {
                    interface: iface_qtn.clone(),
                    in_class_only: iface_data.in_class_only,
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
        let default_names: Vec<&Name> = iface_data
            .default_methods
            .iter()
            .map(|loc| &function_data(db, *loc).name)
            .collect();
        // E0113: a required method the impl neither provides nor the interface defaults.
        for required in &iface_data.required_methods {
            let provided = override_names.iter().any(|n| **n == required.name)
                || default_names.iter().any(|n| **n == required.name);
            if !provided {
                conformance_diags.push((
                    TirTypeError::MissingInterfaceMethod {
                        interface: iface_qtn.clone(),
                        method: required.name.clone(),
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
            let is_member = iface_data.required_methods.iter().any(|m| m.name == *name)
                || default_names.iter().any(|n| **n == *name);
            if !is_member {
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
            && (!block.field_links.is_empty() || !iface_data.fields.is_empty())
        {
            let class_fields = crate::lower::resolve_class_fields(db, class);
            let is_iface_field =
                |name: &Name| iface_data.fields.iter().any(|fld| fld.name == *name);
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
            for iface_field in &iface_data.fields {
                let linked = block
                    .field_links
                    .iter()
                    .any(|fl| fl.interface_field == iface_field.name);
                if !linked && !is_class_field(&iface_field.name) {
                    conformance_diags.push((
                        TirTypeError::MissingInterfaceField {
                            interface: iface_qtn.clone(),
                            field: iface_field.name.clone(),
                        },
                        ImplDiagnosticLocation::InterfaceTarget,
                    ));
                }
            }
        }

        // Associated-type binding hygiene, name-based.
        let is_assoc = |name: &Name| iface_data.associated_types.iter().any(|a| a.name == *name);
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
        for assoc in &iface_data.associated_types {
            if block.is_default {
                conformance_diags.push((
                    TirTypeError::DefaultImplAbstractAssociatedType {
                        interface: iface_qtn.clone(),
                        name: assoc.name.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            } else if assoc.default.is_none()
                && !block
                    .associated_type_bindings
                    .iter()
                    .any(|b| b.name == assoc.name)
            {
                conformance_diags.push((
                    TirTypeError::MissingImplAssociatedTypeBinding {
                        interface: iface_qtn.clone(),
                        name: assoc.name.clone(),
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
        interface: iface_loc,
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
    use baml_compiler2_hir::item_data::{function_data, impl_block_data, interface_data};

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
        // `ImplData::interface` is source-loc based, so a source impl whose
        // target is a mounted interface cannot enter the declaration-body
        // conformance path below. Its loc-free `impl_facts`, however, already
        // owns the canonical lowered header used by selection/export. Replay
        // the validations that depend only on those SAME facts: this preserves
        // E0138/E0135/E0139 for out-of-body impls and applies the interface's
        // `requires` obligations to both in-body and out-of-body impls. Return
        // after this slice so the source-backed path cannot report anything
        // twice.
        Err(ImplDataError::InterfaceUnresolved { .. }) => {
            use crate::impls::ImplHeaderResolution;

            let out_of_body = block.origin == baml_compiler2_ast::ImplOrigin::OutOfBody;

            let (facts, for_ty, validate_requires) = match crate::impls::impl_facts(db, impl_loc) {
                ImplHeaderResolution::Unresolved => return diags,
                ImplHeaderResolution::Poisoned { unconstrained } => {
                    if out_of_body {
                        for name in unconstrained {
                            diags.push((
                                TirTypeError::UnconstrainedImplTypeParam { name: name.clone() },
                                ImplDiagnosticLocation::Bound,
                            ));
                        }
                    }
                    return diags;
                }
                ImplHeaderResolution::NotImplementor { target, facts } => {
                    if out_of_body {
                        diags.push((
                            TirTypeError::ImplTargetNotConcrete {
                                target: target.clone(),
                            },
                            ImplDiagnosticLocation::ForTarget,
                        ));
                    }
                    (facts, target.clone(), false)
                }
                ImplHeaderResolution::Resolved(facts) => {
                    (facts, facts.for_ty_pattern.to_plain(), true)
                }
            };
            let interface = facts.interface.to_plain();
            // A successful loc-free resolution with no source `InterfaceLoc`
            // should mean exactly a mounted interface. Keep this guard
            // fail-closed if another unresolved source shape is introduced.
            let Some(crate::package_interface::ExportedType::Interface {
                self_param: iface_self_param,
                generic_params: iface_generic_params,
                fields: iface_fields,
                required_methods,
                default_methods,
                ..
            }) = crate::package_interface::mounted_type_row(db, &interface.name)
            else {
                return diags;
            };
            if out_of_body {
                if block.is_default {
                    if interface.name.root() != current_package {
                        diags.push((
                            TirTypeError::DefaultImplOrphan {
                                interface: interface.name.clone(),
                            },
                            ImplDiagnosticLocation::InterfaceTarget,
                        ));
                    }
                } else {
                    diags.extend(orphan_violation(
                        current_package,
                        &interface.name,
                        &for_ty,
                        &interface.generics,
                    ));
                }
            }

            let bounds: TypeVarBoundsMap = facts
                .generic_params
                .iter()
                .map(|(param, bounds)| {
                    (
                        param.clone(),
                        bounds
                            .iter()
                            .map(baml_type::interned::ClosedInterface::to_plain)
                            .collect(),
                    )
                })
                .collect();
            let ctx = crate::facts::Facts::with_bounds(
                db,
                impl_loc.file(db).source_root(db),
                bounds.clone().into_iter().collect(),
            );
            // E0125: mounted interface exports carry their transitive
            // `requires` closure in symbolic form. Realize that closure with
            // this impl's receiver and interface arguments, normalize any
            // `Self.member` projections through the same fact oracle as the
            // source-interface path, then ask the shared membership oracle.
            if validate_requires {
                for required in crate::impls::direct_requires_closure_plain(
                    db,
                    &interface,
                    &for_ty,
                    crate::impls::REQUIRES_CLOSURE_FUEL,
                ) {
                    let required_ty = baml_type::normalize::normalize(&required.to_ty(), &ctx);
                    if baml_type::contains_error(&required_ty) {
                        continue;
                    }
                    let Some(required) = required_ty.as_interface() else {
                        continue;
                    };
                    let concrete = crate::impls::interned_ty(&for_ty);
                    let required_interned =
                        baml_type::interned::InferInterface::from_constraint(&required);
                    if !crate::impls::implements_interface(db, &concrete, &required_interned) {
                        diags.push((
                            TirTypeError::MissingRequiredInterface {
                                interface: interface.name.clone(),
                                required,
                            },
                            ImplDiagnosticLocation::InterfaceTarget,
                        ));
                    }
                }
            }
            // The source-interface path's binding-bound check, here over the
            // header's realized bindings and the exported row's bound.
            let realized_pins: Vec<(Name, baml_type::Ty)> = facts
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), ty.to_plain()))
                .collect();
            diags.extend(associated_binding_violations(
                &ctx,
                &block.associated_type_bindings,
                &interface.name,
                &interface.generics,
                &realized_pins,
            ));

            // E0116: field-type conformance (in-body impls of mounted interfaces).
            if !iface_fields.is_empty()
                && !out_of_body
                && let Some(class) =
                    baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
            {
                let class_fields = crate::lower::resolve_class_fields(db, class);
                let mut field_bindings =
                    baml_type::unify::bind_type_vars(iface_generic_params, &interface.generics);
                field_bindings.insert(iface_self_param.clone(), for_ty.clone());
                for (iface_field_name, iface_field_ty, _) in iface_fields {
                    let class_field_name = block
                        .field_links
                        .iter()
                        .find(|l| l.interface_field == *iface_field_name)
                        .map_or(iface_field_name, |l| &l.class_field);
                    let Some((_, class_field_ty)) =
                        class_fields.iter().find(|(n, _)| n == class_field_name)
                    else {
                        continue;
                    };
                    let declared = baml_type::normalize::normalize(
                        &substitute_ty(iface_field_ty, &field_bindings),
                        &ctx,
                    );
                    if !baml_type::normalize::equivalent(&declared, class_field_ty, &ctx) {
                        diags.push((
                            TirTypeError::InterfaceFieldTypeMismatch {
                                interface: interface.name.clone(),
                                field: iface_field_name.clone(),
                                expected: declared,
                                got: class_field_ty.clone(),
                            },
                            ImplDiagnosticLocation::InterfaceTarget,
                        ));
                    }
                }
            }

            // E0120 / E0153: method signature & generic-bound conformance against
            // the mounted interface's exported method signatures.
            let impl_generic_names: Vec<ParamTy> = facts
                .generic_params
                .iter()
                .map(|(n, _)| n.clone())
                .collect();
            let mut iface_bindings =
                baml_type::unify::bind_type_vars(iface_generic_params, &interface.generics);
            iface_bindings.insert(iface_self_param.clone(), for_ty.clone());
            let self_bound = baml_type::Interface::new(
                interface.name.clone(),
                interface.generics.clone(),
                Box::new([]),
            );
            let check = OverrideCheck {
                db,
                ctx: &ctx,
                pkg_items: baml_compiler2_hir::package::package_items(db, pkg_id),
                namespace: &pkg_info.namespace_path,
                impl_generic_names: &impl_generic_names,
                self_param: iface_self_param,
                bounds: &bounds,
                self_bound: &self_bound,
                for_ty: &for_ty,
                interface: &interface.name,
            };
            for &method_loc in &block.methods {
                let method_name = function_data(db, method_loc).name.clone();
                let Some(exported_method) = required_methods
                    .iter()
                    .chain(default_methods.iter())
                    .find(|m| m.name == method_name)
                else {
                    continue; // unknown member → E0115
                };
                let raw_iface_fn = Ty::Function {
                    params: exported_method.params.clone().into(),
                    ret: Box::new(exported_method.return_type.clone()),
                    throws: Box::new(exported_method.callable_throws.clone()),
                };
                check.check(
                    &mut diags,
                    method_loc,
                    &exported_method.generic_params,
                    &iface_bindings,
                    |bindings| {
                        baml_type::normalize::normalize(
                            &substitute_ty(&raw_iface_fn, bindings),
                            &ctx,
                        )
                    },
                    &exported_method.generic_param_bounds,
                );
            }
            return diags;
        }
        Err(ImplDataError::Malformed) => return diags,
    };
    let Some(iface_qtn) = interface_loc_qtn(db, data.interface) else {
        return diags;
    };

    // The canonical algebra context: hir_ty's fact oracle carrying the impl's
    // own param env (TIR's `GlobalTypeContext` role).
    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_id);
    let aliases = super::package_resolved_aliases(db, pkg_id);
    let bounds: TypeVarBoundsMap = data.generic_params.iter().cloned().collect();
    let ctx = crate::facts::Facts::with_bounds(
        db,
        impl_loc.file(db).source_root(db),
        bounds.clone().into_iter().collect(),
    );

    let iface_data = interface_data(db, data.interface);
    let iface_self_param = super::interface_self_param(db, data.interface);
    let iface_generic_params = crate::lower::interface_declared_params(db, data.interface);
    let iface_pkg_info =
        baml_compiler2_hir::file_package::file_package(db, data.interface.file(db));
    let iface_pkg_items = baml_compiler2_hir::package::package_items(db, iface_pkg_info.root);

    // ── E0116: field-type conformance (in-body impls). ──
    if !iface_data.fields.is_empty()
        && matches!(data.origin, InterfaceImplOrigin::InBodyClass { .. })
        && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
    {
        let class_fields = crate::lower::resolve_class_fields(db, class);
        let iface_field_bounds = interface_declared_param_bounds(db, data.interface);
        // Realize the interface's declared field types at the impl's interface args.
        let iface_bindings =
            baml_type::unify::bind_type_vars(&iface_generic_params, &data.interface_args);
        // A field type may name `Self.Item`; realize it symbolically and
        // substitute `Self -> for-type` last.
        let self_bound =
            baml_type::Interface::new(iface_qtn.clone(), data.interface_args.clone(), Box::new([]));
        for iface_field in &iface_data.fields {
            // The satisfying class field: explicit link, else same name. Absent → E0124.
            let class_field_name = block
                .field_links
                .iter()
                .find(|fl| fl.interface_field == iface_field.name)
                .map_or(&iface_field.name, |fl| &fl.class_field);
            let Some((_, class_field_ty)) = class_fields
                .iter()
                .find(|(name, _)| name == class_field_name)
            else {
                continue;
            };
            let mut lower_diags = Vec::new();
            let declared = realize_with_symbolic_self(
                db,
                iface_pkg_items,
                &iface_pkg_info.namespace_path,
                &iface_generic_params,
                &iface_self_param,
                &iface_field_bounds,
                &self_bound,
                &data.for_ty_pattern,
                &iface_bindings,
                |scope| {
                    lower_ref_in(
                        scope,
                        &iface_data.type_refs,
                        iface_field.type_ref,
                        &mut lower_diags,
                    )
                },
            );
            // Field types are invariant — the class field must be the same type.
            if !baml_type::normalize::equivalent(&declared, class_field_ty, &ctx) {
                diags.push((
                    TirTypeError::InterfaceFieldTypeMismatch {
                        interface: iface_qtn.clone(),
                        field: iface_field.name.clone(),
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
    let for_ty = data.for_ty_pattern.clone();
    let impl_generic_names: Vec<ParamTy> =
        data.generic_params.iter().map(|(n, _)| n.clone()).collect();
    let iface_bindings =
        baml_type::unify::bind_type_vars(&iface_generic_params, &data.interface_args);
    let iface_bounds = interface_declared_param_bounds(db, data.interface);
    let self_bound =
        baml_type::Interface::new(iface_qtn.clone(), data.interface_args.clone(), Box::new([]));
    let check = OverrideCheck {
        db,
        ctx: &ctx,
        pkg_items,
        namespace: &pkg_info.namespace_path,
        impl_generic_names: &impl_generic_names,
        self_param: &iface_self_param,
        bounds: &bounds,
        self_bound: &self_bound,
        for_ty: &for_ty,
        interface: &iface_qtn,
    };
    for &method_loc in &data.methods {
        let method_name = function_data(db, method_loc).name.clone();

        // The interface method this override targets.
        let iface_spec = if let Some(sig) = iface_data
            .required_methods
            .iter()
            .find(|m| m.name == method_name)
        {
            InterfaceMethodSpec::from_required(iface_data, sig)
        } else if let Some(&default_loc) = iface_data
            .default_methods
            .iter()
            .find(|loc| function_data(db, **loc).name == method_name)
        {
            InterfaceMethodSpec::from_default(db, default_loc)
        } else {
            continue; // unknown member → E0115 (impl_data)
        };

        // The interface method's function type, realized at `interface_args`.
        let iface_scope_generics =
            super::append_params(&iface_generic_params, &iface_spec.generic_param_names());
        let iface_method_bounds = method_generic_bound_interfaces(
            db,
            data.interface.file(db),
            &iface_scope_generics,
            &iface_bounds,
            &iface_spec,
        )
        .into_iter()
        .map(|(_, bounds)| bounds)
        .collect::<Vec<_>>();
        check.check(
            &mut diags,
            method_loc,
            &iface_scope_generics[iface_generic_params.len()..],
            &iface_bindings,
            |bindings| {
                realize_with_symbolic_self(
                    db,
                    iface_pkg_items,
                    &iface_pkg_info.namespace_path,
                    &iface_scope_generics,
                    &iface_self_param,
                    &iface_bounds,
                    &self_bound,
                    &for_ty,
                    bindings,
                    |scope| iface_spec.to_function_ty(scope, &mut Vec::new()),
                )
            },
            &iface_method_bounds,
        );
    }

    // ── E0125: the for-type must implement each interface the implemented one
    // `requires`. ──
    {
        // Diagnostics from re-lowering the clause are dropped on purpose: the
        // interface's own declaration owns them.
        let mut d = Vec::new();
        for &required_ref in &iface_data.requires {
            // A `requires` clause may project `Self.member`; realize it with
            // `Self` bound to the implemented interface and `Self -> for_ty` last.
            let required = realize_with_symbolic_self(
                db,
                iface_pkg_items,
                &iface_pkg_info.namespace_path,
                &iface_generic_params,
                &iface_self_param,
                &iface_bounds,
                &self_bound,
                &for_ty,
                &iface_bindings,
                |scope| {
                    lower_ref_in_at(
                        scope,
                        &iface_data.type_refs,
                        required_ref,
                        crate::lower::TypePosition::ConstraintHead,
                        &mut d,
                    )
                },
            );
            // Reduce any `Self.member` projection in the realized obligation so
            // the associated pins below are concrete.
            let required = baml_type::normalize::normalize(&required, &ctx);
            let Ty::Interface(qtn, generics, assoc) = &required else {
                continue;
            };
            // An ill-formed clause realizes to an obligation carrying the
            // error sentinel — a cascade off an error already reported at the
            // interface declaration.
            if baml_type::contains_error(&required) {
                continue;
            }
            let required_iface = baml_type::Interface {
                name: qtn.clone(),
                generics: generics.clone(),
                associated_types: assoc.clone(),
            };
            if !implements_interface(db, &for_ty, &required_iface, aliases, |a, b| {
                baml_type::normalize::is_subtype(a, b, &ctx)
            }) {
                diags.push((
                    TirTypeError::MissingRequiredInterface {
                        interface: iface_qtn.clone(),
                        required: required_iface,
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
    self_bound: &'a baml_type::Interface,
    for_ty: &'a Ty,
    interface: &'a DeclName,
}

impl<'db> OverrideCheck<'_, 'db> {
    /// Check one override against the interface method it targets: E0120 (its
    /// function type must be a subtype of the interface method's, with the same
    /// generic arity) and E0276 (it may not add a generic bound the interface
    /// method does not declare). `iface_method_params` are the interface
    /// method's own generic params; `iface_fn` realizes its function type and
    /// `iface_method_bounds` are its per-param bound conjunctions, both before
    /// `iface_bindings` plus the method-param pairing are applied.
    fn check(
        &self,
        diags: &mut Vec<(TirTypeError, ImplDiagnosticLocation)>,
        method_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
        iface_method_params: &[ParamTy],
        iface_bindings: &TypeBindings,
        iface_fn: impl FnOnce(&TypeBindings) -> Ty,
        iface_method_bounds: &[Vec<baml_type::Interface>],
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
            self.self_bound,
            self.for_ty,
            &TypeBindings::default(),
            |scope| impl_spec.to_function_ty(scope, &mut Vec::new()),
        );
        if let Ty::Function { throws, .. } = &mut impl_fn {
            **throws = crate::callable::callable_throws(self.db, method_loc).0;
        }

        let method_generic_arity_matches = impl_method_params.len() == iface_method_params.len();
        let mut iface_method_bindings = iface_bindings.clone();
        if method_generic_arity_matches {
            iface_method_bindings.extend(iface_method_params.iter().zip(impl_method_params).map(
                |(iface_param, impl_param)| (iface_param.clone(), Ty::TypeVar(impl_param.clone())),
            ));
        }
        let iface_fn = iface_fn(&iface_method_bindings);
        if !method_generic_arity_matches
            || !baml_type::normalize::is_subtype(&impl_fn, &iface_fn, self.ctx)
        {
            diags.push((
                TirTypeError::InterfaceMethodSignatureMismatch {
                    interface: self.interface.clone(),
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
            let iface_conjunction: Vec<baml_type::Interface> = iface_method_bounds
                .get(i)
                .into_iter()
                .flatten()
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
                            interface: self.interface.clone(),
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

/// One `implements` block resolved for a specific *realized* `(interface, type)`
/// pair, returned by [`get_implements_block`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedImpl<'db> {
    /// The unique impl block — coherence guarantees at most one per realized
    /// `(interface, type)`.
    pub impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    /// The impl's own generic params bound to the realized type arguments.
    pub bindings: TypeBindings,
}

/// Recursion budget for verifying generic bounds: a bounded blanket can itself
/// be satisfied by *another* blanket, so bound-checking re-enters the resolver.
const BLANKET_IMPL_BOUND_DEPTH: u32 = 16;

/// Whether `ty` is a concrete receiver — a value whose runtime type pins a
/// single static impl. A bare blanket `implement<T> I for T` applies ONLY to
/// these.
fn is_concrete_receiver(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::Class(..)
            | Ty::Enum(..)
            | Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Uint8Array
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Future(..)
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst
    )
}

/// Substitute an interface bound's own generics + associated types through
/// `bindings` — a bound may reference sibling impl params.
pub fn substitute_interface(
    iface: &baml_type::Interface,
    bindings: &TypeBindings,
) -> baml_type::Interface {
    baml_type::Interface {
        name: iface.name.clone(),
        generics: iface
            .generics
            .iter()
            .map(|g| substitute_ty(g, bindings))
            .collect(),
        associated_types: iface
            .associated_types
            .iter()
            .map(|(name, ty)| (name.clone(), substitute_ty(ty, bindings)))
            .collect(),
    }
}

/// Three-valued outcome of looking up an `implements` block for a realized
/// `(interface, concrete implementor)` pair.
///
/// Distinguishes a proved absence (`NotFound`) from alias-expansion exhaustion
/// (`Exhausted`) so coherence checks never refute an overlap on an exhausted
/// match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImplLookup<'db> {
    /// A unique matching `implements` block was found.
    Found(ResolvedImpl<'db>),
    /// Every candidate `implements` block was provably refuted.
    NotFound,
    /// At least one candidate could neither be matched nor refuted because
    /// alias expansion or blanket-bound recursion hit its limit.
    Exhausted,
}

/// Three-valued [`get_implements_block`] distinguishing proved non-existence
/// from alias-expansion exhaustion.
pub fn lookup_implements_block<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    concrete_ty: &Ty,
    requested_iface: &baml_type::Interface,
    aliases: &dyn baml_type::unify::AliasMap,
) -> ImplLookup<'db> {
    lookup_implements_block_within_depth(
        db,
        pkg_id,
        concrete_ty,
        requested_iface,
        aliases,
        BLANKET_IMPL_BOUND_DEPTH,
    )
}

/// The unique `implements` block by which a fully *realized* concrete type
/// implements a fully *realized* interface — the canonical
/// `(interface, concrete implementor)` → impl lookup.
pub fn get_implements_block<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    concrete_ty: &Ty,
    requested_iface: &baml_type::Interface,
    aliases: &dyn baml_type::unify::AliasMap,
) -> Option<ResolvedImpl<'db>> {
    match lookup_implements_block(db, pkg_id, concrete_ty, requested_iface, aliases) {
        ImplLookup::Found(resolved) => Some(resolved),
        ImplLookup::NotFound | ImplLookup::Exhausted => None,
    }
}

/// Collect the package of every qualified type name occurring in `ty`.
fn collect_ty_packages(ty: &Ty, out: &mut Vec<baml_base::SourceRoot>) {
    let push = |qtn: &DeclName, out: &mut Vec<baml_base::SourceRoot>| {
        if !out.contains(&qtn.root()) {
            out.push(qtn.root());
        }
    };
    match ty {
        Ty::Class(qtn, args) | Ty::GenericTypeAlias(qtn, args) => {
            push(qtn, out);
            for a in args {
                collect_ty_packages(a, out);
            }
        }
        Ty::Interface(qtn, args, assoc) => {
            push(qtn, out);
            for a in args {
                collect_ty_packages(a, out);
            }
            for (_, t) in assoc {
                collect_ty_packages(t, out);
            }
        }
        Ty::Enum(qtn) | Ty::EnumVariant(qtn, _) | Ty::TypeAlias(qtn) => push(qtn, out),
        Ty::List(inner) => {
            collect_ty_packages(inner, out);
        }
        Ty::Map { key, value, .. } | Ty::Future(key, value) => {
            collect_ty_packages(key, out);
            collect_ty_packages(value, out);
        }
        Ty::Union(members) | Ty::Tuple(members) => {
            for m in members {
                collect_ty_packages(m, out);
            }
        }
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => {
            for p in params {
                collect_ty_packages(&p.ty, out);
            }
            collect_ty_packages(ret, out);
            collect_ty_packages(throws, out);
        }
        Ty::AssociatedTypeProjection {
            base, interface, ..
        } => {
            collect_ty_packages(base, out);
            collect_interface_packages(interface, out);
        }
        // No qualified name: primitives, literals, type variables, sentinels.
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Uint8Array
        | Ty::Literal(..)
        | Ty::TypeVar(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst
        | Ty::Unknown
        | Ty::Never
        | Ty::Error => {}
    }
}

/// [`collect_ty_packages`] for an interface constraint.
fn collect_interface_packages(iface: &baml_type::Interface, out: &mut Vec<baml_base::SourceRoot>) {
    if !out.contains(&iface.name.root()) {
        out.push(iface.name.root());
    }
    for g in &iface.generics {
        collect_ty_packages(g, out);
    }
    for (_, t) in &iface.associated_types {
        collect_ty_packages(t, out);
    }
}

/// Universal (∀) interface membership — the single seam every membership
/// consumer calls. True iff EVERY realized instantiation of `concrete`
/// implements `interface`. FROZEN CONTRACT: callers depend only on this
/// signature.
pub fn implements_interface(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &baml_type::Interface,
    aliases: &HashMap<DeclName, Ty>,
    mut is_subtype: impl FnMut(&Ty, &Ty) -> bool,
) -> bool {
    // Derived capabilities have no source impl block to find. The normalizer
    // proves their membership using the caller's parameter environment.
    if interface
        .name
        .is_lang_root_type(lang_roots(db), baml_base::LangPackage::Reflect, "AnyClass")
        || crate::impls::is_compare_interface(db, &interface.name)
        || (interface.generics.is_empty()
            && interface.associated_types.is_empty()
            && crate::impls::interface_default_impl(db, &interface.name).is_some())
    {
        return is_subtype(concrete, &interface.to_ty());
    }

    // The orphan rule keeps a legal impl of `(concrete, interface)` in the
    // package of some type that *appears in the query*.
    let mut roots = Vec::new();
    collect_ty_packages(concrete, &mut roots);
    collect_interface_packages(interface, &mut roots);

    let realized = baml_type::RealizedTy::try_from(concrete).is_ok()
        && baml_type::RealizedTy::try_from(&interface.to_ty()).is_ok();
    for pkg_id in roots {
        let found = if realized {
            get_implements_block(db, pkg_id, concrete, interface, aliases).is_some()
        } else {
            type_implements_interface(db, pkg_id, concrete, interface, aliases, &mut is_subtype)
        };
        if found {
            return true;
        }
    }
    false
}

/// Symbolic universal membership — the type-var-bearing backend of
/// [`implements_interface`].
pub fn type_implements_interface(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    concrete: &Ty,
    interface: &baml_type::Interface,
    aliases: &HashMap<DeclName, Ty>,
    mut is_subtype: impl FnMut(&Ty, &Ty) -> bool,
) -> bool {
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        for &impl_loc in package_impl_locs(db, pkg) {
            let Ok(data) = impl_data(db, impl_loc).as_ref() else {
                continue;
            };
            let ImplHeadMatch::Matched(bindings) =
                match_impl_head(db, data, concrete, interface, aliases)
            else {
                continue;
            };
            if impl_bounds_hold_symbolic(data, &bindings, &mut is_subtype) {
                return true;
            }
        }
    }
    false
}

/// [`lookup_implements_block`] with an explicit recursion budget.
fn lookup_implements_block_within_depth<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    concrete_ty: &Ty,
    requested_iface: &baml_type::Interface,
    aliases: &dyn baml_type::unify::AliasMap,
    depth: u32,
) -> ImplLookup<'db> {
    debug_assert!(
        !contains_typevar(concrete_ty)
            && requested_iface
                .generics
                .iter()
                .all(|arg| !contains_typevar(arg))
            && requested_iface
                .associated_types
                .iter()
                .all(|(_, ty)| !contains_typevar(ty)),
        "get_implements_block requires a fully-realized (interface, type); an unrealized \
         receiver dispatches dynamically via a runtime virtual call, never here"
    );

    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));

    let mut saw_exhausted = false;
    for pkg in packages {
        for &impl_loc in package_impl_locs(db, pkg) {
            let Ok(data) = impl_data(db, impl_loc).as_ref() else {
                continue;
            };
            // Structural match: exact interface head, the bare-blanket guard,
            // joint for-type + interface-arg unification, and associated pins.
            let bindings = match match_impl_head(db, data, concrete_ty, requested_iface, aliases) {
                ImplHeadMatch::Matched(bindings) => bindings,
                ImplHeadMatch::Mismatch => continue,
                ImplHeadMatch::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            };

            // Generic bounds must hold: a bound `T extends I` is satisfied iff
            // the bound type itself implements `I` — possibly via another
            // blanket impl, hence the bounded re-entry.
            let mut bound_failed = false;
            let mut bound_exhausted = false;
            'bounds: for (name, bounds) in &data.generic_params {
                let Some(actual) = bindings.get(name) else {
                    continue;
                };
                for bound in bounds {
                    let bound = substitute_interface(bound, &bindings);
                    // A bound still mentioning an unbound param can't be checked
                    // statically here; treat it as vacuously satisfied.
                    if bound.generics.iter().any(contains_typevar)
                        || bound
                            .associated_types
                            .iter()
                            .any(|(_, ty)| contains_typevar(ty))
                    {
                        continue;
                    }
                    if depth == 0 {
                        bound_exhausted = true;
                        continue;
                    }
                    match lookup_implements_block_within_depth(
                        db,
                        pkg_id,
                        actual,
                        &bound,
                        aliases,
                        depth - 1,
                    ) {
                        ImplLookup::Found(_) => {}
                        ImplLookup::NotFound => {
                            bound_failed = true;
                            break 'bounds;
                        }
                        ImplLookup::Exhausted => {
                            bound_exhausted = true;
                        }
                    }
                }
            }
            if bound_failed {
                continue;
            }
            if bound_exhausted {
                saw_exhausted = true;
                continue;
            }

            // Unique by coherence — the first full match is the only match.
            return ImplLookup::Found(ResolvedImpl { impl_loc, bindings });
        }
    }
    if saw_exhausted {
        ImplLookup::Exhausted
    } else {
        ImplLookup::NotFound
    }
}

enum ImplHeadMatch {
    Matched(TypeBindings),
    Mismatch,
    Exhausted,
}

/// Structurally match one impl against a requested `(concrete, interface)`.
/// Declared generic *bounds* are NOT checked here.
fn match_impl_head<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    data: &ImplData<'db>,
    concrete: &Ty,
    requested_iface: &baml_type::Interface,
    aliases: &dyn baml_type::unify::AliasMap,
) -> ImplHeadMatch {
    if interface_loc_qtn(db, data.interface).as_ref() != Some(&requested_iface.name)
        || data.interface_args.len() != requested_iface.generics.len()
    {
        return ImplHeadMatch::Mismatch;
    }
    let alias_ctx = baml_type::unify::AliasEquivCtx {
        aliases,
        lang: lang_roots(db),
        tuple_elements: baml_type::unify::TupleElements::StopAtDisjoint,
    };
    let param_names: Vec<ParamTy> = data
        .generic_params
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    let mut steps = super::MAX_ALIAS_STEPS;
    let Some(for_ty_pattern) =
        super::expand_alias_head_for_match(&data.for_ty_pattern, &alias_ctx, &mut steps)
    else {
        return ImplHeadMatch::Exhausted;
    };
    let Some(concrete) = super::expand_alias_head_for_match(concrete, &alias_ctx, &mut steps)
    else {
        return ImplHeadMatch::Exhausted;
    };
    if let Ty::TypeVar(name) = for_ty_pattern.as_ref()
        && param_names.contains(name)
        && !is_concrete_receiver(concrete.as_ref())
    {
        return ImplHeadMatch::Mismatch;
    }
    let mut pairs: Vec<(&Ty, &Ty)> = Vec::with_capacity(1 + requested_iface.generics.len());
    pairs.push((for_ty_pattern.as_ref(), concrete.as_ref()));
    pairs.extend(data.interface_args.iter().zip(&requested_iface.generics));
    let bindings = match match_ty_patterns_checked(&pairs, &param_names, &alias_ctx) {
        PatternMatchResult::Matched(bindings) => bindings,
        PatternMatchResult::Mismatch => return ImplHeadMatch::Mismatch,
        PatternMatchResult::Exhausted => return ImplHeadMatch::Exhausted,
    };

    let associated_types_agree =
        requested_iface
            .associated_types
            .iter()
            .all(|(name, requested_ty)| {
                match data.associated_types.iter().find(|(n, _)| n == name) {
                    Some((_, impl_ty)) => {
                        alias_ctx.equivalent(&substitute_ty(impl_ty, &bindings), requested_ty)
                    }
                    None => true,
                }
            });
    if associated_types_agree {
        ImplHeadMatch::Matched(bindings)
    } else {
        ImplHeadMatch::Mismatch
    }
}

/// Whether every declared bound the match *pinned* holds, discharged through
/// `is_subtype`. A param the match left free, or a bound still mentioning a
/// free param, is deferred.
fn impl_bounds_hold_symbolic(
    data: &ImplData<'_>,
    bindings: &TypeBindings,
    is_subtype: &mut impl FnMut(&Ty, &Ty) -> bool,
) -> bool {
    data.generic_params.iter().all(|(name, bounds)| {
        let Some(actual) = bindings.get(name) else {
            return true;
        };
        bounds.iter().all(|bound| {
            let bound = substitute_interface(bound, bindings);
            if bound.generics.iter().any(contains_typevar)
                || bound
                    .associated_types
                    .iter()
                    .any(|(_, ty)| contains_typevar(ty))
            {
                return true;
            }
            is_subtype(actual, &bound.to_ty())
        })
    })
}

/// When `concrete` *almost* implements the interface `requested` via some impl
/// block — the implementor shape matches but a concrete generic bound fails —
/// return the first failing `(param, required_bound_as_ty, actual_arg)`.
/// Diagnostic-only.
pub fn first_failing_impl_bound(
    db: &dyn baml_compiler2_hir::Db,
    pkg_id: baml_base::SourceRoot,
    concrete: &Ty,
    requested: &Ty,
    aliases: &HashMap<DeclName, Ty>,
    mut is_subtype: impl FnMut(&Ty, &Ty) -> bool,
) -> Option<(Name, Ty, Ty)> {
    let Ty::Interface(requested_qtn, requested_args, _) = requested else {
        return None;
    };
    let mut packages = vec![pkg_id];
    packages.extend(baml_compiler2_hir::package::package_dependency_closure(
        db, pkg_id,
    ));
    for pkg in packages {
        for &impl_loc in package_impl_locs(db, pkg) {
            let Ok(data) = impl_data(db, impl_loc).as_ref() else {
                continue;
            };
            // Only an impl of the requested interface can "almost" satisfy it.
            if interface_loc_qtn(db, data.interface).as_ref() != Some(requested_qtn) {
                continue;
            }
            let param_names: Vec<ParamTy> = data
                .generic_params
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            let mut pairs: Vec<(&Ty, &Ty)> = vec![(&data.for_ty_pattern, concrete)];
            if data.interface_args.len() == requested_args.len() {
                pairs.extend(data.interface_args.iter().zip(requested_args));
            }
            let Some(bindings) = match_ty_patterns(
                &pairs,
                &param_names,
                &baml_type::unify::AliasEquivCtx {
                    aliases,
                    lang: lang_roots(db),
                    tuple_elements: baml_type::unify::TupleElements::StopAtDisjoint,
                },
            ) else {
                continue;
            };
            for (name, bounds) in &data.generic_params {
                let Some(actual) = bindings.get(name) else {
                    continue;
                };
                for bound in bounds {
                    let bound = substitute_interface(bound, &bindings);
                    if bound.generics.iter().any(contains_typevar)
                        || bound
                            .associated_types
                            .iter()
                            .any(|(_, ty)| contains_typevar(ty))
                    {
                        continue;
                    }
                    let bound_ty = bound.to_ty();
                    if !is_subtype(actual, &bound_ty) {
                        return Some((name.name().clone(), bound_ty, actual.clone()));
                    }
                }
            }
        }
    }
    None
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
    fn collect_ty_packages_covers_head_and_nested_covered_args() {
        let ty = Ty::Class(
            qtn("user", "Box"),
            Box::new([Ty::Enum(qtn("dep", "Meters"))]),
        );
        let mut out = Vec::new();
        collect_ty_packages(&ty, &mut out);
        assert!(
            out.contains(&crate::test_heads::root("user")),
            "for-type head package, got {out:?}"
        );
        assert!(
            out.contains(&crate::test_heads::root("dep")),
            "nested covered-arg package, got {out:?}"
        );
    }

    #[test]
    fn collect_interface_packages_covers_head_args_and_pins() {
        let iface = baml_type::Interface::new(
            qtn("ifacepkg", "Conv"),
            Box::new([Ty::Class(qtn("argpkg", "Meters"), Box::new([]))]),
            Box::new([(Name::new("Out"), Ty::Enum(qtn("pinpkg", "Unit")))]),
        );
        let mut out = Vec::new();
        collect_interface_packages(&iface, &mut out);
        for pkg in ["ifacepkg", "argpkg", "pinpkg"] {
            assert!(
                out.contains(&crate::test_heads::root(pkg)),
                "missing {pkg}, got {out:?}"
            );
        }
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
implement<T> BadIface for Bad<T> {{}}
implement<T extends BadIface> CyclicMarker for T {{}}
implement CyclicMarker for int {{}}
"#
        );
        let (db, root) = crate::test_heads::make_test_db(&source);
        let violations = crate::coherence::package_coherence_diagnostics(&db, root);
        assert_eq!(
            violations.len(),
            2,
            "expected Wrap^65 definite overlap + Bad<T> exhausted-bound indeterminate overlap, got {violations:?}"
        );
        assert!(!violations[0].indeterminate);
        assert!(violations[1].indeterminate);

        let aliases = crate::interfaces::normalized_alias_map(&db, root);
        let loop_int = Ty::GenericTypeAlias(
            DeclName::in_root(root, Vec::new(), Name::new("Loop")),
            Box::new([Ty::Int]),
        );
        let cyclic_iface = baml_type::Interface::new(
            DeclName::in_root(root, Vec::new(), Name::new("CyclicIface")),
            Box::new([]),
            Box::new([]),
        );
        assert_eq!(
            lookup_implements_block(&db, root, &loop_int, &cyclic_iface, aliases),
            ImplLookup::Exhausted
        );
    }
}
