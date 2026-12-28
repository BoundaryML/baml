//! How a generated package calls BAML: the package calls a
//! BAML program compiled with `baml pack --native --shared` through its
//! `baml_lib_*` C functions, using the runtime package
//! `github.com/boundaryml/baml-go/bamllib`.
//!
//! Names, packages, the Go types (`types.go`) and the skip logic of
//! signatures are in the crate root. This module adds, for the root package:
//!
//! - `native_functions.go`: one body per BAML function the library can run
//!   (encode the arguments, call, turn the status into a result or an error,
//!   decode), plus
//!   straight-line encode and decode functions for every type those
//!   functions reach, in the byte format of `bex2_boundary/README.md`;
//! - `native/native.go`: the manifest (function, type and union-site names
//!   the runtime resolves to the library's ids when it loads) and `Load`.
//!
//! Union members: the library writes a union as a member index in an order
//! of its own, which can differ between two places the same union appears.
//! Each place the library writes a union is a *site*; the generated code
//! names a site's members by key ([`member_key`]) and the runtime learns the
//! library's order from `describe` when the library loads.

use std::{
    collections::{BTreeSet, HashMap},
    fmt::Write as _,
};

use baml_base::Name as BaseName;
use baml_sdkgen_types::{ClassCrossing, Name, Symbol, SymbolPool, Ty, UnionNamer, describe_name};

use crate::{
    BAML_GO_MODULE, BANNER, DynamicDocContext, GeneratedFunction, TypeImportContext, TypeVarScope,
    add_function_surface_imports, docstring_with_generated_notes, dynamic_union_doc_notes,
    expanded_return_slots, function_go_type, function_return_go_type, function_returns_only_error,
    media_go_type,
    names::{BamlFqn, GoNameKind, GoNames, GoPackageName, GoVisibility},
    packages::GoPackages,
    render_go_doc_comment, render_go_literal_value, render_projected_go_type,
    rendering::{GeneratorIdent, GoImports},
    types::{
        GoCallbackReturn, GoCallbackThrows, GoFunctionKey, GoLiteral, GoTy, GoTypeProjection,
        GoUnionKey,
    },
};

/// Whether unions inside self-describing values the host sends (a host
/// function's reply, the arguments of a call through a function value) name
/// their member with tag 16. The library takes tag 16 in typed positions
/// only for now; until it takes it there too, those unions are sent plain
/// and the library picks the member.
const MEMBER_FORM_IN_SELF_DESCRIBING: bool = true;

/// Import path of the runtime package of the native back end.
pub(crate) const BAMLLIB_MODULE: &str = "github.com/boundaryml/baml-go/bamllib";
/// Import aliases. Generated names never start with `_`, so these cannot
/// collide with projected BAML names.
const LIB: &str = "_bamllib";
const NATIVE: &str = "_bamlnative";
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
) -> Result<NativeRoute, String> {
    // Every function, generic or not, of the project or of another package:
    // the native renderer writes it in its own Go package; the library
    // exports those its `describe` lists, and the others fail at the call as
    // not available natively.
    skip_reason(routed, pool, projection).map_or(Ok(NativeRoute::Static), Err)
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
) -> Option<String> {
    let function = routed.function;
    if routed.owner_name.is_some() {
        if let Some(receiver) = &routed.receiver {
            let mut visiting = BTreeSet::new();
            if let Err(reason) = supported(
                &projection.project(&receiver.ty()),
                pool,
                projection,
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
            &mut visiting,
        ) {
            return Some(format!("return type: {reason}"));
        }
    }
    None
}

/// Whether a whole parameter or result of type `ty` can cross: a function
/// type is allowed there (a Go function passed to BAML, or a function value
/// BAML returns), not nested in another value.
fn supported_whole(
    ty: &GoTy,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    visiting: &mut BTreeSet<Name>,
) -> Result<(), String> {
    let GoTy::Function(key) = ty else {
        return supported(ty, pool, projection, visiting);
    };
    for param in key.required_params().chain(key.optional_params()) {
        supported(param.ty(), pool, projection, visiting)
            .map_err(|reason| format!("function type parameter: {reason}"))?;
    }
    if let Some(ret) = key.ret() {
        supported(ret, pool, projection, visiting)
            .map_err(|reason| format!("function type result: {reason}"))?;
    }
    if let Some(thrown) = key.throws().thrown() {
        supported(thrown, pool, projection, visiting)
            .map_err(|reason| format!("function type throws: {reason}"))?;
    }
    Ok(())
}

/// Whether values of `ty` can cross the native library as bytes.
fn supported(
    ty: &GoTy,
    pool: &SymbolPool,
    projection: &GoTypeProjection<'_>,
    visiting: &mut BTreeSet<Name>,
) -> Result<(), String> {
    match ty {
        // A recursive alias crosses as its body, unrolled once, its
        // self-references self-describing.
        GoTy::RecursiveAlias(name) => {
            if !visiting.insert(name.clone()) {
                return Ok(());
            }
            match &pool[name] {
                Symbol::TypeAlias(alias) => supported(
                    &projection.project(&alias.resolves_to),
                    pool,
                    projection,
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
        | GoTy::EnumVariant(..) => Ok(()),
        // `json` is a recursive alias: the library exports functions that
        // take or return it, with `unknown` at its self-references
        // ([`JSON_KEY`]); values cross self-described.
        GoTy::Json => Ok(()),
        GoTy::Media(_) => Ok(()),
        GoTy::HostValue => Ok(()),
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
        // A function value inside another value (a class field, a list
        // element, an optional): issued and taken back under its declared
        // type, as a whole one (bex2_boundary README, "Handles").
        GoTy::Function(_) => supported_whole(ty, pool, projection, visiting),
        // Its values cross through the codec of the type argument.
        GoTy::TypeVar(_) => Ok(()),
        GoTy::Unsupported => Err("the type has no Go representation".to_string()),
        GoTy::Class(name, arguments) => {
            // A generic class instance crosses through its codec, which
            // composes its type arguments' codecs.
            for argument in arguments {
                supported(argument, pool, projection, visiting)?;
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
                    visiting,
                )
                .map_err(|reason| format!("field `{name}.{}`: {reason}", property.name))?;
            }
            Ok(())
        }
        GoTy::List(inner) | GoTy::Optional(inner) => supported(inner, pool, projection, visiting),
        GoTy::Map { key, value } => {
            supported(key, pool, projection, visiting)?;
            supported(value, pool, projection, visiting)
        }
        GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
            // Members the library carries alike (an enum and its variants,
            // and containers of them) are one
            // member there, or the whole union when nothing else is left:
            // the generated code tells them apart by value, which it can do
            // through lists, maps and optionals but not through tuples or
            // unions.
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
                supported(member, pool, projection, visiting)?;
            }
            Ok(())
        }
        GoTy::Tuple(key) => {
            if !key.is_named() {
                return Err("tuples of type parameters are not supported natively".to_string());
            }
            for slot in key.slots() {
                supported(slot, pool, projection, visiting)?;
            }
            Ok(())
        }
    }
}

/// The key of a union member, matched against the runtime's
/// `TypeNode.key` (bamllib/describe.go). Nested unions list their member
/// keys sorted, because the library's order is its own there too.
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
        // A bigint literal is a type of its own since format 4 (a union
        // member of its own, `describe`: `{"kind": "literal", "bigint": true}`).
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
        GoTy::Json => "unknown".to_string(),
        GoTy::Media(kind) => format!("class:baml.media.{}", media_go_type(*kind)),
        GoTy::HostValue => "host_value".to_string(),
        // A generic function's or class's own type parameter, as `describe`
        // writes it in the template.
        GoTy::TypeVar(_) => "erased".to_string(),
        // A recursive alias's reference to itself, inside the body `describe`
        // unrolls once (see `NativeRenderer::expand_aliases`).
        GoTy::RecursiveAlias(_) => "unknown".to_string(),
        // A function type written in full (a whole parameter or result):
        // its parameters and result, as `describe` gives them.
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
        _ => "unsupported".to_string(),
    }
}

/// The library's type JSON for `json`: a recursive alias expanded one level,
/// its inner references read as `unknown`, in the canonical form of
/// [`type_key`].
const JSON_KEY: &str = "opt(union(bigint,bool,float,int,list(unknown),map(string,unknown),string))";

/// The canonical key of the type the library describes for a value of `ty`,
/// compared at load with the key the runtime computes from `describe`
/// (`canonicalKey` in bamllib/describe.go). Unions are flattened the way the
/// library flattens them ([`flat_member_keys`]), sorted and deduplicated, and
/// a nullable one is `opt(union(...))`; members the library carries alike
/// (enum variants are their enum) meet.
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
        other => member_key(other),
    }
}

/// The keys of a union's members, flat as the library describes them
/// (`bex2_boundary` README, "Unions and optionals"): a union member contributes
/// its members, an optional member null and its inner type, and null only
/// makes the whole union nullable.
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
                // `json` is a nullable union itself.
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

/// Splits a comma-separated key list at depth zero.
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

/// The indices of `members` grouped by [`type_key`], in order of first
/// appearance: each group is one member of the library's union (the library
/// carries enum variants as their enum, and removes duplicates).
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

/// Whether the library writes a union of `members` as one plain type, with
/// no member index (its members all carry alike).
fn collapses(members: &[GoTy]) -> bool {
    members.len() > 1 && alike_groups(members).len() == 1
}

/// The type the library carries for `ty`: enum variants are their enum,
/// also inside lists, maps and optionals. Its Go type is the same as `ty`'s.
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

/// Whether a value of `ty` can be told from the other members of its
/// group by looking at it (see [`erased`]).
fn pickable(ty: &GoTy) -> bool {
    match ty {
        GoTy::List(inner) | GoTy::Optional(inner) => pickable(inner),
        GoTy::Map { key, value } => pickable(key) && pickable(value),
        GoTy::Tuple(_) | GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } | GoTy::Json => false,
        _ => true,
    }
}

/// Whether `ty` holds an enum variant, whose values a check must look at.
fn narrower_than_erased(ty: &GoTy) -> bool {
    match ty {
        GoTy::EnumVariant(..) => true,
        GoTy::List(inner) | GoTy::Optional(inner) => narrower_than_erased(inner),
        GoTy::Map { key, value } => narrower_than_erased(key) || narrower_than_erased(value),
        _ => false,
    }
}

/// Where a union site's path starts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SiteRoot {
    /// The result of function `index` (manifest order).
    Func(usize),
    /// Parameter `param` of function `index` (an encode site).
    Param(usize, usize),
    /// Field `field` of type `index` (manifest order).
    Field(usize, usize),
    /// Inside union site `index`.
    Site(usize),
}

/// The context a decoder is generated in: where its value sits, so union
/// sites inside it get their path.
#[derive(Clone)]
struct Place {
    root: SiteRoot,
    path: Vec<String>,
}

impl Place {
    fn step(&self, step: impl Into<String>) -> Self {
        let mut path = self.path.clone();
        path.push(step.into());
        Self {
            root: self.root,
            path,
        }
    }
}

/// Whether a place is a class's field itself (or the value of an optional
/// field): a function type there is held as a `baml_go.ReturnedFunction`.
fn is_field_function(place: &Place) -> bool {
    matches!(place.root, SiteRoot::Field(..)) && place.path.iter().all(|step| step == "o")
}

struct SiteOut {
    root: SiteRoot,
    path: Vec<String>,
    members: Option<Vec<String>>,
}

enum TypeOut {
    Class {
        name: String,
        fields: Vec<String>,
        field_types: Vec<String>,
    },
    Enum {
        name: String,
        variants: Vec<String>,
    },
    /// An opaque class: it crosses as a handle.
    Opaque {
        name: String,
    },
}

/// One function of the manifest.
struct FuncOut {
    name: String,
    /// Its Go name (for the names of its helpers).
    go: String,
    /// The class of a method (its describe name): `describe` lists methods
    /// as `Class.method` with the class's id.
    owner: Option<String>,
    /// The [`type_key`] of each parameter and of the result.
    params: Vec<String>,
    returns: String,
    /// Type slots the function's values reach (a mismatch fails only them).
    types: Vec<usize>,
    /// Parameter names and whether each has a default: arguments go by
    /// position, so a reordered library must be refused.
    param_names: Vec<String>,
    defaulted: Vec<bool>,
    /// A method of an `implements` block: the interface with its
    /// arguments, as `bamllib` keys it (`Animal`, `Into<string>`).
    interface: Option<String>,
}

/// Renders the root package's native file and the manifest.
pub(crate) struct NativeRenderer<'a> {
    pool: &'a SymbolPool,
    names: &'a GoNames,
    packages: &'a GoPackages,
    projection: &'a GoTypeProjection<'a>,
    cyclic_edges: &'a BTreeSet<(Name, Name)>,
    sdk_import_path: &'a str,
    root_baml: BaseName,
    /// The package whose file is being written (the root package, or the
    /// package of the functions being rendered), and the other packages'
    /// output so far.
    current_baml: BaseName,
    current_go: GoPackageName,
    outputs: std::collections::BTreeMap<BaseName, PackageOutput>,
    imports: GoImports,
    /// Package-level helpers (codecs).
    helpers: String,
    /// Function bodies and option setters.
    body: String,
    /// Registrations for the program (run in `init`).
    registrations: String,
    funcs: Vec<FuncOut>,
    types: Vec<TypeOut>,
    type_index: HashMap<Name, usize>,
    sites: Vec<SiteOut>,
    /// Typed encoders, by (type, owner package).
    encoders: HashMap<(GoTy, BaseName), String>,
    /// Self-describing encoders.
    dyn_encoders: HashMap<(GoTy, BaseName), String>,
    /// Value checks of union members the library carries alike.
    fits: HashMap<(GoTy, BaseName), String>,
    /// Decoders of values with no union inside (site-independent).
    decoders: HashMap<(GoTy, BaseName), String>,
    /// Self-describing decoders (host-call arguments, function value
    /// results).
    dyn_decoders: HashMap<(GoTy, BaseName), String>,
    class_decoders: HashMap<Name, String>,
    class_encoders: HashMap<Name, String>,
    enum_codecs: HashMap<Name, (String, String)>,
    /// Helper names taken (see [`Self::helper_name`]).
    used_names: BTreeSet<String>,
    /// Where type parameters are named while a generic function or a
    /// generic class's codec is rendered.
    type_scope: TypeScope,
    /// The members of unions as written in BAML (the Go projection sorts
    /// them): the library numbers a union's members in that order.
    union_orders: HashMap<GoUnionKey, Vec<GoTy>>,
    /// The recursive aliases whose body is being written inline at a typed
    /// position: a reference to one of them inside is self-describing.
    alias_unroll: Vec<Name>,
    /// The self-describing codec pairs of recursive aliases, by alias.
    alias_codecs: HashMap<Name, (String, String)>,
}

/// One package's native file while another package is written: its
/// imports, helpers, bodies and registrations, and the helpers it has.
#[derive(Default)]
struct PackageOutput {
    imports: GoImports,
    helpers: String,
    body: String,
    registrations: String,
    encoders: HashMap<(GoTy, BaseName), String>,
    dyn_encoders: HashMap<(GoTy, BaseName), String>,
    fits: HashMap<(GoTy, BaseName), String>,
    decoders: HashMap<(GoTy, BaseName), String>,
    dyn_decoders: HashMap<(GoTy, BaseName), String>,
    class_decoders: HashMap<Name, String>,
    class_encoders: HashMap<Name, String>,
    enum_codecs: HashMap<Name, (String, String)>,
    alias_codecs: HashMap<Name, (String, String)>,
    used_names: BTreeSet<String>,
}

/// The owners of the type parameters in scope (see [`TypeVarScope`]).
#[derive(Clone, Default)]
struct TypeScope {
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

/// Whether a value of `ty` crosses through a codec found at run time
/// (`CodecFor`): its type involves a type parameter or an instantiated
/// generic class. (A function type is a host function, handled apart.)
fn needs_codec(ty: &GoTy) -> bool {
    match ty {
        GoTy::TypeVar(_) => true,
        GoTy::Class(_, arguments) => !arguments.is_empty(),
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
        GoTy::Class(_, arguments) | GoTy::Opaque(_, arguments) => {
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
        sdk_import_path: &'a str,
        root_go: &'a GoPackageName,
    ) -> Self {
        Self {
            pool,
            names,
            packages,
            projection,
            cyclic_edges,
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
            sites: Vec::new(),
            encoders: HashMap::new(),
            dyn_encoders: HashMap::new(),
            fits: HashMap::new(),
            decoders: HashMap::new(),
            dyn_decoders: HashMap::new(),
            class_decoders: HashMap::new(),
            class_encoders: HashMap::new(),
            enum_codecs: HashMap::new(),
            used_names: BTreeSet::new(),
            type_scope: TypeScope::default(),
            union_orders: HashMap::new(),
            alias_unroll: Vec::new(),
            alias_codecs: HashMap::new(),
        }
    }

    /// Makes `package`'s native file the one being written: the functions
    /// of a package live in its Go package (a method must sit next to its
    /// type), with helpers of their own.
    pub(crate) fn enter_package(&mut self, package: &BaseName) {
        if *package == self.current_baml {
            return;
        }
        let out = PackageOutput {
            imports: std::mem::take(&mut self.imports),
            helpers: std::mem::take(&mut self.helpers),
            body: std::mem::take(&mut self.body),
            registrations: std::mem::take(&mut self.registrations),
            encoders: std::mem::take(&mut self.encoders),
            dyn_encoders: std::mem::take(&mut self.dyn_encoders),
            fits: std::mem::take(&mut self.fits),
            decoders: std::mem::take(&mut self.decoders),
            dyn_decoders: std::mem::take(&mut self.dyn_decoders),
            class_decoders: std::mem::take(&mut self.class_decoders),
            class_encoders: std::mem::take(&mut self.class_encoders),
            enum_codecs: std::mem::take(&mut self.enum_codecs),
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
        self.encoders = next.encoders;
        self.dyn_encoders = next.dyn_encoders;
        self.fits = next.fits;
        self.decoders = next.decoders;
        self.dyn_decoders = next.dyn_decoders;
        self.class_decoders = next.class_decoders;
        self.class_encoders = next.class_encoders;
        self.enum_codecs = next.enum_codecs;
        self.alias_codecs = next.alias_codecs;
        self.used_names = next.used_names;
        self.current_go = self.packages.get(package).go_name().clone();
    }

    /// Every package's `native_functions.go`, by BAML package.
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

    /// A helper's name, from the BAML names it is about (`encodePerson`,
    /// `decodeListOfInt`, `encodeEchoUnionValue`): lower camel case, with a
    /// number only when two helpers would otherwise share a name.
    fn helper_name(&mut self, base: &str) -> String {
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

    /// A Go type's name for a helper's name: the type's own Go name without
    /// its package, and containers spelled out (`ListOfInt`,
    /// `MapOfStringToPerson`, `OptionalMood`).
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
            other => {
                let go = self.go_type(other, owner);
                unqualified(&go)
            }
        }
    }

    /// Where a site is, for a helper's name: the function and parameter
    /// (`EchoUnionValue`), the function's result (`EchoUnionResult`), or the
    /// class and field (`PersonPet`), then the path inside.
    fn place_name(&self, place: &Place) -> String {
        let mut name = self.root_name(place.root);
        for step in &place.path {
            match step.as_str() {
                "o" => {}
                "l" => name.push_str("Item"),
                "k" => name.push_str("Key"),
                "v" => name.push_str("Value"),
                "r" => name.push_str("Result"),
                "x" => name.push_str("Error"),
                other => {
                    let (kind, index) = other.split_at(1);
                    let _ = match kind {
                        "t" => write!(name, "Slot{index}"),
                        "p" => write!(name, "Arg{index}"),
                        "m" => write!(name, "Member{index}"),
                        _ => write!(name, "{}", upper_camel(other)),
                    };
                }
            }
        }
        name
    }

    fn root_name(&self, root: SiteRoot) -> String {
        match root {
            SiteRoot::Func(index) => self
                .funcs
                .get(index)
                .map(|f| format!("{}Result", f.go))
                .unwrap_or_default(),
            SiteRoot::Param(index, param) => self
                .funcs
                .get(index)
                .map(|f| {
                    let name = f.param_names.get(param).map_or("", String::as_str);
                    format!("{}{}", f.go, upper_camel(name))
                })
                .unwrap_or_default(),
            SiteRoot::Field(slot, field) => match self.types.get(slot) {
                Some(TypeOut::Class { name, fields, .. }) => format!(
                    "{}{}",
                    upper_camel(name.rsplit('.').next().unwrap_or(name)),
                    upper_camel(fields.get(field).map_or("", String::as_str))
                ),
                _ => String::new(),
            },
            SiteRoot::Site(parent) => self
                .sites
                .get(parent)
                .map(|site| {
                    let place = Place {
                        root: site.root,
                        path: site.path.clone(),
                    };
                    format!("{}Member", self.place_name(&place))
                })
                .unwrap_or_default(),
        }
    }

    fn lib_import(&mut self) {
        self.imports
            .add_package(&GoPackageName::new(LIB), BAMLLIB_MODULE);
    }

    fn runtime_import(&mut self) {
        self.imports
            .add_generator(GeneratorIdent::RuntimePackage, BAML_GO_MODULE);
    }

    fn native_import(&mut self) {
        let path = format!("{}/native", self.sdk_import_path);
        self.imports.add_package(&GoPackageName::new(NATIVE), &path);
    }

    /// The Go type of `ty` as written in the root package, for a value whose
    /// unions and tuples belong to `owner`; adds the imports it needs.
    fn go_type(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        let context = TypeImportContext {
            current_package: &self.current_go,
            pool: self.pool,
            packages: self.packages,
            sdk_import_path: self.sdk_import_path,
            projection: self.projection,
        };
        add_function_surface_imports(ty, owner, &context, &mut self.imports);
        self.add_nested_imports(ty, owner);
        let scope = self.type_scope.clone();
        render_projected_go_type(ty, owner, &self.current_go, self.names, scope.scope())
    }

    /// Imports for the members of unions and slots of tuples, which the
    /// codecs spell out (the surface type alone does not).
    fn add_nested_imports(&mut self, ty: &GoTy, owner: &BaseName) {
        match ty {
            GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => {
                for member in key.members() {
                    let context = TypeImportContext {
                        current_package: &self.current_go,
                        pool: self.pool,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                        projection: self.projection,
                    };
                    add_function_surface_imports(member, owner, &context, &mut self.imports);
                    self.add_nested_imports(member, owner);
                }
            }
            GoTy::Tuple(key) => {
                for slot in key.slots() {
                    let context = TypeImportContext {
                        current_package: &self.current_go,
                        pool: self.pool,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                        projection: self.projection,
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
                        pool: self.pool,
                        packages: self.packages,
                        sdk_import_path: self.sdk_import_path,
                        projection: self.projection,
                    };
                    add_function_surface_imports(ty, owner, &context, &mut self.imports);
                    self.add_nested_imports(ty, owner);
                }
            }
            _ => {}
        }
    }

    /// Imports the Go package that declares the unions and tuples of `owner`.
    fn use_owner_package(&mut self, owner: &BaseName) {
        let target = self.packages.get(owner);
        if target.go_name() != &self.current_go {
            self.imports
                .add_package(target.go_name(), &target.import_path(self.sdk_import_path));
        }
    }

    fn class_fields(&self, name: &Name) -> Vec<(String, String, GoTy, bool)> {
        let Symbol::Class(class) = &self.pool[name] else {
            unreachable!("a class codec is generated only for a class")
        };
        let fqn = BamlFqn::symbol(name);
        // A field name is relative to the package that declares the class
        // (`v.Nanoseconds`, not `v.baml.Nanoseconds`).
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

    /// The type slots of the classes and enums values of `ty` reach.
    fn reach(&mut self, ty: &GoTy, visited: &mut BTreeSet<Name>, out: &mut Vec<usize>) {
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
                // Its parameters and result: the library lists what an
                // exported signature carries, not a function type's throws
                // (thrown values are read generically).
                for param in key.params() {
                    self.reach(param.ty(), visited, out);
                }
                if let Some(ret) = key.ret() {
                    self.reach(ret, visited, out);
                }
            }
            _ => {}
        }
    }

    fn type_slot(&mut self, name: &Name) -> usize {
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

    fn new_site(&mut self, place: &Place, members: Option<Vec<String>>) -> usize {
        let index = self.sites.len();
        self.sites.push(SiteOut {
            root: place.root,
            path: place.path.clone(),
            members,
        });
        index
    }

    // ------------------------------------------------------------ enums

    /// (index function, decode function) of an enum.
    /// The Go constant of enum variant `variant` of `name`.
    fn variant_ident(&self, name: &Name, variant: &BaseName) -> String {
        self.names
            .project(
                &BamlFqn::symbol(name).member(variant),
                GoNameKind::EnumVariant,
                GoVisibility::Exported,
            )
            .identifier(&self.current_go)
            .to_string()
    }

    /// A function that reports whether a Go value of the erased type of
    /// `ty` (see [`erased`]) is a value of `ty`: the variant, the literal,
    /// every element. Only for types [`narrower_than_erased`].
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
                format!("\treturn v == nil || {inner_fn}(*v)\n")
            }
            GoTy::List(inner) => {
                let inner_fn = self.fits_fn(inner, owner);
                format!(
                    "\tfor _, e := range v {{\n\t\tif !{inner_fn}(e) {{\n\t\t\treturn false\n\t\t}}\n\t}}\n\treturn true\n"
                )
            }
            GoTy::Map { key, value } => {
                let key_fn = narrower_than_erased(key).then(|| self.fits_fn(key, owner));
                let value_fn = narrower_than_erased(value).then(|| self.fits_fn(value, owner));
                let (header, check) = match (key_fn, value_fn) {
                    (Some(k), Some(e)) => ("k, e", format!("!{k}(k) || !{e}(e)")),
                    (Some(k), None) => ("k", format!("!{k}(k)")),
                    (None, Some(e)) => ("_, e", format!("!{e}(e)")),
                    (None, None) => unreachable!(),
                };
                format!(
                    "\tfor {header} := range v {{\n\t\tif {check} {{\n\t\t\treturn false\n\t\t}}\n\t}}\n\treturn true\n"
                )
            }
            _ => unreachable!(),
        };
        let _ = write!(
            self.helpers,
            "func {function}(v {go}) bool {{\n{body}}}\n\n"
        );
        function
    }

    fn enum_codec(&mut self, name: &Name) -> (String, String) {
        if let Some(codec) = self.enum_codecs.get(name) {
            return codec.clone();
        }
        self.lib_import();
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
            "\t}}\n\t\u{1}w.Failf(\"invalid BAML enum %q variant %q\", {wire:?}, string(v))\n\treturn 0\n}}\n"
        );
        let _ = writeln!(
            out,
            "func {decode_fn}(r *{LIB}.Reader) {ty} {{\n\tswitch \u{1}r.Variant({}) {{",
            variants.len()
        );
        for (index, variant) in variants.iter().enumerate() {
            let _ = writeln!(out, "\tcase {index}:\n\t\treturn {variant}");
        }
        let _ = writeln!(out, "\t}}\n\treturn \"\"\n}}\n");
        self.helpers.push_str(&out);
        self.native_import();
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterDecoder({slot}, func(r *{LIB}.Reader, d int) any {{ return {decode_fn}(\u{1}r) }})"
        );
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterEncoder({ty}(\"\"), func(w *{LIB}.Writer, v any, d int) {{ \u{1}w.U8({LIB}.TagEnum); \u{1}w.U32({NATIVE}.Program.TypeID({slot})); \u{1}w.U32({index_fn}(\u{1}w, v.({ty}))) }})"
        );
        (index_fn, decode_fn)
    }

    fn media_name(kind: baml_base::ConcreteMediaKind) -> Name {
        Name::new(
            BaseName::new("baml"),
            vec![BaseName::new("media")],
            BaseName::new(media_go_type(kind)),
        )
    }

    fn media_encoder(&mut self, kind: baml_base::ConcreteMediaKind) -> String {
        let name = Self::media_name(kind);
        if let Some(encoder) = self.class_encoders.get(&name) {
            return encoder.clone();
        }
        self.lib_import();
        self.native_import();
        self.runtime_import();
        let slot = self.type_slot(&name);
        let go_name = media_go_type(kind);
        let function = self.helper_name(&format!("encodeMedia{go_name}"));
        self.class_encoders.insert(name, function.clone());
        let ty = format!("baml_go.{go_name}");
        let out = format!(
            "func {function}(w *{LIB}.Writer, v {ty}, d int) {{\n\
             \tif d >= {LIB}.MaxDepth {{\n\
             \t\t\u{1}w.Failf(\"value is nested deeper than %d levels\", {LIB}.MaxDepth)\n\
             \t\treturn\n\
             \t}}\n\
             \turl, rawBytes, b64, mimeType, fileName, err := v.NativeFields()\n\
             \tif err != nil {{\n\
             \t\t\u{1}w.Failf(\"%v\", err)\n\
             \t\treturn\n\
             \t}}\n\
             \tif url == nil {{\n\
             \t\t\u{1}w.Present(false)\n\
             \t}} else {{\n\
             \t\t\u{1}w.Present(true)\n\
             \t\t\u{1}w.String(*url)\n\
             \t}}\n\
             \tif rawBytes == nil {{\n\
             \t\t\u{1}w.Present(false)\n\
             \t}} else {{\n\
             \t\t\u{1}w.Present(true)\n\
             \t\t\u{1}w.Bytes(rawBytes)\n\
             \t}}\n\
             \tif b64 == nil {{\n\
             \t\t\u{1}w.Present(false)\n\
             \t}} else {{\n\
             \t\t\u{1}w.Present(true)\n\
             \t\t\u{1}w.String(*b64)\n\
             \t}}\n\
             \tif mimeType == nil {{\n\
             \t\t\u{1}w.Present(false)\n\
             \t}} else {{\n\
             \t\t\u{1}w.Present(true)\n\
             \t\t\u{1}w.String(*mimeType)\n\
             \t}}\n\
             \tif fileName == nil {{\n\
             \t\t\u{1}w.Present(false)\n\
             \t}} else {{\n\
             \t\t\u{1}w.Present(true)\n\
             \t\t\u{1}w.String(*fileName)\n\
             \t}}\n\
             }}\n\n"
        );
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterEncoder({ty}{{}}, func(w *{LIB}.Writer, v any, d int) {{ \u{1}w.U8({LIB}.TagInstance); \u{1}w.U32({NATIVE}.Program.TypeID({slot})); {function}(\u{1}w, v.({ty}), d+1) }})"
        );
        function
    }

    fn media_decoder(&mut self, kind: baml_base::ConcreteMediaKind) -> String {
        let name = Self::media_name(kind);
        if let Some(decoder) = self.class_decoders.get(&name) {
            return decoder.clone();
        }
        self.lib_import();
        self.native_import();
        self.runtime_import();
        let slot = self.type_slot(&name);
        let go_name = media_go_type(kind);
        let function = self.helper_name(&format!("decodeMedia{go_name}"));
        self.class_decoders.insert(name, function.clone());
        let ty = format!("baml_go.{go_name}");
        let out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {ty}) {{\n\
             \tif !\u{1}r.Enter(d) {{\n\
             \t\treturn v\n\
             \t}}\n\
             \tvar url *string\n\
             \tif \u{1}r.Present() {{\n\
             \t\ts := \u{1}r.String()\n\
             \t\turl = &s\n\
             \t}}\n\
             \tvar rawBytes []byte\n\
             \tif \u{1}r.Present() {{\n\
             \t\trawBytes = \u{1}r.Bytes()\n\
             \t}}\n\
             \tvar b64 *string\n\
             \tif \u{1}r.Present() {{\n\
             \t\ts := \u{1}r.String()\n\
             \t\tb64 = &s\n\
             \t}}\n\
             \tvar mimeType *string\n\
             \tif \u{1}r.Present() {{\n\
             \t\ts := \u{1}r.String()\n\
             \t\tmimeType = &s\n\
             \t}}\n\
             \tvar fileName *string\n\
             \tif \u{1}r.Present() {{\n\
             \t\ts := \u{1}r.String()\n\
             \t\tfileName = &s\n\
             \t}}\n\
             \treturn baml_go.New{go_name}FromNativeFields(url, rawBytes, b64, mimeType, fileName)\n\
             }}\n\n"
        );
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterDecoder({slot}, func(r *{LIB}.Reader, d int) any {{ return {function}(\u{1}r, d) }})"
        );
        function
    }

    // ------------------------------------------------------------ classes

    fn class_encoder(&mut self, name: &Name) -> String {
        if let Some(encoder) = self.class_encoders.get(name) {
            return encoder.clone();
        }
        self.lib_import();
        self.native_import();
        let slot = self.type_slot(name);
        let class_name = self.ty_name(&GoTy::Class(name.clone(), Box::new([])), name.package());
        let function = self.helper_name(&format!("encode{class_name}"));
        self.class_encoders.insert(name.clone(), function.clone());
        let owner = name.package().clone();
        let ty = self.go_type(&GoTy::Class(name.clone(), Box::new([])), &owner);
        let mut out = format!(
            "func {function}(w *{LIB}.Writer, v {ty}, d int) {{\n\tif d >= {LIB}.MaxDepth {{\n\t\t\u{1}w.Failf(\"value is nested deeper than %d levels\", {LIB}.MaxDepth)\n\t\treturn\n\t}}\n"
        );
        for (index, (baml, go, field_ty, pointer)) in
            self.class_fields(name).into_iter().enumerate()
        {
            let place = Place {
                root: SiteRoot::Field(slot, index),
                path: Vec::new(),
            };
            let value = if pointer {
                let _ = writeln!(
                    out,
                    "\tif v.{go} == nil {{\n\t\t\u{1}w.Failf(\"required field {baml} of {} is nil\")\n\t\treturn\n\t}}",
                    describe_name(name)
                );
                format!("*v.{go}")
            } else {
                format!("v.{go}")
            };
            out.push_str(&self.encode_stmt(&field_ty, &owner, &value, "d", 1, Some(&place)));
        }
        out.push_str("}\n\n");
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterEncoder({ty}{{}}, func(w *{LIB}.Writer, v any, d int) {{ \u{1}w.U8({LIB}.TagInstance); \u{1}w.U32({NATIVE}.Program.TypeID({slot})); {function}(\u{1}w, v.({ty}), d+1) }})"
        );
        function
    }

    fn class_decoder(&mut self, name: &Name) -> String {
        if let Some(decoder) = self.class_decoders.get(name) {
            return decoder.clone();
        }
        self.lib_import();
        self.native_import();
        let slot = self.type_slot(name);
        let class_name = self.ty_name(&GoTy::Class(name.clone(), Box::new([])), name.package());
        let function = self.helper_name(&format!("decode{class_name}"));
        self.class_decoders.insert(name.clone(), function.clone());
        let owner = name.package().clone();
        let ty = self.go_type(&GoTy::Class(name.clone(), Box::new([])), &owner);
        let mut out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {ty}) {{\n\tif !\u{1}r.Enter(d) {{\n\t\treturn v\n\t}}\n"
        );
        for (index, (_, go, field_ty, pointer)) in self.class_fields(name).into_iter().enumerate() {
            let place = Place {
                root: SiteRoot::Field(slot, index),
                path: Vec::new(),
            };
            let expr = self.decode_expr(&field_ty, &owner, &place, "d+1");
            if pointer {
                let _ = writeln!(out, "\t{{\n\t\tx := {expr}\n\t\tv.{go} = &x\n\t}}");
            } else {
                let _ = writeln!(out, "\tv.{go} = {expr}");
            }
        }
        out.push_str("\treturn v\n}\n\n");
        self.helpers.push_str(&out);
        let _ = writeln!(
            self.registrations,
            "\t{NATIVE}.Program.RegisterDecoder({slot}, func(r *{LIB}.Reader, d int) any {{ return {function}(\u{1}r, d) }})"
        );
        function
    }

    // ------------------------------------------------------------ type codecs

    /// The `BAMLCodec` method of every class and enum across all packages
    /// that crosses natively: how a value of it crosses the library, found
    /// by `CodecFor` when it is a type argument or inside a generic class.
    /// Each codec is emitted in its declaring Go package beside its type.
    pub(crate) fn render_type_codecs(&mut self, renderable: &BTreeSet<Name>) {
        let mut names = self
            .pool
            .iter()
            .filter(|(name, symbol)| match symbol {
                Symbol::Class(class) => {
                    renderable.contains(*name)
                        && (class.crossing == ClassCrossing::Fields
                            || (class.crossing == ClassCrossing::Opaque
                                && class.generic_params.is_empty()))
                }
                Symbol::Enum(_) => true,
                _ => false,
            })
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>();
        names.sort();
        for name in names {
            let generic_params = match &self.pool[&name] {
                Symbol::Class(class) => class.generic_params.clone(),
                _ => Vec::new(),
            };
            let ty = match &self.pool[&name] {
                Symbol::Enum(_) => GoTy::Enum(name.clone()),
                Symbol::Class(class) if class.crossing == ClassCrossing::Opaque => {
                    GoTy::Opaque(name.clone(), Box::new([]))
                }
                _ => GoTy::Class(
                    name.clone(),
                    generic_params
                        .iter()
                        .map(|parameter| GoTy::TypeVar(parameter.clone()))
                        .collect(),
                ),
            };
            let mut visiting = BTreeSet::new();
            if supported(&ty, self.pool, self.projection, &mut visiting).is_err() {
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
                _ if generic_params.is_empty() => self.class_type_codec(&name),
                _ => self.generic_class_type_codec(&name, &generic_params),
            }
            self.type_scope = TypeScope::default();
        }
        self.render_union_codecs();
        self.render_tuple_codecs();
        self.render_callback_option_types();
    }

    /// The `BAMLCodec` method and dynamic tuple decoder registration of every
    /// generated tuple struct across all packages.
    pub(crate) fn render_tuple_codecs(&mut self) {
        let packages = self
            .packages
            .iter()
            .map(|pkg| pkg.baml_name().clone())
            .collect::<Vec<_>>();
        for package in packages {
            let keys = self
                .projection
                .typed_tuples_in(&package)
                .cloned()
                .collect::<Vec<_>>();
            if keys.is_empty() {
                continue;
            }
            self.enter_package(&package);
            for key in keys {
                let ty = GoTy::Tuple(key.clone());
                let mut visiting = BTreeSet::new();
                if supported(&ty, self.pool, self.projection, &mut visiting).is_err() {
                    continue;
                }
                self.lib_import();
                self.native_import();
                let go = self.go_type(&ty, &package);
                let can_codec = !key.slots().iter().any(contains_site);
                let mut types = String::new();
                let mut encode = String::new();
                let mut decode = String::new();
                if can_codec {
                    let place = Place {
                        root: SiteRoot::Func(usize::MAX),
                        path: Vec::new(),
                    };
                    for (index, slot) in key.slots().iter().enumerate() {
                        let slot_go = self.go_type(slot, &package);
                        let _ = write!(types, ", {LIB}.TypeArgOf[{slot_go}]");
                        let stmt = self.encode_stmt(
                            slot,
                            &package,
                            &format!("v.Item{index}"),
                            "d+1",
                            2,
                            None,
                        );
                        encode.push_str(&stmt);
                        let expr = self.decode_expr(slot, &package, &place, "d+1");
                        let _ = writeln!(decode, "\t\tv.Item{index} = {expr}");
                    }
                }
                let (encode_any_body, decode_any_body, register_tuple_dec) = if needs_codec(&ty) {
                    (
                        format!(
                            "w.Failf(\"a tuple with an instantiated generic class ({go}) crosses the BAML library only where its type arguments are known\")"
                        ),
                        format!("r.Failf(\"cannot decode {go} self-describing\"); return zero"),
                        None,
                    )
                } else {
                    let encode_any = self.dyn_encoder(&ty, &package);
                    let decode_any = self.dyn_decode_expr(&ty, &package, "d", None);
                    let mut body_dec = format!(
                        "if n := r.Len(); r.Err() == nil && n != {} {{ r.Failf(\"a tuple of %d items where %d were expected\", n, {}); return nil }}\n",
                        key.slots().len(),
                        key.slots().len(),
                    );
                    let _ = writeln!(body_dec, "\t\tvar v {go}");
                    for (index, slot) in key.slots().iter().enumerate() {
                        let slot_expr = self.dyn_decode_expr(slot, &package, "d+1", None);
                        let _ = writeln!(
                            body_dec,
                            "\t\tv.Item{index} = {}",
                            slot_expr.replace('\u{1}', "")
                        );
                    }
                    body_dec.push_str("\t\treturn v");
                    (
                        format!("{encode_any}(w, v, d)"),
                        format!("return {}", decode_any.replace('\u{1}', "")),
                        Some(body_dec),
                    )
                };
                if can_codec {
                    let var = Self::codec_var(&go);
                    let decode_any_sig = if needs_codec(&ty) {
                        format!("(zero {go})")
                    } else {
                        go.clone()
                    };
                    let _ = write!(
                        self.helpers,
                        "// BAMLCodec is how a {go} crosses the native BAML library as a type\n\
                         // argument.\n\
                         func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
                         var {var} = &{LIB}.Codec[{go}]{{\n\
                         \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.TupleType(p{types}) }},\n\
                         \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{\n\
                         \t\tif d >= {LIB}.MaxDepth {{\n\
                         \t\t\tw.Failf(\"value is nested deeper than %d levels\", {LIB}.MaxDepth)\n\
                         \t\t\treturn\n\
                         \t\t}}\n\
                         {encode}\
                         \t}},\n\
                         \tDecode: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
                         \t\tif !r.Enter(d) {{\n\
                         \t\t\treturn v\n\
                         \t\t}}\n\
                         {decode}\
                         \t\treturn v\n\
                         \t}},\n\
                         \tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{ {encode_any_body} }},\n\
                         \tDecodeAny: func(r *{LIB}.Reader, d int) {decode_any_sig} {{ {decode_any_body} }},\n\
                         }}\n\n",
                    );
                }
                if let Some(body_dec) = register_tuple_dec {
                    let key_str = self.described_key(&ty);
                    let exact = key.slots().iter().all(|s| {
                        matches!(
                            s,
                            GoTy::Bool
                                | GoTy::Int
                                | GoTy::Float
                                | GoTy::String
                                | GoTy::Uint8Array
                                | GoTy::Bigint
                                | GoTy::Class(_, _)
                                | GoTy::Enum(_)
                                | GoTy::Opaque(_, _)
                                | GoTy::Media(_)
                        )
                    });
                    let arity = key.slots().len();
                    let _ = writeln!(
                        self.registrations,
                        "\t{NATIVE}.Program.RegisterTuple({key_str:?}, {arity}, {exact}, func(r *{LIB}.Reader, d int) any {{\n\t\t{body_dec}\n\t}})"
                    );
                }
            }
        }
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

    /// The `BAMLCodec` method of every union type across all packages whose
    /// members are plain values (a union used as a type argument): its
    /// members numbered in the order of the type it states.
    pub(crate) fn render_union_codecs(&mut self) {
        let packages = self
            .packages
            .iter()
            .map(|pkg| pkg.baml_name().clone())
            .collect::<Vec<_>>();
        for package in packages {
            let keys = self
                .projection
                .typed_unions_in(&package)
                .cloned()
                .collect::<Vec<_>>();
            if keys.is_empty() {
                continue;
            }
            self.enter_package(&package);
            for key in keys {
                let plain = |ty: &GoTy| -> bool {
                    fn plain(ty: &GoTy) -> bool {
                        match ty {
                            GoTy::String
                            | GoTy::Int
                            | GoTy::Float
                            | GoTy::Bool
                            | GoTy::Bigint
                            | GoTy::Uint8Array
                            | GoTy::Enum(_) => true,
                            GoTy::Class(_, arguments) => arguments.iter().all(plain),
                            GoTy::List(inner) => plain(inner),
                            GoTy::Map { key, value } => {
                                matches!(key.as_ref(), GoTy::String) && plain(value)
                            }
                            _ => false,
                        }
                    }
                    plain(ty)
                };
                if !key.members().iter().all(plain) || collapses(key.members()) {
                    continue;
                }
                let ty = GoTy::TypedUnion(key.clone());
                let mut visiting = BTreeSet::new();
                if supported(&ty, self.pool, self.projection, &mut visiting).is_err() {
                    continue;
                }
                // Its members' wire numbers (the canonical order).
                let Some(numbers) = self.member_numbers(key.members()) else {
                    continue;
                };
                self.lib_import();
                let go = self.go_type(&ty, &package);
                let names: &'a GoNames = self.names;
                let union_names = names.union(&package, &key);
                let place = Place {
                    root: SiteRoot::Func(usize::MAX),
                    path: Vec::new(),
                };
                let mut types = String::new();
                let mut encode = String::new();
                let mut decode = String::new();
                for (index, member) in key.members().iter().enumerate() {
                    let arm = union_names.arm(member);
                    let wrapper = arm.wrapper().identifier(&self.current_go).to_string();
                    let constructor = arm.constructor().identifier(&self.current_go).to_string();
                    let member_go = self.go_type(member, &package);
                    let _ = write!(types, ", {LIB}.TypeArgOf[{member_go}]");
                    let stmt = self.encode_stmt(member, &package, "a.Value", "d+1", 3, None);
                    let number = numbers[index];
                    let _ = write!(
                        encode,
                        "\t\tcase {wrapper}:\n\t\t\tw.U8({LIB}.TagMember)\n\t\t\tw.U32({number})\n{stmt}"
                    );
                    let expr = self.decode_expr(member, &package, &place, "d+1");
                    let _ = write!(
                        decode,
                        "\t\tcase {number}:\n\t\t\treturn {constructor}({expr})\n"
                    );
                }
                let (encode_any_body, decode_any_body) = if needs_codec(&ty) {
                    (
                        format!(
                            "w.Failf(\"a union with an instantiated generic class ({go}) crosses the BAML library only where its type arguments are known\")"
                        ),
                        format!(
                            "if r.PeekTag() == {LIB}.TagMember {{ r.Tag({LIB}.TagMember); switch i := r.Member(); i {{\n{decode}\t\tdefault:\n\t\t\tr.Failf(\"union member %d out of range\", i)\n\t\t}}; return zero }} else {{ r.Failf(\"cannot decode {go} without union member tag\"); return zero }}"
                        ),
                    )
                } else {
                    let encode_any = self.dyn_encoder(&ty, &package);
                    let decode_any = self.dyn_decode_expr(&ty, &package, "d", None);
                    (
                        format!("{encode_any}(w, v, d)"),
                        format!("return {}", decode_any.replace('\u{1}', "")),
                    )
                };
                let var = Self::codec_var(&go);
                let decode_any_sig = if needs_codec(&ty) {
                    format!("(zero {go})")
                } else {
                    go.clone()
                };
                let _ = write!(
                    self.helpers,
                    "// BAMLCodec is how a {go} crosses the native BAML library as a type\n\
                     // argument: its members by their wire numbers (the canonical order).\n\
                     func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
                     var {var} = &{LIB}.Codec[{go}]{{\n\
                     \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.UnionType(p{types}) }},\n\
                     \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{\n\
                     \t\tswitch a := v.Variant().(type) {{\n{encode}\
                     \t\tdefault:\n\t\t\tw.Failf(\"zero or invalid {go} union value\")\n\t\t}}\n\
                     \t}},\n\
                     \tDecode: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
                     \t\tswitch i := r.Member(); i {{\n{decode}\
                     \t\tdefault:\n\t\t\tr.Failf(\"union member %d out of range\", i)\n\t\t}}\n\
                     \t\treturn v\n\
                     \t}},\n\
                     \tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{ {encode_any_body} }},\n\
                     \tDecodeAny: func(r *{LIB}.Reader, d int) {decode_any_sig} {{ {decode_any_body} }},\n\
                     }}\n\n",
                );
            }
        }
    }

    /// `codecPerson` for `Person`: the name of a type's codec variable.
    fn codec_var(go: &str) -> String {
        let mut chars = go.chars();
        match chars.next() {
            Some(first) => format!("{}{}Codec", first.to_lowercase(), chars.as_str()),
            None => "codec".to_string(),
        }
    }

    fn class_type_codec(&mut self, name: &Name) {
        self.lib_import();
        self.native_import();
        let owner = name.package().clone();
        let ty = GoTy::Class(name.clone(), Box::new([]));
        let go = self.go_type(&ty, &owner);
        let slot = self.type_slot(name);
        let encoder = self.class_encoder(name);
        let decoder = self.class_decoder(name);
        let decode_any = self.dyn_decode_expr(&ty, &owner, "d", None);
        let var = Self::codec_var(&go);
        let _ = write!(
            self.helpers,
            "// BAMLCodec is how a {go} crosses the native BAML library.\n\
             func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
             var {var} = &{LIB}.Codec[{go}]{{\n\
             \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}) }},\n\
             \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{ {encoder}(w, v, d+1) }},\n\
             \tDecode: func(r *{LIB}.Reader, d int) {go} {{ return {decoder}(r, d) }},\n\
             \tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{\n\
             \t\tw.U8({LIB}.TagInstance)\n\
             \t\tw.U32({NATIVE}.Program.TypeID({slot}))\n\
             \t\t{encoder}(w, v, d+1)\n\
             \t}},\n\
             \tDecodeAny: func(r *{LIB}.Reader, d int) {go} {{ return {} }},\n\
             }}\n\n",
            decode_any.replace('\u{1}', "")
        );
    }

    fn opaque_type_codec(&mut self, name: &Name) {
        self.lib_import();
        self.native_import();
        let owner = name.package().clone();
        let ty = GoTy::Opaque(name.clone(), Box::new([]));
        let go = self.go_type(&ty, &owner);
        let slot = self.type_slot(name);
        let owner_fn = self.opaque_owner_fn();
        let decoder = self.opaque_decoder(&ty, &owner);
        let var = Self::codec_var(&go);
        let _ = write!(
            self.helpers,
            "// BAMLCodec is how a {go} crosses the native BAML library.\n\
             func ({go}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{ return {var}, nil }}\n\n\
             var {var} = &{LIB}.Codec[{go}]{{\n\
             \tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}) }},\n\
             \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{ w.Handle({owner_fn}(v.BAMLInput())) }},\n\
             \tDecode: func(r *{LIB}.Reader, d int) {go} {{ return {decoder}(r) }},\n\
             \tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{\n\
             \t\tw.U8({LIB}.TagInstance)\n\
             \t\tw.U32({NATIVE}.Program.TypeID({slot}))\n\
             \t\tw.Handle({owner_fn}(v.BAMLInput()))\n\
             \t}},\n\
             \tDecodeAny: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
             \t\tif r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !r.TypeID({slot}) {{\n\
             \t\t\treturn v\n\
             \t\t}}\n\
             \t\treturn {decoder}(r)\n\
             \t}},\n\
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
             \tEncode: func(w *{LIB}.Writer, v {go}, d int) {{ w.U32({index_fn}(w, v)) }},\n\
             \tDecode: func(r *{LIB}.Reader, d int) {go} {{ return {decode_fn}(r) }},\n\
             \tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{\n\
             \t\tw.U8({LIB}.TagEnum)\n\
             \t\tw.U32({NATIVE}.Program.TypeID({slot}))\n\
             \t\tw.U32({index_fn}(w, v))\n\
             \t}},\n\
             \tDecodeAny: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
             \t\tif r.Tag({LIB}.TagEnum) != {LIB}.TagEnum || !r.TypeID({slot}) {{\n\
             \t\t\treturn v\n\
             \t\t}}\n\
             \t\treturn {decode_fn}(r)\n\
             \t}},\n\
             }}\n\n"
        );
    }

    /// A generic class's codec composes its type arguments' codecs: fields
    /// typed by a type parameter cross through `CodecFor` of the argument.
    fn generic_class_type_codec(&mut self, name: &Name, params: &[BaseName]) {
        self.lib_import();
        self.native_import();
        let owner = name.package().clone();
        let scope = self.type_scope.clone();
        let vars = params
            .iter()
            .map(|parameter| {
                scope
                    .scope()
                    .identifier(parameter, self.names, &self.current_go)
            })
            .collect::<Vec<_>>();
        let ty = GoTy::Class(
            name.clone(),
            params
                .iter()
                .map(|parameter| GoTy::TypeVar(parameter.clone()))
                .collect(),
        );
        let go = self.go_type(&ty, &owner);
        let slot = self.type_slot(name);
        let receiver = format!(
            "{}[{}]",
            go.split('[').next().unwrap_or(&go),
            vars.join(", ")
        );
        let mut type_args = String::new();
        for var in &vars {
            let _ = write!(type_args, ", {LIB}.TypeArgOf[{var}]");
        }
        if let Symbol::Class(class) = &self.pool[name] {
            for property in &class.properties {
                self.record_union_orders(&property.ty);
            }
        }
        let mut encode = String::new();
        let mut decode = String::new();
        let mut decode_any = String::new();
        for (index, (baml, field, field_ty, pointer)) in
            self.class_fields(name).into_iter().enumerate()
        {
            let place = Place {
                root: SiteRoot::Field(slot, index),
                path: Vec::new(),
            };
            let value = if pointer {
                let _ = writeln!(
                    encode,
                    "\t\tif v.{field} == nil {{\n\t\t\tw.Failf(\"required field {baml} of {} is nil\")\n\t\t\treturn\n\t\t}}",
                    describe_name(name)
                );
                format!("*v.{field}")
            } else {
                format!("v.{field}")
            };
            encode.push_str(&self.encode_stmt(&field_ty, &owner, &value, "d", 2, Some(&place)));
            let expr = self.decode_expr(&field_ty, &owner, &place, "d+1");
            // In the self-describing form (tag 10), positions typed by a
            // class parameter are self-describing (crate README, "Typed
            // form"); the other fields are typed.
            let any_expr = match &field_ty {
                GoTy::TypeVar(_) => self.codec_decode_any(&field_ty, &owner, "d+1"),
                GoTy::List(inner) if matches!(inner.as_ref(), GoTy::TypeVar(_)) => {
                    let inner = self.go_type(inner, &owner);
                    format!("{LIB}.DecodeListAny[{inner}](\u{1}r, d+1)")
                }
                GoTy::Optional(inner) if matches!(inner.as_ref(), GoTy::TypeVar(_)) => {
                    let inner = self.go_type(inner, &owner);
                    format!("{LIB}.DecodeOptionalAny[{inner}](\u{1}r, d+1)")
                }
                GoTy::Map { key, value } if matches!(value.as_ref(), GoTy::TypeVar(_)) => {
                    let key = self.go_type(key, &owner);
                    let value = self.go_type(value, &owner);
                    format!("{LIB}.DecodeMapAny[{key}, {value}](\u{1}r, d+1)")
                }
                other if needs_codec(other) => self.codec_decode_any(other, &owner, "d+1"),
                _ => expr.clone(),
            };
            for (out, expr) in [(&mut decode, expr), (&mut decode_any, any_expr)] {
                if pointer {
                    let _ = writeln!(
                        out,
                        "\t\t{{\n\t\t\tx := {expr}\n\t\t\tv.{field} = &x\n\t\t}}"
                    );
                } else {
                    let _ = writeln!(out, "\t\tv.{field} = {expr}");
                }
            }
        }
        let _ = write!(
            self.helpers,
            "// BAMLCodec is how a {go} crosses the native BAML library: its fields\n\
             // typed by a type parameter cross through the type argument's codec.\n\
             func ({receiver}) BAMLCodec() (*{LIB}.Codec[{go}], error) {{\n\
             \treturn &{LIB}.Codec[{go}]{{\n\
             \t\tType: func(p *{LIB}.Program) (any, error) {{ return {LIB}.ClassType(p, {slot}{type_args}) }},\n\
             \t\tEncode: func(w *{LIB}.Writer, v {go}, d int) {{\n\
             \t\t\tif !{LIB}.CheckDepth(w, d) {{\n\t\t\t\treturn\n\t\t\t}}\n{}\t\t}},\n\
             \t\tDecode: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
             \t\t\tif !r.Enter(d) {{\n\t\t\t\treturn v\n\t\t\t}}\n{}\t\t\treturn v\n\t\t}},\n\
             \t\tEncodeAny: func(w *{LIB}.Writer, v {go}, d int) {{\n\
             \t\t\tw.Failf(\"an instance of the generic class {} crosses the BAML library only where its type arguments are known\")\n\
             \t\t}},\n\
             \t\tDecodeAny: func(r *{LIB}.Reader, d int) (v {go}) {{\n\
             \t\t\tif r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !r.TypeID({slot}) {{\n\t\t\t\treturn v\n\t\t\t}}\n{}\t\t\treturn v\n\t\t}},\n\
             \t}}, nil\n\
             }}\n\n",
            indent_lines(&encode),
            indent_lines(&decode),
            describe_name(name),
            indent_lines(&decode_any),
        );
    }

    /// The wire number of each member of a plain union (rule 9: its place
    /// in the library's canonical order, from the shared
    /// `UnionNamer::member_numbers`), fixed when the code is generated; or
    /// `None` when the library carries two members alike (an enum and its
    /// variant), where the place's table from `describe` still decides.
    fn member_numbers(&self, members: &[GoTy]) -> Option<Vec<u32>> {
        if alike_groups(members).len() != members.len() {
            return None;
        }
        let key = GoUnionKey::from_members(members);
        let source = self.projection.union_source(&key)?;
        let namer = UnionNamer::new(self.pool);
        let shape = namer.shape(&source);
        let numbers = namer.member_numbers(&shape, None);
        let by_member: HashMap<GoTy, u32> = shape
            .members
            .iter()
            .zip(numbers)
            .map(|(member, number)| (self.projection.project(&member.ty), number))
            .collect();
        if by_member.len() != members.len() {
            return None;
        }
        members
            .iter()
            .map(|member| by_member.get(member).copied())
            .collect()
    }

    /// The statements that name member `index` of a union written at
    /// `site`: tag 16 and its wire number.
    fn member_tag(site: usize, index: usize, numbers: Option<&[u32]>, tabs: &str) -> String {
        match numbers {
            Some(numbers) => format!(
                "{tabs}\u{1}w.U8({LIB}.TagMember)\n{tabs}\u{1}w.U32({})\n",
                numbers[index]
            ),
            None => format!("{tabs}\u{1}w.Member({NATIVE}.Program, {site}, {index})\n"),
        }
    }

    // ------------------------------------------------------------ recursive aliases

    /// A recursive alias's body, and whether the alias is a defined type
    /// (its body is not a union: values convert to and from the body).
    fn alias_body(&self, name: &Name) -> (GoTy, bool) {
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

    /// `ty` with each recursive alias replaced by its body, once: what
    /// `describe` writes (a reference inside the body is `unknown`), for the
    /// keys checked at load.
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

    /// The key of `ty` as the library describes it (recursive aliases
    /// unrolled once).
    fn described_key(&self, ty: &GoTy) -> String {
        // A function type written in full: its parameters and result each
        // as described.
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

    /// The self-describing codec pair of recursive alias `name`
    /// (`encodeRecListAny`, `decodeRecListAny`): a reference to the alias
    /// inside its own body is `unknown` to the library, so it crosses
    /// self-describing, through these, by name.
    fn alias_codec(&mut self, name: &Name) -> (String, String) {
        if let Some(pair) = self.alias_codecs.get(name) {
            return pair.clone();
        }
        self.lib_import();
        let owner = name.package().clone();
        let alias = GoTy::RecursiveAlias(name.clone());
        let alias_go = self.go_type(&alias, &owner);
        let base = unqualified(&alias_go);
        let encoder = self.helper_name(&format!("encode{base}Any"));
        let decoder = self.helper_name(&format!("decode{base}Any"));
        self.alias_codecs
            .insert(name.clone(), (encoder.clone(), decoder.clone()));
        let (body, defined) = self.alias_body(name);
        let body_go = self.go_type(&body, &owner);
        let value = if defined {
            format!("{body_go}(v)")
        } else {
            "v".to_string()
        };
        let stmt = self.dyn_stmt(&body, &owner, &value, "d", 1, None);
        let read = self.dyn_decode_expr(&body, &owner, "d+1", None);
        let read = if defined {
            format!("{alias_go}({read})")
        } else {
            read
        };
        let _ = write!(
            self.helpers,
            "// {encoder} writes a {base} self-describing (its references to itself are\n\
             // unknown to the library).\n\
             func {encoder}(w *{LIB}.Writer, v {alias_go}, d int) {{\n\
             \tif !{LIB}.CheckDepth(w, d) {{\n\t\treturn\n\t}}\n{stmt}}}\n\n\
             // {decoder} reads a self-describing {base}.\n\
             func {decoder}(r *{LIB}.Reader, d int) (v {alias_go}) {{\n\
             \tif !r.Enter(d) {{\n\t\treturn v\n\t}}\n\
             \treturn {read}\n\
             }}\n\n"
        );
        (encoder, decoder)
    }

    // ------------------------------------------------------------ codecs found at run time

    /// Records the member order, as written, of every union in `ty`.
    fn record_union_orders(&mut self, ty: &Ty) {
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

    /// The arms of a union with a type-parameter arm, as `ArmOf` values,
    /// and whether it is nullable.
    fn union_arms(&mut self, ty: &GoTy, owner: &BaseName) -> (bool, String) {
        let (key, mut nullable) = match ty {
            GoTy::DynamicUnion { key, nullable } => (key, *nullable),
            GoTy::TypedUnion(key) => (key, false),
            _ => unreachable!("union arms of a union"),
        };
        let mut arms = Vec::new();
        // In the order written: the library numbers the members of each
        // instantiation in that order (see `UnionOf`).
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

    /// Statements that write `value`, whose type needs a codec found at run
    /// time ([`needs_codec`]), in the typed form.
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
            GoTy::List(_) => format!("{LIB}.EncodeList(\u{1}w, {value}, {depth})"),
            GoTy::Map { .. } => format!("{LIB}.EncodeMap(\u{1}w, {value}, {depth})"),
            GoTy::Optional(_) => format!("{LIB}.EncodeOptional(\u{1}w, {value}, {depth})"),
            _ => format!("{LIB}.Encode(\u{1}w, {value}, {depth})"),
        };
        format!("{tabs}{call}\n")
    }

    /// The self-describing counterpart of [`Self::codec_encode`].
    fn codec_encode_any(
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
                    "{LIB}.EncodeUnionAny(\u{1}w, {NATIVE}.Program, {value}, {depth}, {nullable}, {arms})"
                )
            }
            _ => format!("{LIB}.EncodeAny(\u{1}w, {value}, {depth})"),
        };
        format!("{tabs}{call}\n")
    }

    /// An expression that reads a value whose type needs a codec found at
    /// run time, in the typed form.
    fn codec_decode(&mut self, ty: &GoTy, owner: &BaseName, depth: &str) -> String {
        self.lib_import();
        match ty {
            GoTy::DynamicUnion { .. } => {
                self.native_import();
                let (nullable, arms) = self.union_arms(ty, owner);
                format!("{LIB}.DecodeUnion(\u{1}r, {NATIVE}.Program, {depth}, {nullable}, {arms})")
            }
            GoTy::List(inner) => {
                let go = self.go_type(inner, owner);
                format!("{LIB}.DecodeList[{go}](\u{1}r, {depth})")
            }
            GoTy::Map { key, value } => {
                let key = self.go_type(key, owner);
                let value = self.go_type(value, owner);
                format!("{LIB}.DecodeMap[{key}, {value}](\u{1}r, {depth})")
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

    /// The self-describing counterpart of [`Self::codec_decode`].
    fn codec_decode_any(&mut self, ty: &GoTy, owner: &BaseName, depth: &str) -> String {
        self.lib_import();
        if matches!(ty, GoTy::DynamicUnion { .. }) {
            return format!("\u{1}r.Any({depth})");
        }
        let go = self.go_type(ty, owner);
        format!("{LIB}.DecodeAny[{go}](\u{1}r, {depth})")
    }

    // ------------------------------------------------------------ encoding

    /// Statements that write `value` (of type `ty`) in the typed form. With
    /// a `place`, unions name their member with tag 16 (an encode site);
    /// without one (inside a value written for `Writer.Any`), they are
    /// self-describing and the library picks the member.
    fn encode_stmt(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        value: &str,
        depth: &str,
        indent: usize,
        place: Option<&Place>,
    ) -> String {
        if needs_codec(ty) {
            return self.codec_encode(ty, owner, value, depth, indent);
        }
        if let GoTy::RecursiveAlias(name) = ty {
            // At a typed position the library describes the body unrolled
            // once; a reference inside it is self-describing.
            if self.alias_unroll.contains(name) {
                let (encoder, _) = self.alias_codec(name);
                return format!(
                    "{}{encoder}(\u{1}w, {value}, {depth})\n",
                    "\t".repeat(indent)
                );
            }
            let (body, defined) = self.alias_body(name);
            let value = if defined {
                format!("{}({value})", self.go_type(&body, owner))
            } else {
                value.to_string()
            };
            self.alias_unroll.push(name.clone());
            let stmt = self.encode_stmt(&body, owner, &value, depth, indent, place);
            self.alias_unroll.pop();
            return stmt;
        }
        let tabs = "\t".repeat(indent);
        let line = |text: String| format!("{tabs}{text}\n");
        match ty {
            GoTy::String => line(format!("\u{1}w.String({value})")),
            GoTy::Int => line(format!("\u{1}w.I64({value})")),
            GoTy::Float => line(format!("\u{1}w.F64({value})")),
            GoTy::Bool => line(format!("\u{1}w.Bool({value})")),
            GoTy::Uint8Array => line(format!("\u{1}w.Bytes({value})")),
            GoTy::Bigint => line(format!("\u{1}w.Bigint({value})")),
            GoTy::ReflectedType => line(format!("\u{1}w.ReflectedType({value})")),
            // A bigint literal crosses as a bigint; any other value is an
            // error, as for the other literals.
            GoTy::Literal(GoLiteral::Bigint(_)) => {
                let literal = self.literal_value(ty);
                format!(
                    "{tabs}if {value} == nil || {value}.Cmp({literal}) != 0 {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}}\n{tabs}\u{1}w.Bigint({value})\n"
                )
            }
            GoTy::Null => String::new(),
            // A literal takes no bytes; a different Go value is an error, not
            // the literal.
            GoTy::Literal(_) => {
                let literal = self.literal_value(ty);
                format!(
                    "{tabs}if {value} != {literal} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the literal %v\", {value}, {literal})\n{tabs}}}\n"
                )
            }
            // `json` and a nullable dynamic union are written as an optional
            // around a self-describing value (unions cross flat: one presence
            // byte for the whole nullable union).
            GoTy::DynamicUnion {
                nullable: true,
                key,
            } if place.is_some()
                && !collapses(key.members())
                && !key.members().iter().any(|m| matches!(m, GoTy::Json)) =>
            {
                // One presence byte, then the member named (tag 16).
                let encoder = self.dyn_union_encoder(key, owner, place.expect("place"));
                format!(
                    "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.Present(false)\n{tabs}}} else {{\n{tabs}\t\u{1}w.Present(true)\n{tabs}\t{encoder}(\u{1}w, {value}, {depth})\n{tabs}}}\n"
                )
            }
            GoTy::Json | GoTy::DynamicUnion { nullable: true, .. } => {
                self.native_import();
                if let GoTy::DynamicUnion { key, .. } = ty {
                    self.register_members(key.members(), owner);
                }
                // A `json` value (or a dynamic union containing `json`) refuses NaN,
                // infinities, byte slices, and generated BAML values on its JSON arm.
                let write = if matches!(ty, GoTy::Json) {
                    "JSON"
                } else {
                    "Any"
                };
                format!(
                    "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.Present(false)\n{tabs}}} else {{\n{tabs}\t\u{1}w.Present(true)\n{tabs}\t\u{1}w.{write}({NATIVE}.Program, {value}, {depth})\n{tabs}}}\n"
                )
            }
            GoTy::DynamicUnion { key, .. }
                if key.members().iter().any(|m| matches!(m, GoTy::Json)) =>
            {
                // `json` itself is nullable, so the library represents `json | T`
                // as `opt(union(...))` with a leading presence byte.
                self.native_import();
                self.register_members(key.members(), owner);
                format!(
                    "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.Present(false)\n{tabs}}} else {{\n{tabs}\t\u{1}w.Present(true)\n{tabs}\t\u{1}w.JSONOrRegistered({NATIVE}.Program, {value}, {depth})\n{tabs}}}\n"
                )
            }
            GoTy::DynamicUnion { key, .. } if collapses(key.members()) => {
                // The library writes the union as the one type its members
                // carry as (see `collapses`): the typed form of that type,
                // once the value is one of the members.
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
                let stmt = self.encode_stmt(&general, owner, "_bamlU_", depth, indent + 1, None);
                format!(
                    "{tabs}if _bamlU_, ok := {value}.({go}); ok {{\n{check}{stmt}{tabs}}} else {{\n{tabs}\t\u{1}w.Failf(\"a Go %T is not a {}\", {value})\n{tabs}}}\n",
                    go.replace('"', "")
                )
            }
            GoTy::DynamicUnion { key, .. }
                if place.is_some() && !key.members().iter().any(|m| matches!(m, GoTy::Json)) =>
            {
                let encoder = self.dyn_union_encoder(key, owner, place.expect("place"));
                line(format!("{encoder}(\u{1}w, {value}, {depth})"))
            }
            GoTy::DynamicUnion { key, .. } => {
                self.native_import();
                self.register_members(key.members(), owner);
                line(format!("\u{1}w.Any({NATIVE}.Program, {value}, {depth})"))
            }
            GoTy::Enum(name) => {
                let (index_fn, _) = self.enum_codec(name);
                line(format!("\u{1}w.U32({index_fn}(\u{1}w, {value}))"))
            }
            // A variant crosses as its enum; another variant is an error, as
            // for literals.
            GoTy::EnumVariant(name, variant) => {
                let (index_fn, _) = self.enum_codec(name);
                let constant = self.variant_ident(name, variant);
                format!(
                    "{tabs}if {value} != {constant} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the enum variant %v\", {value}, {constant})\n{tabs}}}\n{tabs}\u{1}w.U32({index_fn}(\u{1}w, {value}))\n"
                )
            }
            GoTy::Class(name, _) => {
                let encoder = self.class_encoder(name);
                line(format!("{encoder}(\u{1}w, {value}, {depth}+1)"))
            }
            GoTy::Media(kind) => {
                let encoder = self.media_encoder(*kind);
                line(format!("{encoder}(\u{1}w, {value}, {depth}+1)"))
            }
            GoTy::TypedUnion(_) if place.is_some() => {
                // The member is named (tag 16, the library's index at this
                // site), then its value in the typed form.
                let encoder = self.union_encoder(ty, owner, place.expect("place"), false);
                line(format!("{encoder}(\u{1}w, {value}, {depth})"))
            }
            GoTy::TypedUnion(union) if collapses(union.members()) => {
                // The library writes the union as the one type its members
                // carry as (an enum and its variants): the typed form of the
                // arm's value.
                let encoder = self.collapsed_union_encoder(ty, owner);
                line(format!("{encoder}(\u{1}w, {value}, {depth})"))
            }
            GoTy::TypedUnion(_) => {
                // Without a site, a union is written self-describing.
                let encoder = self.dyn_encoder(ty, owner);
                line(format!("{encoder}(\u{1}w, {value}, {depth})"))
            }
            GoTy::HostValue => {
                self.runtime_import();
                format!(
                    "{tabs}if {value} == (baml_go.HostValue{{}}) {{\n{tabs}\t\u{1}w.Failf(\"uninitialized BAML host value\")\n{tabs}}} else {{\n{tabs}\t\u{1}w.HostValue({value}, {value})\n{tabs}}}\n"
                )
            }
            // An opaque instance: the handle the library issued for it.
            GoTy::Opaque(..) => {
                let owner_fn = self.opaque_owner_fn();
                line(format!("\u{1}w.Handle({owner_fn}({value}.BAMLInput()))"))
            }
            // A class's function-typed field holds a `baml_go.ReturnedFunction`:
            // one the library returned goes back as its handle, one Go made
            // as a host function.
            GoTy::Function(key) if place.is_some_and(is_field_function) => {
                let place = place.expect("a field's place");
                let factory = self.host_fn_factory_returned(key, owner, place);
                self.native_import();
                let tabs = "\t".repeat(indent);
                format!(
                    "{tabs}if h, ok := baml_go.NativeFunctionOwner({value}.BAMLFunction()); ok {{\n\
                     {tabs}\t\u{1}w.FuncHandle(h.(*{LIB}.Handle))\n\
                     {tabs}}} else {{\n\
                     {tabs}\t\u{1}w.HostFn({NATIVE}.Program, {factory}({value}))\n\
                     {tabs}}}\n"
                )
            }
            GoTy::Function(key) => match place {
                Some(place) => {
                    let factory = self.host_fn_factory(key, owner, place);
                    self.native_import();
                    line(format!(
                        "\u{1}w.HostFn({NATIVE}.Program, {factory}({value}))"
                    ))
                }
                None => line("\u{1}w.Failf(\"a function cannot be sent here\")".to_string()),
            },
            GoTy::Optional(inner) => {
                let inner_place = match inner.as_ref() {
                    GoTy::TypedUnion(_) => place.cloned(),
                    _ => place.map(|place| place.step("o")),
                };
                if matches!(inner.as_ref(), GoTy::Bigint) {
                    format!(
                        "{tabs}\u{1}w.Present({value} != nil)\n{tabs}if {value} != nil {{\n{tabs}\t\u{1}w.Bigint({value})\n{tabs}}}\n"
                    )
                } else {
                    // The library counts the optional as a level.
                    let inner_stmt = self.encode_stmt(
                        inner,
                        owner,
                        &format!("(*{value})"),
                        &format!("{depth}+1"),
                        indent + 1,
                        inner_place.as_ref(),
                    );
                    format!(
                        "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.Present(false)\n{tabs}}} else {{\n{tabs}\t\u{1}w.Present(true)\n{inner_stmt}{tabs}}}\n"
                    )
                }
            }
            GoTy::List(_) | GoTy::Map { .. } | GoTy::Tuple(_) => {
                let encoder = self.container_encoder(ty, owner, place);
                line(format!("{encoder}(\u{1}w, {value}, {depth})"))
            }
            _ => line("\u{1}w.Failf(\"unsupported value\")".to_string()),
        }
    }

    fn container_encoder(&mut self, ty: &GoTy, owner: &BaseName, place: Option<&Place>) -> String {
        // Unions inside are encode sites of their own place: such an
        // encoder is not shared.
        let reusable = place.is_none() || !contains_encode_site(ty);
        let key = (ty.clone(), owner.clone());
        if reusable && let Some(encoder) = self.encoders.get(&key) {
            return encoder.clone();
        }
        self.lib_import();
        // A shared encoder is named by its type; one of a site's own by the
        // site.
        let base = match (reusable, place) {
            (false, Some(place)) => format!("encode{}", self.place_name(place)),
            _ => format!("encode{}", self.ty_name(ty, owner)),
        };
        let function = self.helper_name(&base);
        if reusable {
            self.encoders.insert(key, function.clone());
        }
        let place = if reusable { None } else { place };
        let go = self.go_type(ty, owner);
        let mut out = format!("func {function}(w *{LIB}.Writer, v {go}, d int) {{\n");
        match ty {
            // Elements that take no bytes (null, literals) need no loop.
            GoTy::List(inner) => {
                out.push_str("\t\u{1}w.Len(len(v))\n");
                let item = self.encode_stmt(
                    inner,
                    owner,
                    "e",
                    "d+1",
                    2,
                    place.map(|p| p.step("l")).as_ref(),
                );
                if !item.is_empty() {
                    let _ = write!(out, "\tfor _, e := range v {{\n{item}\t}}\n");
                }
            }
            GoTy::Map { key, value } => {
                out.push_str("\t\u{1}w.Len(len(v))\n");
                let key_stmt = self.encode_stmt(
                    key,
                    owner,
                    "k",
                    "d+1",
                    2,
                    place.map(|p| p.step("k")).as_ref(),
                );
                let item = self.encode_stmt(
                    value,
                    owner,
                    "e",
                    "d+1",
                    2,
                    place.map(|p| p.step("v")).as_ref(),
                );
                let header = match (key_stmt.is_empty(), item.is_empty()) {
                    (true, true) => None,
                    (false, true) => Some("for k := range v"),
                    (true, false) => Some("for _, e := range v"),
                    (false, false) => Some("for k, e := range v"),
                };
                if let Some(header) = header {
                    let _ = write!(out, "\t{header} {{\n{key_stmt}{item}\t}}\n");
                }
            }
            GoTy::Tuple(tuple) => {
                for (index, slot) in tuple.slots().iter().enumerate() {
                    out.push_str(&self.encode_stmt(
                        slot,
                        owner,
                        &format!("v.Item{index}"),
                        "d+1",
                        1,
                        place.map(|p| p.step(format!("t{index}"))).as_ref(),
                    ));
                }
            }
            _ => unreachable!(),
        }
        out.push_str("}\n\n");
        self.helpers.push_str(&out);
        function
    }

    /// A function that writes a value of `ty` in the self-describing form.
    fn dyn_encoder(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        let key = (ty.clone(), owner.clone());
        if let Some(encoder) = self.dyn_encoders.get(&key) {
            return encoder.clone();
        }
        self.lib_import();
        let base = format!("encode{}Any", self.ty_name(ty, owner));
        let function = self.helper_name(&base);
        self.dyn_encoders.insert(key, function.clone());
        let go = self.go_type(ty, owner);
        let mut out = format!("func {function}(w *{LIB}.Writer, v {go}, d int) {{\n");
        if let GoTy::TypedUnion(union) = ty {
            self.use_owner_package(owner);
            let names: &'a GoNames = self.names;
            let union_names = names.union(owner, union);
            let mut clauses = String::new();
            let mut uses_value = false;
            for member in union.members() {
                let wrapper = union_names
                    .arm(member)
                    .wrapper()
                    .identifier(&self.current_go)
                    .to_string();
                let _ = writeln!(clauses, "\tcase {wrapper}:");
                if matches!(member, GoTy::Literal(_)) {
                    // A literal arm carries no Go value: write the literal.
                    let literal = self.literal_value(member);
                    let stmt = self.dyn_stmt(member, owner, &literal, "d", 2, None);
                    clauses.push_str(&stmt);
                } else {
                    uses_value = true;
                    let stmt = self.dyn_stmt(member, owner, "a.Value", "d", 2, None);
                    clauses.push_str(&stmt);
                }
            }
            if uses_value {
                out.push_str("\tswitch a := v.Variant().(type) {\n");
            } else {
                out.push_str("\tswitch v.Variant().(type) {\n");
            }
            out.push_str(&clauses);
            let _ = writeln!(
                out,
                "\tdefault:\n\t\t\u{1}w.Failf(\"zero or invalid {} union value\")\n\t}}\n}}\n",
                go.rsplit('.').next().unwrap_or(&go)
            );
            self.native_import();
            let _ = writeln!(
                self.registrations,
                "\t{NATIVE}.Program.RegisterEncoder({go}{{}}, func(w *{LIB}.Writer, v any, d int) {{ {function}(\u{1}w, v.({go}), d) }})"
            );
        } else {
            out.push_str(&self.dyn_stmt(ty, owner, "v", "d", 1, None));
            out.push_str("}\n\n");
            if matches!(ty, GoTy::Tuple(tuple) if tuple.is_named()) {
                // A tuple struct inside `any` (a dynamic union's member).
                self.native_import();
                let _ = writeln!(
                    self.registrations,
                    "\t{NATIVE}.Program.RegisterEncoder({go}{{}}, func(w *{LIB}.Writer, v any, d int) {{ {function}(w, v.({go}), d) }})"
                );
            }
        }
        self.helpers.push_str(&out);
        function
    }

    /// Writes a union the library carries as one type (an enum and its
    /// variants) in that type's typed form.
    fn collapsed_union_encoder(&mut self, ty: &GoTy, owner: &BaseName) -> String {
        let key = (ty.clone(), owner.clone());
        if let Some(encoder) = self.encoders.get(&key) {
            return encoder.clone();
        }
        let GoTy::TypedUnion(union) = ty else {
            unreachable!()
        };
        self.lib_import();
        self.use_owner_package(owner);
        let base = format!("encode{}Collapsed", self.ty_name(ty, owner));
        let function = self.helper_name(&base);
        self.encoders.insert(key, function.clone());
        let go = self.go_type(ty, owner);
        let names: &'a GoNames = self.names;
        let union_names = names.union(owner, union);
        let mut clauses = String::new();
        let mut uses_value = false;
        for member in union.members() {
            let wrapper = union_names
                .arm(member)
                .wrapper()
                .identifier(&self.current_go)
                .to_string();
            // A literal arm writes its literal; any other arm its value in
            // the member's own typed form, which checks variants.
            let stmt = if matches!(member, GoTy::Literal(_)) {
                let literal = self.literal_value(member);
                self.encode_stmt(&erased(member), owner, &literal, "d", 2, None)
            } else {
                uses_value = true;
                self.encode_stmt(member, owner, "a.Value", "d", 2, None)
            };
            let _ = write!(clauses, "\tcase {wrapper}:\n{stmt}");
        }
        let switch = if uses_value {
            "switch a := v.Variant().(type)"
        } else {
            "switch v.Variant().(type)"
        };
        let _ = writeln!(
            self.helpers,
            "func {function}(w *{LIB}.Writer, v {go}, d int) {{\n\t{switch} {{\n{clauses}\tdefault:\n\t\t\u{1}w.Failf(\"zero or invalid {} union value\")\n\t}}\n}}\n",
            go.rsplit('.').next().unwrap_or(&go)
        );
        function
    }

    /// `opaqueOwner(input)`: the handle an opaque wrapper holds
    /// (nil for one the library did not issue, which the writer refuses).
    fn opaque_owner_fn(&mut self) -> String {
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

    /// A function that reads a handle (typed form: a u64) as the generated
    /// wrapper of opaque class `ty`, which owns it from then on.
    fn opaque_decoder(&mut self, ty: &GoTy, owner: &BaseName) -> String {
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
            "func {function}(r *{LIB}.Reader) (v {go}) {{\n\th := r.Handle()\n\tif h == nil {{\n\t\treturn v\n\t}}\n\tx, err := v.BAMLDecode(baml_go.NativeOpaqueValue(h))\n\tif err != nil {{\n\t\tr.Fail(err)\n\t\treturn v\n\t}}\n\tv, _ = x.({go})\n\treturn v\n}}\n"
        );
        function
    }

    /// A function that reads a host value (tag 17 and its token) as the
    /// `baml_go.HostValue` Go sent.
    fn host_value_decoder(&mut self) -> String {
        let function = "decodeHostValue".to_string();
        if !self.helpers.contains("func decodeHostValue(") {
            self.lib_import();
            self.runtime_import();
            let _ = writeln!(
                self.helpers,
                "func {function}(r *{LIB}.Reader) baml_go.HostValue {{\n\tv, _ := r.HostValue().(baml_go.HostValue)\n\treturn v\n}}\n"
            );
        }
        function
    }

    /// A function that writes a typed union at encode site `place`: tag 16
    /// and the library's index of the arm (resolved from `describe` at
    /// load), then the arm's value in its typed form. Where the library
    /// carries the union as one type (an enum and its variants), the value
    /// is written in that type's own form instead (typed, or with `dyn`
    /// self-describing).
    fn union_encoder(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        place: &Place,
        dyn_form: bool,
    ) -> String {
        let GoTy::TypedUnion(union) = ty else {
            unreachable!()
        };
        self.lib_import();
        self.native_import();
        self.use_owner_package(owner);
        let members = union.members().to_vec();
        let numbers = self.member_numbers(&members);
        let site = self.new_site(place, Some(members.iter().map(type_key).collect()));
        let child = Place {
            root: SiteRoot::Site(site),
            path: Vec::new(),
        };
        let base = format!("encode{}", self.place_name(place));
        let function = self.helper_name(&base);
        let go = self.go_type(ty, owner);
        let names: &'a GoNames = self.names;
        let union_names = names.union(owner, union);
        let wrappers = members
            .iter()
            .map(|member| {
                union_names
                    .arm(member)
                    .wrapper()
                    .identifier(&self.current_go)
                    .to_string()
            })
            .collect::<Vec<_>>();
        let mut out = format!("func {function}(w *{LIB}.Writer, v {go}, d int) {{\n");
        if collapses(&members) {
            // The library carries the whole union as one type.
            let mut clauses = String::new();
            let mut uses_value = false;
            for (index, member) in members.iter().enumerate() {
                let stmt = if matches!(member, GoTy::Literal(_)) {
                    let literal = self.literal_value(member);
                    if dyn_form {
                        self.dyn_stmt(member, owner, &literal, "d", 3, None)
                    } else {
                        self.encode_stmt(&erased(member), owner, &literal, "d", 3, None)
                    }
                } else {
                    uses_value = true;
                    if dyn_form {
                        self.dyn_stmt(member, owner, "a.Value", "d", 3, None)
                    } else {
                        self.encode_stmt(member, owner, "a.Value", "d", 3, None)
                    }
                };
                let _ = write!(clauses, "\t\tcase {}:\n{stmt}", wrappers[index]);
            }
            let switch = if uses_value {
                "switch a := v.Variant().(type)"
            } else {
                "switch v.Variant().(type)"
            };
            let _ = write!(
                out,
                "\tif \u{1}w.SiteCollapsed({NATIVE}.Program, {site}) {{\n\t\t{switch} {{\n{clauses}\t\tdefault:\n\t\t\t\u{1}w.Failf(\"zero or invalid {} union value\")\n\t\t}}\n\t\treturn\n\t}}\n",
                go.rsplit('.').next().unwrap_or(&go)
            );
        }
        let mut clauses = String::new();
        let mut uses_value = false;
        for (index, member) in members.iter().enumerate() {
            let arm_place = child.step(format!("m{index}"));
            let stmt = match member {
                GoTy::Literal(GoLiteral::Bigint(_)) => {
                    let literal = self.literal_value(member);
                    format!("\t\t\u{1}w.Bigint({literal})\n")
                }
                GoTy::Literal(_) | GoTy::Null => String::new(),
                _ => {
                    uses_value = true;
                    self.encode_stmt(member, owner, "a.Value", "d+1", 2, Some(&arm_place))
                }
            };
            let tag = Self::member_tag(site, index, numbers.as_deref(), "\t\t");
            let _ = write!(clauses, "\tcase {}:\n{tag}{stmt}", wrappers[index]);
        }
        let switch = if uses_value {
            "switch a := v.Variant().(type)"
        } else {
            "switch v.Variant().(type)"
        };
        let _ = writeln!(
            out,
            "\t{switch} {{\n{clauses}\tdefault:\n\t\t\u{1}w.Failf(\"zero or invalid {} union value\")\n\t}}\n}}\n",
            go.rsplit('.').next().unwrap_or(&go)
        );
        self.helpers.push_str(&out);
        function
    }

    /// A function that writes a dynamic union (Go `any`) at encode site
    /// `place`: a type switch over the members' Go types names the member
    /// (tag 16), then writes its value in the typed form. Members of one Go
    /// type are told apart by value: literals and enum variants first, then
    /// the general member. Any other Go value is written self-describing, as
    /// today, and BAML picks the member or refuses it.
    fn dyn_union_encoder(
        &mut self,
        key: &crate::types::GoUnionKey,
        owner: &BaseName,
        place: &Place,
    ) -> String {
        self.lib_import();
        self.native_import();
        let members = key.members().to_vec();
        let numbers = self.member_numbers(&members);
        let site = self.new_site(place, Some(members.iter().map(type_key).collect()));
        let child = Place {
            root: SiteRoot::Site(site),
            path: Vec::new(),
        };
        let base = format!("encode{}", self.place_name(place));
        let function = self.helper_name(&base);
        // Group by Go type, in member order.
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (index, member) in members.iter().enumerate() {
            let go = self.go_type(member, owner);
            match groups.iter_mut().find(|(g, _)| *g == go) {
                Some((_, group)) => group.push(index),
                None => groups.push((go, vec![index])),
            }
        }
        let mut out = format!(
            "func {function}(w *{LIB}.Writer, v any, d int) {{\n\tswitch x := v.(type) {{\n"
        );
        for (go, group) in &groups {
            let _ = writeln!(out, "\tcase {go}:\n\t\t_ = x");
            let mut narrow = group
                .iter()
                .copied()
                .filter(|&index| matches!(members[index], GoTy::Literal(_) | GoTy::EnumVariant(..)))
                .collect::<Vec<_>>();
            narrow.sort_unstable();
            let general = group
                .iter()
                .copied()
                .find(|&index| !matches!(members[index], GoTy::Literal(_) | GoTy::EnumVariant(..)));
            for index in narrow {
                let check = match &members[index] {
                    GoTy::Literal(GoLiteral::Bigint(_)) => {
                        let literal = self.literal_value(&members[index]);
                        format!("x != nil && x.Cmp({literal}) == 0")
                    }
                    GoTy::Literal(GoLiteral::Int(value)) => format!("x == int64({value})"),
                    GoTy::Literal(_) => {
                        let literal = self.literal_value(&members[index]);
                        format!("x == {literal}")
                    }
                    GoTy::EnumVariant(name, variant) => {
                        format!("x == {}", self.variant_ident(name, variant))
                    }
                    _ => unreachable!(),
                };
                let stmt = self.encode_stmt(
                    &members[index],
                    owner,
                    "x",
                    "d+1",
                    3,
                    Some(&child.step(format!("m{index}"))),
                );
                let tag = Self::member_tag(site, index, numbers.as_deref(), "\t\t\t");
                let _ = write!(out, "\t\tif {check} {{\n{tag}{stmt}\t\t\treturn\n\t\t}}\n");
            }
            match general {
                Some(index) => {
                    let stmt = self.encode_stmt(
                        &members[index],
                        owner,
                        "x",
                        "d+1",
                        2,
                        Some(&child.step(format!("m{index}"))),
                    );
                    let tag = Self::member_tag(site, index, numbers.as_deref(), "\t\t");
                    let _ = write!(out, "{tag}{stmt}");
                }
                None => {
                    // As today: BAML checks a value of no member.
                    let _ = writeln!(out, "\t\t\u{1}w.Any({NATIVE}.Program, v, d)");
                }
            }
        }
        // Any other Go value (an `int`, a `[]any`, ...) is written plain,
        // and BAML picks the member or refuses it.
        self.register_members(&members, owner);
        let _ = writeln!(
            out,
            "\tdefault:\n\t\t\u{1}w.Any({NATIVE}.Program, v, d)\n\t}}\n}}\n"
        );
        self.helpers.push_str(&out);
        function
    }

    /// A function that turns a Go function of the callback type `key` into
    /// the host function adapter the library calls: it reads the
    /// self-describing arguments, calls the Go function with the call's
    /// context, and writes the result (or what it threw) self-describing,
    /// naming union members at the sites under `place` (the parameter that
    /// takes the function: `r` its result, `x` its throws). nil stays nil
    /// (the argument then fails with "host callable is nil").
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

    fn host_fn_factory(&mut self, key: &GoFunctionKey, owner: &BaseName, place: &Place) -> String {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let base = format!("{}Callback", self.place_name(place));
        let function = self.helper_name(&base);
        let go = self.callback_go_type(key, owner);
        let params = key.required_params().collect::<Vec<_>>();
        let opt_params = key.optional_params().collect::<Vec<_>>();
        let total_params = params.len() + opt_params.len();
        // A function type over type parameters: the factory is generic
        // over them, and its values cross through their codecs.
        let (clause, instantiated) = self.fn_type_params(key, &function);
        let mut body = format!(
            "func {function}{clause}(f {go}) {LIB}.HostFn {{\n\tif f == nil {{\n\t\treturn nil\n\t}}\n\treturn func(ctx context.Context, r *{LIB}.Reader, w *{LIB}.Writer) uint32 {{\n\t\tif !r.Count({total_params}) {{\n\t\t\treturn w.ArgumentError({NATIVE}.Program, r.Err())\n\t\t}}\n",
        );
        let mut call_args = vec!["ctx".to_string()];
        for (index, param) in params.iter().enumerate() {
            let expr = self.dyn_decode_expr(
                param.ty(),
                owner,
                "1",
                Some(&place.step(format!("p{index}"))),
            );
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
            for (opt_idx, (param, field)) in opt_params.iter().zip(fields).enumerate() {
                let index = params.len() + opt_idx;
                let expr = self.dyn_decode_expr(
                    param.ty(),
                    owner,
                    "1",
                    Some(&place.step(format!("p{index}"))),
                );
                let _ = writeln!(body, "\t\tif !r.TryOmitted() {{");
                let _ = writeln!(body, "\t\t\topts.{field} = baml_go.NewOptionalArg({expr})");
                let _ = writeln!(body, "\t\t}}");
            }
            call_args.push("opts".to_string());
        }
        let _ = writeln!(
            body,
            "\t\tif err := r.Err(); err != nil {{\n\t\t\treturn w.ArgumentError({NATIVE}.Program, err)\n\t\t}}"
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
                // A value thrown with baml_go.Throw as the declared Go type
                // crosses as the declared throws type.
                let thrown_go = self.go_type(thrown, owner);
                let throws_place = place.step("x");
                let first_site = self.sites.len();
                let stmt = self.dyn_stmt(thrown, owner, "t.Value", "0", 4, Some(&throws_place));
                if matches!(
                    key.throws(),
                    GoCallbackThrows::Values {
                        host_callable: true,
                        ..
                    }
                ) {
                    // The declared union also has baml.errors.HostCallable,
                    // which Go raises as an error and never writes as a
                    // member: the site lists it so it maps onto the
                    // library's union.
                    for site in &mut self.sites[first_site..] {
                        if site.root == throws_place.root
                            && site.path == throws_place.path
                            && let Some(members) = &mut site.members
                        {
                            members.push("class:baml.errors.HostCallable".to_string());
                        }
                    }
                }
                let _ = write!(
                    body,
                    "\t\t\tif t, ok := err.(*baml_go.ThrownValue[{thrown_go}]); ok {{\n{stmt}\t\t\t\tif err := w.Err(); err != nil {{\n\t\t\t\t\treturn w.ContractViolation({NATIVE}.Program, \"the callable's thrown value does not inhabit its declared type: \"+err.Error())\n\t\t\t\t}}\n\t\t\t\treturn {LIB}.ReplyThrew\n\t\t\t}}\n"
                );
            }
            // A BAML error thrown on names its union member as this
            // callback declares it (the site of its throws type).
            let throws_site = self.new_site(&place.step("x"), None);
            let _ = writeln!(
                body,
                "\t\t\treturn w.FailureAt({NATIVE}.Program, err, {throws_site})\n\t\t}}"
            );
        }
        match key.returns() {
            GoCallbackReturn::Value(ret) => {
                let stmt = self.dyn_stmt(ret, owner, "result", "0", 2, Some(&place.step("r")));
                body.push_str(&stmt);
                // A result the SDK cannot write broke the declared
                // contract.
                let _ = writeln!(
                    body,
                    "\t\tif err := w.Err(); err != nil {{\n\t\t\treturn w.ResultError({NATIVE}.Program, err)\n\t\t}}"
                );
            }
            GoCallbackReturn::Null => {
                let _ = writeln!(body, "\t\t\u{1}w.U8({LIB}.TagNull)");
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

    /// The Go function type of a callback parameter.
    /// The host-function factory of a class's function-typed field: it
    /// takes the field's `baml_go.ReturnedFunction` and calls its `Call`.
    fn host_fn_factory_returned(
        &mut self,
        key: &GoFunctionKey,
        owner: &BaseName,
        place: &Place,
    ) -> String {
        let factory = self.host_fn_factory(key, owner, place);
        let base = format!("{}Field", self.place_name(place));
        let function = self.helper_name(&base);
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
            "// {function} is the host function of a field's Go function.\n\
             func {function}{clause}(f {returned}) {LIB}.HostFn {{\n\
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

    /// An expression that wraps a function value BAML returned (its handle,
    /// read from the result) in today's surface, a
    /// `baml_go.ReturnedFunction` whose `Call` calls it through the library
    /// (target kind 1): self-describing arguments, naming union members at
    /// the sites under `place` (the function's result: `p<k>` its
    /// parameters), and a self-describing result. A failure is returned when
    /// the function type's Go surface returns an error, and panics
    /// otherwise.
    fn closure_expr(&mut self, key: &GoFunctionKey, owner: &BaseName, place: &Place) -> String {
        self.lib_import();
        self.native_import();
        self.runtime_import();
        self.imports
            .add_generator(GeneratorIdent::ContextPackage, "context");
        let base = format!("{}Function", self.place_name(place));
        let function = self.helper_name(&base);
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
        // Where the function type's returns and throws sit in `describe`:
        // unions in discarded results or thrown values can arrive as tag 16.
        let returns_site = self.new_site(&place.step("r"), None);
        let throws_site = self.new_site(&place.step("x"), None);
        let mut body = format!(
            "func {function}{clause}(h *{LIB}.Handle) {returned} {{\n\treturn baml_go.NewReturnedFunction(baml_go.NativeFunction(h), func({}){results} {{\n",
            parameters.join(", ")
        );
        if let Some(ret) = &ret_go {
            let _ = writeln!(body, "\t\tvar zero {ret}\n\t\t_ = zero");
        }
        let _ = writeln!(
            body,
            "\t\t_, timeout, cancel, err := baml_go.NativeCallOptions(\"\", options_)\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}\n\t\tc, err := {NATIVE}.Program.BeginValue(ctx, h, timeout, cancel...)\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}\n\t\tc.ReturnsAt({returns_site})\n\t\tc.ThrowsAt({throws_site})\n\t\t\u{1}w := c.Writer()\n\t\t\u{1}w.U32({})",
            fail("err"),
            fail("err"),
            params.len()
        );
        for (index, param) in params.iter().enumerate() {
            let stmt = self.dyn_stmt(
                param.ty(),
                owner,
                &format!("a{index}"),
                "0",
                2,
                Some(&place.step(format!("p{index}"))),
            );
            body.push_str(&stmt);
        }
        let _ = writeln!(
            body,
            "\t\t\u{1}r, err := c.Run()\n\t\tif err != nil {{\n\t\t\t{}\n\t\t}}",
            fail("err")
        );
        match key.ret() {
            Some(ret) => {
                let expr = self.dyn_decode_expr(ret, owner, "0", Some(&place.step("r")));
                let _ = writeln!(body, "\t\tresult := {expr}");
            }
            None => {
                let _ = writeln!(body, "\t\t\u{1}r.Tag({LIB}.TagNull)");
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
        format!("{instantiated}(\u{1}r.Handle())")
    }

    /// An expression that reads a value of `ty` in the self-describing form
    /// (a host call's argument, a function value's result) as its Go type.
    /// A union member is told apart by the value: narrower members (a
    /// literal, an enum variant) are tried first, then the others in order.
    fn dyn_decode_expr(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        depth: &str,
        place: Option<&Place>,
    ) -> String {
        if needs_codec(ty) {
            return self.codec_decode_any(ty, owner, depth);
        }
        if let GoTy::RecursiveAlias(name) = ty {
            // At a place (a host call's argument) the library may name the
            // body's union member (tag 16): read the body there, unrolled
            // once; references inside are plain self-describing.
            if place.is_some() && !self.alias_unroll.contains(name) {
                let (body, defined) = self.alias_body(name);
                self.alias_unroll.push(name.clone());
                let expr = self.dyn_decode_expr(&body, owner, depth, place);
                self.alias_unroll.pop();
                return if defined {
                    format!("{}({expr})", self.go_type(ty, owner))
                } else {
                    expr
                };
            }
            let (_, decoder) = self.alias_codec(name);
            return format!("{decoder}(\u{1}r, {depth})");
        }
        // `json` is a union whose member the library names (tag 16), at
        // any depth: read against the type `describe` gives at this site.
        if let (GoTy::Json, Some(place)) = (ty, place) {
            self.lib_import();
            let site = self.new_site(place, None);
            return format!("\u{1}r.AnySite({site}, {depth})");
        }
        let simple = match ty {
            GoTy::String => Some("\u{1}r.SDString()".to_string()),
            GoTy::Int => Some("\u{1}r.SDInt()".to_string()),
            GoTy::Float => Some("\u{1}r.SDFloat()".to_string()),
            GoTy::Bool => Some("\u{1}r.SDBool()".to_string()),
            GoTy::Uint8Array => Some("\u{1}r.SDBytes()".to_string()),
            GoTy::Bigint => Some("\u{1}r.SDBigint()".to_string()),
            GoTy::ReflectedType => Some("\u{1}r.SDReflectedType()".to_string()),
            GoTy::Json => Some(format!("\u{1}r.Any({depth})")),
            GoTy::DynamicUnion { .. } if place.is_none() => Some(format!("\u{1}r.Any({depth})")),
            _ => None,
        };
        if let Some(expr) = simple {
            self.lib_import();
            return expr;
        }
        // With a place, unions inside are sites of their own (tag 16 from
        // the library names their member): such a decoder is not shared.
        let reusable = place.is_none() || !contains_site(ty);
        let place = if reusable { None } else { place };
        let key = (ty.clone(), owner.clone());
        if reusable && let Some(function) = self.dyn_decoders.get(&key) {
            return format!("{function}(\u{1}r, {depth})");
        }
        self.lib_import();
        // A shared decoder is named by its type; one of a site's own by the
        // site.
        let base = match place {
            Some(place) => format!("decode{}Any", self.place_name(place)),
            None => format!("decode{}Any", self.ty_name(ty, owner)),
        };
        let function = self.helper_name(&base);
        if reusable {
            self.dyn_decoders.insert(key, function.clone());
        }
        let go = self.go_type(ty, owner);
        let mut out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {go}) {{\n\tif !\u{1}r.Enter(d) {{\n\t\treturn v\n\t}}\n"
        );
        // At a union position, the member form: tag 16, the library's index
        // at this site, then the member's typed form.
        if let (GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. }, Some(place)) = (ty, place) {
            let site_fn = self.union_site_form(ty, owner, place, false, false);
            let _ = writeln!(
                out,
                "\tif \u{1}r.PeekTag() == {LIB}.TagMember {{\n\t\t\u{1}r.U8()\n\t\treturn {site_fn}(\u{1}r, d)\n\t}}"
            );
        }
        match ty {
            GoTy::Null => {
                self.runtime_import();
                let _ = writeln!(out, "\t\u{1}r.Tag({LIB}.TagNull)\n\treturn v\n}}\n");
            }
            GoTy::Literal(literal) => {
                let (read, value) = match literal {
                    GoLiteral::String(_) => ("\u{1}r.SDString()", self.literal_value(ty)),
                    GoLiteral::Int(value) => ("\u{1}r.SDInt()", format!("int64({value})")),
                    GoLiteral::Bool(_) => ("\u{1}r.SDBool()", self.literal_value(ty)),
                    GoLiteral::Float(_) => ("\u{1}r.SDFloat()", self.literal_value(ty)),
                    GoLiteral::Bigint(_) => ("\u{1}r.SDBigint()", self.literal_value(ty)),
                };
                let check = if matches!(literal, GoLiteral::Bigint(_)) {
                    format!("x == nil || x.Cmp({value}) != 0")
                } else {
                    format!("x != {value}")
                };
                let _ = writeln!(
                    out,
                    "\tx := {read}\n\tif \u{1}r.Err() == nil && ({check}) {{\n\t\t\u{1}r.Failf(\"%v is not the literal %v\", x, {value})\n\t}}\n\treturn {value}\n}}\n"
                );
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let (_, decode) = self.enum_codec(name);
                let slot = self.type_slot(name);
                let check = match ty {
                    GoTy::EnumVariant(_, variant) => {
                        let constant = self.variant_ident(name, variant);
                        format!(
                            "\tif \u{1}r.Err() == nil && v != {constant} {{\n\t\t\u{1}r.Failf(\"%v is not the enum variant %v\", v, {constant})\n\t}}\n"
                        )
                    }
                    _ => String::new(),
                };
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagEnum) != {LIB}.TagEnum || !\u{1}r.TypeID({slot}) {{\n\t\treturn v\n\t}}\n\tv = {decode}(\u{1}r)\n{check}\treturn v\n}}\n"
                );
            }
            GoTy::Class(name, _) => {
                let decoder = self.class_decoder(name);
                let slot = self.type_slot(name);
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !\u{1}r.TypeID({slot}) {{\n\t\treturn v\n\t}}\n\treturn {decoder}(\u{1}r, d)\n}}\n"
                );
            }
            GoTy::Media(kind) => {
                let decoder = self.media_decoder(*kind);
                let slot = self.type_slot(&Self::media_name(*kind));
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !\u{1}r.TypeID({slot}) {{\n\t\treturn v\n\t}}\n\treturn {decoder}(\u{1}r, d)\n}}\n"
                );
            }
            GoTy::HostValue => {
                self.runtime_import();
                let _ = writeln!(
                    out,
                    "\tv, _ = \u{1}r.HostValue().(baml_go.HostValue)\n\treturn v\n}}\n"
                );
            }
            GoTy::Opaque(name, _) => {
                let slot = self.type_slot(name);
                let decoder = self.opaque_decoder(ty, owner);
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagInstance) != {LIB}.TagInstance || !\u{1}r.TypeID({slot}) {{\n\t\treturn v\n\t}}\n\treturn {decoder}(\u{1}r)\n}}\n"
                );
            }
            GoTy::Optional(inner) => {
                let inner_place = match inner.as_ref() {
                    GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } => place.cloned(),
                    _ => place.map(|place| place.step("o")),
                };
                let expr = self.dyn_decode_expr(inner, owner, "d+1", inner_place.as_ref());
                let tail = if matches!(inner.as_ref(), GoTy::Bigint) {
                    format!("\treturn {expr}\n")
                } else {
                    format!("\tx := {expr}\n\treturn &x\n")
                };
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.PeekTag() == {LIB}.TagNull {{\n\t\t\u{1}r.U8()\n\t\treturn nil\n\t}}\n{tail}}}\n"
                );
            }
            GoTy::List(inner) => {
                let expr =
                    self.dyn_decode_expr(inner, owner, "d+1", place.map(|p| p.step("l")).as_ref());
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagList) != {LIB}.TagList {{\n\t\treturn v\n\t}}\n\tv = make({go}, \u{1}r.Len())\n\tfor i := range v {{\n\t\tif \u{1}r.Err() != nil {{\n\t\t\tbreak\n\t\t}}\n\t\tv[i] = {expr}\n\t}}\n\treturn v\n}}\n"
                );
            }
            GoTy::Map { key, value } => {
                let key_expr =
                    self.dyn_decode_expr(key, owner, "d+1", place.map(|p| p.step("k")).as_ref());
                let value_expr =
                    self.dyn_decode_expr(value, owner, "d+1", place.map(|p| p.step("v")).as_ref());
                let _ = writeln!(
                    out,
                    "\tif \u{1}r.Tag({LIB}.TagMap) != {LIB}.TagMap {{\n\t\treturn v\n\t}}\n\tn := \u{1}r.Len()\n\tv = make({go}, n)\n\tfor i := 0; i < n && \u{1}r.Err() == nil; i++ {{\n\t\tk := {key_expr}\n\t\tv[k] = {value_expr}\n\t}}\n\treturn v\n}}\n"
                );
            }
            GoTy::Tuple(tuple) => {
                let _ = writeln!(
                    out,
                    "\tif !\u{1}r.TupleTag() {{\n\t\treturn v\n\t}}\n\tif n := \u{1}r.Len(); \u{1}r.Err() == nil && n != {} {{\n\t\t\u{1}r.Failf(\"a tuple of %d items where %d were expected\", n, {})\n\t\treturn v\n\t}}",
                    tuple.slots().len(),
                    tuple.slots().len()
                );
                for (index, slot) in tuple.slots().iter().enumerate() {
                    let expr = self.dyn_decode_expr(
                        slot,
                        owner,
                        "d+1",
                        place.map(|p| p.step(format!("t{index}"))).as_ref(),
                    );
                    let _ = writeln!(out, "\tv.Item{index} = {expr}");
                }
                out.push_str("\treturn v\n}\n");
            }
            GoTy::DynamicUnion { .. } => {
                let _ = writeln!(out, "\treturn \u{1}r.Any(d)\n}}\n");
            }
            GoTy::TypedUnion(union) => {
                self.use_owner_package(owner);
                let names: &'a GoNames = self.names;
                let union_names = names.union(owner, union);
                let members = union.members().to_vec();
                // Narrower members first: a value that fits a literal or an
                // enum variant is that member.
                let mut order = (0..members.len()).collect::<Vec<_>>();
                order.sort_by_key(|&index| {
                    !matches!(members[index], GoTy::Literal(_) | GoTy::EnumVariant(..))
                });
                out.push_str("\tmark := \u{1}r.Mark()\n");
                for index in order {
                    let member = &members[index];
                    let constructor = union_names
                        .arm(member)
                        .constructor()
                        .identifier(&self.current_go)
                        .to_string();
                    let expr = self.dyn_decode_expr(member, owner, "d+1", None);
                    let value = if matches!(member, GoTy::Literal(_)) {
                        format!("{constructor}()")
                    } else {
                        format!("{constructor}(x)")
                    };
                    let _ = writeln!(
                        out,
                        "\tif x := {expr}; \u{1}r.Err() == nil {{\n\t\t_ = x\n\t\treturn {value}\n\t}}\n\t\u{1}r.Reset(mark)"
                    );
                }
                let _ = writeln!(
                    out,
                    "\t\u{1}r.Failf(\"the value is none of the union's members\")\n\treturn v\n}}\n"
                );
            }
            _ => {
                let _ = writeln!(
                    out,
                    "\t\u{1}r.Failf(\"values of this type cannot cross natively\")\n\treturn v\n}}\n"
                );
            }
        }
        self.helpers.push_str(&out);
        format!("{function}(\u{1}r, {depth})")
    }

    /// A dynamic union is written with `Writer.Any`, which finds the
    /// generated types it can hold through their registered encoders.
    fn register_members(&mut self, members: &[GoTy], owner: &BaseName) {
        for member in members {
            match member {
                GoTy::Class(name, arguments) if arguments.is_empty() => {
                    self.class_encoder(name);
                }
                GoTy::Media(kind) => {
                    self.media_encoder(*kind);
                    self.media_decoder(*kind);
                }
                GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                    self.enum_codec(name);
                }
                GoTy::TypedUnion(_) => {
                    self.dyn_encoder(member, owner);
                }
                GoTy::List(inner) | GoTy::Optional(inner) => {
                    self.register_members(std::slice::from_ref(inner.as_ref()), owner);
                }
                GoTy::Map { key, value } => {
                    self.register_members(&[key.as_ref().clone(), value.as_ref().clone()], owner);
                }
                GoTy::Tuple(tuple) => {
                    self.register_members(tuple.slots(), owner);
                    if tuple.is_named() {
                        self.dyn_encoder(member, owner);
                    }
                }
                _ => {}
            }
        }
    }

    fn literal_value(&mut self, ty: &GoTy) -> String {
        let GoTy::Literal(literal) = ty else {
            unreachable!()
        };
        if matches!(literal, GoLiteral::Bigint(_) | GoLiteral::Float(_)) {
            self.runtime_import();
        }
        render_go_literal_value(literal, &GeneratorIdent::RuntimePackage.to_string())
    }

    /// Statements that write `value` in the self-describing form (with a
    /// `place`, unions name their member: tag 16).
    fn dyn_stmt(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        value: &str,
        depth: &str,
        indent: usize,
        place: Option<&Place>,
    ) -> String {
        if needs_codec(ty) {
            return self.codec_encode_any(ty, owner, value, depth, indent);
        }
        if let GoTy::RecursiveAlias(name) = ty {
            let (encoder, _) = self.alias_codec(name);
            return format!(
                "{}{encoder}(\u{1}w, {value}, {depth})\n",
                "\t".repeat(indent)
            );
        }
        let tabs = "\t".repeat(indent);
        let tagged =
            |tag: &str, write: String| format!("{tabs}\u{1}w.U8({LIB}.{tag})\n{tabs}{write}\n");
        match ty {
            GoTy::Null => format!("{tabs}\u{1}w.U8({LIB}.TagNull)\n"),
            GoTy::String | GoTy::Literal(GoLiteral::String(_)) => {
                tagged("TagString", format!("\u{1}w.String({value})"))
            }
            GoTy::Int | GoTy::Literal(GoLiteral::Int(_)) => {
                tagged("TagInt", format!("\u{1}w.I64({value})"))
            }
            GoTy::Float | GoTy::Literal(GoLiteral::Float(_)) => {
                tagged("TagFloat", format!("\u{1}w.F64({value})"))
            }
            GoTy::Bool | GoTy::Literal(GoLiteral::Bool(_)) => {
                tagged("TagBool", format!("\u{1}w.Bool({value})"))
            }
            GoTy::Uint8Array => tagged("TagBytes", format!("\u{1}w.Bytes({value})")),
            GoTy::Bigint | GoTy::Literal(GoLiteral::Bigint(_)) => {
                tagged("TagBigint", format!("\u{1}w.Bigint({value})"))
            }
            GoTy::ReflectedType => tagged("TagType", format!("\u{1}w.ReflectedType({value})")),
            GoTy::Json => {
                // NaN and infinities are refused, as today.
                self.native_import();
                format!("{tabs}\u{1}w.JSON({NATIVE}.Program, {value}, {depth})\n")
            }
            GoTy::DynamicUnion { .. } => {
                self.native_import();
                format!("{tabs}\u{1}w.Any({NATIVE}.Program, {value}, {depth})\n")
            }
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                self.native_import();
                let (index_fn, _) = self.enum_codec(name);
                let slot = self.type_slot(name);
                let check = match ty {
                    GoTy::EnumVariant(_, variant) => {
                        let constant = self.variant_ident(name, variant);
                        format!(
                            "{tabs}if {value} != {constant} {{\n{tabs}\t\u{1}w.FailMismatch(\"%v is not the enum variant %v\", {value}, {constant})\n{tabs}}}\n"
                        )
                    }
                    _ => String::new(),
                };
                format!(
                    "{check}{tabs}\u{1}w.U8({LIB}.TagEnum)\n{tabs}\u{1}w.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}\u{1}w.U32({index_fn}(\u{1}w, {value}))\n"
                )
            }
            GoTy::Class(name, _) => {
                self.native_import();
                let encoder = self.class_encoder(name);
                let slot = self.type_slot(name);
                format!(
                    "{tabs}\u{1}w.U8({LIB}.TagInstance)\n{tabs}\u{1}w.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}{encoder}(\u{1}w, {value}, {depth}+1)\n"
                )
            }
            GoTy::Media(kind) => {
                self.native_import();
                let encoder = self.media_encoder(*kind);
                let slot = self.type_slot(&Self::media_name(*kind));
                format!(
                    "{tabs}\u{1}w.U8({LIB}.TagInstance)\n{tabs}\u{1}w.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}{encoder}(\u{1}w, {value}, {depth}+1)\n"
                )
            }
            GoTy::HostValue => {
                self.runtime_import();
                format!(
                    "{tabs}if {value} == (baml_go.HostValue{{}}) {{\n{tabs}\t\u{1}w.Failf(\"uninitialized BAML host value\")\n{tabs}}} else {{\n{tabs}\t\u{1}w.HostValue({value}, {value})\n{tabs}}}\n"
                )
            }
            GoTy::Opaque(name, _) => {
                self.native_import();
                let slot = self.type_slot(name);
                let owner_fn = self.opaque_owner_fn();
                format!(
                    "{tabs}\u{1}w.U8({LIB}.TagInstance)\n{tabs}\u{1}w.U32({NATIVE}.Program.TypeID({slot}))\n{tabs}\u{1}w.Handle({owner_fn}({value}.BAMLInput()))\n"
                )
            }
            GoTy::Optional(inner) => {
                let deref = if matches!(inner.as_ref(), GoTy::Bigint) {
                    value.to_string()
                } else {
                    format!("(*{value})")
                };
                let inner_place = match inner.as_ref() {
                    GoTy::TypedUnion(_) => place.cloned(),
                    _ => place.map(|place| place.step("o")),
                };
                let inner_stmt = self.dyn_stmt(
                    inner,
                    owner,
                    &deref,
                    depth,
                    indent + 1,
                    inner_place.as_ref(),
                );
                format!(
                    "{tabs}if {value} == nil {{\n{tabs}\t\u{1}w.U8({LIB}.TagNull)\n{tabs}}} else {{\n{inner_stmt}{tabs}}}\n"
                )
            }
            GoTy::TypedUnion(_) if place.is_some() && MEMBER_FORM_IN_SELF_DESCRIBING => {
                let encoder = self.union_encoder(ty, owner, place.expect("place"), true);
                format!("{tabs}{encoder}(\u{1}w, {value}, {depth}+1)\n")
            }
            GoTy::TypedUnion(_) => {
                let encoder = self.dyn_encoder(ty, owner);
                format!("{tabs}{encoder}(\u{1}w, {value}, {depth}+1)\n")
            }
            GoTy::List(inner) => {
                let inner_stmt = self.dyn_stmt(
                    inner,
                    owner,
                    "e",
                    &format!("{depth}+1"),
                    indent + 1,
                    place.map(|p| p.step("l")).as_ref(),
                );
                format!(
                    "{tabs}\u{1}w.U8({LIB}.TagList)\n{tabs}\u{1}w.Len(len({value}))\n{tabs}for _, e := range {value} {{\n{tabs}\t_ = e\n{inner_stmt}{tabs}}}\n"
                )
            }
            GoTy::Map { key, value: item } => {
                let key_stmt = self.dyn_stmt(
                    key,
                    owner,
                    "k",
                    &format!("{depth}+1"),
                    indent + 1,
                    place.map(|p| p.step("k")).as_ref(),
                );
                let item_stmt = self.dyn_stmt(
                    item,
                    owner,
                    "e",
                    &format!("{depth}+1"),
                    indent + 1,
                    place.map(|p| p.step("v")).as_ref(),
                );
                format!(
                    "{tabs}\u{1}w.U8({LIB}.TagMap)\n{tabs}\u{1}w.Len(len({value}))\n{tabs}for k, e := range {value} {{\n{tabs}\t_, _ = k, e\n{key_stmt}{item_stmt}{tabs}}}\n"
                )
            }
            GoTy::Tuple(tuple) => {
                let mut out = format!(
                    "{tabs}\u{1}w.U8({LIB}.TagTuple)\n{tabs}\u{1}w.Len({})\n",
                    tuple.slots().len()
                );
                for (index, slot) in tuple.slots().iter().enumerate() {
                    out.push_str(&self.dyn_stmt(
                        slot,
                        owner,
                        &format!("{value}.Item{index}"),
                        depth,
                        indent,
                        place.map(|p| p.step(format!("t{index}"))).as_ref(),
                    ));
                }
                out
            }
            _ => format!("{tabs}\u{1}w.Failf(\"unsupported value\")\n"),
        }
    }

    // ------------------------------------------------------------ decoding

    /// An expression that reads a value of `ty` (typed form) at `place`.
    fn decode_expr(&mut self, ty: &GoTy, owner: &BaseName, place: &Place, depth: &str) -> String {
        if needs_codec(ty) {
            return self.codec_decode(ty, owner, depth);
        }
        // An optional function-typed field: a pointer to the function
        // value's `baml_go.ReturnedFunction`.
        if let GoTy::Optional(inner) = ty
            && let GoTy::Function(key) = inner.as_ref()
            && is_field_function(place)
        {
            let expr = self.decode_expr(inner, owner, &place.step("o"), depth);
            let scope = self.type_scope.clone();
            let returned = crate::render_returned_callback_go_type(
                key,
                owner,
                &self.current_go,
                self.names,
                scope.scope(),
            );
            return format!(
                "func() *{returned} {{\n\t\tif !\u{1}r.Present() {{\n\t\t\treturn nil\n\t\t}}\n\t\tx := {expr}\n\t\treturn &x\n\t}}()"
            );
        }
        if let GoTy::RecursiveAlias(name) = ty {
            if self.alias_unroll.contains(name) {
                let (_, decoder) = self.alias_codec(name);
                return format!("{decoder}(\u{1}r, {depth})");
            }
            let (body, defined) = self.alias_body(name);
            self.alias_unroll.push(name.clone());
            let expr = self.decode_expr(&body, owner, place, depth);
            self.alias_unroll.pop();
            return if defined {
                format!("{}({expr})", self.go_type(ty, owner))
            } else {
                expr
            };
        }
        match ty {
            GoTy::String => "\u{1}r.String()".to_string(),
            GoTy::Int => "\u{1}r.I64()".to_string(),
            GoTy::Float => "\u{1}r.F64()".to_string(),
            GoTy::Bool => "\u{1}r.Bool()".to_string(),
            GoTy::Uint8Array => "\u{1}r.Bytes()".to_string(),
            GoTy::Bigint => "\u{1}r.Bigint()".to_string(),
            GoTy::ReflectedType => "\u{1}r.ReflectedType()".to_string(),
            GoTy::Literal(GoLiteral::Bigint(_)) => {
                let literal = self.literal_value(ty);
                format!("\u{1}r.BigintLiteral({literal})")
            }
            GoTy::Null => {
                self.runtime_import();
                format!("{}.Null{{}}", GeneratorIdent::RuntimePackage)
            }
            // Typed, so `result_ := ...` has the Go type of the surface.
            GoTy::Literal(GoLiteral::Int(value)) => format!("int64({value})"),
            GoTy::Literal(_) => self.literal_value(ty),
            GoTy::Json => {
                let site = self.new_site(place, None);
                format!("\u{1}r.Dynamic({site}, {depth})")
            }
            GoTy::HostValue => {
                self.runtime_import();
                format!("{}(\u{1}r)", self.host_value_decoder())
            }
            GoTy::Opaque(..) => {
                let decoder = self.opaque_decoder(ty, owner);
                format!("{decoder}(\u{1}r)")
            }
            GoTy::Function(key) => self.closure_expr(key, owner, place),
            GoTy::Enum(name) | GoTy::EnumVariant(name, _) => {
                let (_, decode) = self.enum_codec(name);
                format!("{decode}(\u{1}r)")
            }
            GoTy::Class(name, _) => {
                let decoder = self.class_decoder(name);
                format!("{decoder}(\u{1}r, {depth})")
            }
            GoTy::Media(kind) => {
                let decoder = self.media_decoder(*kind);
                format!("{decoder}(\u{1}r, {depth})")
            }
            GoTy::DynamicUnion { key, .. }
                if key.members().iter().any(|m| matches!(m, GoTy::Json)) =>
            {
                self.register_members(key.members(), owner);
                let site = self.new_site(place, None);
                format!("\u{1}r.Dynamic({site}, {depth})")
            }
            GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } => {
                let function = self.union_site(ty, owner, place, false);
                format!("{function}(\u{1}r, {depth})")
            }
            GoTy::Optional(inner)
                if matches!(
                    inner.as_ref(),
                    GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. }
                ) =>
            {
                let function = self.union_site(inner, owner, place, true);
                format!("{function}(\u{1}r, {depth})")
            }
            GoTy::Optional(_) | GoTy::List(_) | GoTy::Map { .. } | GoTy::Tuple(_) => {
                let function = self.container_decoder(ty, owner, place);
                format!("{function}(\u{1}r, {depth})")
            }
            _ => "nil /* unsupported */".to_string(),
        }
    }

    fn container_decoder(&mut self, ty: &GoTy, owner: &BaseName, place: &Place) -> String {
        let reusable = !contains_site(ty);
        let key = (ty.clone(), owner.clone());
        if reusable && let Some(decoder) = self.decoders.get(&key) {
            return decoder.clone();
        }
        self.lib_import();
        let base = if reusable {
            format!("decode{}", self.ty_name(ty, owner))
        } else {
            format!("decode{}", self.place_name(place))
        };
        let function = self.helper_name(&base);
        if reusable {
            self.decoders.insert(key, function.clone());
        }
        let go = self.go_type(ty, owner);
        let mut out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {go}) {{\n\tif !\u{1}r.Enter(d) {{\n\t\treturn v\n\t}}\n"
        );
        match ty {
            GoTy::Optional(inner) => {
                let expr = self.decode_expr(inner, owner, &place.step("o"), "d+1");
                if matches!(inner.as_ref(), GoTy::Bigint) {
                    let _ = writeln!(
                        out,
                        "\tif !\u{1}r.Present() {{\n\t\treturn nil\n\t}}\n\treturn {expr}\n}}\n"
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "\tif !\u{1}r.Present() {{\n\t\treturn nil\n\t}}\n\tx := {expr}\n\treturn &x\n}}\n"
                    );
                }
            }
            GoTy::List(inner) => {
                let expr = self.decode_expr(inner, owner, &place.step("l"), "d+1");
                let _ = writeln!(
                    out,
                    "\tv = make({go}, \u{1}r.Len())\n\tfor i := range v {{\n\t\tif \u{1}r.Err() != nil {{\n\t\t\tbreak\n\t\t}}\n\t\tv[i] = {expr}\n\t}}\n\treturn v\n}}\n"
                );
            }
            GoTy::Map { key, value } => {
                let key_expr = self.decode_expr(key, owner, &place.step("k"), "d+1");
                let value_expr = self.decode_expr(value, owner, &place.step("v"), "d+1");
                let _ = writeln!(
                    out,
                    "\tn := \u{1}r.Len()\n\tv = make({go}, n)\n\tfor i := 0; i < n && \u{1}r.Err() == nil; i++ {{\n\t\tk := {key_expr}\n\t\tv[k] = {value_expr}\n\t}}\n\treturn v\n}}\n"
                );
            }
            GoTy::Tuple(tuple) => {
                for (index, slot) in tuple.slots().iter().enumerate() {
                    let expr =
                        self.decode_expr(slot, owner, &place.step(format!("t{index}")), "d+1");
                    let _ = writeln!(out, "\tv.Item{index} = {expr}");
                }
                out.push_str("\treturn v\n}\n");
            }
            _ => unreachable!(),
        }
        out.push('\n');
        self.helpers.push_str(&out);
        function
    }

    /// A function that reads the union of type `ty` at `place`. With
    /// `nullable`, the Go value is a pointer (nil for null); a dynamic union
    /// is `any` either way (nil for null).
    fn union_site(&mut self, ty: &GoTy, owner: &BaseName, place: &Place, nullable: bool) -> String {
        self.union_site_form(ty, owner, place, nullable, true)
    }

    /// `union_site`, with `presence` false for the member form after tag 16
    /// in a self-describing value: no presence byte (null is tag 0 there).
    fn union_site_form(
        &mut self,
        ty: &GoTy,
        owner: &BaseName,
        place: &Place,
        nullable: bool,
        presence: bool,
    ) -> String {
        self.lib_import();
        let members = match ty {
            GoTy::TypedUnion(key) | GoTy::DynamicUnion { key, .. } => key.members().to_vec(),
            _ => unreachable!(),
        };
        let numbers = self.member_numbers(&members);
        let site = self.new_site(place, Some(members.iter().map(type_key).collect()));
        let base = format!("decode{}", self.place_name(place));
        let function = self.helper_name(&base);
        let go = self.go_type(ty, owner);
        let typed = matches!(ty, GoTy::TypedUnion(_));
        let result = if typed && nullable {
            format!("*{go}")
        } else {
            go
        };
        let child = Place {
            root: SiteRoot::Site(site),
            path: Vec::new(),
        };
        let mut out = format!(
            "func {function}(r *{LIB}.Reader, d int) (v {result}) {{\n\tif !\u{1}r.Enter(d) {{\n\t\treturn v\n\t}}\n"
        );
        if presence {
            let _ = writeln!(
                out,
                "\tif \u{1}r.SiteOptional({site}) && !\u{1}r.Present() {{"
            );
            if typed && !nullable {
                out.push_str("\t\t\u{1}r.Failf(\"null where a value is required\")\n");
            }
            out.push_str("\t\treturn v\n\t}\n");
        }
        let names: &'a GoNames = self.names;
        let union_names = if let GoTy::TypedUnion(key) = ty {
            self.use_owner_package(owner);
            Some(names.union(owner, key))
        } else {
            None
        };
        let root_go = &self.current_go.clone();
        // The value of arm `index` holding `expr`, returned.
        let ret = |index: usize, expr: &str, tabs: &str| {
            let member = &members[index];
            let value = match union_names {
                Some(names) => {
                    let constructor = names
                        .arm(member)
                        .constructor()
                        .identifier(root_go)
                        .to_string();
                    if matches!(member, GoTy::Literal(_)) {
                        format!("{constructor}()")
                    } else {
                        format!("{constructor}({expr})")
                    }
                }
                None => expr.to_string(),
            };
            if typed && nullable {
                format!("{tabs}x := {value}\n{tabs}return &x\n")
            } else {
                format!("{tabs}return {value}\n")
            }
        };
        // Members the library carries alike are one library member (or the
        // whole union, written as that one type with no index): read the
        // value once and pick the arm by value, narrower arms first.
        let groups = alike_groups(&members);
        let pick = |this: &mut Self, group: &[usize], tabs: &str| {
            let general = erased(&members[group[0]]);
            let expr = this.decode_expr(
                &general,
                owner,
                &child.step(format!("m{}", group[0])),
                "d+1",
            );
            let mut out = format!("{tabs}u := {expr}\n");
            let mut fallback = None;
            for &index in group {
                if narrower_than_erased(&members[index]) {
                    let check = this.fits_fn(&members[index], owner);
                    let _ = writeln!(out, "{tabs}if {check}(u) {{");
                    out.push_str(&ret(index, "u", &format!("{tabs}\t")));
                    let _ = writeln!(out, "{tabs}}}");
                } else if fallback.is_none() {
                    fallback = Some(index);
                }
            }
            match fallback {
                Some(index) => out.push_str(&ret(index, "u", tabs)),
                None => {
                    let _ = writeln!(
                        out,
                        "{tabs}\u{1}r.Failf(\"%v is none of the union's members\", u)\n{tabs}return v"
                    );
                }
            }
            out
        };
        if groups.len() == 1 && members.len() > 1 {
            let _ = writeln!(out, "\tif \u{1}r.SiteCollapsed({site}) {{");
            let block = pick(self, &groups[0], "\t\t");
            out.push_str(&block);
            out.push_str("\t}\n");
        }
        // Null is the presence byte above (unions cross flat): an index
        // always names a member.
        // The member's wire number, known when the code is generated (or
        // the place's table, for members the library carries alike).
        match &numbers {
            Some(_) => {
                let _ = writeln!(out, "\tswitch member := \u{1}r.U32(); member {{");
            }
            None => {
                let _ = writeln!(out, "\tswitch \u{1}r.Arm({site}) {{");
            }
        }
        for group in &groups {
            let list = group
                .iter()
                .map(|&index| match &numbers {
                    Some(numbers) => numbers[index].to_string(),
                    None => index.to_string(),
                })
                .collect::<Vec<_>>()
                .join(", ");
            let _ = writeln!(out, "\tcase {list}:");
            if let [index] = group.as_slice()
                && !narrower_than_erased(&members[*index])
            {
                let member = &members[*index];
                let expr = self.decode_expr(member, owner, &child.step(format!("m{index}")), "d+1");
                if matches!(member, GoTy::Literal(GoLiteral::Bigint(_))) {
                    // A bigint literal takes the bytes of a bigint (format
                    // 4); its arm has no Go value, so read and check them.
                    let _ = writeln!(out, "\t\t_ = {expr}");
                }
                out.push_str(&ret(*index, &expr, "\t\t"));
            } else {
                let block = pick(self, group, "\t\t");
                out.push_str(&block);
            }
        }
        if numbers.is_some() {
            out.push_str(
                "\tdefault:\n\t\t\u{1}r.Failf(\"union member %d out of range\", member)\n",
            );
        }
        out.push_str("\t}\n\treturn v\n}\n\n");
        self.helpers.push_str(&out);
        function
    }

    // ------------------------------------------------------------ functions

    pub(crate) fn render_function(&mut self, routed: &GeneratedFunction<'_>) {
        let function = routed.function;
        let root = self.current_baml.clone();
        let index = self.funcs.len();
        self.type_scope = TypeScope {
            callable: Some(routed.fqn.clone()),
            helper: routed.method_helper,
            class: routed.owner_name.map(BamlFqn::symbol),
        };
        let wire = routed.go_name.wire().to_string();
        // A method is `<class>.<method>` in `describe`; an instance method's
        // first parameter is `self`, in its typed form.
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
            go: routed.go_name.identifier(&self.current_go).to_string(),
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
        // The Go type parameters: a
        // method helper's (and a static method's) class parameters first,
        // then the function's own. A method's class parameters come with its
        // receiver's type.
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
        // `T.Item`: a Go type parameter per associated type, declared before
        // the function's own, which the interfaces constrain (see
        // `projections`). The library takes no type argument for it.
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
        // The type arguments the library takes, in `describe` order: the
        // class's parameters (those Go does not state are `Unknown`), then
        // the function's.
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

        // Option type and setters.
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
                // A value over the function's type parameters needs its
                // own.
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

        // Signature.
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
        let expanded = expanded_return_slots(&function.return_type, self.projection);
        let return_types: Vec<String> = if only_error {
            Vec::new()
        } else if let Some(slots) = &expanded {
            slots
                .slots()
                .iter()
                .map(|slot| self.go_type(slot, &root))
                .collect()
        } else {
            let context = TypeImportContext {
                current_package: &self.current_go,
                pool: self.pool,
                packages: self.packages,
                sdk_import_path: self.sdk_import_path,
                projection: self.projection,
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
        // Named zero values, not `*new(T)`: a parameter may be called `new`.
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
        // Names a local may not take: the function's parameters.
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
            // WithTypeArg states type arguments in place of the Go ones.
            let _ = writeln!(
                out,
                "\t{opts}, _bamlTimeout_, _bamlCancel_, _bamlTypeArgs_, err_ := baml_go.NativeGenericCallOptions({wire:?}, options_)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
        } else {
            let _ = writeln!(
                out,
                "\t{opts}, _bamlTimeout_, _bamlCancel_, err_ := baml_go.NativeCallOptions({wire:?}, options_)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
        }
        if generic {
            // The derived function for these type arguments, made once.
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
                "\t_bamlCall_, err_ := {NATIVE}.Program.Begin(ctx_, {index}, _bamlTimeout_, _bamlCancel_...)\n\tif err_ != nil {{\n\t\t{}\n\t}}",
                fail("err_")
            );
        }
        if !routed.arguments.is_empty() || self_ty.is_some() {
            out.push_str("\t\u{1}w := _bamlCall_.Writer()\n");
        }
        let first_param = usize::from(self_ty.is_some());
        if let Some(ty) = &self_ty {
            let place = Place {
                root: SiteRoot::Param(index, 0),
                path: Vec::new(),
            };
            out.push_str("\t\u{1}w.Arg(\"self\")\n\t\u{1}w.Present(true)\n");
            out.push_str(&self.encode_stmt(ty, &root, "receiver_", "0", 1, Some(&place)));
        }
        for (position, argument) in routed.arguments.iter().enumerate() {
            let ty = self.projection.project(&argument.argument.ty);
            let place = Place {
                root: SiteRoot::Param(index, first_param + position),
                path: Vec::new(),
            };
            let _ = writeln!(out, "\t\u{1}w.Arg({:?})", argument.argument.name.as_str());
            if argument.argument.default.is_some() {
                let surface = self.signature_type(&argument.argument.ty, scope);
                let stmt = self.encode_stmt(&ty, &root, "_bamlV_", "0", 2, Some(&place));
                let param = argument
                    .option_setter
                    .as_ref()
                    .expect("setter")
                    .wire()
                    .to_string();
                // The setter stores the parameter's Go type; another
                // function's setter for a parameter of the same name may not.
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
                    "\tif _bamlAny_, _bamlOk_ := _bamlOpts_[{param:?}]; _bamlOk_ {{\n{assert}\t\t_ = _bamlV_\n\t\t\u{1}w.Present(true)\n{stmt}\t}} else {{\n\t\t\u{1}w.Present(false)\n\t}}"
                );
            } else {
                let value = argument.go_name.identifier(&self.current_go).to_string();
                out.push_str("\t\u{1}w.Present(true)\n");
                out.push_str(&self.encode_stmt(&ty, &root, &value, "0", 1, Some(&place)));
            }
        }
        let place = Place {
            root: SiteRoot::Func(index),
            path: Vec::new(),
        };
        // The decoding statements first, so the reader is bound only when
        // they use it.
        let mut tail = String::new();
        if function.return_type.is_unit() {
            tail.push_str("\treturn _bamlCall_.End()\n}\n");
        } else if matches!(function.return_type, Ty::Never) {
            let _ = writeln!(
                tail,
                "\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\treturn err_\n\t}}\n\treturn baml_go.UnexpectedNeverReturn({:?})\n}}",
                routed.go_name.wire().to_string()
            );
        } else if let Some(slots) = &expanded {
            let mut results = Vec::new();
            for (slot_index, slot) in slots.slots().iter().enumerate() {
                let expr =
                    self.decode_expr(slot, &root, &place.step(format!("t{slot_index}")), "0");
                let _ = writeln!(tail, "\t_bamlSlot{slot_index}_ := {expr}");
                results.push(format!("_bamlSlot{slot_index}_"));
            }
            let _ = writeln!(
                tail,
                "\tif err_ := _bamlCall_.End(); err_ != nil {{\n\t\t{}\n\t}}\n\treturn {}, nil\n}}",
                fail("err_"),
                results.join(", ")
            );
        } else {
            let ty = self.projection.project(&function.return_type);
            let expr = self.decode_expr(&ty, &root, &place, "0");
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
            pool: self.pool,
            packages: self.packages,
            sdk_import_path: self.sdk_import_path,
            projection: self.projection,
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

    /// The root package's `native_functions.go`.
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

    /// `native/native.go`: the manifest and `Load`.
    pub(crate) fn render_manifest(&self, default_library: &str) -> String {
        plain_aliases(&self.render_manifest_text(default_library))
    }

    fn render_manifest_text(&self, default_library: &str) -> String {
        let mut out = String::from(BANNER);
        out.push_str(
            "// Package native holds what the generated package knows about its BAML\n\
             // library (built with `baml pack --native --shared`): the names of its\n\
             // functions and types, and the places where it writes unions. The runtime\n\
             // resolves them to the library's ids when the library loads.\n",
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
        out.push_str("\t},\n\tSites: []_bamllib.SiteSpec{\n");
        for site in &self.sites {
            // Rendered as Go integer literals; -1 means "none".
            let (func, ty, field, parent, arg) = match site.root {
                SiteRoot::Func(index) => {
                    (index.to_string(), "-1".to_string(), 0, "-1".to_string(), 0)
                }
                SiteRoot::Param(index, param) => (
                    index.to_string(),
                    "-1".to_string(),
                    0,
                    "-1".to_string(),
                    param + 1,
                ),
                SiteRoot::Field(ty, field) => {
                    ("-1".to_string(), ty.to_string(), field, "-1".to_string(), 0)
                }
                SiteRoot::Site(parent) => {
                    ("-1".to_string(), "-1".to_string(), 0, parent.to_string(), 0)
                }
            };
            let members = match &site.members {
                Some(members) => format!("[]string{{{}}}", quoted(members)),
                None => "nil".to_string(),
            };
            let _ = writeln!(
                out,
                "\t\t{{Func: {func}, Arg: {arg}, Type: {ty}, Field: {field}, Parent: {parent}, Path: []string{{{}}}, Members: {members}}},",
                quoted(&site.path)
            );
        }
        out.push_str("\t},\n");
        out.push_str(
            "\tNewError: func(kind, className, message string, value any, payload []byte, held any) error {\n\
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

/// A function body with plain local names (`w`, `r`, `err`, `call`,
/// `zero`, `result`, ...) for the placeholders it was written with. A local
/// whose name a parameter of the function already has (`taken`) gets `_`
/// appended, and only then. Replacements apply only to Go identifiers outside
/// string literals, raw string literals, rune literals, and comments.
fn readable_locals(code: &str, zeros: usize, taken: &BTreeSet<String>) -> String {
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
            // Line comment `//...\n`
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                let start = i;
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                out.push_str(&code[start..i]);
            }
            // Block comment `/*...*/`
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                let start = i;
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push_str(&code[start..i]);
            }
            // Interpreted string literal `"..."` or rune literal `'...'`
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
            // Raw string literal `` `...` ``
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
            // Sentinel placeholders `\u{1}w` and `\u{1}r`
            0x01 if i + 1 < bytes.len() && (bytes[i + 1] == b'w' || bytes[i + 1] == b'r') => {
                if bytes[i + 1] == b'w' {
                    out.push_str(&writer_name);
                } else {
                    out.push_str(&reader_name);
                }
                i += 2;
            }
            // Go identifier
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

/// `first_name` → `FirstName`: a BAML name in upper camel case, for the
/// names of helpers.
fn upper_camel(name: &str) -> String {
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

/// A Go type's name without its package qualifier or type arguments.
fn unqualified(go: &str) -> String {
    let base = go.split('[').next().unwrap_or(go);
    let base = base.rsplit('.').next().unwrap_or(base);
    base.trim_start_matches('*').to_string()
}

/// `code` with the runtime packages under their own names (`bamllib`,
/// `native`) where nothing in it is called that; otherwise they keep the
/// `_baml` prefix that keeps them apart from BAML names.
fn plain_aliases(code: &str) -> String {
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

/// `code` indented one more tab.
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

/// The import block without the imports `code` does not use. Imports are
/// collected generously while rendering (a type's package, `math/big` for a
/// bigint anywhere in it); Go rejects an unused one, so the final text
/// decides.
fn used_imports(block: &str, code: &str) -> String {
    // Only references count: not a doc comment that mentions `big.`, not a
    // string such as "user.big.Thing".
    let code = without_comments_and_strings(code);
    let mut kept = Vec::new();
    for line in block.lines().filter(|line| !line.trim().is_empty()) {
        let trimmed = line.trim();
        let Some(path_start) = trimmed.find('"') else {
            kept.push(line.to_string());
            continue;
        };
        let path = trimmed[path_start..].trim_matches('"');
        // An import without an alias is named by its package clause, which
        // is the last path segment except for the runtime module.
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
        // Only `import (` and `)` are left.
        return String::new();
    }
    let mut out = kept.join("\n");
    out.push_str("\n\n");
    out
}

/// Whether `code` names `alias.` as a qualified identifier (not as the tail
/// of a longer identifier such as `_bamlbig.`).
fn references(code: &str, alias: &str) -> bool {
    let needle = format!("{alias}.");
    code.match_indices(&needle).any(|(at, _)| {
        code[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !(before.is_alphanumeric() || before == '_'))
    })
}

/// Go source with comments and string, rune and raw-string literals blanked
/// out, so that import usage is decided from code alone.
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

/// Whether generated statements read from the reader `r`.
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

/// Whether encoding `ty` reaches a typed union (an encode site) or a
/// function directly (not through a class, whose encoder owns its sites).
fn contains_encode_site(ty: &GoTy) -> bool {
    match ty {
        GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } | GoTy::Function(_) => true,
        GoTy::List(inner) | GoTy::Optional(inner) => contains_encode_site(inner),
        GoTy::Map { key, value } => contains_encode_site(key) || contains_encode_site(value),
        GoTy::Tuple(key) => key.slots().iter().any(contains_encode_site),
        _ => false,
    }
}

/// Whether decoding `ty` reaches a union or `json` value directly (not
/// through a class, whose decoder owns its own sites).
fn contains_site(ty: &GoTy) -> bool {
    match ty {
        GoTy::TypedUnion(_) | GoTy::DynamicUnion { .. } | GoTy::Json => true,
        GoTy::List(inner) | GoTy::Optional(inner) => contains_site(inner),
        GoTy::Map { key, value } => contains_site(key) || contains_site(value),
        GoTy::Tuple(key) => key.slots().iter().any(contains_site),
        _ => false,
    }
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
                crossing: baml_sdkgen_types::ClassCrossing::Fields,
                name: name.clone(),
                generic_params: vec![],
                docstring: None,
                properties: fields
                    .into_iter()
                    .map(|(field, ty)| ClassProperty {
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

    /// Generic functions, and functions whose values reach an instantiated
    /// generic class, have codecs like any other.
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
        // Generic functions are generated codecs too: their type arguments'
        // codecs are found at run time, and the instance is made once per
        // type arguments.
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
        // A callback over T: a factory generic over T.
        assert!(
            native_functions.contains("func Apply[T any]("),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("[T any](f func(context.Context, T) T) bamllib.HostFn"),
            "{native_functions}"
        );
        // Not generic, but its result is an instance of a generic class.
        assert!(
            native_functions.contains("func IntBox("),
            "{native_functions}"
        );
        assert!(
            native_functions.contains("bamllib.Decode[Box[int64]](r, 0)"),
            "{native_functions}"
        );
        // The generic class composes its argument's codec.
        assert!(
            native_functions.contains("func (Box[T]) BAMLCodec() (*bamllib.Codec[Box[T]], error)"),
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
            "func RoundTripPerson(ctx_ context.Context, person Person, options_ ...baml_go.CallOption) (Person, error) {",
            "func RoundTripInt(ctx_ context.Context, value int64, options_ ...baml_go.CallOption) (int64, error) {",
        ] {
            assert!(functions.contains(signature), "{signature}\n{functions}");
        }
        assert!(functions.contains("native.Program.Begin(ctx_, "));
        assert!(functions.contains("w.I64(value)"));
        assert!(functions.contains("r.I64()"));
        // Straight-line class codecs.
        assert!(functions.contains("w.String(v.Name)"));
        assert!(functions.contains("v.Age = r.I64()"));
        let manifest = file(&generated, "native/native.go");
        assert!(
            manifest.contains(r#"{Name: "round_trip_person", Params: []string{"class:Person"}, Returns: "class:Person", Types: []int{0}, ParamNames: []string{"person"}, Defaulted: []bool{false}}"#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#"{Name: "Person", Fields: []string{"name", "age"}, FieldTypes: []string{"string", "int"}}"#),
            "{manifest}"
        );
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
        assert!(functions.contains("w.Present(false)"));
    }

    #[test]
    fn unions_are_sites_resolved_by_member_keys() {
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
        // Member numbers are fixed when the code is generated: the canonical
        // order (int before string).
        assert!(
            functions.contains("switch member := r.U32(); member {"),
            "{functions}"
        );
        assert!(
            functions.contains("\tcase 0:\n\t\treturn NewIntOrStringFromInt("),
            "{functions}"
        );
        assert!(
            manifest.contains(r#"Members: []string{"string", "int"}"#)
                || manifest.contains(r#"Members: []string{"int", "string"}"#),
            "{manifest}"
        );
        // Host to library, a typed union names its member: tag 16 and its
        // wire number.
        assert!(
            functions.contains("w.U8(bamllib.TagMember)\n\t\tw.U32(1)\n\t\tw.String(a.Value)"),
            "{functions}"
        );
        assert!(manifest.contains("{Func: 0, Arg: 1,"), "{manifest}");
        // The argument is not written self-describing (the union's own
        // codec, for when it is a type argument, has that form too).
        let body = &functions[functions.find("func Pick(").expect("Pick")..];
        let body = &body[..body.find("\n}\n").expect("end of Pick")];
        assert!(!body.contains("bamllib.TagInt"), "{body}");
    }

    #[test]
    fn nested_nullable_unions_cross_flat() {
        // `(int | bool)? | bool`: the library describes it as
        // optional(union[int, bool]) (format 3). The site lists the flat
        // members, null is the presence byte, and an argument is one
        // presence byte and the self-describing value.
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
        assert!(
            manifest.contains(r#"Members: []string{"int", "bool"}"#)
                || manifest.contains(r#"Members: []string{"bool", "int"}"#),
            "{manifest}"
        );
        assert!(!manifest.contains("Encode"), "{manifest}");
        assert!(
            functions.contains("r.SiteOptional(1) && !r.Present()"),
            "{functions}"
        );
        assert!(!functions.contains("case -1"), "{functions}");
        assert!(functions.contains("w.Present(false)"), "{functions}");
    }

    #[test]
    fn unions_the_library_writes_as_one_type_pick_the_arm_by_value() {
        // `E0 | E0.A`: the library carries the variant as its enum and
        // writes the union as plain `E0`, with no member index. The decoder
        // reads the enum when the site is collapsed and picks the variant
        // arm when the value is that variant; arguments use the typed form.
        let e0 = user("E0");
        let enum_ = Symbol::Enum(baml_sdkgen_types::Enum {
            name: e0.clone(),
            docstring: None,
            variants: ["A", "B"]
                .iter()
                .map(|variant| baml_sdkgen_types::EnumVariant {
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
        assert!(functions.contains("if r.SiteCollapsed(1) {"), "{functions}");
        assert!(functions.contains("\tcase 0, 1:\n\t\tu := "), "{functions}");
        assert!(functions.contains("return v == E0A"), "{functions}");
        // An argument: the one type's own form where the library collapses
        // the union, the member named otherwise.
        assert!(
            functions.contains("if w.SiteCollapsed(native.Program, 0) {"),
            "{functions}"
        );
        assert!(functions.contains("is not the enum variant"), "{functions}");
        assert!(!functions.contains("_bamlNativeEncodeAny"), "{functions}");
    }

    #[test]
    fn functions_the_library_cannot_run_are_skipped_with_a_reason() {
        // A function that returns a spec: a value only the engine can hold.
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
        let json = function(
            &user("parse"),
            vec![argument("s", Ty::String)],
            Ty::TypeAlias(Name::new(
                BaseName::new("baml"),
                vec![BaseName::new("json")],
                BaseName::new("json"),
            )),
        );
        let json_ty = || {
            Ty::TypeAlias(Name::new(
                BaseName::new("baml"),
                vec![BaseName::new("json")],
                BaseName::new("json"),
            ))
        };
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
        // `json` crosses self-described: the library exports it with
        // `unknown` at its self-references.
        assert!(reason("user.parse").is_none(), "{:?}", generated.warnings);
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("func Hello("));
        assert!(functions.contains("func Parse("));
        assert!(functions.contains("func DescribeImage("));
        // A json argument refuses NaN and infinities, as today.
        assert!(functions.contains(".JSON("), "{functions}");
        assert!(!functions.contains("func Extract("));
    }

    /// Review C1: a package of primitive functions has no codec helper, so
    /// it must not import the runtime package it does not name.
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
        // Used through `baml_go.NativeCallOptions`, imported from the embedded
        // `<sdk_import_path>/baml_go` package without an alias.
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
                .contains_key(&std::path::PathBuf::from("baml_go/runtime.go"))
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

    /// Review C2: a class of another package is read and written with field
    /// names relative to its own package.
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
        let functions = file(&generated, "native_functions.go");
        assert!(functions.contains("v.Nanoseconds"), "{functions}");
        assert!(!functions.contains("v.baml."), "{functions}");
    }

    /// A class with an underscore field crosses by its fields like any other
    /// (only a `rust class` is a handle): its functions are rendered.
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

    /// Review N3: a doc comment that mentions `big.` must not keep the
    /// `math/big` import, which the code itself does not use.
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

    /// Review N4: a bigint literal parameter is checked like the other
    /// literals, and a bigint literal result too.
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
            functions.contains("BigintLiteral(baml_go.MustBigIntLiteral(\"5\"))"),
            "{functions}"
        );
    }

    /// Format 4: each bigint literal is a union member of its own (keyed by
    /// its value), so `1n | 2n` is an ordinary union site, not one type.
    #[test]
    fn bigint_literal_unions_have_a_member_index() {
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
            manifest.contains(r#"Members: []string{"lit:n:1", "lit:n:2"}"#),
            "{manifest}"
        );
        assert!(
            manifest.contains(r#"Returns: "union(lit:n:1,lit:n:2)""#),
            "{manifest}"
        );
        let functions = file(&generated, "native_functions.go");
        assert!(!functions.contains("SiteCollapsed"), "{functions}");
    }

    /// Review N1: parameter names and defaults are in the manifest, so a
    /// library whose parameters were reordered is refused at load.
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

    /// Verification review 2, C1: a parameter named `new` must not shadow
    /// what the body uses (no `*new(T)`).
    #[test]
    fn a_parameter_named_new_does_not_break_the_body() {
        let generated = native(&SymbolPool::from([function(
            &user("f"),
            vec![argument("new", Ty::Int)],
            Ty::List(Box::new(Ty::Int)),
        )]));
        let functions = file(&generated, "native_functions.go");
        assert!(!functions.contains("new("), "{functions}");
        assert!(functions.contains("var zero []int64"), "{functions}");
    }

    /// A union with two list members is sent with its member named (tag
    /// 16), so the library never has to pick between them.
    #[test]
    fn unions_of_two_lists_name_their_member() {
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
            functions.contains("w.U8(bamllib.TagMember)\n\t\tw.U32(0)"),
            "{functions}"
        );
        assert!(
            functions.contains("w.U8(bamllib.TagMember)\n\t\tw.U32(1)"),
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

    /// Methods are exported as `Class.method`: an instance method is a Go
    /// method whose receiver is sent first (`self`), a static one a package
    /// helper; both are found by their class at load.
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
            functions.contains("func (receiver_ Counter) Bump(ctx_ context.Context, by int64"),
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

    /// A Go function passed to BAML becomes a host function adapter; a
    /// function value BAML returns becomes a `baml_go.ReturnedFunction`
    /// calling its handle; host values cross as tag 17 tokens.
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
            functions.contains("w.HostFn(native.Program, applyFCallback(f))"),
            "{functions}"
        );
        assert!(functions.contains("if !r.Count(1) {"), "{functions}");
        assert!(
            manifest.contains(r#"Params: []string{"fn(int)->int", "int"}"#),
            "{manifest}"
        );
        assert!(
            functions.contains("baml_go.NewReturnedFunction(baml_go.NativeFunction(h)"),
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
            // `baml.host.Value` is not in this hand-built pool's projection.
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
        // The shared signature rules already refuse a list of functions;
        // the native rule covers what they let through.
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
        // Native: both packages define their own local recursive alias helpers.
        let nat = native(&pool);
        let models_nat = file(&nat, "packages/models/native_functions.go");
        let root_nat = file(&nat, "native_functions.go");
        assert!(models_nat.contains("func encodeTreeAny("), "{models_nat}");
        assert!(root_nat.contains("func encodeTreeAny("), "{root_nat}");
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
        let functions = file(&generated, "functions.go");
        assert!(
            functions.contains(r#"untaggedErr == nil && untagged == "draft""#),
            "{functions}"
        );
        assert!(
            functions.contains(r#"untaggedErr == nil && untagged == "published""#),
            "{functions}"
        );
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
        // Also put a colliding class `SourceView` in `user` with a `user.Source` interface,
        // and a colliding field `as_source` on `Reader`.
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
                    methods: vec![],
                    implementations: vec![],
                    origin: origin(),
                }),
            ),
            class(&local_view_collision, vec![("x", Ty::Int)]),
        ]);
        let nat = native(&pool);
        // Interface-only package `models` emits `packages/models/types.go` with `SourceView`.
        let models_types = file(&nat, "packages/models/types.go");
        assert!(
            models_types.contains("type SourceView interface"),
            "{models_types}"
        );
        // Root `types.go`:
        // 1) `AsSource()` keeps its base name while colliding field `as_source` gets suffixed.
        // 2) Tuple return in view & plain wrapper adapts expanded helper slots into named tuple.
        // 3) `LocalView` struct and `Local`'s view interface do not share the same identifier.
        let root_types = file(&nat, "types.go");
        assert!(
            root_types.contains("func (value_ Reader) AsSource() models.SourceView"),
            "{root_types}"
        );
        assert!(
            root_types.contains("AsSource_"),
            "colliding field should be suffixed:\n{root_types}"
        );
        assert!(
            root_types.contains("slot0_, slot1_, err_ := "),
            "tuple wrapper should adapt expanded helper:\n{root_types}"
        );
        assert!(
            root_types.contains("Item0: slot0_, Item1: slot1_"),
            "{root_types}"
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
            models_nat.contains("func (Duration) BAMLCodec()"),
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
            fns.contains("func makeIdentityResultFunction[T any](h *bamllib.Handle)"),
            "{fns}"
        );
        assert!(
            fns.contains("makeIdentityResultFunction[T](r.Handle())"),
            "{fns}"
        );
        assert!(fns.contains("c.ReturnsAt("), "{fns}");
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
        assert!(fns.contains(r#"result := "err_""#), "{fns}");
    }
}
