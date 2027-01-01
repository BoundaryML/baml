//! How a generated package calls BAML: the package calls a
//! BAML program compiled with `baml pack --native --shared` through its
//! `baml_lib_*` C functions, using the runtime package
//! `github.com/boundaryml/baml-go/bamllib` over the Format v7 flat
//! handles-only wire protocol.
//!
//! Names, packages, the Go types (`types.go`) and the skip logic of
//! signatures are in the crate root. This module adds, for each package:
//!
//! - `native_functions.go`: one body per BAML function the library can run
//!   (encode arguments as flat slots, call, turn the status into a result or
//!   an error, decode flat slot), plus straight-line flat-slot encode and
//!   decode helpers for every type those functions reach;
//! - `native/native.go`: the manifest (function and type names the runtime
//!   resolves to the library's ids when it loads) and `Load`.

use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
};

use baml_base::Name as BaseName;
use baml_sdkgen_types::{ClassCrossing, Name, Symbol, SymbolPool, Ty, describe_name};

use crate::{
    BAML_GO_MODULE, BANNER, DynamicDocContext, GeneratedFunction, TypeImportContext, TypeVarScope,
    add_function_surface_imports, docstring_with_generated_notes, dynamic_union_doc_notes,
    function_go_type, function_return_go_type, function_returns_only_error, media_go_type,
    names::{BamlFqn, GoNameKind, GoNames, GoPackageName, GoVisibility},
    packages::GoPackages,
    render_go_doc_comment, render_go_literal_value, render_projected_go_type,
    rendering::{GeneratorIdent, GoImports},
    types::{GoCallbackReturn, GoFunctionKey, GoLiteral, GoTy, GoTypeProjection, GoUnionKey},
};

/// Import path of the runtime package of the native back end.
pub(crate) const BAMLLIB_MODULE: &str = "github.com/boundaryml/baml-go/bamllib";
/// Import aliases. Generated names never start with `_`, so these cannot
/// collide with projected BAML names.
pub(crate) const LIB: &str = "_bamllib";
pub(crate) const NATIVE: &str = "_bamlnative";
/// Placeholders for the writer and reader variables. Helpers name them `w`
/// and `r`; a function body names them `_bamlW_` and `_bamlR_`, because a
/// BAML parameter may be called `w` or `r`.
const WRITER: &str = "\u{1}w";
const READER: &str = "\u{1}r";

/// How the native back end calls a function: with generated codecs
/// ([`NativeRenderer::render_function`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NativeRoute {
    Static,
}

/// How the native library runs `routed`, or why it cannot.
pub(crate) fn route(
    routed: &GeneratedFunction<'_>,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    bridge3_interfaces: &BTreeSet<Name>,
) -> Result<NativeRoute, String> {
    skip_reason(routed, pool, projection, bridge3_interfaces).map_or(Ok(NativeRoute::Static), Err)
}

/// Functions the library does not implement (`trace.current_context`).
fn common_skip_reason(routed: &GeneratedFunction<'_>) -> Option<String> {
    if routed.go_name.wire().to_string() == "trace.current_context" {
        return Some("trace functions are not implemented by the native runtime".to_string());
    }
    None
}

/// Why the static path cannot call `routed`, or `None` when it can.
pub(crate) fn skip_reason(
    routed: &GeneratedFunction<'_>,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    bridge3_interfaces: &BTreeSet<Name>,
) -> Option<String> {
    let function = routed.function;
    if routed.owner_name.is_some() {
        if let Some(receiver) = &routed.receiver {
            let mut visiting = BTreeSet::new();
            if let Err(reason) = supported(
                &projection.project(&receiver.ty()),
                pool,
                projection,
                bridge3_interfaces,
                &mut visiting,
            ) {
                return Some(format!("receiver: {reason}"));
            }
        }
    }
    if routed
        .arguments
        .iter()
        .any(|arg| arg.argument.default.is_some() && arg.option_setter.is_none())
    {
        return Some(
            "implementation method with defaulted parameters is not supported natively yet"
                .to_string(),
        );
    }
    if let Some(reason) = common_skip_reason(routed) {
        return Some(reason);
    }
    let mut visiting = BTreeSet::new();
    for argument in &function.arguments {
        if let Err(reason) = supported_whole(
            &projection.project(&argument.ty),
            pool,
            projection,
            bridge3_interfaces,
            &mut visiting,
        ) {
            return Some(format!("parameter `{}`: {reason}", argument.name));
        }
    }
    if !matches!(function.return_type, Ty::Never) && !function.return_type.is_unit() {
        if let Err(reason) = supported_whole(
            &projection.project(&function.return_type),
            pool,
            projection,
            bridge3_interfaces,
            &mut visiting,
        ) {
            return Some(format!("return type: {reason}"));
        }
    }
    None
}

/// Whether a whole parameter or result of type `ty` can cross.
fn supported_whole(
    ty: &GoTy,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    bridge3_interfaces: &BTreeSet<Name>,
    visiting: &mut BTreeSet<Name>,
) -> Result<(), String> {
    let GoTy::Function(key) = ty else {
        return supported(ty, pool, projection, bridge3_interfaces, visiting);
    };
    for param in key.required_params().chain(key.optional_params()) {
        supported(param.ty(), pool, projection, bridge3_interfaces, visiting)
            .map_err(|reason| format!("function type parameter: {reason}"))?;
    }
    if let Some(ret) = key.ret() {
        supported(ret, pool, projection, bridge3_interfaces, visiting)
            .map_err(|reason| format!("function type result: {reason}"))?;
    }
    if let Some(thrown) = key.throws().thrown() {
        supported(thrown, pool, projection, bridge3_interfaces, visiting)
            .map_err(|reason| format!("function type throws: {reason}"))?;
    }
    Ok(())
}

/// Whether values of `ty` can cross the native library over Format v7 flat slots.
pub(crate) fn supported(
    ty: &GoTy,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    bridge3_interfaces: &BTreeSet<Name>,
    visiting: &mut BTreeSet<Name>,
) -> Result<(), String> {
    match ty {
        GoTy::RecursiveAlias(name) => {
            if !visiting.insert(name.clone()) {
                return Ok(());
            }
            match &pool[name] {
                Symbol::TypeAlias(alias) => supported(
                    &projection.project(&alias.resolves_to),
                    pool,
                    projection,
                    bridge3_interfaces,
                    visiting,
                ),
                _ => Err(format!("`{name}` is not an alias")),
            }
        }
        GoTy::String
        | GoTy::Int
        | GoTy::Bigint
        | GoTy::Float
        | GoTy::Bool
        | GoTy::Null
        | GoTy::Uint8Array
        | GoTy::ReflectedType
        | GoTy::Literal(_)
        | GoTy::Enum(_)
        | GoTy::EnumVariant(..)
        | GoTy::Json
        | GoTy::Media(_)
        | GoTy::HostValue
        | GoTy::TypeVar(_) => Ok(()),
        GoTy::Prompt(_) | GoTy::FunctionSpec { .. } | GoTy::Stream { .. } => {
            Err("LLM values do not compile natively yet".to_string())
        }
        GoTy::Opaque(name, arguments) => {
            if arguments.is_empty() {
                Ok(())
            } else {
                Err(format!(
                    "generic class `{name}` needs type arguments, which the native library does not take yet"
                ))
            }
        }
        GoTy::Function(_) => supported_whole(ty, pool, projection, bridge3_interfaces, visiting),
        GoTy::Future { value } => supported(value, pool, projection, bridge3_interfaces, visiting),
        GoTy::Unsupported => Err("the type has no Go representation".to_string()),
        GoTy::Interface(name, arguments) => {
            if !bridge3_interfaces.contains(name) {
                return Err(format!("interface `{name}` is not exposed in this SDK"));
            }
            for argument in arguments {
                supported(argument, pool, projection, bridge3_interfaces, visiting)?;
            }
            Ok(())
        }
        GoTy::Class(name, arguments) => {
            for argument in arguments {
                supported(argument, pool, projection, bridge3_interfaces, visiting)?;
            }
            if !visiting.insert(name.clone()) {
                return Ok(());
            }
            let Symbol::Class(class) = &pool[name] else {
                return Err(format!("`{name}` is not a class"));
            };
            if class.crossing != ClassCrossing::Fields {
                return Err(format!("`{name}` does not cross by its fields"));
            }
            for property in &class.properties {
                supported(
                    &projection.project(&property.ty),
                    pool,
                    projection,
                    bridge3_interfaces,
                    visiting,
                )
                .map_err(|reason| format!("field `{name}.{}`: {reason}", property.name))?;
            }
            Ok(())
        }
        GoTy::List(inner) | GoTy::Optional(inner) => {
            supported(inner, pool, projection, bridge3_interfaces, visiting)
        }
        GoTy::Map { key, value } => {
            supported(key, pool, projection, bridge3_interfaces, visiting)?;
            supported(value, pool, projection, bridge3_interfaces, visiting)
        }
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            for group in alike_groups(key.members()) {
                if group.len() > 1
                    && let Some(member) = group
                        .iter()
                        .find(|&&index| !pickable(&key.members()[index]))
                {
                    return Err(format!(
                        "union members that the native library carries as one type ({}) can only be told apart by value through lists, maps and optionals",
                        type_key(&key.members()[*member])
                    ));
                }
            }
            for member in key.members() {
                supported(member, pool, projection, bridge3_interfaces, visiting)?;
            }
            Ok(())
        }
        GoTy::Tuple(key) => {
            if !key.is_named() {
                return Err("tuples of type parameters are not supported natively".to_string());
            }
            for slot in key.slots() {
                supported(slot, pool, projection, bridge3_interfaces, visiting)?;
            }
            Ok(())
        }
    }
}

/// The key of a type matched against the runtime's `TypeNode.key`
/// (`bamllib/describe.go`).
fn member_key(ty: &GoTy) -> String {
    match ty {
        GoTy::String => "string".to_string(),
        GoTy::Int => "int".to_string(),
        GoTy::Float => "float".to_string(),
        GoTy::Bool => "bool".to_string(),
        GoTy::Null => "null".to_string(),
        GoTy::Uint8Array => "bytes".to_string(),
        GoTy::Bigint => "bigint".to_string(),
        GoTy::ReflectedType => "type".to_string(),
        GoTy::Literal(GoLiteral::Bigint(value)) => format!("lit:n:{value}"),
        GoTy::Literal(GoLiteral::String(value)) => format!("lit:s:{value}"),
        GoTy::Literal(GoLiteral::Int(value)) => format!("lit:i:{value}"),
        GoTy::Literal(GoLiteral::Bool(value)) => format!("lit:b:{value}"),
        GoTy::Literal(GoLiteral::Float(value)) => {
            let bits = value.parse::<f64>().map(f64::to_bits).unwrap_or_default();
            format!("lit:f:{bits:x}")
        }
        GoTy::Enum(name) | GoTy::EnumVariant(name, _) => format!("enum:{}", describe_name(name)),
        GoTy::Class(name, arguments) | GoTy::Opaque(name, arguments) => {
            if arguments.is_empty() {
                format!("class:{}", describe_name(name))
            } else {
                let args = arguments
                    .iter()
                    .map(member_key)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("class:{}<{args}>", describe_name(name))
            }
        }
        GoTy::Interface(name, arguments) => {
            if arguments.is_empty() {
                format!("interface:{}", describe_name(name))
            } else {
                let args = arguments
                    .iter()
                    .map(member_key)
                    .collect::<Vec<_>>()
                    .join(",");
                format!("interface:{}<{args}>", describe_name(name))
            }
        }
        GoTy::List(inner) => format!("list({})", member_key(inner)),
        GoTy::Optional(inner) => format!("opt({})", member_key(inner)),
        GoTy::Map { key, value } => format!("map({},{})", member_key(key), member_key(value)),
        GoTy::Tuple(key) => format!(
            "tuple({})",
            key.slots()
                .iter()
                .map(member_key)
                .collect::<Vec<_>>()
                .join(",")
        ),
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            let mut keys = key.members().iter().map(member_key).collect::<Vec<_>>();
            keys.sort();
            let union = format!("union({})", keys.join(","));
            if matches!(ty, GoTy::DynamicUnion { nullable: true, .. }) {
                format!("opt({union})")
            } else {
                union
            }
        }
        GoTy::Json | GoTy::RecursiveAlias(_) => "unknown".to_string(),
        GoTy::Media(kind) => format!("class:baml.media.{}", media_go_type(*kind)),
        GoTy::HostValue => "host_value".to_string(),
        GoTy::TypeVar(_) => "erased".to_string(),
        GoTy::Function(key) => {
            let params = key
                .params()
                .iter()
                .map(|param| type_key(param.ty()))
                .collect::<Vec<_>>()
                .join(",");
            let ret = match key.returns() {
                GoCallbackReturn::Value(ret) => type_key(ret),
                GoCallbackReturn::Null => "null".to_string(),
                GoCallbackReturn::Never => "never".to_string(),
            };
            format!("fn({params})->{ret}")
        }
        GoTy::Future { .. } => "future".to_string(),
        _ => "unsupported".to_string(),
    }
}

/// The library's type JSON for `json`: a recursive alias expanded one level,
/// its inner references read as `unknown`, in the canonical form of [`type_key`].
const JSON_KEY: &str = "opt(union(bigint,bool,float,int,list(unknown),map(string,unknown),string))";

/// Canonical key compared at load against `canonicalKey` in `bamllib/describe.go`.
fn type_key(ty: &GoTy) -> String {
    match ty {
        GoTy::Optional(inner) => {
            let inner = type_key(inner);
            if inner.starts_with("opt(") {
                inner
            } else {
                format!("opt({inner})")
            }
        }
        GoTy::List(inner) => format!("list({})", type_key(inner)),
        GoTy::Map { key, value } => format!("map({},{})", type_key(key), type_key(value)),
        GoTy::Tuple(key) => format!(
            "tuple({})",
            key.slots()
                .iter()
                .map(type_key)
                .collect::<Vec<_>>()
                .join(",")
        ),
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            let mut nullable = matches!(ty, GoTy::DynamicUnion { nullable: true, .. });
            let mut keys = Vec::new();
            flat_member_keys(key.members(), &mut nullable, &mut keys);
            keys.sort();
            keys.dedup();
            let base = match keys.len() {
                0 => return "null".to_string(),
                1 => keys.pop().unwrap_or_default(),
                _ => format!("union({})", keys.join(",")),
            };
            if nullable {
                format!("opt({base})")
            } else {
                base
            }
        }
        GoTy::Json => JSON_KEY.to_string(),
        GoTy::EnumVariant(name, _) => format!("enum:{}", describe_name(name)),
        GoTy::Class(name, arguments) | GoTy::Opaque(name, arguments) if !arguments.is_empty() => {
            let args = arguments.iter().map(type_key).collect::<Vec<_>>().join(",");
            format!("class:{}<{args}>", describe_name(name))
        }
        GoTy::Interface(name, arguments) if !arguments.is_empty() => {
            let args = arguments.iter().map(type_key).collect::<Vec<_>>().join(",");
            format!("interface:{}<{args}>", describe_name(name))
        }
        other => member_key(other),
    }
}

fn flat_member_keys(members: &[GoTy], nullable: &mut bool, out: &mut Vec<String>) {
    for member in members {
        match member {
            GoTy::Null => *nullable = true,
            GoTy::Optional(inner) => {
                *nullable = true;
                flat_member_keys(std::slice::from_ref(inner.as_ref()), nullable, out);
            }
            GoTy::TypedUnion(key) => flat_member_keys(key.members(), nullable, out),
            GoTy::DynamicUnion { key, nullable: n } => {
                *nullable |= *n;
                flat_member_keys(key.members(), nullable, out);
            }
            GoTy::Json => {
                *nullable = true;
                let members = JSON_KEY
                    .strip_prefix("opt(union(")
                    .and_then(|k| k.strip_suffix("))"))
                    .unwrap_or_default();
                out.extend(split_top_level(members));
            }
            other => out.push(type_key(other)),
        }
    }
}

fn split_top_level(keys: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut depth, mut start) = (0usize, 0usize);
    for (index, c) in keys.char_indices() {
        match c {
            '(' | '<' => depth += 1,
            ')' | '>' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                out.push(keys[start..index].to_string());
                start = index + 1;
            }
            _ => {}
        }
    }
    if start < keys.len() {
        out.push(keys[start..].to_string());
    }
    out
}

fn alike_groups(members: &[GoTy]) -> Vec<Vec<usize>> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (index, member) in members.iter().enumerate() {
        let key = type_key(member);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, group)) => group.push(index),
            None => groups.push((key, vec![index])),
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// Whether the library carries all members of `members` as one type (e.g. an
/// enum and its variants).
pub(crate) fn collapses(members: &[GoTy]) -> bool {
    members.len() > 1 && alike_groups(members).len() == 1
}

/// Whether a projected Go field name collides with one of the reserved methods
/// on `*Foo` / `bamllib.ObjectHandle`.
pub(crate) fn collides_with_ref_method(field_go: &str) -> bool {
    matches!(
        field_go,
        "Downgrade"
            | "Equal"
            | "Repr"
            | "RealizedType"
            | "Release"
            | "Close"
            | "Handle"
            | "Program"
            | "BAMLTypeID"
            | "BAMLCodec"
    )
}

fn erased(ty: &GoTy) -> GoTy {
    match ty {
        GoTy::EnumVariant(name, _) => GoTy::Enum(name.clone()),
        GoTy::List(inner) => GoTy::List(Box::new(erased(inner))),
        GoTy::Optional(inner) => GoTy::Optional(Box::new(erased(inner))),
        GoTy::Map { key, value } => GoTy::Map {
            key: Box::new(erased(key)),
            value: Box::new(erased(value)),
        },
        other => other.clone(),
    }
}

fn pickable(ty: &GoTy) -> bool {
    match ty {
        GoTy::List(inner) | GoTy::Optional(inner) => pickable(inner),
        GoTy::Map { key, value } => pickable(key) && pickable(value),
        GoTy::Tuple(_) | GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } | GoTy::Json => false,
        _ => true,
    }
}

fn narrower_than_erased(ty: &GoTy) -> bool {
    match ty {
        GoTy::EnumVariant(..) => true,
        GoTy::List(inner) | GoTy::Optional(inner) => narrower_than_erased(inner),
        GoTy::Map { key, value } => narrower_than_erased(key) || narrower_than_erased(value),
        _ => false,
    }
}

enum TypeOut {
    Class {
        name: String,
        fields: Vec<String>,
        field_types: Vec<String>,
    },
    Interface {
        name: String,
        fields: Vec<String>,
        field_types: Vec<String>,
    },
    Enum {
        name: String,
        variants: Vec<String>,
    },
    Opaque {
        name: String,
    },
}

/// One function of the manifest.
pub(crate) struct FuncOut {
    pub(crate) name: String,
    pub(crate) owner: Option<String>,
    pub(crate) params: Vec<String>,
    pub(crate) returns: String,
    pub(crate) types: Vec<usize>,
    pub(crate) param_names: Vec<String>,
    pub(crate) defaulted: Vec<bool>,
    pub(crate) interface: Option<String>,
}

/// Renders each package's `native_functions.go` and `native/native.go`.
pub(crate) struct NativeRenderer<'a> {
    pub(crate) pool: &'a SymbolPool,
    pub(crate) names: &'a GoNames,
    pub(crate) packages: &'a GoPackages,
    pub(crate) projection: &'a GoTypeProjection<'a>,
    pub(crate) cyclic_edges: &'a BTreeSet<(Name, Name)>,
    pub(crate) bridge3_interfaces: &'a BTreeSet<Name>,
    pub(crate) sdk_import_path: &'a str,
    pub(crate) root_baml: BaseName,
    pub(crate) current_baml: BaseName,
    pub(crate) current_go: GoPackageName,
    outputs: std::collections::BTreeMap<BaseName, PackageOutput>,
    pub(crate) imports: GoImports,
    pub(crate) helpers: String,
    pub(crate) body: String,
    pub(crate) registrations: String,
    pub(crate) funcs: Vec<FuncOut>,
    types: Vec<TypeOut>,
    type_index: HashMap<Name, usize>,
    /// Flat-slot value decoders by (type, owner package).
    decoders: HashMap<(GoTy, BaseName), String>,
    /// Value checks for union members carried alike.
    fits: HashMap<(GoTy, BaseName), String>,
    enum_codecs: HashMap<Name, (String, String)>,
    media_encoders: HashMap<Name, String>,
    media_decoders: HashMap<Name, String>,
    used_names: BTreeSet<String>,
    type_scope: TypeScope,
    union_orders: HashMap<GoUnionKey, Vec<GoTy>>,
    alias_codecs: HashMap<Name, (String, String)>,
}

#[derive(Default)]
struct PackageOutput {
    imports: GoImports,
    helpers: String,
    body: String,
    registrations: String,
    decoders: HashMap<(GoTy, BaseName), String>,
    fits: HashMap<(GoTy, BaseName), String>,
    enum_codecs: HashMap<Name, (String, String)>,
    media_encoders: HashMap<Name, String>,
    media_decoders: HashMap<Name, String>,
    alias_codecs: HashMap<Name, (String, String)>,
    used_names: BTreeSet<String>,
}

#[derive(Clone, Default)]
pub(crate) struct TypeScope {
    callable: Option<BamlFqn>,
    helper: bool,
    class: Option<BamlFqn>,
}

impl TypeScope {
    fn scope(&self) -> TypeVarScope<'_> {
        TypeVarScope {
            callback: None,
            helper: if self.helper {
                self.callable.as_ref()
            } else {
                None
            },
            callable: self.callable.as_ref(),
            class: self.class.as_ref(),
        }
    }
}

/// Whether a value of `ty` crosses through a codec found at run time (`CodecFor`).
fn needs_codec(ty: &GoTy) -> bool {
    match ty {
        GoTy::TypeVar(_) => true,
        GoTy::Class(_, arguments) | GoTy::Interface(_, arguments) => !arguments.is_empty(),
        GoTy::List(inner) | GoTy::Optional(inner) => needs_codec(inner),
        GoTy::Map { key, value } => needs_codec(key) || needs_codec(value),
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            key.members().iter().any(needs_codec)
        }
        GoTy::Tuple(key) => key.slots().iter().any(needs_codec),
        _ => false,
    }
}

/// The type parameters `ty` mentions, in order of first mention.
pub(crate) fn type_vars_of(ty: &GoTy, out: &mut Vec<BaseName>) {
    match ty {
        GoTy::TypeVar(name) => {
            if !out.contains(name) {
                out.push(name.clone());
            }
        }
        GoTy::List(inner) | GoTy::Optional(inner) => type_vars_of(inner, out),
        GoTy::Map { key, value } => {
            type_vars_of(key, out);
            type_vars_of(value, out);
        }
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            for member in key.members() {
                type_vars_of(member, out);
            }
        }
        GoTy::Tuple(key) => {
            for slot in key.slots() {
                type_vars_of(slot, out);
            }
        }
        GoTy::Class(_, arguments) | GoTy::Interface(_, arguments) | GoTy::Opaque(_, arguments) => {
            for argument in arguments {
                type_vars_of(argument, out);
            }
        }
        GoTy::Function(key) => {
            for component in key.component_tys() {
                type_vars_of(component, out);
            }
        }
        _ => {}
    }
}

impl<'a> NativeRenderer<'a> {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        pool: &'a SymbolPool,
        names: &'a GoNames,
        packages: &'a GoPackages,
        projection: &'a GoTypeProjection<'a>,
        cyclic_edges: &'a BTreeSet<(Name, Name)>,
        bridge3_interfaces: &'a BTreeSet<Name>,
        sdk_import_path: &'a str,
        root_go: &'a GoPackageName,
    ) -> Self {
        Self {
            pool,
            names,
            packages,
            projection,
            cyclic_edges,
            bridge3_interfaces,
            sdk_import_path,
            root_baml: BaseName::new("user"),
            current_baml: BaseName::new("user"),
            current_go: root_go.clone(),
            outputs: std::collections::BTreeMap::new(),
            imports: GoImports::default(),
            helpers: String::new(),
            body: String::new(),
            registrations: String::new(),
            funcs: Vec::new(),
            types: Vec::new(),
            type_index: HashMap::new(),
            decoders: HashMap::new(),
            fits: HashMap::new(),
            enum_codecs: HashMap::new(),
            media_encoders: HashMap::new(),
            media_decoders: HashMap::new(),
            used_names: BTreeSet::new(),
            type_scope: TypeScope::default(),
            union_orders: HashMap::new(),
            alias_codecs: HashMap::new(),
        }
    }

    pub(crate) fn set_class_type_scope(&mut self, name: &Name) -> TypeScope {
        std::mem::replace(
            &mut self.type_scope,
            TypeScope {
                callable: None,
                helper: false,
                class: Some(BamlFqn::symbol(name)),
            },
        )
    }

    pub(crate) fn restore_type_scope(&mut self, prev: TypeScope) {
        self.type_scope = prev;
    }

    pub(crate) fn enter_package(&mut self, package: &BaseName) {
        if *package == self.current_baml {
            return;
        }
        let out = PackageOutput {
            imports: std::mem::take(&mut self.imports),
            helpers: std::mem::take(&mut self.helpers),
            body: std::mem::take(&mut self.body),
            registrations: std::mem::take(&mut self.registrations),
            decoders: std::mem::take(&mut self.decoders),
            fits: std::mem::take(&mut self.fits),
            enum_codecs: std::mem::take(&mut self.enum_codecs),
            media_encoders: std::mem::take(&mut self.media_encoders),
            media_decoders: std::mem::take(&mut self.media_decoders),
            alias_codecs: std::mem::take(&mut self.alias_codecs),
            used_names: std::mem::take(&mut self.used_names),
        };
        let previous = std::mem::replace(&mut self.current_baml, package.clone());
        self.outputs.insert(previous, out);
        let next = self.outputs.remove(package).unwrap_or_default();
        self.imports = next.imports;
        self.helpers = next.helpers;
        self.body = next.body;
        self.registrations = next.registrations;
        self.decoders = next.decoders;
        self.fits = next.fits;
        self.enum_codecs = next.enum_codecs;
        self.media_encoders = next.media_encoders;
        self.media_decoders = next.media_decoders;
        self.alias_codecs = next.alias_codecs;
        self.used_names = next.used_names;
        self.current_go = self.packages.get(package).go_name().clone();
    }

    pub(crate) fn render_files(&mut self) -> Vec<(BaseName, String)> {
        let packages = std::iter::once(self.current_baml.clone())
            .chain(self.outputs.keys().cloned())
            .collect::<BTreeSet<_>>();
        let mut files = Vec::new();
        for package in packages {
            self.enter_package(&package);
            if package != self.root_baml
                && self.body.is_empty()
                && self.helpers.is_empty()
                && self.registrations.is_empty()
            {
                continue;
            }
            files.push((package, self.render_file()));
        }
        files
    }

    pub(crate) fn helper_name(&mut self, base: &str) -> String {
        let mut chars = base.chars();
        let base = match chars.next() {
            Some(first) => format!("{}{}", first.to_lowercase(), chars.as_str()),
            None => "helper".to_string(),
        };
        let mut name = base.clone();
        let mut n = 1;
        while !self.used_names.insert(name.clone()) {
            n += 1;
            name = format!("{base}{n}");
        }
        name
    }

    fn ty_name(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        match ty {
            GoTy::String => "String".to_string(),
            GoTy::Int => "Int".to_string(),
            GoTy::Float => "Float".to_string(),
            GoTy::Bool => "Bool".to_string(),
            GoTy::Bigint => "Bigint".to_string(),
            GoTy::Uint8Array => "Bytes".to_string(),
            GoTy::Null => "Null".to_string(),
            GoTy::ReflectedType => "Type".to_string(),
            GoTy::Json => "JSON".to_string(),
            GoTy::Media(kind) => media_go_type(*kind).to_string(),
            GoTy::HostValue => "HostValue".to_string(),
            GoTy::Literal(literal) => format!(
                "Literal{}",
                upper_camel(&match literal {
                    GoLiteral::String(value) => value.clone(),
                    GoLiteral::Int(value) => value.to_string(),
                    GoLiteral::Bigint(value) => value.clone(),
                    GoLiteral::Float(value) => value.replace('.', "_"),
                    GoLiteral::Bool(value) => value.to_string(),
                })
            ),
            GoTy::List(inner) => format!("ListOf{}", self.ty_name(inner, owner)),
            GoTy::Optional(inner) => format!("Optional{}", self.ty_name(inner, owner)),
            GoTy::Map { key, value } => format!(
                "MapOf{}To{}",
                self.ty_name(key, owner),
                self.ty_name(value, owner)
            ),
            GoTy::Tuple(key) => {
                let slots = key.slots().to_vec();
                let names = slots
                    .iter()
                    .map(|slot| self.ty_name(slot, owner))
                    .collect::<Vec<_>>();
                format!("TupleOf{}", names.join("And"))
            }
            GoTy::DynamicUnion { key, .. } => {
                let members = key.members().to_vec();
                let names = members
                    .iter()
                    .map(|member| self.ty_name(member, owner))
                    .collect::<Vec<_>>();
                names.join("Or")
            }
            GoTy::EnumVariant(name, variant) => {
                let go = self.go_type(&GoTy::Enum(name.clone()), owner);
                format!("{}{}", unqualified(&go), upper_camel(variant.as_str()))
            }
            GoTy::Function(_) => "Function".to_string(),
            GoTy::Future { value } => format!("FutureOf{}", self.ty_name(value, owner)),
            other => {
                let go = self.go_type(other, owner);
                unqualified(&go)
            }
        }
    }

    pub(crate) fn lib_import(&mut self) {
        self.imports
            .add_package(&GoPackageName::new(LIB), BAMLLIB_MODULE);
    }

    pub(crate) fn runtime_import(&mut self) {
        self.imports
            .add_generator(GeneratorIdent::RuntimePackage, BAML_GO_MODULE);
    }

    pub(crate) fn native_import(&mut self) {
        let path = format!("{}/native", self.sdk_import_path);
        self.imports.add_package(&GoPackageName::new(NATIVE), &path);
    }

    pub(crate) fn go_type(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        let context = TypeImportContext {
            current_package: &self.current_go,
            packages: self.packages,
            sdk_import_path: self.sdk_import_path,
        };
        add_function_surface_imports(ty, owner, &context, &mut self.imports);
        self.add_nested_imports(ty, owner);
        let scope = self.type_scope.clone();
        render_projected_go_type(ty, owner, &self.current_go, self.names, scope.scope())
    }

    fn add_nested_imports(&mut self, ty: &GoTy, owner: &BaseName) {
        match ty {
            GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
                for member in key.members() {
                    let context = TypeImportContext {
                        current_package: &self.current_go,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                    };
                    add_function_surface_imports(member, owner, &context, &mut self.imports);
                    self.add_nested_imports(member, owner);
                }
            }
            GoTy::Tuple(key) => {
                for slot in key.slots() {
                    let context = TypeImportContext {
                        current_package: &self.current_go,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                    };
                    add_function_surface_imports(slot, owner, &context, &mut self.imports);
                    self.add_nested_imports(slot, owner);
                }
            }
            GoTy::List(inner) | GoTy::Optional(inner) => self.add_nested_imports(inner, owner),
            GoTy::Map { key, value } => {
                self.add_nested_imports(key, owner);
                self.add_nested_imports(value, owner);
            }
            GoTy::Function(key) => {
                for ty in key.component_tys() {
                    let context = TypeImportContext {
                        current_package: &self.current_go,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                    };
                    add_function_surface_imports(ty, owner, &context, &mut self.imports);
                    self.add_nested_imports(ty, owner);
                }
            }
            _ => {}
        }
    }

    fn use_owner_package(&mut self, owner: &BaseName) {
        let target = self.packages.get(owner);
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
    }

    pub(crate) fn class_fields(&self, name: &Name) -> Vec<(String, String, GoTy, bool)> {
        let Symbol::Class(class) = &self.pool[name] else {
            unreachable!("a class codec is generated only for a class")
        };
        let fqn = BamlFqn::symbol(name);
        let owner_go = self.packages.get(name.package()).go_name();
        class
            .properties
            .iter()
            .map(|property| {
                let go = self
                    .names
                    .project(
                        &fqn.member(&property.name),
                        GoNameKind::Field,
                        GoVisibility::Exported,
                    )
                    .identifier(owner_go)
                    .to_string();
                let ty = self.projection.project(&property.ty);
                let pointer = matches!(&ty, GoTy::Class(target, _)
                    if self.cyclic_edges.contains(&(name.clone(), target.clone())));
                (property.name.to_string(), go, ty, pointer)
            })
            .collect()
    }

    pub(crate) fn reach(&mut self, ty: &GoTy, visited: &mut BTreeSet<Name>, out: &mut Vec<usize>) {
        match ty {
            GoTy::RecursiveAlias(name) => {
                if visited.insert(name.clone()) {
                    let (body, _) = self.alias_body(name);
                    self.reach(&body, visited, out);
                }
            }
            GoTy::Class(name, args) => {
                for arg in args {
                    self.reach(arg, visited, out);
                }
                if !visited.insert(name.clone()) {
                    return;
                }
                out.push(self.type_slot(name));
                for (_, _, field, _) in self.class_fields(name) {
                    self.reach(&field, visited, out);
                }
            }
            GoTy::Interface(name, args) => {
                for arg in args {
                    self.reach(arg, visited, out);
                }
                if !visited.insert(name.clone()) {
                    return;
                }
                out.push(self.type_slot(name));
                if let Some(Symbol::Interface(iface)) = self.pool.get(name) {
                    let fields: Vec<GoTy> = iface
                        .fields
                        .iter()
                        .map(|f| self.projection.project(&f.ty))
                        .collect();
                    for field in fields {
                        self.reach(&field, visited, out);
                    }
                }
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) | GoTy::Opaque(name, _) => {
                if visited.insert(name.clone()) {
                    out.push(self.type_slot(name));
                }
            }
            GoTy::List(inner) | GoTy::Optional(inner) => self.reach(inner, visited, out),
            GoTy::Map { key, value } => {
                self.reach(key, visited, out);
                self.reach(value, visited, out);
            }
            GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
                for member in key.members() {
                    self.reach(member, visited, out);
                }
            }
            GoTy::Tuple(key) => {
                for slot in key.slots() {
                    self.reach(slot, visited, out);
                }
            }
            GoTy::Function(key) => {
                for param in key.params() {
                    self.reach(param.ty(), visited, out);
                }
                if let Some(ret) = key.ret() {
                    self.reach(ret, visited, out);
                }
            }
            GoTy::Future { value } => self.reach(value, visited, out),
            _ => {}
        }
    }

    pub(crate) fn type_slot(&mut self, name: &Name) -> usize {
        if let Some(&index) = self.type_index.get(name) {
            return index;
        }
        let index = self.types.len();
        let out = match self.pool.get(name) {
            Some(Symbol::Class(class)) if class.crossing == ClassCrossing::Opaque => {
                TypeOut::Opaque {
                    name: describe_name(name),
                }
            }
            Some(Symbol::Class(class)) => TypeOut::Class {
                name: describe_name(name),
                fields: class
                    .properties
                    .iter()
                    .map(|p| p.name.to_string())
                    .collect(),
                field_types: class
                    .properties
                    .iter()
                    .map(|p| self.described_key(&self.projection.project(&p.ty)))
                    .collect(),
            },
            Some(Symbol::Interface(iface)) => TypeOut::Interface {
                name: describe_name(name),
                fields: iface.fields.iter().map(|f| f.name.to_string()).collect(),
                field_types: iface
                    .fields
                    .iter()
                    .map(|f| self.described_key(&self.projection.project(&f.ty)))
                    .collect(),
            },
            Some(Symbol::Enum(enum_)) => TypeOut::Enum {
                name: describe_name(name),
                variants: enum_.variants.iter().map(|v| v.name.to_string()).collect(),
            },
            None if matches!(
                name.to_string().as_str(),
                "baml.media.Image" | "baml.media.Audio" | "baml.media.Video" | "baml.media.Pdf"
            ) =>
            {
                TypeOut::Class {
                    name: describe_name(name),
                    fields: vec![
                        "_url".to_string(),
                        "_bytes".to_string(),
                        "_base64".to_string(),
                        "_mime_type".to_string(),
                        "_name".to_string(),
                    ],
                    field_types: vec![
                        "opt(string)".to_string(),
                        "opt(bytes)".to_string(),
                        "opt(string)".to_string(),
                        "opt(string)".to_string(),
                        "opt(string)".to_string(),
                    ],
                }
            }
            _ => unreachable!("only classes and enums have type slots"),
        };
        self.types.push(out);
        self.type_index.insert(name.clone(), index);
        index
    }

    // ------------------------------------------------------------ enums & literals

    pub(crate) fn variant_ident(&self, name: &Name, variant: &BaseName) -> String {
        self.names
            .project(
                &BamlFqn::symbol(name).member(variant),
                GoNameKind::EnumVariant,
                GoVisibility::Exported,
            )
            .identifier(&self.current_go)
            .to_string()
    }

    pub(crate) fn literal_value(&mut self, ty: &GoTy) -> String {
        let GoTy::Literal(literal) = ty else {
            unreachable!()
        };
        if matches!(literal, GoLiteral::Bigint(_) | GoLiteral::Float(_)) {
            self.runtime_import();
        }
        render_go_literal_value(literal, &GeneratorIdent::RuntimePackage.to_string())
    }

    fn fits_fn(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        let key = (ty.clone(), owner.clone());
        if let Some(function) = self.fits.get(&key) {
            return function.clone();
        }
        let base = format!("fits{}", self.ty_name(ty, owner));
        let function = self.helper_name(&base);
        self.fits.insert(key, function.clone());
        let go = self.go_type(ty, owner);
        let body = match ty {
            GoTy::EnumVariant(name, variant) => {
                format!("\treturn v == {}\n", self.variant_ident(name, variant))
            }
            GoTy::Optional(inner) => {
                let inner_fn = self.fits_fn(inner, owner);
                if self.bridge3_is_nillable(inner) {
                    format!("\treturn v == nil || {inner_fn}(v)\n")
                } else {
                    format!("\treturn v == nil || {inner_fn}(*v)\n")
                }
            }
            GoTy::List(_) | GoTy::Map { .. } => "\treturn v != nil\n".to_string(),
            _ => unreachable!(),
        };
        let _ = write!(
            self.helpers,
            "func {function}(v {go}) bool {{\n{body}}}\n\n"
        );
        function
    }

    /// Returns `(index_fn, decode_fn)` for an enum over Format v7 `SlotEnum`.
    pub(crate) fn enum_codec(&mut self, name: &Name) -> (String, String) {
        if let Some(codec) = self.enum_codecs.get(name) {
            return codec.clone();
        }
        self.lib_import();
        self.native_import();
        let slot = self.type_slot(name);
        let enum_name = self.ty_name(&GoTy::Enum(name.clone()), name.package());
        let index_fn = self.helper_name(&format!("{enum_name}Index"));
        let decode_fn = self.helper_name(&format!("decode{enum_name}"));
        self.enum_codecs
            .insert(name.clone(), (index_fn.clone(), decode_fn.clone()));
        let ty = self.go_type(&GoTy::Enum(name.clone()), name.package());
        let Symbol::Enum(enum_) = &self.pool[name] else {
            unreachable!()
        };
        let fqn = BamlFqn::symbol(name);
        let variants = enum_
            .variants
            .iter()
            .map(|variant| {
                self.names
                    .project(
                        &fqn.member(&variant.name),
                        GoNameKind::EnumVariant,
                        GoVisibility::Exported,
                    )
                    .identifier(&self.current_go)
                    .to_string()
            })
            .collect::<Vec<_>>();
        let mut out = String::new();
        let _ = writeln!(
            out,
            "func {index_fn}(w *{LIB}.Writer, v {ty}) uint32 {{\n\tswitch v {{"
        );
        for (index, variant) in variants.iter().enumerate() {
            let _ = writeln!(out, "\tcase {variant}:\n\t\treturn {index}");
        }
        let wire = self
            .names
            .project(
                &BamlFqn::symbol(name),
                GoNameKind::Enum,
                GoVisibility::Exported,
            )
            .wire()
            .to_string();
        let _ = writeln!(
            out,
            "\t}}\n\tw.Failf(\"invalid BAML enum %q variant %q\", {wire:?}, string(v))\n\treturn 0\n}}\n"
        );
        let _ = writeln!(
            out,
            "func {decode_fn}(r *{LIB}.Reader) {ty} {{\n\tif r.ExpectSlot({LIB}.SlotEnum) != {LIB}.SlotEnum || !r.TypeID({slot}) {{\n\t\treturn \"\"\n\t}}\n\tswitch r.Variant({}) {{",
            variants.len()
        );
        for (index, variant) in variants.iter().enumerate() {
            let _ = writeln!(out, "\tcase {index}:\n\t\treturn {variant}");
        }
        let _ = writeln!(out, "\t}}\n\treturn \"\"\n}}\n");
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterDecoder({slot}, func(r *{LIB}.Reader, d int) any {{ return {decode_fn}(r) }})"
        );
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterEncoder({ty}(\"\"), func(w *{LIB}.Writer, v any, d int) {{ w.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {index_fn}(w, v.({ty}))) }})"
        );
        (index_fn, decode_fn)
    }

    pub(crate) fn media_name(kind: baml_base::ConcreteMediaKind) -> Name {
        Name::new(
            BaseName::new("baml"),
            vec![BaseName::new("media")],
            BaseName::new(media_go_type(kind)),
        )
    }

    fn media_encoder(&mut self, kind: baml_base::ConcreteMediaKind) -> String {
        let name = Self::media_name(kind);
        if let Some(encoder) = self.media_encoders.get(&name) {
            return encoder.clone();
        }
        self.lib_import();
        self.native_import();
        self.runtime_import();
        let slot = self.type_slot(&name);
        let go_name = media_go_type(kind);
        let function = self.helper_name(&format!("encodeMedia{go_name}"));
        self.media_encoders.insert(name, function.clone());
        let ty = format!("baml_go.{go_name}");
        let out = format!(
            "func {function}(w *{LIB}.Writer, v {ty}, d int) {{\n\
             \t_ = d\n\
             \turl, rawBytes, b64, mimeType, fileName, err := v.NativeFields()\n\
             \tif err != nil {{\n\
             \t\tw.Failf(\"%v\", err)\n\
             \t\treturn\n\
             \t}}\n\
             \tw.WriteSlotMedia({NATIVE}.Program, {slot}, url, rawBytes, b64, mimeType, fileName)\n\
             }}\n\n"
        );
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterEncoder({ty}{{}}, func(w *{LIB}.Writer, v any, d int) {{ {function}(w, v.({ty}), d+1) }})"
        );
        function
    }

    fn media_decoder(&mut self, kind: baml_base::ConcreteMediaKind) -> String {
        let name = Self::media_name(kind);
        if let Some(decoder) = self.media_decoders.get(&name) {
            return decoder.clone();
        }
        self.lib_import();
        self.native_import();
        self.runtime_import();
        let slot = self.type_slot(&name);
        let go_name = media_go_type(kind);
        let function = self.helper_name(&format!("decodeMedia{go_name}"));
        self.media_decoders.insert(name, function.clone());
        let ty = format!("baml_go.{go_name}");
        let out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {ty}) {{\n\
             \t_ = d\n\
             \turl, rawBytes, b64, mimeType, fileName := r.ReadSlotMedia({NATIVE}.Program, {slot})\n\
             \tif r.Err() != nil {{\n\
             \t\treturn v\n\
             \t}}\n\
             \treturn baml_go.New{go_name}FromNativeFields(url, rawBytes, b64, mimeType, fileName)\n\
             }}\n\n"
        );
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterDecoder({slot}, func(r *{LIB}.Reader, d int) any {{ return {function}(r, d) }})"
        );
        function
    }

    // ------------------------------------------------------------ type codecs

    pub(crate) fn render_type_codecs(&mut self, renderable: &BTreeSet<Name>) {
        let mut names = self
            .pool
            .iter()
            .filter(|(name, symbol)| match symbol {
                Symbol::Class(class) => {
                    renderable.contains(*name)
                        && class.crossing == ClassCrossing::Opaque
                        && class.generic_params.is_empty()
                }
                Symbol::Enum(_) => true,
                _ => false,
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        names.sort();
        for name in names {
            let ty = match &self.pool[&name] {
                Symbol::Enum(_) => GoTy::Enum(name.clone()),
                Symbol::Class(class) if class.crossing == ClassCrossing::Opaque => {
                    GoTy::Opaque(name.clone(), Box::new([]))
                }
                _ => continue,
            };
            let mut visiting = BTreeSet::new();
            if supported(
                &ty,
                self.pool,
                self.projection,
                self.bridge3_interfaces,
                &mut visiting,
            )
            .is_err()
            {
                continue;
            }
            let pkg = name.package().clone();
            self.enter_package(&pkg);
            self.type_scope = TypeScope {
                callable: None,
                helper: false,
                class: Some(BamlFqn::symbol(&name)),
            };
            match &ty {
                GoTy::Enum(_) => self.enum_type_codec(&name),
                GoTy::Opaque(..) => self.opaque_type_codec(&name),
                _ => {}
            }
            self.type_scope = TypeScope::default();
        }
        self.render_callback_option_types();
    }

    /// The `Callback...Options` structs for host callbacks with optional
    /// parameters across all packages.
    pub(crate) fn render_callback_option_types(&mut self) {
        let packages = self
            .packages
            .iter()
            .map(|pkg| pkg.baml_name().clone())
            .collect::<Vec<_>>();
        for package in packages {
            let keys = self
                .projection
                .callback_options_in(&package)
                .cloned()
                .collect::<Vec<_>>();
            if keys.is_empty() {
                continue;
            }
            self.enter_package(&package);
            for key in keys {
                let has_type_var = key.optional_params().any(|param| {
                    let mut type_vars = Vec::new();
                    crate::collect_projected_type_vars(param.ty(), &mut type_vars);
                    !type_vars.is_empty()
                });
                if has_type_var {
                    continue;
                }
                self.runtime_import();
                let option_names = self.names.callback_options(&package, &key);
                let option_type = option_names
                    .type_name()
                    .identifier(&self.current_go)
                    .to_string();
                let fields: Vec<(String, String, GoTy)> = key
                    .optional_params()
                    .map(|param| {
                        let wire_name = param
                            .name()
                            .expect("optional callback parameter must have a wire name");
                        let field = option_names
                            .field(wire_name)
                            .identifier(&self.current_go)
                            .to_string();
                        (field, wire_name.as_str().to_string(), param.ty().clone())
                    })
                    .collect();
                let mut out = format!("type {option_type} struct {{\n");
                for (field, wire_name, field_ty) in fields {
                    let field_type = self.go_type(&field_ty, &package);
                    let _ = writeln!(
                        out,
                        "\t{field} baml_go.OptionalArg[{field_type}] `baml:{wire_name:?}`"
                    );
                }
                out.push_str("}\n\n");
                self.helpers.push_str(&out);
            }
        }
    }

    fn codec_var(go: &str) -> String {
        let mut chars = go.chars();
        match chars.next() {
            Some(first) => format!("{}{}Codec", first.to_lowercase(), chars.as_str()),
            None => "codec".to_string(),
        }
    }

    fn opaque_type_codec(&mut self, name: &Name) {
        self.lib_import();
        self.runtime_import();
        let owner = name.package().clone();
        let ty = GoTy::Opaque(name.clone(), Box::new([]));
        let go = self.go_type(&ty, &owner);
        let slot = self.type_slot(name);
        let owner_fn = self.opaque_owner_fn();
        let decoder = self.opaque_decoder(&ty, &owner, slot);
        let var = Self::codec_var(&go);
        let _ = write!(
            self.helpers,
            "// BAMLCodec is how a {go} crosses the native BAML library.\n\
             func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
             var {var} = &{LIB}.Codec[{go}]{{\n\
             \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}) }},\n\
             \tRealizedTy: func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return p.ClassRealizedTy({slot}) }},\n\
             \tMatchesHandle: func(p *{LIB}.Program, actual *{LIB}.RealizedTy) bool {{\n\
             \t\texpected, err := p.ClassRealizedTy({slot})\n\
             \t\treturn err == nil && actual.MatchesExpected(expected)\n\
             \t}},\n\
             \tFromHandle: func(_ *{LIB}.Reader, h *{LIB}.Handle, _ *{LIB}.RealizedTy) (v {go}, err error) {{\n\
             \t\tx, err := v.BAMLDecode(baml_go.NativeOpaqueValue(h))\n\
             \t\tif err != nil {{\n\
             \t\t\treturn v, err\n\
             \t\t}}\n\
             \t\tv, _ = x.({go})\n\
             \t\treturn v, nil\n\
             \t}},\n\
             \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{ w.WriteSlotHandle({owner_fn}(v.BAMLInput())) }},\n\
             \tDecode: func(r *{LIB}.Reader, d int) {go} {{ return {decoder}(r) }},\n\
             }}\n\n"
        );
    }

    fn enum_type_codec(&mut self, name: &Name) {
        self.lib_import();
        self.native_import();
        let owner = name.package().clone();
        let ty = GoTy::Enum(name.clone());
        let go = self.go_type(&ty, &owner);
        let slot = self.type_slot(name);
        let (index_fn, decode_fn) = self.enum_codec(name);
        let var = Self::codec_var(&go);
        let _ = write!(
            self.helpers,
            "// BAMLCodec is how a {go} crosses the native BAML library.\n\
             func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
             var {var} = &{LIB}.Codec[{go}]{{\n\
             \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.EnumType(p, {slot}) }},\n\
             \tRealizedTy: func(p *{LIB}.Program) (*{LIB}.RealizedTy, error) {{ return p.EnumRealizedTy({slot}) }},\n\
             \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{ w.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {index_fn}(w, v)) }},\n\
             \tDecode: func(r *{LIB}.Reader, d int) {go} {{ return {decode_fn}(r) }},\n\
             }}\n\n"
        );
    }

    // ------------------------------------------------------------ recursive aliases

    pub(crate) fn alias_body(&self, name: &Name) -> (GoTy, bool) {
        let Symbol::TypeAlias(alias) = &self.pool[name] else {
            unreachable!("a recursive alias reference names an alias")
        };
        let body = self.projection.project(&alias.resolves_to);
        let union_bodied = match &body {
            GoTy::TypedUnion(_) => true,
            GoTy::Optional(inner) => matches!(inner.as_ref(), GoTy::TypedUnion(_)),
            _ => false,
        };
        (body, !union_bodied)
    }

    fn expand_aliases(&self, ty: &GoTy, unrolling: &mut Vec<Name>) -> GoTy {
        match ty {
            GoTy::RecursiveAlias(name) if !unrolling.contains(name) => {
                unrolling.push(name.clone());
                let (body, _) = self.alias_body(name);
                let expanded = self.expand_aliases(&body, unrolling);
                unrolling.pop();
                expanded
            }
            GoTy::List(inner) => GoTy::List(Box::new(self.expand_aliases(inner, unrolling))),
            GoTy::Optional(inner) => {
                GoTy::Optional(Box::new(self.expand_aliases(inner, unrolling)))
            }
            GoTy::Map { key, value } => GoTy::Map {
                key: Box::new(self.expand_aliases(key, unrolling)),
                value: Box::new(self.expand_aliases(value, unrolling)),
            },
            GoTy::TypedUnion(key) => GoTy::TypedUnion(GoUnionKey::from_members(
                &key.members()
                    .iter()
                    .map(|member| self.expand_aliases(member, unrolling))
                    .collect::<Vec<_>>(),
            )),
            GoTy::DynamicUnion { key, nullable } => GoTy::DynamicUnion {
                key: GoUnionKey::from_members(
                    &key.members()
                        .iter()
                        .map(|member| self.expand_aliases(member, unrolling))
                        .collect::<Vec<_>>(),
                ),
                nullable: *nullable,
            },
            GoTy::Tuple(key) => GoTy::Tuple(crate::GoTupleKey::from_slots(
                key.slots()
                    .iter()
                    .map(|slot| self.expand_aliases(slot, unrolling))
                    .collect(),
            )),
            other => other.clone(),
        }
    }

    pub(crate) fn described_key(&self, ty: &GoTy) -> String {
        if let GoTy::Function(key) = ty {
            let params = key
                .params()
                .iter()
                .map(|param| self.described_key(param.ty()))
                .collect::<Vec<_>>()
                .join(",");
            let ret = match key.returns() {
                GoCallbackReturn::Value(ret) => self.described_key(ret),
                GoCallbackReturn::Null => "null".to_string(),
                GoCallbackReturn::Never => "never".to_string(),
            };
            return format!("fn({params})->{ret}");
        }
        type_key(&self.expand_aliases(ty, &mut Vec::new()))
    }

    pub(crate) fn alias_codec(&mut self, name: &Name) -> (String, String) {
        if let Some(pair) = self.alias_codecs.get(name) {
            return pair.clone();
        }
        self.lib_import();
        let owner = name.package().clone();
        let alias = GoTy::RecursiveAlias(name.clone());
        let alias_go = self.go_type(&alias, &owner);
        let base = unqualified(&alias_go);
        let encoder = self.helper_name(&format!("encode{base}Slot"));
        let decoder = self.helper_name(&format!("decode{base}Slot"));
        self.alias_codecs
            .insert(name.clone(), (encoder.clone(), decoder.clone()));
        let (body, defined) = self.alias_body(name);
        let body_go = self.go_type(&body, &owner);
        let value = if defined {
            if body_go.starts_with('*') {
                format!("({body_go})(v)")
            } else {
                format!("{body_go}(v)")
            }
        } else {
            "v".to_string()
        };
        let stmt = self
            .encode_slot_stmt(&body, &owner, &value, "d+1", 1)
            .replace(WRITER, "w");
        let read = self
            .decode_value_slot_expr(&body, &owner, "d+1")
            .replace(READER, "r");
        let read = if defined {
            format!("{alias_go}({read})")
        } else {
            read
        };
        let _ = write!(
            self.helpers,
            "func {encoder}(w *{LIB}.Writer, v {alias_go}, d int) {{\n\
             \tif !{LIB}.CheckDepth(w, d) {{\n\t\treturn\n\t}}\n{stmt}}}\n\n\
             func {decoder}(r *{LIB}.Reader, d int) (v {alias_go}) {{\n\
             \tif !r.Enter(d) {{\n\t\treturn v\n\t}}\n\
             \treturn {read}\n\
             }}\n\n"
        );
        (encoder, decoder)
    }

    // ------------------------------------------------------------ codecs found at run time

    pub(crate) fn record_union_orders(&mut self, ty: &Ty) {
        match ty {
            Ty::Union(members) => {
                if let GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } =
                    self.projection.project(ty)
                {
                    fn flatten(members: &[Ty], out: &mut Vec<Ty>) {
                        for member in members {
                            match member {
                                Ty::Union(nested) => flatten(nested, out),
                                other => out.push(other.clone()),
                            }
                        }
                    }
                    let mut flat = Vec::new();
                    flatten(members, &mut flat);
                    let mut order: Vec<GoTy> = Vec::new();
                    for member in &flat {
                        let go = self.projection.project(member);
                        if go != GoTy::Null && !order.contains(&go) {
                            order.push(go);
                        }
                    }
                    self.union_orders.insert(key, order);
                }
                for member in members {
                    self.record_union_orders(member);
                }
            }
            Ty::List(inner) => self.record_union_orders(inner),
            Ty::Map { key, value, .. } => {
                self.record_union_orders(key);
                self.record_union_orders(value);
            }
            Ty::Class(_, arguments) => {
                for argument in arguments {
                    self.record_union_orders(argument);
                }
            }
            _ => {}
        }
    }

    fn union_arms(&mut self, ty: &GoTy, owner: &BaseName) -> (bool, String) {
        let (key, mut nullable) = match ty {
            GoTy::DynamicUnion { key, nullable } => (key, *nullable),
            GoTy::TypedUnion(key) => (key, false),
            _ => unreachable!("union arms of a union"),
        };
        let mut arms = Vec::new();
        let members = match self.union_orders.get(key) {
            Some(order) if order.len() == key.members().len() => order.clone(),
            _ => key.members().to_vec(),
        };
        for member in &members {
            match member {
                GoTy::Null => nullable = true,
                GoTy::Optional(inner) => {
                    nullable = true;
                    let go = self.go_type(inner, owner);
                    arms.push(format!("{LIB}.ArmOf[{go}]"));
                }
                other => {
                    let go = self.go_type(other, owner);
                    arms.push(format!("{LIB}.ArmOf[{go}]"));
                }
            }
        }
        (nullable, arms.join(", "))
    }

    fn codec_encode(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        value: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        self.lib_import();
        let tabs = "\t".repeat(indent);
        let call = match ty {
            GoTy::DynamicUnion { .. } => {
                self.native_import();
                let (nullable, arms) = self.union_arms(ty, owner);
                format!(
                    "{LIB}.EncodeUnion(\u{1}w, {NATIVE}.Program, {value}, {depth}, {nullable}, {arms})"
                )
            }
            GoTy::List(inner) if self.bridge3_optional_nillable(inner).is_some() => {
                format!("{LIB}.Encode(\u{1}w, {value}, {depth})")
            }
            GoTy::List(_) => format!("{LIB}.EncodeList(\u{1}w, {value}, {depth})"),
            GoTy::Map { value: val, .. } if self.bridge3_optional_nillable(val).is_some() => {
                format!("{LIB}.Encode(\u{1}w, {value}, {depth})")
            }
            GoTy::Map { .. } => format!("{LIB}.EncodeMap(\u{1}w, {value}, {depth})"),
            GoTy::Optional(inner) if self.bridge3_is_nillable(inner) => {
                return self.codec_encode(inner, owner, value, depth, indent);
            }
            GoTy::Optional(_) => format!("{LIB}.EncodeOptional(\u{1}w, {value}, {depth})"),
            _ => format!("{LIB}.Encode(\u{1}w, {value}, {depth})"),
        };
        format!("{tabs}{call}\n")
    }

    fn codec_decode(&mut self, ty: &GoTy, owner: &BaseName, depth: &str) -> String {
        self.lib_import();
        match ty {
            GoTy::DynamicUnion { .. } => {
                self.native_import();
                let (nullable, arms) = self.union_arms(ty, owner);
                format!("{LIB}.DecodeUnion(\u{1}r, {NATIVE}.Program, {depth}, {nullable}, {arms})")
            }
            GoTy::List(inner) => {
                if let Some(opt_inner) = self.bridge3_optional_nillable(inner) {
                    let go = self.go_type(opt_inner, owner);
                    format!("{LIB}.Decode[*{LIB}.OptionalListRef[{go}]](\u{1}r, {depth})")
                } else {
                    let go = self.go_type(inner, owner);
                    format!("{LIB}.DecodeList[{go}](\u{1}r, {depth})")
                }
            }
            GoTy::Map { key, value } => {
                let key = self.go_type(key, owner);
                if let Some(opt_val) = self.bridge3_optional_nillable(value) {
                    let value = self.go_type(opt_val, owner);
                    format!("{LIB}.Decode[*{LIB}.OptionalMapRef[{key}, {value}]](\u{1}r, {depth})")
                } else {
                    let value = self.go_type(value, owner);
                    format!("{LIB}.DecodeMap[{key}, {value}](\u{1}r, {depth})")
                }
            }
            GoTy::Optional(inner) if self.bridge3_is_nillable(inner) => {
                self.codec_decode(inner, owner, depth)
            }
            GoTy::Optional(inner) => {
                let go = self.go_type(inner, owner);
                format!("{LIB}.DecodeOptional[{go}](\u{1}r, {depth})")
            }
            _ => {
                let go = self.go_type(ty, owner);
                format!("{LIB}.Decode[{go}](\u{1}r, {depth})")
            }
        }
    }

    // ------------------------------------------------------------ ONE flat-slot value encoder

    /// Emits statements writing Go value `value` as ONE Format v7 flat slot.
    pub(crate) fn encode_slot_stmt(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        value: &str,
        depth: &str,
        indent: usize,
    ) -> String {
        self.encode_slot_stmt_inner(ty, owner, value, depth, indent, false)
    }

    fn encode_slot_stmt_inner(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        value: &str,
        depth: &str,
        indent: usize,
        in_field: bool,
    ) -> String {
        if needs_codec(ty) {
            return self.codec_encode(ty, owner, value, depth, indent);
        }
        if let GoTy::RecursiveAlias(name) = ty {
            let (encoder, _) = self.alias_codec(name);
            return format!(
                "{}{encoder}(\u{1}w, {value}, {depth})\n",
                "\t".repeat(indent)
            );
        }
        let tabs = "\t".repeat(indent);
        let line = |text: String| format!("{tabs}{text}\n");
        match ty {
            GoTy::String => line(format!("\u{1}w.WriteSlotString({value})")),
            GoTy::Int => line(format!("\u{1}w.WriteSlotInt({value})")),
            GoTy::Float => line(format!("\u{1}w.WriteSlotFloat({value})")),
            GoTy::Bool => line(format!("\u{1}w.WriteSlotBool({value})")),
            GoTy::Uint8Array => line(format!("\u{1}w.WriteSlotBytes({value})")),
            GoTy::Bigint => line(format!("\u{1}w.WriteSlotBigInt({value})")),
            GoTy::ReflectedType => line(format!("\u{1}w.WriteSlotReflectedType({value})")),
            GoTy::Null => line("\u{1}w.WriteSlotNull()".to_string()),
            GoTy::Literal(lit) => match lit {
                GoLiteral::Bigint(_) => {
                    let literal = self.literal_value(ty);
                    format!(
                        "{tabs}if {value} == nil || {value}.Cmp({literal}) != 0 {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotBigInt({value})\n{tabs}}}\n"
                    )
                }
                GoLiteral::String(_) => {
                    let literal = self.literal_value(ty);
                    format!(
                        "{tabs}if {value} != {literal} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotString({value})\n{tabs}}}\n"
                    )
                }
                GoLiteral::Int(i) => format!(
                    "{tabs}if {value} != int64({i}) {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %d\", {value}, int64({i}))\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotInt({value})\n{tabs}}}\n"
                ),
                GoLiteral::Bool(_) => {
                    let literal = self.literal_value(ty);
                    format!(
                        "{tabs}if {value} != {literal} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotBool({value})\n{tabs}}}\n"
                    )
                }
                GoLiteral::Float(_) => {
                    let literal = self.literal_value(ty);
                    format!(
                        "{tabs}if {value} != {literal} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotFloat({value})\n{tabs}}}\n"
                    )
                }
            },
            GoTy::Json => {
                self.native_import();
                line(format!("\u{1}w.JSON({NATIVE}.Program, {value}, {depth})"))
            }
            GoTy::DynamicUnion { key, nullable } if collapses(key.members()) => {
                let members = key.members();
                let general = erased(&members[0]);
                let go = self.go_type(&general, owner);
                let mut checks = Vec::new();
                let mut any_value = false;
                for member in members {
                    if narrower_than_erased(member) {
                        checks.push(format!("{}(_bamlU_)", self.fits_fn(member, owner)));
                    } else {
                        any_value = true;
                    }
                }
                let check = if any_value {
                    String::new()
                } else {
                    format!(
                        "{tabs}\tif !({}) {{\n{tabs}\t\t\u{1}w.FailMismatch(\"%v is none of the union's members\", _bamlU_)\n{tabs}\t}}\n",
                        checks.join(" || ")
                    )
                };
                let stmt = self.encode_slot_stmt(&general, owner, "_bamlU_", depth, indent + 1);
                let non_nil = format!(
                    "{tabs}if _bamlU_, ok := {value}.({go}); ok {{\n{check}{stmt}{tabs}}} else {{\n{tabs}\t\u{1}w.Failf(\"a Go %T is not a {}\", {value})\n{tabs}}}\n",
                    go.replace('"', "")
                );
                if *nullable {
                    format!(
                        "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.WriteSlotNull()\n{tabs}}} else {{\n{}{tabs}}}\n",
                        indent_lines(&non_nil)
                    )
                } else {
                    non_nil
                }
            }
            GoTy::DynamicUnion { key, nullable } => {
                self.native_import();
                self.register_members(key.members(), owner);
                let has_json = key.members().iter().any(|m| matches!(m, GoTy::Json));
                if has_json {
                    line(format!(
                        "\u{1}w.DynamicUnionWithJSON({NATIVE}.Program, {value}, {depth})"
                    ))
                } else if *nullable {
                    line(format!("\u{1}w.Any({NATIVE}.Program, {value}, {depth})"))
                } else {
                    format!(
                        "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.FailMismatch(\"null is not a member of the union\")\n{tabs}}} else {{\n{tabs}\t\u{1}w.Any({NATIVE}.Program, {value}, {depth})\n{tabs}}}\n"
                    )
                }
            }
            GoTy::Enum(name) => {
                self.native_import();
                let slot = self.type_slot(name);
                let (index_fn, _) = self.enum_codec(name);
                line(format!(
                    "\u{1}w.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {index_fn}(\u{1}w, {value}))"
                ))
            }
            GoTy::EnumVariant(name, variant) => {
                self.native_import();
                let slot = self.type_slot(name);
                let (index_fn, _) = self.enum_codec(name);
                let constant = self.variant_ident(name, variant);
                format!(
                    "{tabs}if {value} != {constant} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the enum variant %v\", {value}, {constant})\n{tabs}}}\n{tabs}\u{1}w.WriteSlotEnum({NATIVE}.Program.TypeID({slot}), {index_fn}(\u{1}w, {value}))\n"
                )
            }
            GoTy::Media(kind) => {
                let encoder = self.media_encoder(*kind);
                line(format!("{encoder}(\u{1}w, {value}, {depth}+1)"))
            }
            GoTy::Interface(..) => {
                let iface_go = self.go_type(ty, owner);
                format!(
                    "{tabs}if {value} == nil {{ \u{1}w.Failf(\"nil {iface_go}\") }} else {{ \u{1}w.WriteSlotHandle({value}.Handle()) }}\n"
                )
            }
            GoTy::Class(name, args) => {
                let cls_go = self.go_type(ty, owner);
                if args.is_empty() && self.bridge3_class_has_handle_ty(name) {
                    let unq = unqualified(&cls_go);
                    format!(
                        "{tabs}if {value} == nil {{ \u{1}w.Failf(\"nil {cls_go}\") }} else {{ {value}.BAMLEncode{unq}Slot(\u{1}w) }}\n"
                    )
                } else {
                    format!(
                        "{tabs}if {value} == nil {{ \u{1}w.Failf(\"nil {cls_go}\") }} else {{ \u{1}w.WriteSlotHandle({value}.Handle()) }}\n"
                    )
                }
            }
            GoTy::TypedUnion(_) => {
                self.use_owner_package(owner);
                let u_go = self.go_type(ty, owner);
                let unq = unqualified(&u_go);
                format!(
                    "{tabs}if {LIB}.IsNilInput({value}) {{ \u{1}w.Failf(\"nil {u_go}\") }} else {{ {value}.BAMLEncode{unq}Slot(\u{1}w) }}\n"
                )
            }
            GoTy::HostValue => {
                self.runtime_import();
                format!(
                    "{tabs}if {value} == (baml_go.HostValue{{}}) {{\n{tabs}\t\u{1}w.Failf(\"uninitialized BAML host value\")\n{tabs}}} else {{\n{tabs}\t\u{1}w.WriteSlotHostValue({value}, {value})\n{tabs}}}\n"
                )
            }
            GoTy::Opaque(..) => {
                let owner_fn = self.opaque_owner_fn();
                line(format!(
                    "\u{1}w.WriteSlotHandle({owner_fn}({value}.BAMLInput()))"
                ))
            }
            GoTy::List(_) | GoTy::Map { .. } | GoTy::Tuple(_) | GoTy::Future { .. } => {
                format!(
                    "{tabs}if {value} == nil {{ \u{1}w.Failf(\"nil handle\") }} else {{ \u{1}w.WriteSlotHandle({value}.Handle()) }}\n"
                )
            }
            GoTy::Function(key) if in_field => {
                let factory = self.host_fn_factory_returned(key, owner);
                self.native_import();
                self.runtime_import();
                format!(
                    "{tabs}if h, ok := baml_go.NativeFunctionOwner({value}.BAMLFunction()); ok {{\n\
                     {tabs}\t\u{1}w.WriteSlotHandle(h.(*{LIB}.Handle))\n\
                     {tabs}}} else {{\n\
                     {tabs}\t\u{1}w.WriteSlotHostFn({NATIVE}.Program, {factory}({value}))\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Function(key) => {
                let factory = self.host_fn_factory(key, owner);
                self.native_import();
                line(format!(
                    "\u{1}w.WriteSlotHostFn({NATIVE}.Program, {factory}({value}))"
                ))
            }
            GoTy::Optional(inner) => {
                let is_nillable = self.bridge3_is_nillable(inner);
                let nil_check = if is_nillable {
                    format!("{LIB}.IsNilInput({value})")
                } else {
                    format!("{value} == nil")
                };
                let deref = if is_nillable {
                    value.to_string()
                } else {
                    format!("(*{value})")
                };
                let inner_stmt = self.encode_slot_stmt_inner(
                    inner,
                    owner,
                    &deref,
                    &format!("{depth}+1"),
                    indent + 1,
                    in_field,
                );
                format!(
                    "{tabs}if {nil_check} {{\n{tabs}\t\u{1}w.WriteSlotNull()\n{tabs}}} else {{\n{inner_stmt}{tabs}}}\n"
                )
            }
            _ => line("\u{1}w.Failf(\"unsupported value\")".to_string()),
        }
    }

    #[allow(clippy::only_used_in_recursion)]
    fn register_members(&mut self, members: &[GoTy], owner: &BaseName) {
        for member in members {
            match member {
                GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                    self.enum_codec(name);
                }
                GoTy::List(inner) | GoTy::Optional(inner) => {
                    self.register_members(std::slice::from_ref(inner.as_ref()), owner);
                }
                GoTy::Map { key, value } => {
                    self.register_members(&[key.as_ref().clone(), value.as_ref().clone()], owner);
                }
                GoTy::Tuple(tuple) => {
                    self.register_members(tuple.slots(), owner);
                }
                _ => {}
            }
        }
    }

    pub(crate) fn opaque_owner_fn(&mut self) -> String {
        let function = "opaqueOwner".to_string();
        if !self.helpers.contains("func opaqueOwner(") {
            self.lib_import();
            self.runtime_import();
            let _ = writeln!(
                self.helpers,
                "func {function}(in baml_go.Input) *{LIB}.Handle {{\n\towner, _ := baml_go.NativeOpaqueInputOwner(in)\n\th, _ := owner.(*{LIB}.Handle)\n\treturn h\n}}\n"
            );
        }
        function
    }

    /// Reads `SlotRefHandle(HandleKindObject, slot)` into the generated opaque wrapper.
    pub(crate) fn opaque_decoder(&mut self, ty: &GoTy, owner: &BaseName, slot: usize) -> String {
        let key = (ty.clone(), owner.clone());
        if let Some(function) = self.decoders.get(&key) {
            return function.clone();
        }
        self.lib_import();
        self.runtime_import();
        let base = format!("decode{}", self.ty_name(ty, owner));
        let function = self.helper_name(&base);
        self.decoders.insert(key, function.clone());
        let go = self.go_type(ty, owner);
        let _ = writeln!(
            self.helpers,
            "func {function}(r *{LIB}.Reader) (v {go}) {{\n\th := r.ReadSlotRefHandle({LIB}.HandleKindObject, {slot})\n\tif h == nil {{\n\t\treturn v\n\t}}\n\tx, err := v.BAMLDecode(baml_go.NativeOpaqueValue(h))\n\tif err != nil {{\n\t\tr.Fail(err)\n\t\treturn v\n\t}}\n\tv, _ = x.({go})\n\treturn v\n}}\n"
        );
        function
    }

    fn host_value_decoder(&mut self) -> String {
        let function = "decodeHostValue".to_string();
        if !self.helpers.contains("func decodeHostValue(") {
            self.lib_import();
            self.runtime_import();
            let _ = writeln!(
                self.helpers,
                "func {function}(r *{LIB}.Reader) baml_go.HostValue {{\n\tv, _ := r.ReadSlotHostValue().(baml_go.HostValue)\n\treturn v\n}}\n"
            );
        }
        function
    }

    // ------------------------------------------------------------ callbacks & closures

    fn fn_type_params(&self, key: &GoFunctionKey, function: &str) -> (String, String) {
        let mut vars = Vec::new();
        type_vars_of(&GoTy::Function(key.clone()), &mut vars);
        let scope = self.type_scope.clone();
        let var_names = vars
            .iter()
            .map(|var| scope.scope().identifier(var, self.names, &self.current_go))
            .collect::<Vec<_>>();
        if var_names.is_empty() {
            (String::new(), function.to_string())
        } else {
            (
                format!(
                    "[{}]",
                    var_names
                        .iter()
                        .map(|name| format!("{name} any"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
                format!("{function}[{}]", var_names.join(", ")),
            )
        }
    }

    fn host_fn_factory(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let function = self.helper_name("callback");
        let go = self.callback_go_type(key, owner);
        let params = key.required_params().collect::<Vec<_>>();
        let opt_params = key.optional_params().collect::<Vec<_>>();
        let total_params = params.len() + opt_params.len();
        let (clause, instantiated) = self.fn_type_params(key, &function);
        let mut body = format!(
            "func {function}{clause}(f {go}) {LIB}.HostFn {{\n\tif f == nil {{\n\t\treturn nil\n\t}}\n\treturn func(ctx context.Context, r *{LIB}.Reader, w *{LIB}.Writer) uint32 {{\n\t\tif !r.Count({total_params}) {{\n\t\t\treturn w.ArgumentError({NATIVE}.Program, r.Err())\n\t\t}}\n",
        );
        let mut call_args = vec!["ctx".to_string()];
        for (index, param) in params.iter().enumerate() {
            let expr = self
                .decode_value_slot_expr(param.ty(), owner, "1")
                .replace(READER, "r");
            let _ = writeln!(body, "\t\ta{index} := {expr}");
            call_args.push(format!("a{index}"));
        }
        if !opt_params.is_empty() {
            let option_type = self
                .names
                .callback_options(owner, key)
                .type_name()
                .identifier(&self.current_go)
                .to_string();
            let fields: Vec<String> = {
                let option_names = self.names.callback_options(owner, key);
                opt_params
                    .iter()
                    .map(|param| {
                        let wire_name = param
                            .name()
                            .expect("optional callback parameter must have a wire name");
                        option_names
                            .field(wire_name)
                            .identifier(&self.current_go)
                            .to_string()
                    })
                    .collect()
            };
            let _ = writeln!(body, "\t\tvar opts {option_type}");
            for (param, field) in opt_params.iter().zip(fields) {
                let expr = self
                    .decode_value_slot_expr(param.ty(), owner, "1")
                    .replace(READER, "r");
                let _ = writeln!(body, "\t\tif !r.TryOmitted() {{");
                let _ = writeln!(body, "\t\t\topts.{field} = baml_go.NewOptionalArg({expr})");
                let _ = writeln!(body, "\t\t}}");
            }
            call_args.push("opts".to_string());
        }
        let _ = writeln!(
            body,
            "\t\tif err := r.Done(); err != nil {{\n\t\t\treturn w.ArgumentError({NATIVE}.Program, err)\n\t\t}}"
        );
        let call = format!("f({})", call_args.join(", "));
        let returns_error = key.throws().returns_error();
        let has_value = key.ret().is_some();
        match (has_value, returns_error) {
            (true, true) => {
                let _ = writeln!(body, "\t\tresult, err := {call}");
            }
            (true, false) => {
                let _ = writeln!(body, "\t\tresult := {call}");
            }
            (false, true) => {
                let _ = writeln!(body, "\t\terr := {call}");
            }
            (false, false) => {
                let _ = writeln!(body, "\t\t{call}");
            }
        }
        if returns_error {
            body.push_str("\t\tif err != nil {\n");
            if let Some(thrown) = key.throws().thrown() {
                let thrown_go = self.go_type(thrown, owner);
                let stmt = self
                    .encode_slot_stmt(thrown, owner, "t.Value", "0", 4)
                    .replace(WRITER, "w");
                let _ = write!(
                    body,
                    "\t\t\tif t, ok := err.(*baml_go.ThrownValue[{thrown_go}]); ok {{\n{stmt}\t\t\t\tif err := w.Err(); err != nil {{\n\t\t\t\t\treturn w.ContractViolation({NATIVE}.Program, \"the callable's thrown value does not inhabit its declared type: \"+err.Error())\n\t\t\t\t}}\n\t\t\t\treturn {LIB}.ReplyThrew\n\t\t\t}}\n"
                );
            }
            let _ = writeln!(
                body,
                "\t\t\treturn w.Failure({NATIVE}.Program, err)\n\t\t}}"
            );
        }
        match key.returns() {
            GoCallbackReturn::Value(ret) => {
                let stmt = self
                    .encode_slot_stmt(ret, owner, "result", "0", 2)
                    .replace(WRITER, "w");
                body.push_str(&stmt);
                let _ = writeln!(
                    body,
                    "\t\tif err := w.Err(); err != nil {{\n\t\t\treturn w.ResultError({NATIVE}.Program, err)\n\t\t}}"
                );
            }
            GoCallbackReturn::Null => {
                let _ = writeln!(body, "\t\tw.WriteSlotNull()");
            }
            GoCallbackReturn::Never => {
                let _ = writeln!(
                    body,
                    "\t\treturn w.ContractViolation({NATIVE}.Program, \"BAML host callable declared to return never returned\")"
                );
            }
        }
        if !matches!(key.returns(), GoCallbackReturn::Never) {
            let _ = writeln!(body, "\t\treturn {LIB}.ReplyReturned");
        }
        let _ = writeln!(body, "\t}}\n}}\n");
        self.helpers.push_str(&body);
        instantiated
    }

    fn host_fn_factory_returned(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        let factory = self.host_fn_factory(key, owner);
        let function = self.helper_name("callbackField");
        let (clause, instantiated) = self.fn_type_params(key, &function);
        let scope = self.type_scope.clone();
        let returned = crate::render_returned_callback_go_type(
            key,
            owner,
            &self.current_go,
            self.names,
            scope.scope(),
        );
        let params = key.required_params().collect::<Vec<_>>();
        let mut parameters = vec!["ctx context.Context".to_string()];
        let mut args = vec!["ctx".to_string()];
        for (index, param) in params.iter().enumerate() {
            let go = self.go_type(param.ty(), owner);
            parameters.push(format!("a{index} {go}"));
            args.push(format!("a{index}"));
        }
        let returns_error = key.throws().returns_error();
        let ret_go = key.ret().map(|ret| self.go_type(ret, owner));
        let results = match (&ret_go, returns_error) {
            (Some(ret), true) => format!(" ({ret}, error)"),
            (Some(ret), false) => format!(" {ret}"),
            (None, true) => " error".to_string(),
            (None, false) => String::new(),
        };
        let call = format!("f.Call({})", args.join(", "));
        let body = if results.is_empty() {
            call
        } else {
            format!("return {call}")
        };
        let _ = writeln!(
            self.helpers,
            "func {function}{clause}(f {returned}) {LIB}.HostFn {{\n\
             \tif f.Call == nil {{\n\t\treturn nil\n\t}}\n\
             \treturn {factory}(func({}){results} {{ {body} }})\n}}\n",
            parameters.join(", "),
        );
        instantiated
    }

    fn callback_go_type(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.add_nested_imports(&GoTy::Function(key.clone()), owner);
        for ty in key.component_tys() {
            self.go_type(ty, owner);
        }
        let scope = self.type_scope.clone();
        crate::render_callback_go_type(key, owner, &self.current_go, self.names, scope.scope())
    }

    pub(crate) fn returned_callback_go_type(
        &mut self,
        key: &GoFunctionKey,
        owner: &BaseName,
    ) -> String {
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        self.add_nested_imports(&GoTy::Function(key.clone()), owner);
        for ty in key.component_tys() {
            self.go_type(ty, owner);
        }
        let scope = self.type_scope.clone();
        crate::render_returned_callback_go_type(
            key,
            owner,
            &self.current_go,
            self.names,
            scope.scope(),
        )
    }

    fn closure_expr(&mut self, key: &GoFunctionKey, owner: &BaseName) -> String {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let function = self.helper_name("returnedFunction");
        let (clause, instantiated) = self.fn_type_params(key, &function);
        for ty in key.component_tys() {
            self.go_type(ty, owner);
        }
        let scope = self.type_scope.clone();
        let returned = crate::render_returned_callback_go_type(
            key,
            owner,
            &self.current_go,
            self.names,
            scope.scope(),
        );
        let params = key.required_params().collect::<Vec<_>>();
        let mut parameters = vec!["ctx context.Context".to_string()];
        for (index, param) in params.iter().enumerate() {
            let go = self.go_type(param.ty(), owner);
            parameters.push(format!("a{index} {go}"));
        }
        parameters.push("options_ ...baml_go.CallOption".to_string());
        let returns_error = key.throws().returns_error();
        let ret_go = key.ret().map(|ret| self.go_type(ret, owner));
        let results = match (&ret_go, returns_error) {
            (Some(ret), true) => format!(" ({ret}, error)"),
            (Some(ret), false) => format!(" {ret}"),
            (None, true) => " error".to_string(),
            (None, false) => String::new(),
        };
        let fail = |err: &str| match (&ret_go, returns_error) {
            (Some(_), true) => format!("return zero, {err}"),
            (None, true) => format!("return {err}"),
            (_, false) => format!("panic({err})"),
        };
        let mut body = format!(
            "func {function}{clause}(h *{LIB}.Handle) {returned} {{\n\treturn baml_go.NewReturnedFunction(baml_go.NativeFunction(h), func({}){results} {{\n",
            parameters.join(", ")
        );
        if let Some(ret) = &ret_go {
            let _ = writeln!(body, "\t\tvar zero {ret}\n\t\t_ = zero");
        }
        let _ = writeln!(
            body,
            "\t\t_, timeout, cancel, err := baml_go.NativeCallOptions(\"\", options_)\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}\n\t\tc, err := {NATIVE}.Program.BeginValue(ctx, h, timeout, cancel...)\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}\n\t\tw := c.Writer()\n\t\tw.U32({})",
            fail("err"),
            fail("err"),
            params.len()
        );
        for (index, param) in params.iter().enumerate() {
            let stmt = self
                .encode_slot_stmt(param.ty(), owner, &format!("a{index}"), "0", 2)
                .replace(WRITER, "w");
            body.push_str(&stmt);
        }
        let _ = writeln!(
            body,
            "\t\tr, err := c.Run()\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}",
            fail("err")
        );
        match key.ret() {
            Some(ret) => {
                let expr = self
                    .decode_value_slot_expr(ret, owner, "0")
                    .replace(READER, "r");
                let _ = writeln!(body, "\t\tresult := {expr}");
            }
            None => {
                let _ = writeln!(body, "\t\tr.ReadSlotNull()");
            }
        }
        let _ = writeln!(
            body,
            "\t\tif err := c.End(); err != nil {{\n\t\t\t{}\n\t\t}}",
            fail("err")
        );
        match (key.ret().is_some(), returns_error) {
            (true, true) => body.push_str("\t\treturn result, nil\n"),
            (true, false) => body.push_str("\t\treturn result\n"),
            (false, true) => body.push_str("\t\treturn nil\n"),
            (false, false) => {}
        }
        body.push_str("\t})\n}\n\n");
        self.helpers.push_str(&body);
        format!("{instantiated}(\u{1}r.ReadSlotRefHandle({LIB}.HandleKindFunction, -1))")
    }

    // ------------------------------------------------------------ ONE flat-slot value decoder

    /// Returns a Go expression decoding ONE Format v7 flat slot into a Go value
    /// or handle of type `ty`. Used uniformly for regular functions, generic
    /// codecs, callbacks, and closures.
    pub(crate) fn decode_value_slot_expr(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        depth: &str,
    ) -> String {
        self.decode_value_slot_expr_inner(ty, owner, depth, false)
    }

    pub(crate) fn decode_value_slot_expr_inner(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        depth: &str,
        in_field: bool,
    ) -> String {
        if needs_codec(ty) {
            return self.codec_decode(ty, owner, depth);
        }
        if let GoTy::Optional(inner) = ty
            && let GoTy::Function(key) = inner.as_ref()
            && in_field
        {
            let expr = self.closure_expr(key, owner);
            let scope = self.type_scope.clone();
            let returned = crate::render_returned_callback_go_type(
                key,
                owner,
                &self.current_go,
                self.names,
                scope.scope(),
            );
            return format!(
                "func() *{returned} {{\n\t\tif \u{1}r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\t\t\t\u{1}r.U8()\n\t\t\treturn nil\n\t\t}}\n\t\tx := {expr}\n\t\treturn &x\n\t}}()"
            );
        }
        if let GoTy::RecursiveAlias(name) = ty {
            let (_, decoder) = self.alias_codec(name);
            return format!("{decoder}(\u{1}r, {depth})");
        }
        match ty {
            GoTy::String => "\u{1}r.ReadSlotString()".to_string(),
            GoTy::Int => "\u{1}r.ReadSlotInt()".to_string(),
            GoTy::Float => "\u{1}r.ReadSlotFloat()".to_string(),
            GoTy::Bool => "\u{1}r.ReadSlotBool()".to_string(),
            GoTy::Uint8Array => "\u{1}r.ReadSlotBytes()".to_string(),
            GoTy::Bigint => "\u{1}r.ReadSlotBigInt()".to_string(),
            GoTy::ReflectedType => "\u{1}r.SDReflectedType()".to_string(),
            GoTy::Null => {
                self.runtime_import();
                format!(
                    "func() {0}.Null {{ \u{1}r.ReadSlotNull(); return {0}.Null{{}} }}()",
                    GeneratorIdent::RuntimePackage
                )
            }
            GoTy::Literal(lit) => match lit {
                GoLiteral::String(s) => format!("\u{1}r.ReadSlotStringLiteral({s:?})"),
                GoLiteral::Int(i) => format!("\u{1}r.ReadSlotIntLiteral({i})"),
                GoLiteral::Bool(b) => format!("\u{1}r.ReadSlotBoolLiteral({b})"),
                GoLiteral::Float(_) => {
                    let literal = self.literal_value(ty);
                    format!("\u{1}r.ReadSlotFloatLiteral({literal})")
                }
                GoLiteral::Bigint(_) => {
                    let literal = self.literal_value(ty);
                    format!("\u{1}r.ReadSlotBigIntLiteral({literal})")
                }
            },
            GoTy::Json => format!("\u{1}r.ReadSlotJSON({depth})"),
            GoTy::HostValue => {
                self.runtime_import();
                format!("{}(\u{1}r)", self.host_value_decoder())
            }
            GoTy::Opaque(name, _) => {
                let slot = self.type_slot(name);
                let decoder = self.opaque_decoder(ty, owner, slot);
                format!("{decoder}(\u{1}r)")
            }
            GoTy::Function(key) => self.closure_expr(key, owner),
            GoTy::Enum(name) => {
                let (_, decode) = self.enum_codec(name);
                format!("{decode}(\u{1}r)")
            }
            GoTy::EnumVariant(name, variant) => {
                let (_, decode) = self.enum_codec(name);
                let go = self.go_type(ty, owner);
                let constant = self.variant_ident(name, variant);
                format!(
                    "func() {go} {{ x := {decode}(\u{1}r); if \u{1}r.Err() == nil && x != {constant} {{ \u{1}r.Failf(\"%v is not the enum variant %v\", x, {constant}) }}; return x }}()"
                )
            }
            GoTy::Media(kind) => {
                let decoder = self.media_decoder(*kind);
                format!("{decoder}(\u{1}r, {depth})")
            }
            GoTy::Class(name, args)
                if args.is_empty() && self.bridge3_class_has_handle_ty(name) =>
            {
                self.decode_slot_expr(ty, owner, "\u{1}r")
            }
            GoTy::Interface(..) => self.decode_slot_expr(ty, owner, "\u{1}r"),
            GoTy::TypedUnion(_)
            | GoTy::Optional(_)
            | GoTy::List(_)
            | GoTy::Map { .. }
            | GoTy::Tuple(_)
            | GoTy::Future { .. } => self.decode_slot_expr(ty, owner, "\u{1}r"),
            GoTy::DynamicUnion { key, nullable } if collapses(key.members()) => {
                let function = self.collapsed_dynamic_union_decoder(ty, owner, *nullable);
                format!("{function}(\u{1}r, {depth})")
            }
            GoTy::DynamicUnion { key, nullable } => {
                self.register_members(key.members(), owner);
                let has_json = key.members().iter().any(|m| matches!(m, GoTy::Json));
                if has_json {
                    format!("\u{1}r.ReadSlotJSON({depth})")
                } else if *nullable {
                    format!("\u{1}r.ReadSlotAny({depth})")
                } else {
                    format!(
                        "func() any {{ if \u{1}r.PeekSlotTag() == int({LIB}.SlotNull) {{ \u{1}r.Failf(\"null where a value is required\"); return nil }}; return \u{1}r.ReadSlotAny({depth}) }}()"
                    )
                }
            }
            _ => {
                let go = self.go_type(ty, owner);
                format!("func() (z {go}) {{ \u{1}r.Failf(\"unsupported value\"); return z }}()")
            }
        }
    }

    fn collapsed_dynamic_union_decoder(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        nullable: bool,
    ) -> String {
        let key = (ty.clone(), owner.clone());
        if let Some(decoder) = self.decoders.get(&key) {
            return decoder.clone();
        }
        let GoTy::DynamicUnion { key: union, .. } = ty else {
            unreachable!()
        };
        self.lib_import();
        let base = format!("decode{}", self.ty_name(ty, owner));
        let function = self.helper_name(&base);
        self.decoders.insert(key, function.clone());
        let members = union.members().to_vec();
        let general = erased(&members[0]);
        let expr = self
            .decode_value_slot_expr(&general, owner, "d+1")
            .replace(READER, "r");
        let mut out = format!(
            "func {function}(r *{LIB}.Reader, d int) any {{\n\tif !r.Enter(d) {{\n\t\treturn nil\n\t}}\n"
        );
        if nullable {
            let _ = writeln!(
                out,
                "\tif r.PeekSlotTag() == int({LIB}.SlotNull) {{\n\t\tr.U8()\n\t\treturn nil\n\t}}"
            );
        }
        let _ = writeln!(
            out,
            "\tu := {expr}\n\tif r.Err() != nil {{\n\t\treturn nil\n\t}}"
        );
        let mut any_value = false;
        let mut checks = Vec::new();
        for member in &members {
            if narrower_than_erased(member) {
                checks.push(format!("{}(u)", self.fits_fn(member, owner)));
            } else {
                any_value = true;
            }
        }
        if !any_value {
            let _ = writeln!(
                out,
                "\tif !({}) {{\n\t\tr.Failf(\"%v is none of the union's members\", u)\n\t\treturn nil\n\t}}",
                checks.join(" || ")
            );
        }
        out.push_str("\treturn u\n}\n\n");
        self.helpers.push_str(&out);
        function
    }

    // ------------------------------------------------------------ functions

    pub(crate) fn render_function(&mut self, routed: &GeneratedFunction<'_>) {
        if self.can_use_bridge3_function(routed) {
            self.render_bridge3_function(routed);
            return;
        }
        let function = routed.function;
        let root = self.current_baml.clone();
        let index = self.funcs.len();
        self.type_scope = TypeScope {
            callable: Some(routed.fqn.clone()),
            helper: routed.method_helper,
            class: routed.owner_name.map(BamlFqn::symbol),
        };
        let wire = routed.go_name.wire().to_string();
        let describe = match routed.owner_name {
            Some(owner) => format!("{}.{}", describe_name(owner), function.name),
            None => wire.strip_prefix("user.").unwrap_or(&wire).to_string(),
        };
        let self_ty = routed
            .receiver
            .as_ref()
            .map(|receiver| self.projection.project(&receiver.ty()));
        for argument in &function.arguments {
            self.record_union_orders(&argument.ty);
        }
        self.record_union_orders(&function.return_type);
        let mut reached = Vec::new();
        let mut visited = BTreeSet::new();
        let mut params = Vec::new();
        if let Some(ty) = &self_ty {
            self.reach(ty, &mut visited, &mut reached);
            params.push(self.described_key(ty));
        }
        for argument in &function.arguments {
            let ty = self.projection.project(&argument.ty);
            self.reach(&ty, &mut visited, &mut reached);
            params.push(self.described_key(&ty));
        }
        let returns = if matches!(function.return_type, Ty::Never) {
            "never".to_string()
        } else if function.return_type.is_unit() {
            "null".to_string()
        } else {
            let ty = self.projection.project(&function.return_type);
            self.reach(&ty, &mut visited, &mut reached);
            self.described_key(&ty)
        };
        reached.sort_unstable();
        let interface = routed.implements.map(|(interface, arguments)| {
            let mut key = describe_name(interface);
            if !arguments.is_empty() {
                let arguments = arguments
                    .iter()
                    .map(|argument| self.described_key(&self.projection.project(argument)))
                    .collect::<Vec<_>>();
                key = format!("{key}<{}>", arguments.join(","));
            }
            key
        });
        self.funcs.push(FuncOut {
            interface,
            owner: routed.owner_name.map(describe_name),
            name: describe,
            params,
            returns,
            types: reached,
            param_names: self_ty
                .iter()
                .map(|_| "self".to_string())
                .chain(
                    function
                        .arguments
                        .iter()
                        .map(|argument| argument.name.to_string()),
                )
                .collect(),
            defaulted: self_ty
                .iter()
                .map(|_| false)
                .chain(
                    function
                        .arguments
                        .iter()
                        .map(|argument| argument.default.is_some()),
                )
                .collect(),
        });
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");

        let go_name = routed.go_name.identifier(&self.current_go).to_string();
        let type_scope = self.type_scope.clone();
        let scope = type_scope.scope();
        let project_param = |parameter: &BaseName, kind: GoNameKind| {
            self.names
                .project(&routed.fqn.member(parameter), kind, GoVisibility::Exported)
                .identifier(&self.current_go)
                .to_string()
        };
        let mut type_params = Vec::new();
        if !routed.method_syntax {
            for parameter in &routed.owner_type_parameters {
                type_params.push(project_param(parameter, GoNameKind::HelperTypeParameter));
            }
        }
        let own_kind = if routed.method_helper {
            GoNameKind::HelperTypeParameter
        } else {
            GoNameKind::CallableTypeParameter
        };
        for parameter in &function.generic_params {
            type_params.push(project_param(parameter, own_kind));
        }
        let callable_param = |parameter: &BaseName| project_param(parameter, own_kind);
        let interface_ident =
            |interface: &Name| crate::view_ident(interface, self.names, &self.current_go);
        let mut declared = crate::projections::projection_params(function, self.pool)
            .iter()
            .map(|parameter| format!("{} any", callable_param(parameter)))
            .collect::<Vec<_>>();
        let own_start = type_params.len() - function.generic_params.len();
        for (index, name) in type_params.iter().enumerate() {
            let constraint = match index.checked_sub(own_start) {
                Some(own) => crate::projections::constraint(
                    function,
                    self.pool,
                    &function.generic_params[own],
                    &interface_ident,
                    &callable_param,
                ),
                None => "any".to_string(),
            };
            declared.push(format!("{name} {constraint}"));
        }
        let type_param_clause = if declared.is_empty() {
            String::new()
        } else {
            format!("[{}]", declared.join(", "))
        };
        let class_params = routed
            .owner_name
            .and_then(|owner| match &self.pool[owner] {
                Symbol::Class(class) => Some(class.generic_params.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let generic = !class_params.is_empty() || !function.generic_params.is_empty();
        let mut type_args = Vec::new();
        let mut stated = Vec::new();
        for parameter in &class_params {
            let baml = parameter.as_str();
            if routed.method_syntax && routed.receiver.is_some() {
                let name = scope.identifier(parameter, self.names, &self.current_go);
                type_args.push(format!("{LIB}.TypeArgFor[{name}]({baml:?})"));
                stated.push(name);
            } else if routed.owner_type_parameters.contains(&parameter) {
                let name = project_param(parameter, GoNameKind::HelperTypeParameter);
                type_args.push(format!("{LIB}.TypeArgFor[{name}]({baml:?})"));
                stated.push(name);
            } else {
                type_args.push(format!("{LIB}.UnknownTypeArg({baml:?})"));
            }
        }
        for (parameter, name) in function.generic_params.iter().zip(
            type_params
                .iter()
                .skip(type_params.len() - function.generic_params.len()),
        ) {
            let baml = parameter.as_str();
            type_args.push(format!("{LIB}.TypeArgFor[{name}]({baml:?})"));
            stated.push(name.clone());
        }

        let option_type = routed
            .option_type
            .as_ref()
            .map(|name| name.identifier(&self.current_go).to_string());
        if let Some(option_type) = &option_type {
            let _ = writeln!(self.body, "\ntype {option_type} = baml_go.CallOption");
            for argument in routed
                .arguments
                .iter()
                .filter(|a| a.argument.default.is_some())
            {
                let setter = argument
                    .option_setter
                    .as_ref()
                    .expect("defaulted argument must have an option setter");
                let surface = self.signature_type(&argument.argument.ty, scope);
                let mut vars = Vec::new();
                type_vars_of(&self.projection.project(&argument.argument.ty), &mut vars);
                let setter_params = vars
                    .iter()
                    .map(|var| {
                        format!(
                            "{} any",
                            scope.identifier(var, self.names, &self.current_go)
                        )
                    })
                    .collect::<Vec<_>>();
                let setter_clause = if setter_params.is_empty() {
                    String::new()
                } else {
                    format!("[{}]", setter_params.join(", "))
                };
                let _ = writeln!(
                    self.body,
                    "\nfunc {}{setter_clause}(value_ {surface}) {option_type} {{\n\treturn baml_go.NativeArgument({wire:?}, {:?}, value_)\n}}",
                    setter.identifier(&self.current_go),
                    setter.wire().to_string()
                );
            }
        }

        let mut signature = vec!["ctx_ context.Context".to_string()];
        if let (Some(ty), false) = (&self_ty, routed.method_syntax) {
            signature.push(format!("receiver_ {}", self.go_type(ty, &root)));
        }
        for argument in routed
            .arguments
            .iter()
            .filter(|a| a.argument.default.is_none())
        {
            let surface = self.signature_type(&argument.argument.ty, scope);
            signature.push(format!(
                "{} {surface}",
                argument.go_name.identifier(&self.current_go)
            ));
        }
        signature.push(format!(
            "options_ ...{}",
            option_type
                .clone()
                .unwrap_or_else(|| "baml_go.CallOption".to_string())
        ));
        let only_error = function_returns_only_error(&function.return_type);
        let return_types: Vec<String> = if only_error {
            Vec::new()
        } else {
            let context = TypeImportContext {
                current_package: &self.current_go,
                packages: self.packages,
                sdk_import_path: self.sdk_import_path,
            };
            add_function_surface_imports(
                &self.projection.project(&function.return_type),
                &root,
                &context,
                &mut self.imports,
            );
            vec![function_return_go_type(
                &function.return_type,
                &root,
                &self.current_go,
                self.names,
                self.projection,
                scope,
            )]
        };
        let zeros = (0..return_types.len())
            .map(|index| format!("_bamlZero{index}_"))
            .collect::<Vec<_>>();
        let fail = |err: &str| {
            if zeros.is_empty() {
                format!("return {err}")
            } else {
                format!("return {}, {err}", zeros.join(", "))
            }
        };

        let mut notes = Vec::new();
        for argument in &routed.arguments {
            notes.extend(dynamic_union_doc_notes(
                &self.projection.project(&argument.argument.ty),
                &format!(
                    "Parameter {}",
                    argument.go_name.identifier(&self.current_go)
                ),
                &root,
                &self.current_go,
                self.names,
                DynamicDocContext::Argument,
                scope,
            ));
        }
        notes.extend(dynamic_union_doc_notes(
            &self.projection.project(&function.return_type),
            "The return value",
            &root,
            &self.current_go,
            self.names,
            DynamicDocContext::Return,
            scope,
        ));
        if function.throws.is_some() || matches!(function.return_type, Ty::Never) {
            notes.push(
                "BAML failures are returned as *baml_go.BamlError values containing the BAML stack trace."
                    .to_string(),
            );
        }
        notes.push(
            "A context deadline or cancellation returns ctx.Err(): at once while the call waits, and when the call ends if it never waits; BAML code that only computes is not interrupted."
                .to_string(),
        );
        let docstring = docstring_with_generated_notes(function.docstring.as_deref(), &notes);
        self.body.push('\n');
        render_go_doc_comment(&mut self.body, &go_name, docstring.as_deref());

        let returns = if only_error {
            "error".to_string()
        } else {
            format!("({}, error)", return_types.join(", "))
        };
        let receiver = match (&routed.receiver, &self_ty) {
            (Some(_), Some(ty)) if routed.method_syntax => {
                format!("(receiver_ {}) ", self.go_type(ty, &root))
            }
            _ => String::new(),
        };
        let mut out = format!(
            "func {receiver}{go_name}{type_param_clause}({}) {returns} {{\n",
            signature.join(", ")
        );
        for (zero, ty) in zeros.iter().zip(&return_types) {
            let _ = writeln!(out, "\tvar {zero} {ty}");
        }
        let mut taken = routed
            .arguments
            .iter()
            .map(|argument| argument.go_name.identifier(&self.current_go).to_string())
            .collect::<BTreeSet<_>>();
        taken.extend(type_params.iter().cloned());
        taken.extend([
            "ctx_".to_string(),
            "options_".to_string(),
            "receiver_".to_string(),
        ]);
        let has_options = routed
            .arguments
            .iter()
            .any(|a| a.argument.default.is_some());
        let opts = if has_options { "_bamlOpts_" } else { "_" };
        if generic {
            let _ = writeln!(
                out,
                "\t{opts}, _bamlTimeout_, _bamlCancel_, _bamlTypeArgs_, err_ := baml_go.NativeGenericCallOptions({wire:?}, options_)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
            let _ = writeln!(
                out,
                "\t_bamlInstance_, err_ := {LIB}.InstanceOf[func({})]({NATIVE}.Program, {index}, _bamlTypeArgs_, {})\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                stated.join(", "),
                type_args.join(", "),
                fail("err_")
            );
            let _ = writeln!(
                out,
                "\t_bamlCall_, err_ := {NATIVE}.Program.BeginInstance(ctx_, _bamlInstance_, _bamlTimeout_, _bamlCancel_...)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
        } else {
            let _ = writeln!(
                out,
                "\t{opts}, _bamlTimeout_, _bamlCancel_, err_ := baml_go.NativeCallOptions({wire:?}, options_)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
            let _ = writeln!(
                out,
                "\t_bamlCall_, err_ := {NATIVE}.Program.Begin(ctx_, {index}, _bamlTimeout_, _bamlCancel_...)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
        }
        let total_args = usize::from(self_ty.is_some()) + routed.arguments.len();
        let _ = writeln!(
            out,
            "\t\u{1}w := _bamlCall_.Writer()\n\t\u{1}w.U32({total_args})"
        );
        if let Some(ty) = &self_ty {
            out.push_str("\t\u{1}w.Arg(\"self\")\n");
            out.push_str(&self.encode_slot_stmt(ty, &root, "receiver_", "0", 1));
        }
        for argument in &routed.arguments {
            let ty = self.projection.project(&argument.argument.ty);
            let _ = writeln!(out, "\t\u{1}w.Arg({:?})", argument.argument.name.as_str());
            if argument.argument.default.is_some() {
                let surface = self.signature_type(&argument.argument.ty, scope);
                let stmt = self.encode_slot_stmt(&ty, &root, "_bamlV_", "0", 2);
                let param = argument
                    .option_setter
                    .as_ref()
                    .expect("setter")
                    .wire()
                    .to_string();
                let assert = if surface == "any" {
                    "\t\t_bamlV_ := _bamlAny_\n".to_string()
                } else {
                    format!(
                        "\t\t_bamlV_, _bamlTyped_ := _bamlAny_.({surface})\n\t\tif !_bamlTyped_ {{\n\t\t\t_bamlCall_.Abort()\n\t\t\t{}\n\t\t}}\n",
                        fail(&format!(
                            "baml_go.NativeArgumentTypeError({wire:?}, {param:?}, _bamlAny_)"
                        ))
                    )
                };
                let _ = writeln!(
                    out,
                    "\tif _bamlAny_, _bamlOk_ := _bamlOpts_[{param:?}]; _bamlOk_ {{\n{assert}\t\t_ = _bamlV_\n{stmt}\t}} else {{\n\t\t\u{1}w.WriteSlotOmitted()\n\t}}"
                );
            } else {
                let value = argument.go_name.identifier(&self.current_go).to_string();
                out.push_str(&self.encode_slot_stmt(&ty, &root, &value, "0", 1));
            }
        }
        let mut tail = String::new();
        if function.return_type.is_unit() {
            tail.push_str("\t\u{1}r.ReadSlotNull()\n\treturn _bamlCall_.End()\n}\n");
        } else if matches!(function.return_type, Ty::Never) {
            let _ = writeln!(
                tail,
                "\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\treturn err_\n\t}}\n\treturn baml_go.UnexpectedNeverReturn({:?})\n}}",
                routed.go_name.wire().to_string()
            );
        } else {
            let ty = self.projection.project(&function.return_type);
            let expr = self.decode_value_slot_expr(&ty, &root, "0");
            let _ = writeln!(
                tail,
                "\tresult_ := {expr}\n\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\t{}\n\t}}\n\treturn result_, nil\n}}",
                fail("err_")
            );
        }
        let run = if uses_reader(&tail) {
            "\u{1}r, err_ := _bamlCall_.Run()"
        } else {
            "_, err_ = _bamlCall_.Run()"
        };
        let _ = writeln!(
            out,
            "\t{run}\n\tif err_ != nil {{\n\t\t{}\n\t}}",
            fail("err_")
        );
        out.push_str(&tail);
        self.body
            .push_str(&readable_locals(&out, zeros.len(), &taken));
        self.type_scope = TypeScope::default();
    }

    fn signature_type(&mut self, ty: &Ty, scope: TypeVarScope<'_>) -> String {
        let root = self.current_baml.clone();
        let context = TypeImportContext {
            current_package: &self.current_go,
            packages: self.packages,
            sdk_import_path: self.sdk_import_path,
        };
        add_function_surface_imports(
            &self.projection.project(ty),
            &root,
            &context,
            &mut self.imports,
        );
        function_go_type(
            ty,
            &root,
            &self.current_go,
            self.names,
            self.projection,
            scope,
        )
    }

    pub(crate) fn render_file(&mut self) -> String {
        let local = |code: &str| {
            code.replace(WRITER, "w")
                .replace(READER, "r")
                .replace("_bamlU_", "u")
        };
        let mut code = String::new();
        if !self.registrations.is_empty() {
            let _ = writeln!(code, "func init() {{\n{}}}\n", local(&self.registrations));
        }
        code.push_str(&local(&self.helpers));
        code.push_str(
            &self
                .body
                .replace(WRITER, "_bamlW_")
                .replace(READER, "_bamlR_"),
        );
        let mut out = String::from(BANNER);
        let _ = writeln!(out, "package {}\n", self.current_go.as_str());
        out.push_str(&used_imports(&self.imports.render(), &code));
        out.push_str(&code);
        plain_aliases(&out)
    }

    pub(crate) fn render_manifest(&self, default_library: &str) -> String {
        plain_aliases(&self.render_manifest_text(default_library))
    }

    fn render_manifest_text(&self, default_library: &str) -> String {
        let mut out = String::from(BANNER);
        out.push_str(
            "// Package native holds what the generated package knows about its BAML\n\
             // library (built with `baml pack --native --shared`): the names of its\n\
             // functions and types. The runtime resolves them to the library's ids\n\
             // when the library loads.\n",
        );
        let _ = writeln!(
            out,
            "package native\n\nimport (\n\t\"path/filepath\"\n\t\"runtime\"\n\n\tbaml_go {BAML_GO_MODULE:?}\n\t{LIB} {BAMLLIB_MODULE:?}\n)\n"
        );
        out.push_str(
            "// defaultLibraryDir returns the generated SDK directory next to this\n\
             // native/ subpackage so `go run` / `go test` find the compiled shared\n\
             // library without setting $BAML_LIBRARY. Builds compiled with `-trimpath`\n\
             // omit absolute source paths from runtime.Caller, so they fall back to\n\
             // the executable's directory, $BAML_LIBRARY, or an explicit native.Load.\n\
             func defaultLibraryDir() string {\n\
             \t_, file, _, ok := runtime.Caller(0)\n\
             \tif !ok || !filepath.IsAbs(file) {\n\
             \t\treturn \"\"\n\
             \t}\n\
             \treturn filepath.Dir(filepath.Dir(file))\n\
             }\n\n",
        );
        out.push_str(
            "// Load loads the BAML library from path. Call it before the first BAML call;\n\
             // otherwise the first call loads $BAML_LIBRARY, or else the library named\n\
             // after the package next to the executable or generated SDK (see Program.DefaultPath;\n\
             // `-trimpath` builds require placing the library beside the executable or passing\n\
             // an explicit path via $BAML_LIBRARY or Load).\n\
             func Load(path string) error { return Program.Load(path) }\n\n",
        );
        out.push_str("// Program is the generated package's view of its library.\n");
        let _ = writeln!(out, "var Program = {LIB}.NewProgram({LIB}.Manifest{{");
        let _ = writeln!(out, "\tDefaultLibrary: {default_library:?},");
        out.push_str("\tDefaultLibraryDir: defaultLibraryDir(),\n");
        out.push_str("\tFunctions: []_bamllib.FuncSpec{\n");
        for function in &self.funcs {
            let types = function
                .types
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let defaulted = function
                .defaulted
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            let owner = function
                .owner
                .as_ref()
                .map(|owner| format!("Owner: {owner:?}, "))
                .unwrap_or_default();
            let interface = function
                .interface
                .as_ref()
                .map(|interface| format!("Interface: {interface:?}, "))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "\t\t{{Name: {:?}, {owner}{interface}Params: []string{{{}}}, Returns: {:?}, Types: []int{{{types}}}, ParamNames: []string{{{}}}, Defaulted: []bool{{{defaulted}}}}},",
                function.name,
                quoted(&function.params),
                function.returns,
                quoted(&function.param_names)
            );
        }
        out.push_str("\t},\n\tTypes: []_bamllib.TypeSpec{\n");
        for ty in &self.types {
            match ty {
                TypeOut::Class {
                    name,
                    fields,
                    field_types,
                } => {
                    let _ = writeln!(
                        out,
                        "\t\t{{Name: {name:?}, Fields: []string{{{}}}, FieldTypes: []string{{{}}}}},",
                        quoted(fields),
                        quoted(field_types)
                    );
                }
                TypeOut::Interface {
                    name,
                    fields,
                    field_types,
                } => {
                    let _ = writeln!(
                        out,
                        "\t\t{{Name: {name:?}, Interface: true, Fields: []string{{{}}}, FieldTypes: []string{{{}}}}},",
                        quoted(fields),
                        quoted(field_types)
                    );
                }
                TypeOut::Enum { name, variants } => {
                    let _ = writeln!(
                        out,
                        "\t\t{{Name: {name:?}, Enum: true, Variants: []string{{{}}}}},",
                        quoted(variants)
                    );
                }
                TypeOut::Opaque { name } => {
                    let _ = writeln!(out, "\t\t{{Name: {name:?}, Opaque: true}},");
                }
            }
        }
        out.push_str(
            "\t},\n\
             \tNewError: func(kind, className, message string, value any, payload []byte, held any) error {\n\
             \t\treturn baml_go.NewNativeBamlError(kind, className, message, value, payload, held)\n\
             \t},\n\
             \tClassify: func(err error) _bamllib.Failure {\n\
             \t\tif payload, held, kind, ok := baml_go.NativeErrorPayload(err); ok {\n\
             \t\t\treturn _bamllib.Failure{Kind: _bamllib.FailForward, Payload: payload, Held: held, Panic: kind == \"panic\"}\n\
             \t\t}\n\
             \t\tif goType, ok := baml_go.NativeThrownType(err); ok {\n\
             \t\t\treturn _bamllib.Failure{Kind: _bamllib.FailThrown, GoType: goType}\n\
             \t\t}\n\
             \t\treturn _bamllib.Failure{}\n\
             \t},\n\
             \tHostValue: func(value any) any {\n\
             \t\tif v, ok := value.(baml_go.HostValue); ok {\n\
             \t\t\treturn v\n\
             \t\t}\n\
             \t\treturn baml_go.NewHostValue(value)\n\
             \t},\n})\n",
        );
        out
    }
}

pub(crate) fn readable_locals(code: &str, zeros: usize, taken: &BTreeSet<String>) -> String {
    let pick = |name: &str| {
        let mut name = name.to_string();
        while taken.contains(&name) {
            name.push('_');
        }
        name
    };
    let mut table = HashMap::<String, String>::new();
    for index in 0..zeros {
        let name = if zeros == 1 {
            pick("zero")
        } else {
            pick(&format!("zero{}", index + 1))
        };
        table.insert(format!("_bamlZero{index}_"), name);
    }
    for (placeholder, local) in [
        ("_bamlOpts_", "opts"),
        ("_bamlTimeout_", "timeout"),
        ("_bamlCancel_", "cancel"),
        ("_bamlTypeArgs_", "typeArgs"),
        ("_bamlInstance_", "instance"),
        ("_bamlCall_", "call"),
        ("_bamlV_", "v"),
        ("_bamlAny_", "value"),
        ("_bamlOk_", "ok"),
        ("_bamlTyped_", "typed"),
        ("_bamlU_", "u"),
        ("_bamlTr_", "tr"),
        ("err_", "err"),
        ("result_", "result"),
    ] {
        table.insert(placeholder.to_string(), pick(local));
    }
    let writer_name = pick("w");
    let reader_name = pick("r");

    let is_ident_start = |b: u8| b.is_ascii_alphabetic() || b == b'_';
    let is_ident_cont = |b: u8| b.is_ascii_alphanumeric() || b == b'_';

    let bytes = code.as_bytes();
    let mut out = String::with_capacity(code.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&code[start..i]);
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&code[start..i]);
            }
            b'"' | b'\'' => {
                let quote = bytes[i];
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                        continue;
                    }
                    let ch = bytes[i];
                    i += 1;
                    if ch == quote {
                        break;
                    }
                }
                out.push_str(&code[start..i]);
            }
            b'`' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let ch = bytes[i];
                    i += 1;
                    if ch == b'`' {
                        break;
                    }
                }
                out.push_str(&code[start..i]);
            }
            0x01 if i + 1 < bytes.len() && (bytes[i + 1] == b'w' || bytes[i + 1] == b'r') => {
                if bytes[i + 1] == b'w' {
                    out.push_str(&writer_name);
                } else {
                    out.push_str(&reader_name);
                }
                i += 2;
            }
            b if is_ident_start(b) => {
                let start = i;
                i += 1;
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                let ident = &code[start..i];
                if let Some(replacement) = table.get(ident) {
                    out.push_str(replacement);
                } else if let Some(slot_num) = ident
                    .strip_prefix("_bamlSlot")
                    .and_then(|s| s.strip_suffix('_'))
                    .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                {
                    out.push_str(&pick(&format!("slot{slot_num}")));
                } else {
                    out.push_str(ident);
                }
            }
            _ => {
                let c = code[i..].chars().next().unwrap_or(' ');
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

pub(crate) fn upper_camel(name: &str) -> String {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect()
}

fn unqualified(go: &str) -> String {
    let base = go.split('[').next().unwrap_or(go);
    let base = base.rsplit('.').next().unwrap_or(base);
    base.trim_start_matches('*').to_string()
}

pub(crate) fn plain_aliases(code: &str) -> String {
    let visible = without_comments_and_strings(code);
    let used_as_word = |word: &str| {
        visible.match_indices(word).any(|(at, _)| {
            let before = visible[..at].chars().next_back();
            let after = visible[at + word.len()..].chars().next();
            let boundary =
                |c: Option<char>| !c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
            boundary(before) && boundary(after)
        })
    };
    let mut out = code.to_string();
    if !used_as_word("bamllib") {
        out = out
            .replace(&format!("{LIB}."), "bamllib.")
            .replace(&format!("{LIB} \""), "bamllib \"");
    }
    if !used_as_word("native") {
        out = out
            .replace(&format!("{NATIVE}."), "native.")
            .replace(&format!("{NATIVE} \""), "native \"");
    }
    out
}

fn indent_lines(code: &str) -> String {
    code.lines()
        .map(|line| {
            if line.is_empty() {
                "\n".to_string()
            } else {
                format!("\t{line}\n")
            }
        })
        .collect()
}

pub(crate) fn used_imports(block: &str, code: &str) -> String {
    let code = without_comments_and_strings(code);
    let mut kept = Vec::new();
    for line in block.lines().filter(|line| !line.trim().is_empty()) {
        let trimmed = line.trim();
        let Some(path_start) = trimmed.find('"') else {
            kept.push(line.to_string());
            continue;
        };
        let path = trimmed[path_start..].trim_matches('"');
        let alias = match trimmed[..path_start].trim() {
            "" if path == BAML_GO_MODULE => GeneratorIdent::RuntimePackage.as_str(),
            "" => path.rsplit('/').next().unwrap_or(path),
            explicit => explicit,
        };
        if references(&code, alias) {
            kept.push(line.to_string());
        }
    }
    if kept.len() <= 2 {
        return String::new();
    }
    let mut out = kept.join("\n");
    out.push_str("\n\n");
    out
}

fn references(code: &str, alias: &str) -> bool {
    let needle = format!("{alias}.");
    code.match_indices(&needle).any(|(at, _)| {
        code[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !(before.is_alphanumeric() || before == '_'))
    })
}

fn without_comments_and_strings(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '/' if chars.peek() == Some(&'/') => {
                for next in chars.by_ref() {
                    if next == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut previous = ' ';
                for next in chars.by_ref() {
                    if previous == '*' && next == '/' {
                        break;
                    }
                    previous = next;
                }
                out.push(' ');
            }
            '"' | '\'' => {
                let mut escaped = false;
                for next in chars.by_ref() {
                    if escaped {
                        escaped = false;
                    } else if next == '\\' {
                        escaped = true;
                    } else if next == c || next == '\n' {
                        break;
                    }
                }
                out.push_str("\"\"");
            }
            '`' => {
                for next in chars.by_ref() {
                    if next == '`' {
                        break;
                    }
                }
                out.push_str("\"\"");
            }
            other => out.push(other),
        }
    }
    out
}

fn uses_reader(code: &str) -> bool {
    code.contains(READER)
}

fn quoted(items: &[String]) -> String {
    items
        .iter()
        .map(|item| format!("{item:?}"))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{
        Class, ClassProperty, Freshness, Function, FunctionArgument, FunctionArgumentDefault, Name,
        NamingConvention, Origin, SkipWarning, Symbol, SymbolPool, Ty,
    };

    use crate::{
        DEFAULT_MAX_TYPED_UNION_ARITY, DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY, DEFAULT_PACKAGE_NAME,
        Generated, GoGenOptions, try_to_source_code,
    };

    const IMPORT: &str = "example.com/project/baml_sdk";

    fn options() -> GoGenOptions<'static> {
        GoGenOptions {
            naming_convention: NamingConvention::Language,
            sdk_import_path: IMPORT,
            package_name: DEFAULT_PACKAGE_NAME,
            max_typed_union_arity: DEFAULT_MAX_TYPED_UNION_ARITY,
        }
    }

    fn native(pool: &SymbolPool) -> Generated {
        let mut opts = options();
        opts.max_typed_union_arity = DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY;
        try_to_source_code(pool, &opts, None).expect("native generation")
    }

    fn origin() -> Origin {
        Origin {
            source_file_path: "main.baml".to_string(),
            span_start: 0,
        }
    }

    fn user(name: &str) -> Name {
        Name::new(BaseName::new("user"), vec![], BaseName::new(name))
    }

    fn argument(name: &str, ty: Ty) -> FunctionArgument {
        FunctionArgument {
            name: BaseName::new(name),
            docstring: None,
            ty,
            default: None,
        }
    }

    fn function(name: &Name, arguments: Vec<FunctionArgument>, return_type: Ty) -> (Name, Symbol) {
        (
            name.clone(),
            Symbol::Function(Function {
                explicit_name: None,
                name: name.name().clone(),
                generic_params: vec![],
                docstring: None,
                arguments,
                return_type,
                throws: None,
                watchers: vec![],
                origin: origin(),
            }),
        )
    }

    fn class(name: &Name, fields: Vec<(&str, Ty)>) -> (Name, Symbol) {
        (
            name.clone(),
            Symbol::Class(Class {
                explicit_name: None,
                constructible: true,
                crossing: baml_sdkgen_types::ClassCrossing::Fields,
                name: name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: fields
                    .into_iter()
                    .map(|(field, ty)| ClassProperty {
                        explicit_name: None,
                        name: BaseName::new(field),
                        docstring: None,
                        ty,
                        json_fallback: false,
                        json_flatten: false,
                        json_rename: None,
                    })
                    .collect(),
                static_methods: vec![],
                instance_methods: vec![],
                origin: origin(),
                json_omit_nulls: false,
            }),
        )
    }

    fn file<'a>(generated: &'a Generated, path: &str) -> &'a str {
        generated
            .files
            .get(&PathBuf::from(path))
            .unwrap_or_else(|| panic!("missing {path}"))
    }

    fn person_pool() -> SymbolPool {
        let person = user("Person");
        SymbolPool::from([
            class(&person, vec![("name", Ty::String), ("age", Ty::Int)]),
            function(
                &user("round_trip_person"),
                vec![argument("person", Ty::Class(person.clone(), vec![].into()))],
                Ty::Class(person, vec![].into()),
            ),
            function(
                &user("round_trip_int"),
                vec![argument("value", Ty::Int)],
                Ty::Int,
            ),
        ])
    }

    #[test]
    fn generic_functions_are_generated_codecs() {
        let t = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, BaseName::new("T")));
        let boxed = user("Box");
        let mut box_class = class(&boxed, vec![("value", t())]);
        if let Symbol::Class(class) = &mut box_class.1 {
            class.generic_params = vec![BaseName::new("T")];
        }
        let mut identity = function(&user("identity"), vec![argument("x", t())], t());
        if let Symbol::Function(function) = &mut identity.1 {
            function.generic_params = vec![BaseName::new("T")];
        }
        let int_box = function(
            &user("int_box"),
            vec![],
            Ty::Class(boxed, vec![Ty::Int].into()),
        );
        let mut callback = function(
            &user("apply"),
            vec![
                argument("x", t()),
                argument("f", callable(vec![(None, t())], t(), Ty::Never)),
            ],
            t(),
        );
        if let Symbol::Function(function) = &mut callback.1 {
            function.generic_params = vec![BaseName::new("T")];
        }
        let pool = SymbolPool::from([
            box_class,
            identity,
            int_box,
            callback,
            function(&user("plain"), vec![argument("x", Ty::Int)], Ty::Int),
        ]);
        let generated = native(&pool);
        assert!(
            generated
                .warnings
                .iter()
                .all(|w| !w.fqn.starts_with("user.")),
            "{:?}",
            generated.warnings
        );
        let native_functions = file(&generated, "native_functions.go");
        assert!(native_functions.contains("func Plain("));
        assert!(
            native_functions.contains("func Identity[T any](ctx_ context.Context, x T, "),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("bamllib.InstanceOf[func(T)](native.Program, "),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("bamllib.Encode(w, x, 0)"),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("bamllib.Decode[T](r, 0)"),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("func Apply[T any]("),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("[T any](f func(context.Context, T) T) bamllib.HostFn"),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("func IntBox("),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("BAMLWrapBox[int64](h)")
                || native_functions.contains("bamllib.Decode[*Box[int64]](r, 0)"),
            "{native_functions}"
        );
        assert!(
            native_functions
                .contains("func (*Box[T]) BAMLCodec() (*bamllib.Codec[*Box[T]], error)"),
            "{native_functions}"
        );
        assert!(!native_functions.contains("CallDynamic"));
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest
                .contains(r#"{Name: "identity", Params: []string{"erased"}, Returns: "erased", "#),
            "{manifest}"
        );
    }

    #[test]
    fn native_backend_keeps_signatures_and_calls_the_library() {
        let pool = person_pool();
        let generated = native(&pool);
        let functions = file(&generated, "native_functions.go");
        for signature in [
            "func RoundTripPerson(ctx_ context.Context, person *Person, options_ ...baml_go.CallOption) (*Person, error) {",
            "func RoundTripInt(ctx_ context.Context, value int64, options_ ...baml_go.CallOption) (int64, error) {",
        ] {
            assert!(functions.contains(signature), "{signature}\n{functions}");
        }
        assert!(functions.contains("native.Program.Begin(ctx_, "));
        assert!(functions.contains("w.WriteSlotInt(value)"));
        assert!(functions.contains("r.ReadSlotInt()"));
        assert!(functions.contains("func NewPerson("));
        assert!(functions.contains("func (r *Person) Name(ctx context.Context) (string, error)"));
        assert!(functions.contains("func (r *Person) Age(ctx context.Context) (int64, error)"));
        assert!(!functions.contains("PersonInput"));
        assert!(!functions.contains("PersonRef"));
        assert!(!functions.contains("ToGo("));
        assert!(!functions.contains("BeginRef("));
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest.contains(r#"{Name: "round_trip_person", Params: []string{"class:Person"}, Returns: "class:Person", Types: []int{0}, ParamNames: []string{"person"}, Defaulted: []bool{false}}"#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#"{Name: "Person", Fields: []string{"name", "age"}, FieldTypes: []string{"string", "int"}}"#),
            "{manifest}"
        );
        assert!(!manifest.contains("Sites:"), "{manifest}");
        assert!(
            manifest.contains(r#"DefaultLibrary:    "baml_sdk""#)
                || manifest.contains(r#"DefaultLibrary: "baml_sdk""#),
            "{manifest}"
        );
        assert!(
            manifest.contains("DefaultLibraryDir: defaultLibraryDir()"),
            "{manifest}"
        );
    }

    #[test]
    fn optional_arguments_use_native_call_options() {
        let name = user("probe");
        let mut defaulted = argument("opt", Ty::Union(vec![Ty::Int, Ty::Null].into()));
        defaulted.default = Some(FunctionArgumentDefault::Null);
        let pool = SymbolPool::from([function(
            &name,
            vec![argument("arg0", Ty::Int), defaulted],
            Ty::Int,
        )]);
        let generated = native(&pool);
        let functions = file(&generated, "native_functions.go");
        assert!(
            functions.contains("type ProbeOption = baml_go.CallOption"),
            "{functions}"
        );
        assert!(
            functions.contains(r#"return baml_go.NativeArgument("user.probe", "opt", value_)"#),
            "{functions}"
        );
        assert!(functions.contains(r#"opts["opt"]"#));
        assert!(functions.contains("w.WriteSlotOmitted()"));
    }

    #[test]
    fn unions_use_flat_slot_dispatch() {
        let pool = SymbolPool::from([function(
            &user("pick"),
            vec![argument(
                "value",
                Ty::Union(vec![Ty::Int, Ty::String].into()),
            )],
            Ty::Union(vec![Ty::Int, Ty::String].into()),
        )]);
        let generated = native(&pool);
        let functions = file(&generated, "native_functions.go");
        let manifest = file(&generated, "native/native.go");
        assert!(
            functions.contains("type IntOrString interface"),
            "{functions}"
        );
        assert!(
            functions.contains("BAMLDecodeIntOrStringSlot(r)"),
            "{functions}"
        );
        assert!(
            functions.contains("value.BAMLEncodeIntOrStringSlot(w)"),
            "{functions}"
        );
        assert!(!functions.contains("IntOrStringRef"), "{functions}");
        assert!(!functions.contains("r.Arm("), "{functions}");
        assert!(!manifest.contains("Sites:"), "{manifest}");
    }

    #[test]
    fn nested_nullable_unions_cross_flat() {
        let nested = || {
            Ty::Union(
                vec![
                    Ty::Union(vec![Ty::Int, Ty::Bool, Ty::Null].into()),
                    Ty::Bool,
                ]
                .into(),
            )
        };
        let pool = SymbolPool::from([function(
            &user("flat"),
            vec![argument("value", nested())],
            nested(),
        )]);
        let generated = native(&pool);
        let functions = file(&generated, "native_functions.go");
        let manifest = file(&generated, "native/native.go");
        assert!(!manifest.contains("Sites:"), "{manifest}");
        assert!(
            functions.contains("PeekSlotTag() == int(bamllib.SlotNull)"),
            "{functions}"
        );
        assert!(functions.contains("WriteSlotNull()"), "{functions}");
    }

    #[test]
    fn unions_the_library_writes_as_one_type_pick_the_arm_by_value() {
        let e0 = user("E0");
        let enum_ = Symbol::Enum(baml_sdkgen_types::Enum {
            explicit_name: None,
            name: e0.clone(),
            docstring: None,
            variants: ["A", "B"]
                .iter()
                .map(|variant| baml_sdkgen_types::EnumVariant {
                    explicit_name: None,
                    name: BaseName::new(*variant),
                    docstring: None,
                    value: (*variant).to_string(),
                    json_rename: None,
                })
                .collect(),
            origin: origin(),
        });
        let union = || {
            Ty::Union(
                vec![
                    Ty::Enum(e0.clone()),
                    Ty::EnumVariant(e0.clone(), BaseName::new("A")),
                ]
                .into(),
            )
        };
        let two = Ty::Union(
            vec![
                Ty::EnumVariant(e0.clone(), BaseName::new("A")),
                Ty::EnumVariant(e0.clone(), BaseName::new("B")),
            ]
            .into(),
        );
        let pool = SymbolPool::from([
            (e0.clone(), enum_),
            function(&user("pick"), vec![argument("value", union())], union()),
            function(&user("two"), vec![argument("value", two.clone())], two),
        ]);
        let generated = native(&pool);
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let functions = file(&generated, "native_functions.go");
        assert!(
            functions.contains("return E0AOrE0BE0A{Value: E0A}"),
            "{functions}"
        );
        assert!(
            functions.contains("return E0OrE0AE0A{Value: E0A}"),
            "{functions}"
        );
        assert!(functions.contains("switch r.PeekSlotTag()"), "{functions}");
        assert!(!functions.contains("r.Mark()"), "{functions}");
        assert!(functions.contains("is not the enum variant"), "{functions}");
        assert!(!functions.contains("SiteCollapsed"), "{functions}");
    }

    #[test]
    fn functions_the_library_cannot_run_are_skipped_with_a_reason() {
        let spec_name = Name::new(BaseName::new("ai"), vec![], BaseName::new("FunctionSpec"));
        let mut spec_class = class(&spec_name, vec![]);
        if let Symbol::Class(class) = &mut spec_class.1 {
            class.crossing = baml_sdkgen_types::ClassCrossing::FunctionSpec;
        }
        let spec = function(
            &user("extract"),
            vec![argument("text", Ty::String)],
            Ty::Class(spec_name, vec![Ty::String].into()),
        );
        let media = function(
            &user("describe_image"),
            vec![argument("img", Ty::Media(baml_base::MediaKind::Image))],
            Ty::String,
        );
        let literal = function(
            &user("hello"),
            vec![],
            Ty::Literal(
                baml_base::Literal::String("hi".to_string()),
                Freshness::Regular,
            ),
        );
        let json_ty = || {
            Ty::TypeAlias(Name::new(
                BaseName::new("baml"),
                vec![BaseName::new("json")],
                BaseName::new("json"),
            ))
        };
        let json = function(&user("parse"), vec![argument("s", Ty::String)], json_ty());
        let keep = function(&user("keep"), vec![argument("j", json_ty())], Ty::Int);
        let pool = SymbolPool::from([spec_class, spec, media, literal, json, keep]);
        let generated = native(&pool);
        let reason = |fqn: &str| -> Option<&SkipWarning> {
            generated.warnings.iter().find(|warning| warning.fqn == fqn)
        };
        assert!(reason("user.extract").is_some_and(|w| w.reason.contains("LLM values")));
        assert!(
            reason("user.describe_image").is_none(),
            "{:?}",
            generated.warnings
        );
        assert!(reason("user.hello").is_none());
        assert!(reason("user.parse").is_none(), "{:?}", generated.warnings);
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("func Hello("));
        assert!(functions.contains("func Parse("));
        assert!(functions.contains("func DescribeImage("));
        assert!(functions.contains(".JSON("), "{functions}");
        assert!(!functions.contains("func Extract("));
    }

    #[test]
    fn primitive_only_package_imports_only_what_it_uses() {
        let pool = SymbolPool::from([function(
            &user("add"),
            vec![argument("a", Ty::Int), argument("b", Ty::Int)],
            Ty::Int,
        )]);
        let generated = native(&pool);
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("func Add("), "{functions}");
        assert!(
            functions.contains("\"example.com/project/baml_sdk/baml_go\""),
            "{functions}"
        );
        assert!(
            !functions.contains("github.com/boundaryml/baml-go"),
            "{functions}"
        );
        assert!(!functions.contains("_bamllib \""), "{functions}");
        for (path, content) in &generated.files {
            for line in content.lines() {
                let trimmed = line.trim();
                let is_const = trimmed.starts_with("const BridgeRuntimeName =");
                if !is_const {
                    assert!(
                        !trimmed.contains("\"github.com/boundaryml/baml-go\"")
                            && !trimmed.contains("\"github.com/boundaryml/baml-go/"),
                        "{} still imports external baml-go module: {trimmed}",
                        path.display()
                    );
                }
            }
        }
        assert!(
            generated
                .files
                .contains_key(&std::path::PathBuf::from("baml_go/types.go"))
        );
        assert!(
            !generated
                .files
                .contains_key(&std::path::PathBuf::from("functions.go"))
        );
        assert!(
            generated
                .files
                .contains_key(&std::path::PathBuf::from("baml_go/bamllib/program.go"))
        );
        for line in functions
            .lines()
            .filter(|line| line.starts_with('\t') && line.ends_with('"'))
        {
            let alias = line.split_whitespace().next().unwrap_or_default();
            let alias = match alias {
                quoted if quoted.starts_with('"') => quoted
                    .trim_matches('"')
                    .rsplit('/')
                    .next()
                    .unwrap_or_default(),
                explicit => explicit,
            };
            assert!(
                functions.contains(&format!("{alias}.")),
                "unused import {line}\n{functions}"
            );
        }
    }

    #[test]
    fn class_of_another_package_uses_its_own_field_names() {
        let duration = Name::new(
            BaseName::new("baml"),
            vec![BaseName::new("time")],
            BaseName::new("Duration"),
        );
        let pool = SymbolPool::from([
            class(&duration, vec![("nanoseconds", Ty::Int)]),
            function(
                &user("dur"),
                vec![argument("d", Ty::Class(duration.clone(), vec![].into()))],
                Ty::Class(duration, vec![].into()),
            ),
        ]);
        let generated = native(&pool);
        let baml_functions = file(&generated, "baml/native_functions.go");
        assert!(
            baml_functions.contains("func (r *TimeDuration) Nanoseconds("),
            "{baml_functions}"
        );
        assert!(!baml_functions.contains("v.baml."), "{baml_functions}");
        let functions = file(&generated, "native_functions.go");
        assert!(
            functions.contains("baml.BAMLDecodeTimeDuration"),
            "{functions}"
        );
    }

    #[test]
    fn class_with_an_underscore_field_crosses_by_its_fields() {
        let secret = user("Secret");
        let pool = SymbolPool::from([
            class(&secret, vec![("name", Ty::String), ("_token", Ty::String)]),
            function(
                &user("mk"),
                vec![argument("n", Ty::String)],
                Ty::Class(secret, vec![].into()),
            ),
        ]);
        let generated = native(&pool);
        assert!(
            !generated
                .warnings
                .iter()
                .any(|warning| warning.fqn == "user.mk"),
            "{:?}",
            generated.warnings
        );
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("func Mk("), "{functions}");
        assert!(file(&generated, "native/native.go").contains("Secret"));
    }

    #[test]
    fn imports_are_decided_by_references_not_comments() {
        let mut documented = function(
            &user("ib"),
            vec![argument("x", Ty::Union(vec![Ty::Int, Ty::Bigint].into()))],
            Ty::Union(vec![Ty::Int, Ty::Bigint].into()),
        );
        if let Symbol::Function(function) = &mut documented.1 {
            function.docstring = Some("Returns a big.Int or an int; see big.NewInt.".to_string());
        }
        let generated = native(&SymbolPool::from([documented]));
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("// Ib Returns a big.Int"), "{functions}");
        let code = super::without_comments_and_strings(functions);
        assert_eq!(
            functions.contains("\"math/big\""),
            super::references(&code, "big"),
            "{functions}"
        );
        assert!(!super::references("x := _bamlbig.Y", "big"));
        assert!(super::references("x := big.NewInt(1)", "big"));
        assert!(!super::references(
            &super::without_comments_and_strings("s := \"user.big.Thing\""),
            "big"
        ));
    }

    #[test]
    fn bigint_literals_are_checked() {
        let five = Ty::Literal(
            baml_base::Literal::Bigint(num_bigint::BigInt::from(5)),
            Freshness::Regular,
        );
        let generated = native(&SymbolPool::from([function(
            &user("lit_big"),
            vec![argument("x", five.clone())],
            five,
        )]));
        let functions = file(&generated, "native_functions.go");
        assert!(
            functions.contains("x.Cmp(baml_go.MustBigIntLiteral(\"5\")) != 0"),
            "{functions}"
        );
        assert!(
            functions.contains("ReadSlotBigIntLiteral(baml_go.MustBigIntLiteral(\"5\"))"),
            "{functions}"
        );
    }

    #[test]
    fn bigint_literal_unions_decode_by_literal_value() {
        let big = |n: i64| {
            Ty::Literal(
                baml_base::Literal::Bigint(num_bigint::BigInt::from(n)),
                Freshness::Regular,
            )
        };
        let union = Ty::Union(vec![big(1), big(2)].into());
        let generated = native(&SymbolPool::from([function(
            &user("lit_bigs"),
            vec![argument("x", union.clone())],
            union,
        )]));
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest.contains(r#"Returns: "union(lit:n:1,lit:n:2)""#),
            "{manifest}"
        );
        let functions = file(&generated, "native_functions.go");
        assert!(!functions.contains("SiteCollapsed"), "{functions}");
        assert!(
            functions.contains("baml_go.MustBigIntLiteral(\"1\")"),
            "{functions}"
        );
        assert!(
            functions.contains("baml_go.MustBigIntLiteral(\"2\")"),
            "{functions}"
        );
        assert!(functions.contains("switch r.PeekSlotTag()"), "{functions}");
        assert!(!functions.contains("r.Mark()"), "{functions}");
    }

    #[test]
    fn manifest_names_parameters_and_defaults() {
        let mut b = argument("b", Ty::Int);
        b.default = Some(FunctionArgumentDefault::Null);
        let generated = native(&SymbolPool::from([function(
            &user("sub"),
            vec![argument("a", Ty::Int), b],
            Ty::Int,
        )]));
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest.contains(r#"ParamNames: []string{"a", "b"}, Defaulted: []bool{false, true}"#),
            "{manifest}"
        );
    }

    #[test]
    fn a_parameter_named_new_does_not_break_the_body() {
        let generated = native(&SymbolPool::from([function(
            &user("f"),
            vec![argument("new", Ty::Int)],
            Ty::List(Box::new(Ty::Int)),
        )]));
        let functions = file(&generated, "native_functions.go");
        assert!(!functions.contains("new("), "{functions}");
        assert!(
            functions.contains("var zero *bamllib.ListRef[int64]"),
            "{functions}"
        );
    }

    #[test]
    fn unions_of_two_lists_use_flat_slot_encoding() {
        let ambiguous =
            || Ty::Union(vec![Ty::List(Box::new(Ty::Int)), Ty::List(Box::new(Ty::String))].into());
        let generated = native(&SymbolPool::from([
            function(&user("takes"), vec![argument("x", ambiguous())], Ty::Int),
            function(&user("gives"), vec![argument("n", Ty::Int)], ambiguous()),
        ]));
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("func Takes("), "{functions}");
        assert!(functions.contains("func Gives("), "{functions}");
        assert!(
            functions.contains("BAMLEncodeIntListOrStringListSlot"),
            "{functions}"
        );
        assert!(
            functions.contains("BAMLDecodeIntListOrStringListSlot"),
            "{functions}"
        );
    }

    fn callable(params: Vec<(Option<&str>, Ty)>, ret: Ty, throws: Ty) -> Ty {
        Ty::Function {
            params: params
                .into_iter()
                .map(|(name, ty)| baml_sdkgen_types::CallableParam {
                    name: name.map(BaseName::new),
                    ty,
                    mode: baml_sdkgen_types::CodegenFunctionParamMode::Required,
                })
                .collect(),
            ret: Box::new(ret),
            throws: Box::new(throws),
        }
    }

    fn method(name: &str, arguments: Vec<FunctionArgument>, return_type: Ty) -> Function {
        let (_, Symbol::Function(function)) = function(&user(name), arguments, return_type) else {
            unreachable!()
        };
        function
    }

    #[test]
    fn methods_are_exported_by_their_class() {
        let counter = user("Counter");
        let (name, mut symbol) = class(&counter, vec![("n", Ty::Int)]);
        if let Symbol::Class(class) = &mut symbol {
            class.instance_methods.push(method(
                "bump",
                vec![argument("by", Ty::Int)],
                Ty::Class(counter.clone(), Box::new([])),
            ));
            class
                .static_methods
                .push(method("zero", vec![], Ty::Class(counter, Box::new([]))));
        }
        let generated = native(&SymbolPool::from([(name, symbol)]));
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let functions = file(&generated, "native_functions.go");
        assert!(
            functions.contains("func (receiver_ *Counter) Bump(ctx_ context.Context, by int64"),
            "{functions}"
        );
        assert!(
            functions.contains("func CounterZero(ctx_ context.Context"),
            "{functions}"
        );
        assert!(functions.contains("w.Arg(\"self\")"), "{functions}");
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest.contains(r#"{Name: "Counter.bump", Owner: "Counter", Params: []string{"class:Counter", "int"}"#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#"ParamNames: []string{"self", "by"}"#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#"{Name: "Counter.zero", Owner: "Counter","#),
            "{manifest}"
        );
    }

    #[test]
    fn callbacks_function_values_and_host_values() {
        let int_to_int = || callable(vec![(None, Ty::Int)], Ty::Int, Ty::Never);
        let host_value = Ty::Class(
            Name::new(
                BaseName::new("baml"),
                vec![BaseName::new("host")],
                BaseName::new("Value"),
            ),
            Box::new([]),
        );
        let generated = native(&SymbolPool::from([
            function(
                &user("apply"),
                vec![argument("f", int_to_int()), argument("x", Ty::Int)],
                Ty::Int,
            ),
            function(
                &user("make_adder"),
                vec![argument("n", Ty::Int)],
                callable(vec![(Some("x"), Ty::Int)], Ty::Int, Ty::Never),
            ),
            function(
                &user("echo_host"),
                vec![argument("v", host_value.clone())],
                host_value,
            ),
        ]));
        let skipped = generated
            .warnings
            .iter()
            .map(|warning| format!("{}: {}", warning.fqn, warning.reason))
            .collect::<Vec<_>>();
        let functions = file(&generated, "native_functions.go");
        let manifest = file(&generated, "native/native.go");
        assert!(
            functions.contains("w.WriteSlotHostFn(native.Program, bridge3HostFn(f))"),
            "{functions}"
        );
        assert!(functions.contains("if !args.Count(1) {"), "{functions}");
        assert!(
            manifest.contains(r#"Params: []string{"fn(int)->int", "int"}"#),
            "{manifest}"
        );
        assert!(
            functions
                .contains("bridge3Closure(r.ReadSlotRefHandle(bamllib.HandleKindFunction, -1))"),
            "{functions}"
        );
        assert!(
            functions.contains("native.Program.BeginValue(ctx, h, timeout, cancel...)"),
            "{functions}"
        );
        if skipped
            .iter()
            .any(|warning| warning.starts_with("user.echo_host"))
        {
            return;
        }
        assert!(functions.contains("HostValue("), "{functions}\n{skipped:?}");
    }

    /// A function type nested in another value stays unavailable, while a
    /// callback with optional parameters is generated with an options struct.
    #[test]
    fn function_types_the_library_cannot_take_are_skipped() {
        let nested = Ty::List(Box::new(callable(
            vec![(None, Ty::Int)],
            Ty::Int,
            Ty::Never,
        )));
        let optional = Ty::Function {
            params: vec![baml_sdkgen_types::CallableParam {
                name: Some(BaseName::new("y")),
                ty: Ty::Int,
                mode: baml_sdkgen_types::CodegenFunctionParamMode::Optional,
            }]
            .into_iter()
            .collect(),
            ret: Box::new(Ty::Int),
            throws: Box::new(Ty::Never),
        };
        let generated = native(&SymbolPool::from([
            function(&user("hof"), vec![argument("fs", nested)], Ty::Int),
            function(&user("opt"), vec![argument("f", optional)], Ty::Int),
        ]));
        let reason = |fqn: &str| {
            generated
                .warnings
                .iter()
                .find(|warning| warning.fqn == fqn)
                .map(|warning| warning.reason.clone())
                .unwrap_or_default()
        };
        assert!(!reason("user.hof").is_empty(), "hof is generated");
        assert!(
            reason("user.opt").is_empty(),
            "optional callback param should be supported: {}",
            reason("user.opt")
        );
        let native_fn = file(&generated, "native_functions.go");
        assert!(native_fn.contains("Opt("), "{native_fn}");
    }

    #[test]
    fn native_union_arity_is_unlimited_by_default() {
        let wide = Ty::Union(vec![Ty::Int, Ty::String, Ty::Bool, Ty::Float].into());
        let pool = SymbolPool::from([function(
            &user("f"),
            vec![argument("x", wide.clone())],
            wide,
        )]);
        let nat = native(&pool);
        let native_fn = file(&nat, "native_functions.go");
        assert!(
            native_fn.contains("x BoolOrFloatOrIntOrString"),
            "{native_fn}"
        );
    }

    #[test]
    fn cross_package_recursive_alias_uses_scoped_native_helpers() {
        let tree_name = Name::new(BaseName::new("models"), vec![], BaseName::new("Tree"));
        let tree_alias = (
            tree_name.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: tree_name.clone(),
                resolves_to: Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(Ty::TypeAlias(tree_name.clone())),
                },
                recursive: true,
                origin: origin(),
            }),
        );
        let models_fn_name = Name::new(BaseName::new("models"), vec![], BaseName::new("echo_tree"));
        let pool = SymbolPool::from([
            tree_alias,
            function(
                &models_fn_name,
                vec![argument("t", Ty::TypeAlias(tree_name.clone()))],
                Ty::TypeAlias(tree_name.clone()),
            ),
            function(
                &user("round_trip"),
                vec![argument("t", Ty::TypeAlias(tree_name.clone()))],
                Ty::TypeAlias(tree_name),
            ),
        ]);
        let nat = native(&pool);
        let models_nat = file(&nat, "packages/models/native_functions.go");
        let root_nat = file(&nat, "native_functions.go");
        assert!(models_nat.contains("func encodeTreeSlot("), "{models_nat}");
        assert!(root_nat.contains("func encodeTreeSlot("), "{root_nat}");
    }

    #[test]
    fn untagged_literal_union_checks_literal_value() {
        let lit_union = Ty::Union(
            vec![
                Ty::Literal(
                    baml_base::Literal::String("draft".to_string()),
                    Freshness::Regular,
                ),
                Ty::Literal(
                    baml_base::Literal::String("published".to_string()),
                    Freshness::Regular,
                ),
            ]
            .into(),
        );
        let pool = SymbolPool::from([function(
            &user("status"),
            vec![argument("s", lit_union.clone())],
            lit_union,
        )]);
        let generated = try_to_source_code(&pool, &options(), None).expect("native generation");
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains(r#"case "draft":"#), "{functions}");
        assert!(functions.contains(r#"case "published":"#), "{functions}");
        assert!(functions.contains("switch r.PeekSlotTag()"), "{functions}");
        assert!(!functions.contains("r.Mark()"), "{functions}");
    }

    #[test]
    fn interface_only_package_view_collision_tuple_impl_and_as_method_collision() {
        let iface_name = Name::new(BaseName::new("models"), vec![], BaseName::new("Source"));
        let impl_class = user("Reader");
        let ret_tuple = Ty::Tuple(vec![Ty::Int, Ty::String].into());
        let read_fn = baml_sdkgen_types::ImplementationMethod {
            function: method("read", vec![], ret_tuple.clone()),
            is_instance: true,
            default: false,
            access: baml_sdkgen_types::MethodAccess::Plain,
        };
        let iface = (
            iface_name.clone(),
            Symbol::Interface(baml_sdkgen_types::Interface {
                name: iface_name,
                self_param: BaseName::new("Self"),
                requires: vec![],
                generic_params: vec![],
                associated_types: vec![],
                fields: vec![],
                methods: vec![baml_sdkgen_types::InterfaceMethod {
                    function: method("read", vec![], ret_tuple),
                    is_instance: true,
                    default: false,
                }],
                implementations: vec![baml_sdkgen_types::Implementation {
                    for_ty: Ty::Class(impl_class.clone(), Box::new([])),
                    generic_params: vec![],
                    interface_args: vec![],
                    associated_types: vec![],
                    methods: vec![read_fn],
                }],
                origin: origin(),
            }),
        );
        let local_iface = user("Local");
        let local_view_collision = user("LocalView");
        let pool = SymbolPool::from([
            iface,
            class(&impl_class, vec![("as_source", Ty::String)]),
            (
                local_iface.clone(),
                Symbol::Interface(baml_sdkgen_types::Interface {
                    name: local_iface,
                    self_param: BaseName::new("Self"),
                    requires: vec![],
                    generic_params: vec![],
                    associated_types: vec![],
                    fields: vec![],
                    methods: vec![],
                    implementations: vec![],
                    origin: origin(),
                }),
            ),
            class(&local_view_collision, vec![("x", Ty::Int)]),
        ]);
        let nat = native(&pool);
        let models_types = file(&nat, "packages/models/types.go");
        assert!(
            models_types.contains("type SourceView interface"),
            "{models_types}"
        );
        let root_types = file(&nat, "types.go");
        assert!(
            root_types.contains("func (value_ *Reader) AsSource() models.SourceView"),
            "{root_types}"
        );
        let root_functions = file(&nat, "native_functions.go");
        assert!(
            root_functions.contains("func (r *Reader) AsSource_"),
            "colliding field getter should be suffixed:\n{root_functions}"
        );
        assert!(
            root_types.contains("*bamllib.Tuple2Ref[int64, string]"),
            "tuple method should return *Tuple2Ref handle:\n{root_types}"
        );
        assert_eq!(
            root_types.matches("type LocalView ").count(),
            0,
            "colliding class and interface view must both be disambiguated:\n{root_types}"
        );
    }

    #[test]
    fn dependency_package_classes_get_baml_codec_in_declaring_package() {
        let dep_class = Name::new(BaseName::new("models"), vec![], BaseName::new("Duration"));
        let pool = SymbolPool::from([
            class(&dep_class, vec![("ms", Ty::Int)]),
            function(&user("ping"), vec![], Ty::Int),
        ]);
        let nat = native(&pool);
        let models_nat = file(&nat, "packages/models/native_functions.go");
        assert!(
            models_nat.contains("func (*Duration) BAMLCodec()"),
            "{models_nat}"
        );
        let root_nat = file(&nat, "native_functions.go");
        assert!(!root_nat.contains("Duration) BAMLCodec"), "{root_nat}");
    }

    #[test]
    fn generic_returned_function_helper_declares_type_parameters() {
        let t_param = baml_type::ParamTy::new(0, BaseName::new("T"));
        let t_ty = Ty::TypeVar(t_param.clone());
        let (_, Symbol::Function(mut f)) = function(
            &user("make_identity"),
            vec![argument("seed", t_ty.clone())],
            callable(vec![(Some("value"), t_ty.clone())], t_ty, Ty::Never),
        ) else {
            unreachable!()
        };
        f.generic_params = vec![t_param.name().clone()];
        let pool = SymbolPool::from([(user("make_identity"), Symbol::Function(f))]);
        let nat = native(&pool);
        let fns = file(&nat, "native_functions.go");
        assert!(
            fns.contains("func returnedFunction[T any](h *bamllib.Handle)"),
            "{fns}"
        );
        assert!(
            fns.contains(
                "returnedFunction[T](r.ReadSlotRefHandle(bamllib.HandleKindFunction, -1))"
            ),
            "{fns}"
        );
        assert!(!fns.contains("c.ReturnsAt("), "{fns}");
    }

    #[test]
    fn optional_type_mismatch_aborts_call_and_string_literal_err_is_preserved() {
        let mut opt_arg = argument("opt", Ty::Int);
        opt_arg.default = Some(FunctionArgumentDefault::Null);
        let pool = SymbolPool::from([
            function(
                &user("with_opt"),
                vec![argument("a", Ty::Int), opt_arg],
                Ty::Int,
            ),
            function(
                &user("lit_err"),
                vec![],
                Ty::Literal(
                    baml_base::Literal::String("err_".to_string()),
                    Freshness::Regular,
                ),
            ),
        ]);
        let nat = native(&pool);
        let fns = file(&nat, "native_functions.go");
        assert!(fns.contains("call.Abort()"), "{fns}");
        assert!(
            fns.contains(r#"result := r.ReadSlotStringLiteral("err_")"#),
            "{fns}"
        );
    }

    #[test]
    fn bridge3_single_type_handle_schema_passes_go_vet_and_compile() {
        let team = user("Team");
        let person = user("Person");
        let free_plan = user("FreePlan");
        let pro_plan = user("ProPlan");
        let billing = user("Billing");
        let account = user("Account");
        let cache_entry = user("CacheEntry");
        let progress = user("Progress");
        let counter = user("Counter");
        let document = user("Document");
        let invalid_age = user("InvalidAge");

        let cls = |n: &Name| Ty::Class(n.clone(), Box::new([]));
        let opt = |t: Ty| Ty::Union(vec![t, Ty::Null].into());

        let (counter_name, mut counter_sym) = class(&counter, vec![("value", Ty::Int)]);
        if let Symbol::Class(c) = &mut counter_sym {
            c.instance_methods
                .push(method("inc", vec![argument("by", Ty::Int)], Ty::Int));
        }

        let mut set_adult_age = function(
            &user("set_adult_age"),
            vec![argument("p", cls(&person)), argument("age", Ty::Int)],
            cls(&person),
        );
        if let Symbol::Function(f) = &mut set_adult_age.1 {
            f.throws = Some(cls(&invalid_age));
        }

        let pool = SymbolPool::from([
            class(
                &team,
                vec![
                    ("name", Ty::String),
                    ("tags", Ty::List(Box::new(Ty::String))),
                    ("parent", opt(cls(&team))),
                ],
            ),
            class(
                &person,
                vec![("name", Ty::String), ("age", Ty::Int), ("team", cls(&team))],
            ),
            class(&free_plan, vec![("max_teams", Ty::Int)]),
            class(
                &pro_plan,
                vec![("seats", Ty::Int), ("coupon", opt(Ty::String))],
            ),
            (
                billing.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: billing.clone(),
                    resolves_to: Ty::Union(vec![cls(&free_plan), cls(&pro_plan)].into()),
                    recursive: false,
                    origin: origin(),
                }),
            ),
            class(
                &account,
                vec![("owner", cls(&person)), ("billing", Ty::TypeAlias(billing))],
            ),
            class(&cache_entry, vec![("key", Ty::String), ("hits", Ty::Int)]),
            class(&progress, vec![("step", Ty::Int), ("label", Ty::String)]),
            (counter_name, counter_sym),
            class(
                &document,
                vec![("title", Ty::String), ("payload", Ty::Uint8Array)],
            ),
            class(&invalid_age, vec![("age", Ty::Int), ("reason", Ty::String)]),
            function(
                &user("rename_team"),
                vec![argument("t", cls(&team)), argument("new_name", Ty::String)],
                cls(&team),
            ),
            function(
                &user("add_tag"),
                vec![argument("t", cls(&team)), argument("tag", Ty::String)],
                Ty::Int,
            ),
            function(
                &user("make_roster"),
                vec![argument("ada", cls(&person)), argument("bob", cls(&person))],
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(opt(cls(&person))),
                },
            ),
            function(
                &user("make_cycle"),
                vec![argument("a", cls(&team)), argument("b", cls(&team))],
                cls(&team),
            ),
            function(&user("force_gc"), vec![], Ty::Int),
            function(
                &user("process_steps"),
                vec![
                    argument("p", cls(&progress)),
                    argument(
                        "on_step",
                        callable(vec![(None, cls(&progress))], Ty::Null, Ty::Never),
                    ),
                ],
                Ty::String,
            ),
            function(
                &user("make_incrementer"),
                vec![argument("c", cls(&counter))],
                callable(vec![(Some("by"), Ty::Int)], Ty::Int, Ty::Never),
            ),
            function(
                &user("make_async_team"),
                vec![argument("name", Ty::String)],
                Ty::Future(Box::new(cls(&team)), Box::new(Ty::Never)),
            ),
            function(
                &user("echo_doc"),
                vec![argument("d", cls(&document))],
                cls(&document),
            ),
            set_adult_age,
            function(
                &user("echo_string"),
                vec![argument("s", Ty::String)],
                Ty::String,
            ),
            function(
                &user("echo_bigint"),
                vec![argument("n", Ty::Bigint)],
                Ty::Bigint,
            ),
            function(
                &user("make_pair"),
                vec![argument("a", Ty::Int), argument("b", Ty::String)],
                Ty::Tuple(vec![Ty::Int, Ty::String].into()),
            ),
            function(
                &user("inspect_cache"),
                vec![argument("e", cls(&cache_entry))],
                cls(&cache_entry),
            ),
        ]);

        let opts = GoGenOptions {
            naming_convention: NamingConvention::Language,
            sdk_import_path: "baml.local/bridge3/baml_sdk",
            package_name: DEFAULT_PACKAGE_NAME,
            max_typed_union_arity: DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY,
        };
        let generated = try_to_source_code(&pool, &opts, None).expect("generate Bridge3 Go SDK");
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);

        let fns = file(&generated, "native_functions.go");
        for forbidden in [
            "TeamRef",
            "TeamInput",
            "PersonRef",
            "PersonInput",
            "StringRef",
            "BytesRef",
            "BigIntRef",
            "ToGo(",
            "FromGo(",
        ] {
            assert!(
                !fns.contains(forbidden),
                "unexpected {forbidden} in:\n{fns}"
            );
        }

        // If `go` is installed, verify `go vet ./...` and `go test -c` on both
        // purego and cgo builds!
        let Ok(which) = std::process::Command::new("which").arg("go").output() else {
            return;
        };
        if !which.status.success() {
            return;
        }
        let go_bin = String::from_utf8_lossy(&which.stdout).trim().to_string();
        let tmp = std::env::temp_dir().join(format!("sdkgen_go_b3_vet_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let sdk_dir = tmp.join("baml_sdk");
        for (rel, content) in &generated.files {
            let dst = sdk_dir.join(rel);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::write(&dst, content).unwrap();
        }
        std::fs::write(
            tmp.join("go.mod"),
            "module baml.local/bridge3\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n",
        )
        .unwrap();
        let baml_go_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_go");
        let sum = std::fs::read_to_string(baml_go_dir.join("bamllib/go.sum")).unwrap();
        std::fs::write(tmp.join("go.sum"), sum).unwrap();
        std::fs::write(
            tmp.join("compile_check_test.go"),
            r#"package compilecheck

import (
	"context"
	"errors"
	"math/big"
	"testing"

	sdk "baml.local/bridge3/baml_sdk"
	baml_go "baml.local/bridge3/baml_sdk/baml_go"
)

func TestCompileSurface(t *testing.T) {
	ctx := context.Background()
	tags, _ := sdk.NewListRef[string](ctx, "go")
	team, _ := sdk.NewTeam(ctx, "Core", tags, nil)
	person, _ := sdk.NewPerson(ctx, "Ada", 36, team)
	_, _ = sdk.RenameTeam(ctx, team, "Bridge3")
	_, _ = sdk.AddTag(ctx, team, "v2")
	roster, _ := sdk.MakeRoster(ctx, person, person)
	_, _, _ = roster.Get(ctx, "lead")
	_, _ = sdk.NewMapRef[string, *sdk.Person](ctx, sdk.MapEntry[string, *sdk.Person]{Key: "k", Value: person})
	_, _ = sdk.NewTuple2Ref[int64, string](ctx, 1, "a")
	pro, _ := sdk.NewProPlan(ctx, 10, nil)
	s := "LAUNCH"
	_ = pro.SetCoupon(ctx, &s)
	_ = pro.SetCoupon(ctx, nil)
	acct, _ := sdk.NewAccount(ctx, person, pro)
	b, _ := acct.Billing(ctx)
	_, _ = b.(*sdk.ProPlan)
	free, _ := sdk.NewFreePlan(ctx, 3)
	_ = acct.SetBilling(ctx, free)
	_, _ = sdk.MakeCycle(ctx, team, team)
	_, _ = team.Repr(ctx)
	entry, _ := sdk.NewCacheEntry(ctx, "k", 0)
	_, _ = sdk.InspectCache(ctx, entry)
	w, _ := entry.Downgrade(ctx)
	_, _, _ = w.Upgrade(ctx)
	prog, _ := sdk.NewProgress(ctx, 0, "init")
	_, _ = sdk.ProcessSteps(ctx, prog, func(cbCtx context.Context, p *sdk.Progress) {
		_, _ = p.Step(cbCtx)
		_, _ = p.Label(cbCtx)
		_ = p.SetLabel(cbCtx, "done")
	})
	c, _ := sdk.NewCounter(ctx, 1)
	inc, _ := sdk.MakeIncrementer(ctx, c)
	_, _ = inc(ctx, 2)
	_, _ = c.Inc(ctx, 3)
	fut, _ := sdk.MakeAsyncTeam(ctx, "a")
	_, _ = fut.Await(ctx)
	doc, _ := sdk.NewDocument(ctx, "t", []byte("hi"))
	_, _ = sdk.EchoDoc(ctx, doc)
	_, _ = doc.Payload(ctx)
	_ = doc.SetPayload(ctx, []byte("bye"))
	_, err := sdk.SetAdultAge(ctx, person, 12)
	var thrown *sdk.ThrownError[*sdk.InvalidAge]
	_ = errors.As(err, &thrown)
	var be *baml_go.BamlError
	_ = errors.As(err, &be)
	_, _ = sdk.EchoString(ctx, "hi")
	_, _ = sdk.EchoBigint(ctx, big.NewInt(42))
	pair, _ := sdk.MakePair(ctx, 42, "answer")
	_, _ = pair.Item0(ctx)
	_, _ = pair.Item1(ctx)
}
"#,
        )
        .unwrap();

        let vet = std::process::Command::new(&go_bin)
            .current_dir(&tmp)
            .args(["vet", "./..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go vet");
        let build_cgo = std::process::Command::new(&go_bin)
            .current_dir(&tmp)
            .args(["test", "-tags", "bamllib_cgo", "-c", "-o", "/dev/null", "."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go test -tags bamllib_cgo -c");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(
            vet.status.success(),
            "go vet ./... failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&vet.stdout),
            String::from_utf8_lossy(&vet.stderr),
        );
        assert!(
            build_cgo.status.success(),
            "go test -tags bamllib_cgo -c failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&build_cgo.stdout),
            String::from_utf8_lossy(&build_cgo.stderr),
        );
    }

    #[test]
    fn stdlib_unions_and_generic_function_fields_pass_go_vet() {
        let reflect = |n: &str| Name::new(BaseName::new("reflect"), vec![], BaseName::new(n));
        let baml_pkg = |n: &str| Name::new(BaseName::new("baml"), vec![], BaseName::new(n));
        let cls = |n: &Name| Ty::Class(n.clone(), Box::new([]));

        // 1. `reflect` package with a wide 14-arm union (including classes with ReflectedType/Media fields)
        let r_type = reflect("Type");
        let r_arms = [
            "Array",
            "Class",
            "Enum",
            "Float",
            "Function",
            "Int",
            "Literal",
            "Map",
            "Media",
            "Null",
            "Primitive",
            "String",
            "Tuple",
            "Union",
        ];
        let mut symbols: Vec<(Name, Symbol)> = Vec::new();
        let mut r_union_members = Vec::new();
        for arm in r_arms {
            let n = reflect(arm);
            r_union_members.push(cls(&n));
            let fields = match arm {
                "Array" => vec![("item", Ty::TypeAlias(r_type.clone()))],
                "Class" => vec![("name", Ty::String), ("meta", Ty::Type)],
                "Media" => vec![("img", Ty::Media(baml_base::MediaKind::Image))],
                "Tuple" => vec![("slots", Ty::List(Box::new(Ty::TypeAlias(r_type.clone()))))],
                _ => vec![("label", Ty::String)],
            };
            symbols.push(class(&n, fields));
        }
        symbols.push((
            r_type.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: r_type,
                resolves_to: Ty::Union(r_union_members.into()),
                recursive: true,
                origin: origin(),
            }),
        ));
        // Also add an unrenderable class (`ClassPendingType` with an unsupported
        // field) referenced by an unrenderable union in `reflect`: neither the
        // class nor the union may leak into `native_functions.go`.
        let pending = reflect("ClassPendingType");
        symbols.push(class(&pending, vec![("raw", Ty::Unknown)]));
        let unrenderable_alias = reflect("PendingOrString");
        symbols.push((
            unrenderable_alias.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: unrenderable_alias,
                resolves_to: Ty::Union(vec![cls(&pending), Ty::String].into()),
                recursive: false,
                origin: origin(),
            }),
        ));

        // 2. `baml` package with a recursive union alias (`BoolOrFloatOrIntOr7More`-like)
        //    and a generic class `Task<T, E>` with required + optional function-typed fields
        let b_val = baml_pkg("Value");
        let b_arr = baml_pkg("JsonArray");
        let b_obj = baml_pkg("JsonObject");
        let b_null = baml_pkg("JsonNull");
        let b_extra1 = baml_pkg("Extra1");
        let b_extra2 = baml_pkg("Extra2");
        let b_extra3 = baml_pkg("Extra3");
        symbols.push(class(
            &b_arr,
            vec![("items", Ty::List(Box::new(Ty::TypeAlias(b_val.clone()))))],
        ));
        symbols.push(class(
            &b_obj,
            vec![(
                "entries",
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(Ty::TypeAlias(b_val.clone())),
                },
            )],
        ));
        symbols.push(class(&b_null, vec![]));
        symbols.push(class(&b_extra1, vec![("a", Ty::Int)]));
        symbols.push(class(&b_extra2, vec![("b", Ty::String)]));
        symbols.push(class(&b_extra3, vec![("c", Ty::Bool)]));
        symbols.push((
            b_val.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: b_val.clone(),
                resolves_to: Ty::Union(
                    vec![
                        Ty::Bool,
                        Ty::Float,
                        Ty::Int,
                        Ty::String,
                        cls(&b_arr),
                        cls(&b_obj),
                        cls(&b_null),
                        cls(&b_extra1),
                        cls(&b_extra2),
                        cls(&b_extra3),
                    ]
                    .into(),
                ),
                recursive: true,
                origin: origin(),
            }),
        ));
        symbols.push(function(
            &baml_pkg("echo_value"),
            vec![argument("v", Ty::TypeAlias(b_val.clone()))],
            Ty::TypeAlias(b_val),
        ));

        let t_var = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, BaseName::new("T")));
        let e_var = || Ty::TypeVar(baml_sdkgen_types::ParamTy::new(1, BaseName::new("E")));
        let task_name = baml_pkg("Task");
        let mut task_sym = class(
            &task_name,
            vec![
                ("run", callable(vec![], t_var(), e_var())),
                (
                    "fallback",
                    Ty::Union(vec![callable(vec![], t_var(), e_var()), Ty::Null].into()),
                ),
            ],
        );
        if let Symbol::Class(c) = &mut task_sym.1 {
            c.generic_params = vec![BaseName::new("T"), BaseName::new("E")];
        }
        symbols.push(task_sym);
        symbols.push(function(&user("ping"), vec![], Ty::Int));

        let pool = SymbolPool::from_iter(symbols);
        let opts = GoGenOptions {
            naming_convention: NamingConvention::Language,
            sdk_import_path: "baml.local/stdlibcheck/baml_sdk",
            package_name: DEFAULT_PACKAGE_NAME,
            max_typed_union_arity: DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY,
        };
        let generated = try_to_source_code(&pool, &opts, None).expect("generate stdlib SDK");

        let reflect_nat = file(&generated, "packages/reflect/native_functions.go");
        assert!(
            reflect_nat.contains("type ArrayOrClassOrEnumOr11More interface"),
            "{reflect_nat}"
        );
        assert!(
            !reflect_nat.contains("ClassPendingType"),
            "unrenderable union arm must not leak into native_functions.go:\n{reflect_nat}"
        );
        let baml_nat = file(&generated, "baml/native_functions.go");
        assert!(
            baml_nat.contains("type BoolOrExtra1OrExtra2Or7More interface")
                || baml_nat.contains("BAMLDecodeBoolOr"),
            "{baml_nat}"
        );
        assert!(
            baml_nat.contains(
                "baml_go.ReturnedFunction[func(context.Context, ...baml_go.CallOption) (T, error)]"
            ),
            "{baml_nat}"
        );

        let Ok(which) = std::process::Command::new("which").arg("go").output() else {
            return;
        };
        if !which.status.success() {
            return;
        }
        let go_bin = String::from_utf8_lossy(&which.stdout).trim().to_string();
        let tmp = std::env::temp_dir().join(format!("sdkgen_go_stdlib_vet_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let sdk_dir = tmp.join("baml_sdk");
        for (rel, content) in &generated.files {
            let dst = sdk_dir.join(rel);
            std::fs::create_dir_all(dst.parent().unwrap()).unwrap();
            std::fs::write(&dst, content).unwrap();
        }
        std::fs::write(
            tmp.join("go.mod"),
            "module baml.local/stdlibcheck\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n",
        )
        .unwrap();
        let baml_go_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_go");
        let sum = std::fs::read_to_string(baml_go_dir.join("bamllib/go.sum")).unwrap();
        std::fs::write(tmp.join("go.sum"), sum).unwrap();

        let vet = std::process::Command::new(&go_bin)
            .current_dir(&tmp)
            .args(["vet", "./..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go vet");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(
            vet.status.success(),
            "go vet ./... on stdlib schema failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&vet.stdout),
            String::from_utf8_lossy(&vet.stderr),
        );
    }

    #[test]
    fn decode_realized_ty_matches_all_golden_fixtures_in_go() {
        use std::fmt::Write as _;

        use baml_type::{
            Freshness, Literal, RealizedTy,
            realized_wire::{WireHead, encode_realized_ty, golden_fixtures},
        };

        let Ok(which) = std::process::Command::new("which").arg("go").output() else {
            return;
        };
        if !which.status.success() {
            return;
        }
        let go_bin = String::from_utf8_lossy(&which.stdout).trim().to_string();

        let mut fixtures = golden_fixtures();
        fixtures.push((
            "literal_i64_min",
            RealizedTy::Literal(Literal::Int(i64::MIN), Freshness::Regular),
        ));
        fixtures.push((
            "literal_i64_max",
            RealizedTy::Literal(Literal::Int(i64::MAX), Freshness::Fresh),
        ));
        fixtures.push((
            "class_describe_id_zero",
            RealizedTy::Class(WireHead::new(0, Some(0), "user.Zero"), Box::new([])),
        ));

        let mut go_cases = String::new();
        for (label, ty) in &fixtures {
            let bytes = encode_realized_ty(ty);
            let mut hex_str = String::with_capacity(bytes.len() * 2);
            for b in &bytes {
                let _ = write!(hex_str, "{b:02x}");
            }
            let _ = writeln!(go_cases, "\t\t{{{label:?}, {hex_str:?}}},");
        }

        let tmp = std::env::temp_dir().join(format!("sdkgen_go_golden_rt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let bamllib_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_go/bamllib");
        let bamllib_abs = std::fs::canonicalize(&bamllib_dir).unwrap();
        let baml_go_abs = std::fs::canonicalize(bamllib_dir.parent().unwrap()).unwrap();

        std::fs::write(
            tmp.join("go.mod"),
            format!(
                "module baml.local/golden\n\ngo 1.25.0\n\n\
                 require github.com/boundaryml/baml-go v0.0.0\n\
                 require github.com/boundaryml/baml-go/bamllib v0.0.0\n\
                 replace github.com/boundaryml/baml-go => {}\n\
                 replace github.com/boundaryml/baml-go/bamllib => {}\n",
                baml_go_abs.display(),
                bamllib_abs.display(),
            ),
        )
        .unwrap();
        let sum = std::fs::read_to_string(bamllib_dir.join("go.sum")).unwrap();
        std::fs::write(tmp.join("go.sum"), sum).unwrap();

        let test_go = format!(
            r#"package golden

import (
	"encoding/hex"
	"math"
	"math/big"
	"testing"

	"github.com/boundaryml/baml-go/bamllib"
)

func TestGoldenFixturesParity(t *testing.T) {{
	cases := []struct {{
		label string
		hex   string
	}}{{
{go_cases}	}}
	byLabel := map[string]*bamllib.RealizedTy{{}}
	for _, tc := range cases {{
		raw, err := hex.DecodeString(tc.hex)
		if err != nil {{
			t.Fatalf("%s: bad hex: %v", tc.label, err)
		}}
		got, err := bamllib.DecodeRealizedTy(raw)
		if err != nil {{
			t.Fatalf("%s: DecodeRealizedTy failed: %v", tc.label, err)
		}}
		byLabel[tc.label] = got
	}}
	if len(byLabel) < 24 {{
		t.Fatalf("expected >= 24 fixtures, got %d", len(byLabel))
	}}
	if got := byLabel["literal_i64_min"]; got.Literal.Int != math.MinInt64 {{
		t.Fatalf("i64_min = %d", got.Literal.Int)
	}}
	if got := byLabel["literal_i64_max"]; got.Literal.Int != math.MaxInt64 || got.Freshness != bamllib.FreshnessFresh {{
		t.Fatalf("i64_max = %+v", got)
	}}
	if got := byLabel["class_describe_id_zero"]; got.Head.DescribeTypeID == nil || *got.Head.DescribeTypeID != 0 {{
		t.Fatalf("describe_id_zero = %+v", got.Head)
	}}
	hugePos, _ := new(big.Int).SetString("12345678901234567890123456789012345678901234567890", 10)
	if got := byLabel["literal_bigint_pos_huge"]; got.Literal.Bigint.Cmp(hugePos) != 0 {{
		t.Fatalf("bigint_pos_huge = %v", got.Literal.Bigint)
	}}
	if got := byLabel["literal_bigint_neg_huge"]; got.Literal.Bigint.Cmp(new(big.Int).Neg(hugePos)) != 0 || got.Freshness != bamllib.FreshnessFresh {{
		t.Fatalf("bigint_neg_huge = %+v", got)
	}}
	if got := byLabel["literal_bigint_zero"]; got.Literal.Bigint.Sign() != 0 {{
		t.Fatalf("bigint_zero = %v", got.Literal.Bigint)
	}}
	fn := byLabel["function"]
	if len(fn.Params) != 3 || fn.Params[0].Name != nil || fn.Params[1].Name == nil || *fn.Params[1].Name != "" || fn.Params[2].Name == nil || *fn.Params[2].Name != "limit" || fn.Params[2].Mode != bamllib.FunctionParamOptional {{
		t.Fatalf("function params mismatch: %+v", fn.Params)
	}}
	if got := byLabel["class_generic"]; got.Head.TypeTag != 0x1111222233334444 || got.Head.DescribeTypeID == nil || *got.Head.DescribeTypeID != 7 || got.Head.QualifiedName != "user.Box" || len(got.TypeArgs) != 2 {{
		t.Fatalf("class_generic = %+v", got)
	}}
	if got := byLabel["class_anonymous"]; got.Head.DescribeTypeID != nil || got.Head.TypeTag != 0xDEADBEEFCAFEBABE {{
		t.Fatalf("class_anonymous = %+v", got)
	}}
	if got := byLabel["tuple"]; got.Kind != bamllib.RealizedTyTuple || len(got.Elements) != 3 {{
		t.Fatalf("tuple = %+v", got)
	}}
}}
"#
        );
        std::fs::write(tmp.join("golden_test.go"), test_go).unwrap();

        let out = std::process::Command::new(&go_bin)
            .current_dir(&tmp)
            .args(["test", "-count=1", "-v", "."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go test for golden fixtures");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            out.status.success(),
            "Go golden fixture parity test failed:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr),
        );
    }

    // Finding 7 (#5108020306): Bridge3 class constructors (`NewFoo`) must be
    // allocated in GoNames alongside other package declarations so `class Foo`
    // and `function new_foo() -> int` never collide.
    #[test]
    fn class_constructor_does_not_collide_with_new_foo_function() {
        let foo = user("Foo");
        let new_foo = user("new_foo");
        let pool = SymbolPool::from([
            class(&foo, vec![("x", Ty::Int)]),
            function(&new_foo, vec![], Ty::Int),
        ]);
        let generated = native(&pool);
        let native_fns = file(&generated, "native_functions.go");
        assert!(
            !native_fns.contains("func NewFoo("),
            "colliding constructor and function must both be disambiguated:\n{native_fns}"
        );
        let new_foo_decls: Vec<&str> = native_fns
            .lines()
            .filter(|line| line.starts_with("func NewFoo"))
            .collect();
        assert_eq!(
            new_foo_decls.len(),
            2,
            "expected 2 distinct disambiguated NewFoo_* declarations, got: {new_foo_decls:?}"
        );
        assert_ne!(
            new_foo_decls[0], new_foo_decls[1],
            "constructor and function declarations must be distinct"
        );

        let Some(go_bin) = ["go", "/usr/local/go/bin/go"].into_iter().find(|bin| {
            std::process::Command::new(bin)
                .arg("version")
                .output()
                .is_ok()
        }) else {
            return;
        };

        let tmp = std::env::temp_dir().join(format!(
            "baml_sdkgen_go_ctor_collision_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let sdk_dir = tmp.join("baml_sdk");
        std::fs::create_dir_all(&sdk_dir).unwrap();
        for (rel, content) in &generated.files {
            let dest = sdk_dir.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dest, content).unwrap();
        }
        let bamllib_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_go/bamllib");
        let go_mod = "module example.com/project\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n";
        std::fs::write(tmp.join("go.mod"), go_mod).unwrap();
        std::fs::write(
            tmp.join("go.sum"),
            std::fs::read_to_string(bamllib_dir.join("go.sum")).unwrap(),
        )
        .unwrap();

        let vet = std::process::Command::new(go_bin)
            .current_dir(&tmp)
            .args(["vet", "./baml_sdk/..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go vet");
        let build = std::process::Command::new(go_bin)
            .current_dir(&tmp)
            .args(["build", "./baml_sdk/..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go build");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            vet.status.success(),
            "go vet failed on class Foo + function new_foo:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&vet.stdout),
            String::from_utf8_lossy(&vet.stderr),
        );
        assert!(
            build.status.success(),
            "go build failed on class Foo + function new_foo:\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr),
        );
    }

    // Finding 8 (#5108020312): supported_go_type must recurse into GoTy::Future
    // so an alias `type F = Future<Hidden>` is omitted when `Hidden` is omitted.
    #[test]
    fn future_alias_to_unsupported_class_is_omitted() {
        let hidden = user("Hidden");
        let alias_name = user("HiddenFuture");
        let pool = SymbolPool::from([
            // Class with an unsupported field type (function returning function)
            // so `Hidden` is omitted from renderable classes.
            class(&hidden, vec![("bad", Ty::Resource)]),
            (
                alias_name.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: alias_name,
                    resolves_to: Ty::Future(
                        Box::new(Ty::Class(hidden, vec![].into())),
                        Box::new(Ty::Never),
                    ),
                    recursive: false,
                    origin: origin(),
                }),
            ),
        ]);
        let generated = native(&pool);
        let types_go = generated
            .files
            .get(&PathBuf::from("types.go"))
            .map(String::as_str)
            .unwrap_or("");
        assert!(
            !types_go.contains("type Hidden "),
            "Hidden should be omitted:\n{types_go}"
        );
        assert!(
            !types_go.contains("type HiddenFuture"),
            "HiddenFuture = Future<Hidden> must also be omitted when Hidden is omitted:\n{types_go}"
        );
    }

    // Finding 9 (#5108020319): collect_typed_unions must traverse GoTy::Future
    // so `type F = Future<int | string>` registers the inner union without panicking.
    #[test]
    fn future_alias_with_inner_union_generates_without_panicking() {
        let alias_name = user("FutureIntOrStr");
        let pool = SymbolPool::from([(
            alias_name.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: alias_name,
                resolves_to: Ty::Future(
                    Box::new(Ty::Union(vec![Ty::Int, Ty::String].into()).canonicalize()),
                    Box::new(Ty::Never),
                ),
                recursive: false,
                origin: origin(),
            }),
        )]);
        let generated = native(&pool);
        let types_go = file(&generated, "types.go");
        assert!(
            types_go.contains("type FutureIntOrStr = *bamllib.FutureRef[IntOrString]"),
            "expected FutureIntOrStr alias referencing IntOrString:\n{types_go}"
        );
        let native_fns = file(&generated, "native_functions.go");
        assert!(
            native_fns.contains("type IntOrString interface"),
            "expected inner union IntOrString to be emitted in native_functions.go:\n{native_fns}"
        );
    }

    fn verify_generated_go_compiles(generated: &Generated, tag: &str) {
        let Some(go_bin) = ["go", "/usr/local/go/bin/go"].into_iter().find(|bin| {
            std::process::Command::new(bin)
                .arg("version")
                .output()
                .is_ok()
        }) else {
            return;
        };

        let tmp = std::env::temp_dir().join(format!("baml_sdkgen_go_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let sdk_dir = tmp.join("baml_sdk");
        std::fs::create_dir_all(&sdk_dir).unwrap();
        for (rel, content) in &generated.files {
            let dest = sdk_dir.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(dest, content).unwrap();
        }
        let bamllib_dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../baml_go/bamllib");
        let go_mod = "module example.com/project\n\ngo 1.25.0\n\nrequire github.com/ebitengine/purego v0.11.3\n";
        std::fs::write(tmp.join("go.mod"), go_mod).unwrap();
        std::fs::write(
            tmp.join("go.sum"),
            std::fs::read_to_string(bamllib_dir.join("go.sum")).unwrap(),
        )
        .unwrap();

        let vet = std::process::Command::new(go_bin)
            .current_dir(&tmp)
            .args(["vet", "./baml_sdk/..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go vet");
        let build = std::process::Command::new(go_bin)
            .current_dir(&tmp)
            .args(["build", "./baml_sdk/..."])
            .env("GOFLAGS", "-mod=mod")
            .env("GOTOOLCHAIN", "local")
            .output()
            .expect("run go build");
        let _ = std::fs::remove_dir_all(&tmp);
        assert!(
            vet.status.success(),
            "go vet failed ({tag}):\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&vet.stdout),
            String::from_utf8_lossy(&vet.stderr),
        );
        assert!(
            build.status.success(),
            "go build failed ({tag}):\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&build.stdout),
            String::from_utf8_lossy(&build.stderr),
        );
    }

    // Round-2 Finding D: root-export collision check must include enum variant
    // constants (and all other package-level declarations) so `enum NewOptionalList { Ref }`
    // does not collide with the root `NewOptionalListRef` helper.
    #[test]
    fn root_exports_skip_colliding_enum_variant_constant() {
        let enum_name = user("NewOptionalList");
        let pool = SymbolPool::from([(
            enum_name.clone(),
            Symbol::Enum(baml_sdkgen_types::Enum {
                explicit_name: None,
                name: enum_name,
                variants: vec![baml_sdkgen_types::EnumVariant {
                    explicit_name: None,
                    name: BaseName::new("Ref"),
                    docstring: None,
                    json_rename: None,
                    value: "Ref".to_string(),
                }],
                docstring: None,
                origin: origin(),
            }),
        )]);
        let generated = native(&pool);
        let types_go = file(&generated, "types.go");
        assert!(
            types_go.contains("NewOptionalListRef"),
            "expected enum variant constant NewOptionalListRef in types.go:\n{types_go}"
        );
        let native_fns = file(&generated, "native_functions.go");
        assert!(
            !native_fns.contains("func NewOptionalListRef"),
            "root export NewOptionalListRef must be skipped when enum constant NewOptionalListRef exists:\n{native_fns}"
        );
        verify_generated_go_compiles(&generated, "enum_const_root_export_collision");
    }

    // Round-2 Finding E (+ Finding C): returned function values in lists, maps,
    // optional lists, and unions must use returned-function host-fn factories
    // (`...baml_go.CallOption` and `error`) and compile cleanly with `go build`.
    #[test]
    fn returned_function_values_in_list_map_union_compile() {
        use std::collections::{BTreeSet, HashMap};

        use super::NativeRenderer;
        use crate::{
            GeneratedFunction,
            names::{BamlFqn, GoNameKind, GoVisibility},
            types::{GoTy, GoTypeProjection},
        };

        let fn_never = callable(vec![(Some("x"), Ty::Int)], Ty::Int, Ty::Never);
        let fn_throws_str = callable(vec![(Some("x"), Ty::Int)], Ty::Int, Ty::String);
        let opt_fn_never = Ty::Union(vec![fn_never.clone(), Ty::Null].into()).canonicalize();
        let union_ty = Ty::Union(vec![fn_never.clone(), Ty::String].into()).canonicalize();
        let pool = SymbolPool::from([
            function(
                &user("fn_list"),
                vec![],
                Ty::List(Box::new(fn_never.clone())),
            ),
            function(
                &user("fn_opt_list"),
                vec![],
                Ty::List(Box::new(opt_fn_never.clone())),
            ),
            function(
                &user("fn_throws_list"),
                vec![],
                Ty::List(Box::new(fn_throws_str)),
            ),
            function(
                &user("fn_map"),
                vec![],
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(fn_never),
                },
            ),
            function(
                &user("fn_opt_map"),
                vec![],
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(opt_fn_never),
                },
            ),
            function(&user("fn_union"), vec![], union_ty.clone()),
        ]);

        let opts = options();
        let root_pkg = BaseName::new("user");
        let packages = crate::packages::GoPackages::for_pool_with_interfaces(
            &pool,
            &BTreeSet::new(),
            opts.package_name,
        );
        let projection = GoTypeProjection::new(&pool, DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY);
        let names =
            crate::names::GoNames::for_pool(&pool, &packages, &projection, &BTreeSet::new());
        let root_go = packages.get(&root_pkg).go_name().clone();
        let cyclic_edges = BTreeSet::new();
        let bridge3_interfaces = BTreeSet::new();
        let mut renderer = NativeRenderer::new(
            &pool,
            &names,
            &packages,
            &projection,
            &cyclic_edges,
            &bridge3_interfaces,
            opts.sdk_import_path,
            &root_go,
        );
        renderer.enter_package(&root_pkg);
        for (name, sym) in &pool {
            let Symbol::Function(func) = sym else {
                continue;
            };
            let fqn = BamlFqn::symbol(name);
            let routed = GeneratedFunction {
                implements: None,
                function: func,
                fqn: fqn.clone(),
                owner_name: None,
                owner_type_parameters: vec![],
                receiver: None,
                method_syntax: false,
                method_helper: false,
                go_name: names
                    .project(&fqn, GoNameKind::Function, GoVisibility::Exported)
                    .clone(),
                option_type: None,
                arguments: vec![],
            };
            assert!(
                renderer.can_use_bridge3_function(&routed),
                "expected bridge3 support for {name}"
            );
            renderer.render_bridge3_function(&routed);
        }
        if let GoTy::TypedUnion(ref ukey) = projection.project(&union_ty) {
            renderer.render_bridge3_union(&root_pkg, ukey);
        }
        renderer.render_bridge3_handles(&BTreeSet::new());

        let mut files = HashMap::new();
        for (pkg, content) in renderer.render_files() {
            files.insert(packages.get(&pkg).file("native_functions.go"), content);
        }
        files.insert(
            PathBuf::from("native/native.go"),
            renderer.render_manifest(opts.package_name),
        );
        for content in files.values_mut() {
            if content.contains(crate::BAML_GO_MODULE) {
                *content =
                    crate::embedded_runtime::rewrite_runtime_imports(content, opts.sdk_import_path);
            }
        }
        for (path, content) in crate::embedded_runtime::files(opts.sdk_import_path) {
            files.insert(path, content);
        }
        let generated = Generated {
            files,
            warnings: vec![],
        };

        let native_fns = file(&generated, "native_functions.go");
        assert!(
            native_fns.contains(
                "fn func(context.Context, int64, ...baml_go.CallOption) (int64, error)) bamllib.HostFn"
            ),
            "expected returned-function host-fn factory accepting ...baml_go.CallOption and returning error:\n{native_fns}"
        );
        assert!(
            !native_fns.contains("fn func(context.Context, int64) int64)"),
            "container/union encoders must not generate callback-shaped host-fn factory:\n{native_fns}"
        );
        assert!(
            native_fns.contains("*bamllib.OptionalListRef[func(context.Context, int64, ...baml_go.CallOption) (int64, error)]"),
            "expected OptionalListRef for nullable returned-function list:\n{native_fns}"
        );
        assert!(
            native_fns.contains("*bamllib.OptionalMapRef[string, func(context.Context, int64, ...baml_go.CallOption) (int64, error)]"),
            "expected OptionalMapRef for nullable returned-function map:\n{native_fns}"
        );
        verify_generated_go_compiles(&generated, "returned_fn_containers_and_unions");
    }
}
