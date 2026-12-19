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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplData<'db> {
    pub interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    pub interface_args: Box<[Ty]>,
    pub for_ty_pattern: Ty,
    pub generic_params: Vec<(ParamTy, Vec<baml_type::Interface>)>,
    pub diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
    pub methods: Vec<baml_compiler2_hir::loc::FunctionLoc<'db>>,
    pub associated_types: Vec<(Name, Ty)>,
    pub field_links: Vec<(Name, Name)>,
    pub origin: InterfaceImplOrigin,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for ImplData<'_> {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImplDiagnosticLocation {
    InterfaceTarget,
    ForTarget,
    Bound,
    Method(Name),
    InterfaceFieldLink(Name),
    ClassFieldLink(Name),
    AssociatedBinding(Name),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplDataSourceMap {
    pub impl_span: Span,
    pub interface_target_span: Span,
    pub for_target_span: Option<Span>,
    pub method_spans: HashMap<Name, Vec<Span>>,
    pub interface_field_link_spans: HashMap<Name, Vec<Span>>,
    pub class_field_link_spans: HashMap<Name, Vec<Span>>,
    pub associated_binding_spans: HashMap<Name, Vec<Span>>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub enum ImplDataError {
    InterfaceUnresolved {
        diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
    },
    Malformed,
    CyclicHeader,
}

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
            Ty::Error | Ty::Unknown => {}
            other => diags.push(TirTypeError::GenericBoundNotInterface { bound: other }),
        }
    }
    ifaces
}

fn impl_data_cycle_result<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Result<ImplData<'db>, ImplDataError> {
    Err(ImplDataError::CyclicHeader)
}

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

    let (for_target, generics) = (&block.for_target, &block.generics);
    let names: Vec<Name> = generics.iter().map(|g| g.name.clone()).collect();
    let generic_param_names = crate::lower::impl_frame(db, impl_loc);
    let mut bound_diags = Vec::new();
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
            _ => InterfaceImplOrigin::OutOfBody,
        },
    };
    let for_ty_pattern = for_ty;

    let mut interface_target_diags = Vec::new();
    let bounds = generic_params.iter().cloned().collect();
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

    let mut conformance_diags: Vec<(TirTypeError, ImplDiagnosticLocation)> = Vec::new();
    if let Some(iface_qtn) = interface_loc_qtn(db, iface_loc) {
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
        if let InterfaceImplOrigin::InBodyClass { class_qtn } = &origin
            && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
            && (!block.field_links.is_empty() || !iface_data.fields.is_empty())
        {
            let class_fields = crate::lower::resolve_class_fields(db, class);
            let is_iface_field =
                |name: &Name| iface_data.fields.iter().any(|fld| fld.name == *name);
            let is_class_field = |name: &Name| class_fields.iter().any(|(n, _, _)| n == name);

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

        let is_assoc = |name: &Name| iface_data.associated_types.iter().any(|a| a.name == *name);
        for (idx, binding) in block.associated_type_bindings.iter().enumerate() {
            if block.associated_type_bindings[..idx]
                .iter()
                .any(|b| b.name == binding.name)
            {
                continue;
            }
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
        for assoc in &iface_data.associated_types {
            if assoc.default.is_none()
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
    let (impl_range, for_target_span) = match block.origin {
        baml_compiler2_ast::ImplOrigin::InBody => (interface_target_range, None),
        baml_compiler2_ast::ImplOrigin::OutOfBody => (
            spans.span,
            Some(Span::new(file_id, spans.type_refs.span(block.for_target))),
        ),
    };
    let mut method_spans: HashMap<Name, Vec<Span>> = HashMap::new();
    for &func_loc in &block.methods {
        method_spans
            .entry(function_data(db, func_loc).name.clone())
            .or_default()
            .push(Span::new(file_id, function_source_map(db, func_loc).span));
    }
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

#[derive(Debug, Clone, Copy)]
enum SigTypeRef {
    Id(baml_compiler2_hir::type_ref::TypeRefId),
    SelfReceiver,
    Missing,
}

struct InterfaceMethodParam {
    name: Name,
    ty: SigTypeRef,
}

pub(crate) struct InterfaceMethodSpec<'db> {
    sig_refs: &'db baml_compiler2_hir::type_ref::TypeRefStore,
    bound_refs: &'db baml_compiler2_hir::type_ref::TypeRefStore,
    args: Vec<InterfaceMethodParam>,
    kwargs: Vec<InterfaceMethodParam>,
    return_type: SigTypeRef,
    throws: SigTypeRef,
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

    pub(crate) fn to_function_ty(
        &self,
        scope: &LowerScope<'_, '_>,
        diags: &mut Vec<TirTypeError>,
    ) -> Ty {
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

enum OrphanOutcome {
    Ok,
    UncoveredParam(Name),
    NoLocalType,
}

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
    let mut substitution = bindings.clone();
    substitution.insert(self_param.clone(), receiver.clone());
    substitute_ty(&lowered, &substitution)
}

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
        Err(ImplDataError::CyclicHeader) => {
            return vec![(
                TirTypeError::CyclicImplHeader,
                ImplDiagnosticLocation::ForTarget,
            )];
        }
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
                diags.extend(orphan_violation(
                    current_package,
                    &interface.name,
                    &for_ty,
                    &interface.generics,
                ));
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
                    let Some((_, class_field_ty, _)) =
                        class_fields.iter().find(|(n, _, _)| n == class_field_name)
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
                    continue;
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

    if !iface_data.fields.is_empty()
        && matches!(data.origin, InterfaceImplOrigin::InBodyClass { .. })
        && let Some(class) = baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc)
    {
        let class_fields = crate::lower::resolve_class_fields(db, class);
        let iface_field_bounds = interface_declared_param_bounds(db, data.interface);
        let iface_bindings =
            baml_type::unify::bind_type_vars(&iface_generic_params, &data.interface_args);
        let self_bound =
            baml_type::Interface::new(iface_qtn.clone(), data.interface_args.clone(), Box::new([]));
        for iface_field in &iface_data.fields {
            let class_field_name = block
                .field_links
                .iter()
                .find(|fl| fl.interface_field == iface_field.name)
                .map_or(&iface_field.name, |fl| &fl.class_field);
            let Some((_, class_field_ty, _)) = class_fields
                .iter()
                .find(|(name, _, _)| name == class_field_name)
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

    if matches!(data.origin, InterfaceImplOrigin::OutOfBody) {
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
        diags.extend(orphan_violation(
            current_package,
            &iface_qtn,
            &data.for_ty_pattern,
            &data.interface_args,
        ));
    }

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
            continue;
        };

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

    {
        let mut d = Vec::new();
        for &required_ref in &iface_data.requires {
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
            let required = baml_type::normalize::normalize(&required, &ctx);
            let Ty::Interface(qtn, generics, assoc) = &required else {
                continue;
            };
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedImpl<'db> {
    pub impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    pub bindings: TypeBindings,
}

const BLANKET_IMPL_BOUND_DEPTH: u32 = 16;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImplLookup<'db> {
    Found(ResolvedImpl<'db>),
    NotFound,
    Exhausted,
}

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

pub fn implements_interface(
    db: &dyn baml_compiler2_hir::Db,
    concrete: &Ty,
    interface: &baml_type::Interface,
    aliases: &HashMap<DeclName, Ty>,
    mut is_subtype: impl FnMut(&Ty, &Ty) -> bool,
) -> bool {
    if interface
        .name
        .is_lang_root_type(lang_roots(db), baml_base::LangPackage::Reflect, "AnyClass")
        || crate::impls::structural_interface(db, &interface.name).is_some()
    {
        return is_subtype(concrete, &interface.to_ty());
    }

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
            let bindings = match match_impl_head(db, data, concrete_ty, requested_iface, aliases) {
                ImplHeadMatch::Matched(bindings) => bindings,
                ImplHeadMatch::Mismatch => continue,
                ImplHeadMatch::Exhausted => {
                    saw_exhausted = true;
                    continue;
                }
            };

            let mut bound_failed = false;
            let mut bound_exhausted = false;
            'bounds: for (name, bounds) in &data.generic_params {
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
class Box<T> { value T }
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
class Box<T> {{ value T }}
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
