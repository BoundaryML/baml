//! Sigil-free human-readable text printer for `.bmeta` ([`BcuMeta`]).
//!
//! Uses plain BAML syntax (`bmeta`, `deps { ... }`, `class`, `enum`,
//! `interface`, `type`, `let`, `fn`, `implements`) with `root.` and
//! dependency-edge prefixes for every nominal head.

use std::{
    borrow::Cow,
    fmt::{self, Write as _},
};

use baml_base::Name;
use baml_type::{
    BuiltinKind, FunctionParamMode, Interface, ParamTy, Ty, TyRenderStrategy, WireName,
    wire::{DepSlot, Dependencies, Digest, EdgePath, Locator},
};

use crate::meta::{
    BcuMeta, ExportedClassBody, ExportedFunction, ExportedImpl, ExportedType, ExportedValue,
    ReExport,
};

/// Format a [`BcuMeta`] into a deterministic, human-readable text string.
pub fn format_bcu_meta(meta: &BcuMeta) -> String {
    let mut out = String::new();
    let _ = fmt_bcu_meta(meta, &mut out);
    out
}

/// Write a deterministic, human-readable text view of `meta` into `f`.
pub fn fmt_bcu_meta(meta: &BcuMeta, f: &mut impl fmt::Write) -> fmt::Result {
    let renderer = WireTyRenderer {
        slots: SlotNames::new(&meta.dependencies),
    };

    write!(f, "bmeta")?;
    if let Some(label) = claimed_label(&meta.claimed) {
        write!(f, " {label}")?;
    }
    writeln!(f, " (compiler {}) {{", meta.compiler_version)?;

    if !meta.dependencies.is_empty() {
        fmt_dependencies(&meta.dependencies, &renderer.slots, f)?;
    }

    for (namespace, items) in &meta.rows.types {
        for (name, exported) in items {
            let item_path = root_item_path(namespace, name);
            fmt_exported_type(exported, &item_path, &renderer, f)?;
        }
    }

    for (namespace, items) in &meta.rows.values {
        for (name, value) in items {
            let item_path = root_item_path(namespace, name);
            fmt_exported_value(value, &item_path, &renderer, f)?;
        }
    }

    for (namespace, items) in &meta.rows.functions {
        for (name, function) in items {
            let item_path = root_item_path(namespace, name);
            write!(f, "  ")?;
            fmt_exported_function(function, &item_path, None, &renderer, f)?;
            writeln!(f)?;
        }
    }

    for imp in &meta.rows.impls {
        fmt_exported_impl(imp, &renderer, f)?;
    }

    for (namespace, items) in &meta.rows.reexports {
        for (name, reexport) in items {
            let item_path = root_item_path(namespace, name);
            match reexport {
                ReExport::Type(target) => {
                    writeln!(f, "  reexport type {item_path} = {}", renderer.qtn(target))?;
                }
                ReExport::Function(target) => {
                    writeln!(f, "  reexport fn {item_path} = {}", renderer.qtn(target))?;
                }
            }
        }
    }

    writeln!(f, "}}")
}

/// The `deps` block both text views print: the edges of the artifact's own
/// package, then each entry as `prelude` or its interface digest, with the
/// edges it was followed out by. An edge is its name and the slot it leads
/// to.
pub(crate) fn fmt_dependencies(
    dependencies: &Dependencies,
    slots: &SlotNames,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    let edges = |slot: DepSlot| -> String {
        dependencies
            .edges_of(slot)
            .iter()
            .map(|edge| format!("{} = {}", edge.name, slots.name(edge.to)))
            .collect::<Vec<_>>()
            .join(", ")
    };
    writeln!(f, "  deps {{")?;
    if !dependencies.own.is_empty() {
        writeln!(f, "    root -> {}", edges(DepSlot::SELF))?;
    }
    for (index, locator) in dependencies.iter().enumerate() {
        let slot = DepSlot::of_dependency_index(index);
        write!(f, "    {} = ", slots.name(slot))?;
        match locator {
            Locator::Prelude(_) => writeln!(f, "prelude")?,
            Locator::Package { digest, edges: out } if out.is_empty() => {
                writeln!(f, "{}", hex_digest(digest))?;
            }
            Locator::Package { digest, .. } => {
                writeln!(f, "{} -> {}", hex_digest(digest), edges(slot))?;
            }
        }
    }
    writeln!(f, "  }}")
}

/// Every slot of a table as its least path spells it from the artifact's own
/// package: the edge names dotted. A slot no edge leads to still renders.
pub(crate) struct SlotNames(Vec<String>);

impl SlotNames {
    pub(crate) fn new(dependencies: &Dependencies) -> Self {
        let name = |(index, (locator, path)): (usize, (&Locator, Option<EdgePath>))| match locator {
            Locator::Prelude(lang) => lang.manifest_name().to_owned(),
            Locator::Package { .. } => path.map_or_else(
                || format!("dep_{}", DepSlot::of_dependency_index(index).0),
                |path| path.to_string(),
            ),
        };
        let entries = dependencies.iter().zip(dependencies.paths());
        Self(entries.enumerate().map(name).collect())
    }

    pub(crate) fn name(&self, slot: DepSlot) -> Cow<'_, str> {
        match slot.dependency_index() {
            None => Cow::Borrowed("root"),
            Some(index) => self.0.get(index).map_or_else(
                || Cow::Owned(format!("slot_{}", slot.0)),
                |name| Cow::Borrowed(name.as_str()),
            ),
        }
    }
}

struct WireTyRenderer {
    slots: SlotNames,
}

impl WireTyRenderer {
    fn render_interface(&self, iface: &Interface<WireName>) -> String {
        iface.to_ty().render_with(self)
    }

    fn render_ty(&self, ty: &Ty<WireName>) -> String {
        ty.render_with(self)
    }
}

impl TyRenderStrategy<WireName> for WireTyRenderer {
    fn qtn(&self, qtn: &WireName) -> String {
        let mut out = self.slots.name(qtn.slot()).into_owned();
        for segment in qtn.namespace() {
            out.push('.');
            out.push_str(segment.as_str());
        }
        out.push('.');
        out.push_str(qtn.name().as_str());
        out
    }

    fn type_var(&self, name: &Name) -> String {
        name.as_str().to_owned()
    }
}

fn claimed_label(claimed: &baml_base::ClaimedIdentity) -> Option<String> {
    let mut pkg = String::new();
    if let Some(registry) = &claimed.registry {
        pkg.push_str(registry);
        pkg.push('/');
    }
    if let Some(org) = &claimed.organization {
        pkg.push_str(org);
        pkg.push('/');
    }
    if let Some(name) = &claimed.name {
        pkg.push_str(name);
    }
    (!pkg.is_empty()).then_some(pkg)
}

pub(crate) fn hex_digest(digest: &Digest) -> String {
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

fn root_item_path(namespace: &[Name], name: &Name) -> String {
    let mut out = String::from("root");
    for segment in namespace {
        out.push('.');
        out.push_str(segment.as_str());
    }
    out.push('.');
    out.push_str(name.as_str());
    out
}

fn fmt_generics(
    params: &[ParamTy],
    bounds: &[Vec<Interface<WireName>>],
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    if params.is_empty() {
        return Ok(());
    }
    write!(f, "<")?;
    for (index, param) in params.iter().enumerate() {
        if index > 0 {
            write!(f, ", ")?;
        }
        write!(f, "{}", param.as_str())?;
        if let Some(param_bounds) = bounds.get(index)
            && !param_bounds.is_empty()
        {
            write!(f, " extends ")?;
            for (b_idx, bound) in param_bounds.iter().enumerate() {
                if b_idx > 0 {
                    write!(f, " & ")?;
                }
                write!(f, "{}", renderer.render_interface(bound))?;
            }
        }
    }
    write!(f, ">")
}

fn fmt_exported_type(
    exported: &ExportedType<WireName>,
    item_path: &str,
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    match exported {
        ExportedType::Class {
            body,
            methods,
            generic_params,
            generic_param_bounds,
            is_panic,
            ..
        } => {
            write!(f, "  class {item_path}")?;
            fmt_generics(generic_params, generic_param_bounds, renderer, f)?;
            if *is_panic {
                write!(f, " [panic]")?;
            }
            if matches!(body, ExportedClassBody::Fields(fields) if fields.is_empty())
                && methods.is_empty()
            {
                writeln!(f, " {{}}")?;
                return Ok(());
            }
            writeln!(f, " {{")?;
            match body {
                ExportedClassBody::Fields(fields) => {
                    for (name, ty, _) in fields {
                        writeln!(f, "    {}: {}", name.as_str(), renderer.render_ty(ty))?;
                    }
                }
                ExportedClassBody::RustType(kind) => match kind.spelling() {
                    Some(spelling) => writeln!(f, "    @@rust_type(\"{spelling}\")")?,
                    None => writeln!(f, "    @@rust_type")?,
                },
            }
            for method in methods {
                write!(f, "    ")?;
                fmt_exported_function(method, method.name.as_str(), None, renderer, f)?;
                writeln!(f)?;
            }
            writeln!(f, "  }}")
        }
        ExportedType::Enum { variants, .. } => {
            if variants.is_empty() {
                writeln!(f, "  enum {item_path} {{}}")?;
                return Ok(());
            }
            writeln!(f, "  enum {item_path} {{")?;
            for variant in variants {
                writeln!(f, "    {}", variant.as_str())?;
            }
            writeln!(f, "  }}")
        }
        ExportedType::TypeAlias {
            generic_params,
            generic_param_bounds,
            resolved,
            ..
        } => {
            write!(f, "  type {item_path}")?;
            fmt_generics(generic_params, generic_param_bounds, renderer, f)?;
            writeln!(f, " = {}", renderer.render_ty(resolved))
        }
        ExportedType::Interface {
            generic_params,
            param_bounds,
            requires,
            associated_types,
            fields,
            required_methods,
            default_methods,
            in_class_only,
            default_impl,
            ..
        } => {
            if *in_class_only {
                writeln!(f, "  //baml:in_class_only")?;
            }
            write!(f, "  interface {item_path}")?;
            fmt_generics(generic_params, param_bounds, renderer, f)?;
            if !requires.is_empty() {
                write!(f, " requires ")?;
                for (index, req) in requires.iter().enumerate() {
                    if index > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{}", renderer.render_interface(req))?;
                }
            }
            let empty_body = associated_types.is_empty()
                && fields.is_empty()
                && required_methods.is_empty()
                && default_methods.is_empty();
            if empty_body {
                writeln!(f, " {{}}")?;
            } else {
                writeln!(f, " {{")?;
                for assoc in associated_types {
                    write!(f, "    type {}", assoc.name.as_str())?;
                    if let Some(bound) = &assoc.bound {
                        write!(f, " extends {}", renderer.render_interface(bound))?;
                    }
                    if let Some(default) = &assoc.default {
                        write!(f, " = {}", renderer.render_ty(default))?;
                    }
                    writeln!(f)?;
                }
                for (name, ty, _) in fields {
                    writeln!(f, "    {}: {}", name.as_str(), renderer.render_ty(ty))?;
                }
                for method in required_methods {
                    write!(f, "    ")?;
                    fmt_exported_function(method, method.name.as_str(), None, renderer, f)?;
                    writeln!(f)?;
                }
                for method in default_methods {
                    write!(f, "    ")?;
                    fmt_exported_function(
                        method,
                        method.name.as_str(),
                        Some("default"),
                        renderer,
                        f,
                    )?;
                    writeln!(f)?;
                }
                writeln!(f, "  }}")?;
            }
            if let Some(default_impl) = default_impl {
                fmt_exported_impl_with_prefix(default_impl, "  default implements", renderer, f)?;
            }
            Ok(())
        }
    }
}

fn fmt_exported_value(
    value: &ExportedValue<WireName>,
    item_path: &str,
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    writeln!(f, "  let {item_path}: {}", renderer.render_ty(&value.ty))
}

fn fmt_exported_function(
    function: &ExportedFunction<WireName>,
    display_name: &str,
    prefix: Option<&str>,
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    if let Some(prefix) = prefix {
        write!(f, "{prefix} ")?;
    }
    write!(f, "fn {display_name}")?;
    fmt_generics(
        &function.generic_params,
        &function.generic_param_bounds,
        renderer,
        f,
    )?;
    write!(f, "(")?;
    for (index, param) in function.params.iter().enumerate() {
        if index > 0 {
            write!(f, ", ")?;
        }
        let ty = renderer.render_ty(&param.ty);
        match (&param.name, param.mode) {
            (Some(name), FunctionParamMode::Optional) => write!(f, "{}?: {ty}", name.as_str())?,
            (Some(name), FunctionParamMode::Required) => write!(f, "{}: {ty}", name.as_str())?,
            (None, _) => write!(f, "{ty}")?,
        }
    }
    write!(f, ") -> {}", renderer.render_ty(&function.return_type))?;
    if !matches!(function.callable_throws, Ty::Never) {
        write!(
            f,
            " throws {}",
            renderer.render_ty(&function.callable_throws)
        )?;
    }
    if let Some(kind) = function.builtin_kind {
        let label = match kind {
            BuiltinKind::Vm => "vm",
            BuiltinKind::Io => "io",
            BuiltinKind::Intrinsic => "intrinsic",
            BuiltinKind::Spawn => "spawn",
        };
        write!(f, " builtin({label})")?;
    }
    Ok(())
}

fn fmt_exported_impl(
    imp: &ExportedImpl<WireName>,
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    fmt_exported_impl_with_prefix(imp, "  implements", renderer, f)
}

fn fmt_exported_impl_with_prefix(
    imp: &ExportedImpl<WireName>,
    prefix: &str,
    renderer: &WireTyRenderer,
    f: &mut impl fmt::Write,
) -> fmt::Result {
    write!(f, "{prefix}")?;
    fmt_generics(&imp.generic_params, &imp.param_bounds, renderer, f)?;
    write!(
        f,
        " {} for {}",
        renderer.render_interface(&imp.interface),
        renderer.render_ty(&imp.for_ty_pattern)
    )?;
    if imp.associated_types.is_empty() && imp.field_links.is_empty() && imp.methods.is_empty() {
        writeln!(f, " {{}}")?;
        return Ok(());
    }
    writeln!(f, " {{")?;
    for (name, ty) in &imp.associated_types {
        writeln!(f, "    type {} = {}", name.as_str(), renderer.render_ty(ty))?;
    }
    for (iface_field, class_field) in &imp.field_links {
        writeln!(
            f,
            "    field {} = {}",
            iface_field.as_str(),
            class_field.as_str()
        )?;
    }
    for method in &imp.methods {
        write!(f, "    ")?;
        fmt_exported_function(method, method.name.as_str(), None, renderer, f)?;
        writeln!(f)?;
    }
    writeln!(f, "  }}")
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use baml_base::{ClaimedIdentity, LangPackage, Name};
    use baml_type::{
        BuiltinKind, FunctionParamMode, FunctionParamTy, Interface, ParamTy, Ty, WireName,
        wire::{DepSlot, Locator},
    };
    use indexmap::IndexMap;

    use crate::{
        BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedEffects,
        ExportedFieldAttrs, ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType,
        ExportedValue, ExternalCallTarget, ExternalLinkability, FunctionThrowSets,
        PackageInterface, ReExport,
    };

    fn sample_meta() -> BcuMeta {
        let own_user = WireName::own(Vec::new(), Name::new("User"));
        let own_color = WireName::own(vec![Name::new("ui")], Name::new("Color"));
        let own_show = WireName::own(Vec::new(), Name::new("Show"));
        let own_id = WireName::own(Vec::new(), Name::new("UserId"));
        let http_client = WireName::qualified(
            DepSlot::of_dependency_index(0),
            Vec::new(),
            Name::new("Client"),
        );
        let net_socket = WireName::qualified(
            DepSlot::of_dependency_index(2),
            vec![Name::new("tcp")],
            Name::new("Socket"),
        );
        let baml_image = WireName::qualified(
            DepSlot::of_dependency_index(1),
            vec![Name::new("media")],
            Name::new("Image"),
        );

        let t_param = ParamTy::new(0, Name::new("T"));
        let self_param = ParamTy::new(0, Name::new("Self"));
        let show_iface = Interface::new(own_show.clone(), Box::new([]), Box::new([]));

        let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<WireName>>> =
            IndexMap::new();
        let root_types = types.entry(Vec::new()).or_default();
        root_types.insert(
            Name::new("Show"),
            ExportedType::Interface {
                qtn: own_show.clone(),
                docstring: None,
                self_param,
                generic_params: Vec::new(),
                param_bounds: Vec::new(),
                requires: Vec::new(),
                associated_types: vec![ExportedAssociatedType {
                    name: Name::new("Output"),
                    bound: None,
                    default: Some(Ty::String),
                }],
                fields: Vec::new(),
                required_methods: vec![ExportedFunction {
                    name: Name::new("show"),
                    docstring: None,
                    params: vec![FunctionParamTy {
                        name: Some(Name::new("self")),
                        ty: Ty::TypeVar(ParamTy::new(0, Name::new("Self"))),
                        mode: FunctionParamMode::Required,
                    }],
                    return_type: Ty::String,
                    callable_throws: Ty::Never,
                    generic_params: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    builtin_kind: None,
                    target: ExternalCallTarget::Interface {
                        interface: own_show.clone(),
                        method: Name::new("show"),
                    },
                    linkability: ExternalLinkability::Linkable,
                    effects: ExportedEffects::default(),
                    is_llm: false,
                    is_language_internal: false,
                    origin: crate::mir::FunctionOrigin::UserDefined,
                    inline: None,
                }],
                default_methods: Vec::new(),
                in_class_only: false,
                default_impl: None,
            },
        );
        root_types.insert(
            Name::new("User"),
            ExportedType::Class {
                qtn: own_user.clone(),
                docstring: None,
                body: ExportedClassBody::Fields(vec![
                    (Name::new("name"), Ty::String, ExportedFieldAttrs::default()),
                    (
                        Name::new("avatar"),
                        Ty::Class(baml_image, Box::new([])),
                        ExportedFieldAttrs::default(),
                    ),
                    (
                        Name::new("client"),
                        Ty::Class(http_client.clone(), Box::new([])),
                        ExportedFieldAttrs::default(),
                    ),
                    (
                        Name::new("socket"),
                        Ty::Class(net_socket, Box::new([])),
                        ExportedFieldAttrs::default(),
                    ),
                ]),
                methods: vec![ExportedFunction {
                    name: Name::new("id"),
                    docstring: None,
                    params: vec![FunctionParamTy {
                        name: Some(Name::new("self")),
                        ty: Ty::Class(own_user.clone(), Box::new([Ty::TypeVar(t_param.clone())])),
                        mode: FunctionParamMode::Required,
                    }],
                    return_type: Ty::TypeVar(t_param.clone()),
                    callable_throws: Ty::Never,
                    generic_params: Vec::new(),
                    generic_param_bounds: Vec::new(),
                    builtin_kind: None,
                    target: ExternalCallTarget::Method {
                        class: own_user,
                        name: Name::new("id"),
                    },
                    linkability: ExternalLinkability::Linkable,
                    effects: ExportedEffects::default(),
                    is_llm: false,
                    is_language_internal: false,
                    origin: crate::mir::FunctionOrigin::UserDefined,
                    inline: None,
                }],
                generic_params: vec![t_param],
                generic_param_bounds: vec![vec![show_iface.clone()]],
                is_panic: false,
                crossing: baml_type::ClassCrossing::Fields,
                json_omit_nulls: false,
            },
        );
        root_types.insert(
            Name::new("UserId"),
            ExportedType::TypeAlias {
                qtn: own_id,
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                resolved: Ty::Int,
            },
        );
        types.entry(vec![Name::new("ui")]).or_default().insert(
            Name::new("Color"),
            ExportedType::Enum {
                qtn: own_color,
                docstring: None,
                variants: vec![Name::new("Red"), Name::new("Blue")],
                variant_attrs: vec![
                    crate::ExportedEnumVariantAttrs::default(),
                    crate::ExportedEnumVariantAttrs::default(),
                ],
            },
        );

        let mut values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue<WireName>>> =
            IndexMap::new();
        values.entry(Vec::new()).or_default().insert(
            Name::new("DEFAULT_PORT"),
            ExportedValue {
                name: Name::new("DEFAULT_PORT"),
                ty: Ty::Int,
            },
        );

        let mut functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction<WireName>>> =
            IndexMap::new();
        let parse_fn = WireName::own(Vec::new(), Name::new("parse"));
        functions.entry(Vec::new()).or_default().insert(
            Name::new("parse"),
            ExportedFunction {
                name: Name::new("parse"),
                docstring: None,
                params: vec![
                    FunctionParamTy {
                        name: Some(Name::new("raw")),
                        ty: Ty::String,
                        mode: FunctionParamMode::Required,
                    },
                    FunctionParamTy {
                        name: Some(Name::new("strict")),
                        ty: Ty::Bool,
                        mode: FunctionParamMode::Optional,
                    },
                ],
                return_type: Ty::Int,
                callable_throws: Ty::String,
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                builtin_kind: Some(BuiltinKind::Vm),
                target: ExternalCallTarget::Free { function: parse_fn },
                linkability: ExternalLinkability::ReservedBuiltin,
                effects: ExportedEffects::default(),
                is_llm: false,
                is_language_internal: false,
                origin: crate::mir::FunctionOrigin::UserDefined,
                inline: None,
            },
        );

        let mut reexports: IndexMap<Vec<Name>, IndexMap<Name, ReExport<WireName>>> =
            IndexMap::new();
        reexports
            .entry(Vec::new())
            .or_default()
            .insert(Name::new("HttpClient"), ReExport::Type(http_client));

        let impls = vec![ExportedImpl {
            interface: show_iface,
            for_ty_pattern: Ty::Int,
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            associated_types: vec![(Name::new("Output"), Ty::String)],
            field_links: Vec::new(),
            origin: ExportedImplOrigin::OutOfBody,
            methods: vec![ExportedFunction {
                name: Name::new("show"),
                docstring: None,
                params: vec![FunctionParamTy {
                    name: Some(Name::new("self")),
                    ty: Ty::Int,
                    mode: FunctionParamMode::Required,
                }],
                return_type: Ty::String,
                callable_throws: Ty::Never,
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                builtin_kind: None,
                target: ExternalCallTarget::Interface {
                    interface: own_show,
                    method: Name::new("show"),
                },
                linkability: ExternalLinkability::Linkable,
                effects: ExportedEffects::default(),
                is_llm: false,
                is_language_internal: false,
                origin: crate::mir::FunctionOrigin::UserDefined,
                inline: None,
            }],
        }];

        BcuMeta {
            claimed: ClaimedIdentity {
                registry: None,
                organization: Some("acme".to_owned()),
                name: Some("app".to_owned()),
            },
            compiler_version: COMPILER_VERSION.to_owned(),
            dependencies: {
                let mut table = baml_type::wire::Dependencies::default();
                let http = table.add_direct(Name::new("http"), [0xab; 32]);
                table.add_language(LangPackage::Baml);
                table.add_via(http, Name::new("net"), [0xef; 32]);
                table
            },
            rows: PackageInterface {
                types,
                functions,
                values,
                throw_sets: FunctionThrowSets::default(),
                namespaces: BTreeSet::from([Vec::new(), vec![Name::new("ui")]]),
                impls,
                reexports,
            },
            inline_mir: crate::InlineMirSection::default(),
        }
    }

    #[test]
    fn borsh_and_artifact_round_trip() {
        // Only an interface in deterministic form decodes.
        let meta = sample_meta().in_deterministic_form();

        let raw = borsh::to_vec(&meta).expect("BcuMeta serializes with borsh");
        let from_raw = borsh::from_slice::<BcuMeta>(&raw).expect("BcuMeta deserializes from borsh");
        assert_eq!(meta, from_raw);

        let artifact = meta
            .encode_artifact()
            .expect("BcuMeta encodes into artifact");
        let from_artifact =
            BcuMeta::decode_artifact(&artifact).expect("BcuMeta decodes from artifact");
        assert_eq!(meta, from_artifact);

        let artifact_digest =
            baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, &artifact)
                .expect("artifact payload digest computes");
        assert_eq!(meta.payload_digest(), artifact_digest);
    }

    #[test]
    fn exported_effects_borsh_round_trip_and_digest_sensitivity() {
        let base = sample_meta().in_deterministic_form();
        let mut with_effects = base.clone();
        let parse_fn = with_effects
            .rows
            .functions
            .get_mut(&Vec::new())
            .and_then(|ns| ns.get_mut(&Name::new("parse")))
            .expect("parse function present");
        parse_fn.effects = ExportedEffects {
            call: crate::ExportedEffectSet {
                tags_bits: 0b101,
                opaque: false,
                indirect: true,
                params: vec![Name::new("cb")],
                dispatched_methods: vec![Name::new("eq"), Name::new("hash")],
            },
            returns: crate::ExportedEffectSet {
                tags_bits: 0,
                opaque: false,
                indirect: false,
                params: vec![Name::new("cb")],
                dispatched_methods: Vec::new(),
            },
            mutates: vec![(
                Name::new("self"),
                crate::ExportedEffectSet {
                    tags_bits: 0,
                    opaque: false,
                    indirect: false,
                    params: vec![Name::new("cb")],
                    dispatched_methods: Vec::new(),
                },
            )],
            defaults: Vec::new(),
            called_params: vec![Name::new("cb")],
            returned_params: vec![Name::new("cb")],
        };

        assert_ne!(base.payload_digest(), with_effects.payload_digest());
        let encoded = with_effects
            .encode_artifact()
            .expect("encodes with effects");
        let decoded = BcuMeta::decode_artifact(&encoded).expect("decodes with effects");
        assert_eq!(with_effects, decoded);
    }

    #[test]
    fn payload_digest_is_deterministic_and_sensitive_to_changes() {
        let meta = sample_meta();
        let digest_a = meta.payload_digest();
        let digest_b = meta.payload_digest();
        assert_eq!(digest_a, digest_b);

        let mut modified = meta.clone();
        modified.claimed.name = Some("renamed".to_owned());
        assert_ne!(digest_a, modified.payload_digest());

        let mut modified_rows = meta.clone();
        modified_rows.rows.values.clear();
        assert_ne!(digest_a, modified_rows.payload_digest());

        // Changing a transitive dependency's digest must change the payload digest.
        let mut modified_transitive = meta;
        if let Locator::Package { digest, .. } = &mut modified_transitive.dependencies.entries[2] {
            *digest = [0x99; 32];
        } else {
            panic!("expected transitive locator at index 2");
        }
        assert_ne!(digest_a, modified_transitive.payload_digest());
    }

    #[test]
    fn text_formatter_renders_sigil_free_baml_syntax() {
        let meta = sample_meta();
        let rendered = meta.format_text();
        assert_eq!(rendered, meta.to_string());

        let expected = format!(
            "\
bmeta acme/app (compiler {COMPILER_VERSION}) {{
  deps {{
    root -> http = http
    http = {http_digest} -> net = http.net
    baml = prelude
    http.net = {net_digest}
  }}
  interface root.Show {{
    type Output = string
    fn show(self: Self) -> string
  }}
  class root.User<T extends root.Show> {{
    name: string
    avatar: baml.media.Image
    client: http.Client
    socket: http.net.tcp.Socket
    fn id(self: root.User<T>) -> T
  }}
  type root.UserId = int
  enum root.ui.Color {{
    Red
    Blue
  }}
  let root.DEFAULT_PORT: int
  fn root.parse(raw: string, strict?: bool) -> int throws string builtin(vm)
  implements root.Show for int {{
    type Output = string
    fn show(self: int) -> string
  }}
  reexport type root.HttpClient = http.Client
}}
",
            http_digest = "ab".repeat(32),
            net_digest = "ef".repeat(32),
        );
        assert_eq!(rendered, expected);
    }
}
