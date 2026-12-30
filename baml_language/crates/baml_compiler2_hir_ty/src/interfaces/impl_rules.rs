use std::collections::HashMap;

use baml_base::{Name, Span};
use baml_compiler2_hir::{loc::DeclRef, package::lang_roots};
use baml_type::{
    DeclName, ParamTy, Ty,
    interned::InferInterface,
    normalize::TypeContext,
    pattern_overlap::TypeVarBoundsMap,
    unify::{TypeBindings, substitute_ty},
};

use super::{lower_impl_associated_bindings, lower_reporting, normalized_arg_implements_bound};
use crate::{
    callable::{callable_ty, callable_user_generic_params},
    diagnostics::TirTypeError,
    extern_loc::{FunctionRef, InterfaceRef},
    layout,
    lower::TypePosition,
};

/// Fully-resolved data for one `implements` block, keyed by its stable
/// [`ImplLoc`](baml_compiler2_hir::loc::ImplLoc).
///
/// Every impl — in-body or out-of-body — normalizes to the same *free* shape
/// here: an in-body `implements I {…}` inside `class C<T>` resolves exactly as
/// `implement<T> I for C<T>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImplData<'db> {
    /// The implemented interface, wherever it is declared.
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
    /// Interface associated-type bindings supplied by this impl body
    /// (`type Item = int`), resolved.
    pub associated_types: Vec<(Name, Ty)>,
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

/// Why [`impl_data`] could not produce an [`ImplData`].
#[derive(Debug, Clone, PartialEq, Eq, salsa::SalsaValue)]
pub enum ImplDataError {
    /// The implements target does not name an interface. The diagnostics
    /// lowered before the failure ride along so check.rs still surfaces them.
    InterfaceUnresolved {
        diagnostics: Vec<(TirTypeError, ImplDiagnosticLocation)>,
    },
    /// The impl header references its own resolution: **concrete projections in
    /// an impl header are illegal** (the salsa cycle converges here).
    CyclicHeader,
}

/// The names in `names`, each once and in order, with whether it occurs again.
fn distinct_names<'a>(names: impl IntoIterator<Item = &'a Name>) -> Vec<(&'a Name, bool)> {
    let mut distinct: Vec<(&Name, bool)> = Vec::new();
    for name in names {
        match distinct.iter_mut().find(|(known, _)| *known == name) {
            Some((_, repeated)) => *repeated = true,
            None => distinct.push((name, false)),
        }
    }
    distinct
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
    use baml_compiler2_hir::item_data::impl_block_data;

    // The lowering below answers a cycle through this block with an error of
    // its own; the cycle is what to report.
    if matches!(
        crate::impls::impl_facts(db, impl_loc),
        crate::impls::ImplHeaderResolution::Cyclic
    ) {
        return Err(ImplDataError::CyclicHeader);
    }
    let file = impl_loc.file(db);
    let block = impl_block_data(db, impl_loc);

    let mut bound_diags = Vec::new();
    // `implements<T, T> …` — a duplicate impl generic is a declaration error.
    for (idx, generic) in block.generics.iter().enumerate() {
        let name = &generic.name;
        if block.generics[..idx].iter().any(|g| g.name == *name) {
            bound_diags.push(TirTypeError::DuplicateGenericParam { name: name.clone() });
        }
    }
    let frame = crate::lower::impl_frame(db, impl_loc);
    let ctx = crate::lower::lower_ctx_for_file(db, file)
        .with_frame(frame.clone())
        .with_bounds(crate::lower::impl_generic_bounds(db, impl_loc));
    let mut generic_params = Vec::new();
    for (param, generic) in frame.iter().zip(&block.generics) {
        let mut interfaces = Vec::new();
        for &bound in &generic.bounds {
            let lowered = lower_reporting(
                &ctx,
                &block.type_refs,
                bound,
                TypePosition::ConstraintHead,
                &mut bound_diags,
            );
            match lowered {
                // BEP-062: `reflect.AnyFunction` is legal only as a value type; as a
                // bound it is rejected and contributes no constraint.
                Ty::Interface(interface, ..) if is_any_function(db, &interface) => {
                    bound_diags.push(TirTypeError::BuiltinInterfaceNotABound { interface });
                }
                Ty::Interface(name, generics, associated_types) => {
                    interfaces.push(baml_type::Interface {
                        name,
                        generics,
                        associated_types,
                    });
                }
                // Already diagnosed by lowering the bound itself.
                Ty::Error | Ty::Unknown => {}
                // BEP-044 requires bounds to be interfaces (E0142).
                bound => bound_diags.push(TirTypeError::GenericBoundNotInterface { bound }),
            }
        }
        generic_params.push((param.clone(), interfaces));
    }
    let bounds: TypeVarBoundsMap = generic_params.iter().cloned().collect();
    let ctx = ctx.with_bounds(bounds.clone());

    // Both spellings arrive in one shape: an in-body block carries its class's
    // generics and the class as its for-target.
    let mut for_target_diags = Vec::new();
    let for_ty_pattern = lower_reporting(
        &ctx,
        &block.type_refs,
        block.for_target,
        TypePosition::Existential,
        &mut for_target_diags,
    );

    // The target is a constraint head: it pins only its written inline bindings.
    let mut interface_target_diags = Vec::new();
    let lowered_interface = lower_reporting(
        &ctx,
        &block.type_refs,
        block.interface_target,
        TypePosition::ConstraintHead,
        &mut interface_target_diags,
    );
    let tagged = |errors: Vec<TirTypeError>, location: ImplDiagnosticLocation| {
        errors
            .into_iter()
            .map(move |error| (error, location.clone()))
    };
    let resolved = match &lowered_interface {
        Ty::Interface(name, args, _) => layout::interface_ref_of(db, name)
            .map(|interface| (interface, name.clone(), args.clone())),
        _ => None,
    };
    let Some((interface, interface_name, interface_args)) = resolved else {
        let head_diags = match &lowered_interface {
            Ty::Class(qtn, ..) | Ty::Enum(qtn, ..) => vec![TirTypeError::ImplTargetNotInterface {
                name: qtn.name().clone(),
            }],
            _ => interface_target_diags,
        };
        let diagnostics = tagged(head_diags, ImplDiagnosticLocation::InterfaceTarget)
            .chain(tagged(for_target_diags, ImplDiagnosticLocation::ForTarget))
            .chain(tagged(bound_diags, ImplDiagnosticLocation::Bound))
            .collect();
        return Err(ImplDataError::InterfaceUnresolved { diagnostics });
    };

    let decls = layout::interface_assoc_decls(db, interface);
    let mut assoc_diags = Vec::new();
    let associated_types = lower_impl_associated_bindings(
        db,
        impl_loc,
        &decls,
        &interface_name,
        &interface_args,
        &for_ty_pattern,
        &bounds,
        &mut assoc_diags,
    );

    let diagnostics = tagged(
        interface_target_diags,
        ImplDiagnosticLocation::InterfaceTarget,
    )
    .chain(tagged(assoc_diags, ImplDiagnosticLocation::InterfaceTarget))
    .chain(membership_diagnostics(
        db,
        impl_loc,
        interface,
        &interface_name,
        &decls,
    ))
    .chain(tagged(for_target_diags, ImplDiagnosticLocation::ForTarget))
    .chain(tagged(bound_diags, ImplDiagnosticLocation::Bound))
    .collect();

    Ok(ImplData {
        interface,
        interface_args,
        for_ty_pattern,
        generic_params,
        diagnostics,
        associated_types,
    })
}

/// The class whose body `impl_loc` is written in. An `implement I for C` beside
/// `C` is not in its body, though `impl_enclosing_class` answers `C` for it.
fn in_body_class<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Option<baml_compiler2_hir::loc::ClassLoc<'db>> {
    let origin = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc).origin;
    (origin == baml_compiler2_ast::ImplOrigin::InBody)
        .then(|| baml_compiler2_hir::item_data::impl_enclosing_class(db, impl_loc))
        .flatten()
}

fn is_any_function(db: &dyn baml_compiler2_hir::Db, interface: &DeclName) -> bool {
    interface.is_lang_root_type(
        lang_roots(db),
        baml_base::LangPackage::Reflect,
        "AnyFunction",
    )
}

/// What an `implements` block gets wrong by name alone: members it leaves out,
/// names the interface does not declare, and names written twice. Types are
/// [`validate_impl_signatures`]'s part.
fn membership_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
    interface: InterfaceRef<'db>,
    name: &DeclName,
    decls: &layout::InterfaceAssocDecls,
) -> Vec<(TirTypeError, ImplDiagnosticLocation)> {
    use baml_compiler2_hir::item_data::function_data;

    let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
    let class = in_body_class(db, impl_loc);
    let fields = layout::interface_field_names(db, interface);
    let mut diags = Vec::new();

    // BEP-062 (E0153): `reflect.AnyFunction`'s conformance is compiler-derived;
    // a written impl is rejected outright.
    if is_any_function(db, name) {
        diags.push((
            TirTypeError::BuiltinInterfaceNotImplementable {
                interface: name.clone(),
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }
    let in_class_only = layout::interface_in_class_only(db, interface);
    if class.is_none() && (in_class_only || !fields.is_empty()) {
        diags.push((
            TirTypeError::OutOfBodyImplementsInClassOnlyInterface {
                interface: name.clone(),
                in_class_only,
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }
    if let Some(class) = class
        && layout::cleanup_interface_head(db).as_ref() == Some(name)
    {
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        if class_data.rust_type.is_some() {
            diags.push((
                TirTypeError::RustClassImplementsCleanup {
                    class_name: class_data.name.clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        }
    }

    // E0113: a required method the impl neither provides nor the interface defaults.
    let overrides = distinct_names(
        block
            .methods
            .iter()
            .map(|&method| &function_data(db, method).name),
    );
    for required in layout::interface_required_method_names(db, interface) {
        if !overrides.iter().any(|(name, _)| **name == required) {
            diags.push((
                TirTypeError::MissingInterfaceMethod {
                    interface: name.clone(),
                    method: required,
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        }
    }
    // E0115: an override matching no required or default method.
    for (method, _) in overrides {
        if layout::interface_method(db, interface, method).is_none() {
            diags.push((
                TirTypeError::UnknownInterfaceMember {
                    interface: name.clone(),
                    member: method.clone(),
                },
                ImplDiagnosticLocation::Method(method.clone()),
            ));
        }
    }

    // Field-side conformance, in-body class impls only.
    if let Some(class) = class
        && (!block.field_links.is_empty() || !fields.is_empty())
    {
        let class_fields = crate::lower::resolve_class_fields(db, class);
        let is_class_field = |name: &Name| class_fields.iter().any(|(n, _)| n == name);
        let links = &block.field_links;

        // E0130: an interface field linked more than once. E0128: unknown interface field.
        for (field, repeated) in distinct_names(links.iter().map(|link| &link.interface_field)) {
            let location = ImplDiagnosticLocation::InterfaceFieldLink(field.clone());
            if repeated {
                diags.push((
                    TirTypeError::DuplicateInterfaceFieldLink {
                        interface: name.clone(),
                        field: field.clone(),
                    },
                    location.clone(),
                ));
            }
            if !fields.contains(field) {
                diags.push((
                    TirTypeError::UnknownInterfaceFieldLink {
                        interface: name.clone(),
                        field: field.clone(),
                    },
                    location,
                ));
            }
        }
        // E0129: unknown class field, for links whose interface field is valid.
        let class_sides = links
            .iter()
            .filter(|link| fields.contains(&link.interface_field))
            .map(|link| &link.class_field);
        for (field, _) in distinct_names(class_sides) {
            if !is_class_field(field) {
                diags.push((
                    TirTypeError::UnknownClassFieldInInterfaceLink {
                        class: baml_compiler2_hir::item_data::class_data(db, class)
                            .name
                            .clone(),
                        interface: name.clone(),
                        field: field.clone(),
                    },
                    ImplDiagnosticLocation::ClassFieldLink(field.clone()),
                ));
            }
        }
        // E0124: every interface field must be covered by a same-named class
        // field or an explicit link.
        for field in &fields {
            if !links.iter().any(|link| link.interface_field == *field) && !is_class_field(field) {
                diags.push((
                    TirTypeError::MissingInterfaceField {
                        interface: name.clone(),
                        field: field.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
        }
    }

    let bindings = distinct_names(
        block
            .associated_type_bindings
            .iter()
            .map(|binding| &binding.name),
    );
    for &(binding, repeated) in &bindings {
        let location = ImplDiagnosticLocation::AssociatedBinding(binding.clone());
        if repeated {
            diags.push((
                TirTypeError::DuplicateAssociatedTypeBinding {
                    interface: name.clone(),
                    name: binding.clone(),
                },
                location.clone(),
            ));
        }
        if !decls.members.iter().any(|(member, _)| member == binding) {
            diags.push((
                TirTypeError::UnknownAssociatedTypeBinding {
                    interface: name.clone(),
                    name: binding.clone(),
                },
                location,
            ));
        }
    }
    // Missing: an associated type with no default and no binding.
    // BEP-104: `default implements` forbids associated types outright in v1
    // (both abstract and defaulted, since projection/default-impl tables do
    // not synthesize associated-type bindings for universal defaults).
    for (member, default) in &decls.members {
        if block.is_default {
            diags.push((
                TirTypeError::DefaultImplAbstractAssociatedType {
                    interface: name.clone(),
                    name: member.clone(),
                },
                ImplDiagnosticLocation::InterfaceTarget,
            ));
        } else if default.is_none() && !bindings.iter().any(|(binding, _)| *binding == member) {
            diags.push((
                TirTypeError::MissingImplAssociatedTypeBinding {
                    interface: name.clone(),
                    name: member.clone(),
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
        diags.push((
            TirTypeError::AssociatedTypeBindingsOnImplementsTarget {
                interface: name.clone(),
            },
            ImplDiagnosticLocation::InterfaceTarget,
        ));
    }
    diags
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

/// E0139, RFC-2451's "covered" rule (BEP-044): an out-of-body impl of a foreign
/// interface is allowed only if — scanning `[T, args..]` left to right — a type
/// local to `current_package` appears before any *uncovered* type parameter.
fn orphan_violation(
    current_package: baml_base::SourceRoot,
    interface: &DeclName,
    interface_args: &[Ty],
    for_ty: &Ty,
) -> Option<TirTypeError> {
    if interface.root() == current_package {
        return None;
    }
    let mut uncovered_param = None;
    for input in std::iter::once(for_ty).chain(interface_args) {
        match input {
            Ty::Class(name, ..) | Ty::Enum(name, ..) if name.root() == current_package => {
                return None;
            }
            Ty::TypeVar(param) => {
                uncovered_param = Some(param.name().clone());
                break;
            }
            _ => {}
        }
    }
    Some(TirTypeError::ImplViolatesOrphanRule {
        interface: interface.clone(),
        uncovered_param,
    })
}

/// BEP-104 Rule 3: a `default implements` target is the unconditional
/// universal one (`<T> I for T`).
fn default_impl_target_violation(
    interface: &DeclName,
    data: &ImplData<'_>,
) -> Option<(TirTypeError, ImplDiagnosticLocation)> {
    let (reason, location) = match data.generic_params.as_slice() {
        _ if !data.interface_args.is_empty() => (
            "generic interfaces cannot have a `default implements`",
            ImplDiagnosticLocation::InterfaceTarget,
        ),
        [(_, bounds)] if !bounds.is_empty() => (
            "type parameter on `default implements` cannot have `extends` bounds",
            ImplDiagnosticLocation::Bound,
        ),
        [(param, _)] if matches!(&data.for_ty_pattern, Ty::TypeVar(target) if target == param) => {
            return None;
        }
        [_] => (
            "`default implements` target must be the bare type parameter `for T`",
            ImplDiagnosticLocation::ForTarget,
        ),
        _ => (
            "`default implements` must declare a single type parameter `<T>`",
            ImplDiagnosticLocation::ForTarget,
        ),
    };
    Some((
        TirTypeError::InvalidDefaultImplTarget {
            interface: interface.clone(),
            reason: reason.to_string(),
        },
        location,
    ))
}

/// Signature conformance for one `implements` block: that its header may be
/// written, and that field and method *types* match the interface's declared
/// ones. The name-based membership checks live in [`impl_data`].
#[salsa::tracked(returns(ref))]
pub fn validate_impl_signatures<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    impl_loc: baml_compiler2_hir::loc::ImplLoc<'db>,
) -> Vec<(TirTypeError, ImplDiagnosticLocation)> {
    let data = match impl_data(db, impl_loc) {
        Ok(data) => data,
        // A cyclic header can't carry its own diagnostic — re-detect and
        // surface it here so the user's impl doesn't silently vanish.
        Err(ImplDataError::CyclicHeader) => {
            return vec![(
                TirTypeError::CyclicImplHeader,
                ImplDiagnosticLocation::ForTarget,
            )];
        }
        Err(ImplDataError::InterfaceUnresolved { .. }) => return Vec::new(),
    };
    let mut diags = Vec::new();
    let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
    let current_package = impl_loc.file(db).source_root(db);
    let interface = layout::interface_head(db, data.interface);
    let for_ty = &data.for_ty_pattern;
    let ctx = crate::facts::Facts::with_bounds(
        db,
        current_package,
        data.generic_params.iter().cloned().collect(),
    );
    // The interface's declarations are written over its own frame; the impl
    // reads them at its arguments, with the for-type for `Self`.
    let decls = layout::interface_assoc_decls(db, data.interface);
    let mut realization = baml_type::unify::bind_type_vars(&decls.params, &data.interface_args);
    realization.insert(decls.self_param, for_ty.clone());

    if let Some(class) = in_body_class(db, impl_loc) {
        // ── E0116: field-type conformance. ──
        let class_fields = crate::lower::resolve_class_fields(db, class);
        for (index, field) in layout::interface_field_names(db, data.interface)
            .into_iter()
            .enumerate()
        {
            // The satisfying class field: explicit link, else same name. Absent → E0124.
            let class_field = block
                .field_links
                .iter()
                .find(|link| link.interface_field == field)
                .map_or(&field, |link| &link.class_field);
            let Some((_, got)) = class_fields.iter().find(|(name, _)| name == class_field) else {
                continue;
            };
            let Some(declared) = layout::interface_field_ty(db, data.interface, index) else {
                continue;
            };
            let expected = substitute_ty(&declared, &realization);
            // Field types are invariant — the class field must be the same type.
            if !baml_type::normalize::equivalent(&expected, got, &ctx) {
                diags.push((
                    TirTypeError::InterfaceFieldTypeMismatch {
                        interface: interface.clone(),
                        field,
                        expected,
                        got: got.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
        }
    } else {
        // ── Impl-header gates (out-of-body only). ──
        //
        // E0138: the for-target must be a single concrete impl subject.
        // E0135: every declared generic param must be determined by the
        // for-type or interface args. Both come from the header's ONE validity
        // decision (`impl_facts`), which also withholds the facts: an impl
        // rejected here is invisible to every consumer, coherence included.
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
            if interface.root() != current_package {
                diags.push((
                    TirTypeError::DefaultImplOrphan {
                        interface: interface.clone(),
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                ));
            }
            diags.extend(default_impl_target_violation(&interface, data));
        } else {
            diags.extend(
                orphan_violation(current_package, &interface, &data.interface_args, for_ty)
                    .map(|error| (error, ImplDiagnosticLocation::InterfaceTarget)),
            );
        }
    }

    for &method in &block.methods {
        let name = &baml_compiler2_hir::item_data::function_data(db, method).name;
        // An unknown member is E0115 (impl_data).
        if let Some(declared) = layout::interface_method(db, data.interface, name) {
            diags.extend(
                override_violations(
                    db,
                    &ctx,
                    &interface,
                    name,
                    DeclRef::Source(method),
                    declared,
                    &realization,
                )
                .into_iter()
                .map(|error| (error, ImplDiagnosticLocation::Method(name.clone()))),
            );
        }
    }

    // ── E0125: the for-type must implement each interface the implemented one
    // `requires`. Only the direct ones: each of those answers for its own. ──
    let target = InferInterface::from_constraint(&baml_type::Interface::new(
        interface.clone(),
        data.interface_args.clone(),
        Box::new([]),
    ));
    diags.extend(missing_required_interfaces(
        &ctx,
        &interface,
        for_ty,
        crate::impls::direct_requires(db, &target, &crate::impls::interned_ty(for_ty))
            .iter()
            .filter_map(|required| baml_type::Interface::try_from(required).ok()),
    ));

    diags.extend(associated_binding_violations(
        &ctx,
        &block.associated_type_bindings,
        &interface,
        &data.interface_args,
        &data.associated_types,
    ));
    diags
}

/// Check an override against the interface method it targets: E0120 (its
/// function type must be a subtype of the interface method's, with the same
/// generic arity) and E0276 (it may not add a generic bound the interface
/// method does not declare). `realization` maps the interface's own frame to
/// the impl's.
fn override_violations<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    ctx: &crate::facts::Facts<'db>,
    interface: &DeclName,
    name: &Name,
    provided: FunctionRef<'db>,
    declared: FunctionRef<'db>,
    realization: &TypeBindings,
) -> Vec<TirTypeError> {
    let provided_params = callable_user_generic_params(db, provided);
    let declared_params = callable_user_generic_params(db, declared);
    let same_arity = provided_params.len() == declared_params.len();
    // The two methods' own parameters correspond by position.
    let mut realization = realization.clone();
    if same_arity {
        realization.extend(declared_params.iter().zip(&provided_params).map(
            |((declared, _), (provided, _))| (declared.clone(), Ty::TypeVar(provided.clone())),
        ));
    }
    let mut errors = Vec::new();
    let got = open_callback_effects(db, provided);
    let expected = substitute_ty(&open_callback_effects(db, declared), &realization);
    if !same_arity || !baml_type::normalize::is_subtype(&got, &expected, ctx) {
        errors.push(TirTypeError::InterfaceMethodSignatureMismatch {
            interface: interface.clone(),
            method: name.clone(),
            expected,
            got,
        });
    }
    for (index, (param, bounds)) in provided_params.into_iter().enumerate() {
        let declared_bounds: Vec<baml_type::Interface> = declared_params
            .get(index)
            .iter()
            .flat_map(|(_, bounds)| bounds)
            .map(|bound| bound.map_tys(|ty| substitute_ty(ty, &realization)))
            .collect();
        for bound in bounds {
            let entailed = declared_bounds.iter().any(|declared| {
                super::carried_bound_satisfies(ctx, declared, &bound)
                    || ctx.interface_requires(declared, &bound)
            });
            if !entailed {
                errors.push(TirTypeError::InterfaceMethodAddsGenericBound {
                    interface: interface.clone(),
                    method: name.clone(),
                    param: param.name().clone(),
                    bound,
                });
            }
        }
    }
    errors
}

/// `callable`'s function type, with the effect of a callback parameter that
/// writes no `throws` left open: it conforms to whatever the other side writes.
fn open_callback_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
) -> Ty {
    let open: TypeBindings = crate::callable::callable_signature(db, callable)
        .generic_params
        .iter()
        .filter(|param| baml_type::is_synthetic_effect_param(param.name()))
        .map(|param| (param.clone(), Ty::error()))
        .collect();
    substitute_ty(&callable_ty(db, callable), &open)
}

/// E0125: the interfaces among `required` that `for_ty` does not implement
/// under the impl's own bounds (`ctx`).
fn missing_required_interfaces(
    ctx: &crate::facts::Facts<'_>,
    interface: &DeclName,
    for_ty: &Ty,
    required: impl IntoIterator<Item = baml_type::Interface>,
) -> Vec<(TirTypeError, ImplDiagnosticLocation)> {
    let concrete = crate::impls::interned_ty(for_ty);
    required
        .into_iter()
        .filter_map(|required| {
            // Reduces a `Self.member` the clause pins an associated type to.
            let required = baml_type::normalize::normalize(&required.to_ty(), ctx);
            // An ill-formed clause is reported where the interface is declared.
            if baml_type::contains_error(&required) {
                return None;
            }
            let required = required.as_interface()?;
            let holds = crate::impls::meets_bound(
                ctx,
                &concrete,
                &InferInterface::from_constraint(&required),
            ) == crate::impls::BoundCheck::Holds;
            (!holds).then(|| {
                (
                    TirTypeError::MissingRequiredInterface {
                        interface: interface.clone(),
                        required,
                    },
                    ImplDiagnosticLocation::InterfaceTarget,
                )
            })
        })
        .collect()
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
        assert!(
            orphan_violation(
                crate::test_heads::root("me"),
                &qtn("me", "I"),
                &[],
                &local_class("dep", "C")
            )
            .is_none()
        );
    }

    #[test]
    fn orphan_foreign_interface_local_for_type_is_ok() {
        assert!(
            orphan_violation(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &[],
                &local_class("me", "C")
            )
            .is_none()
        );
    }

    #[test]
    fn orphan_foreign_interface_no_local_type_is_violation() {
        assert!(matches!(
            orphan_violation(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &[],
                &local_class("dep", "C")
            ),
            Some(TirTypeError::ImplViolatesOrphanRule {
                uncovered_param: None,
                ..
            })
        ));
    }

    #[test]
    fn orphan_uncovered_param_before_local_type_is_violation() {
        // `implement<T> dep.I<me.C> for T`: the bare param precedes the
        // first local type (RFC-2451's covered rule).
        assert!(matches!(
            orphan_violation(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &[local_class("me", "C")],
                &Ty::type_var("T")
            ),
            Some(TirTypeError::ImplViolatesOrphanRule {
                uncovered_param: Some(_),
                ..
            })
        ));
    }

    #[test]
    fn orphan_local_type_in_interface_args_is_ok() {
        // `implement dep.I<me.C> for int`: the local type may appear in the
        // interface args, not only the for-type.
        assert!(
            orphan_violation(
                crate::test_heads::root("me"),
                &qtn("dep", "I"),
                &[local_class("me", "C")],
                &Ty::int()
            )
            .is_none()
        );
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

        let loop_int = crate::impls::interned_ty(&Ty::GenericTypeAlias(
            DeclName::in_root(root, Vec::new(), Name::new("Loop")),
            Box::new([Ty::Int]),
        ));
        let cyclic_iface = InferInterface::new(
            DeclName::in_root(root, Vec::new(), Name::new("CyclicIface")),
            Box::new([]),
            Box::new([]),
        );
        assert!(matches!(
            crate::impls::resolve_impl_checked(
                &db,
                crate::impls::RigidBounds::Assume,
                &loop_int,
                &cyclic_iface
            ),
            crate::impls::ImplResolution::Exhausted
        ));
    }
}
