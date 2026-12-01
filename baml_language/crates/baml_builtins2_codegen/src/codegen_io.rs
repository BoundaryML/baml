//! Code generation for IO (`$rust_io_function`) builtins.
//!
//! Generates:
//! - `SysOp` enum with `path()`, `allowed_error_categories()`,
//!   `allowed_panic_categories()`, `Display`, and `sys_op_for_path()`
//! - Resource traits (`{Kind}Resource`, in `bex_vm_types`): the operations of
//!   a `@@rust_type("Kind")` class, which each platform implements on its own
//!   handle, and the choice enums their signatures state
//! - View structs (`view::{ns}::{ClassName}<'a>`) wrapping `BexClass<'a>`
//! - Owned structs (`owned::{ns}::{ClassName}`) with `AsBexExternalValue`; a
//!   tagged class's owned form is its payload
//! - Class traits (`IoClass{Ns}{Class}`) with clean methods, glue, dispatch;
//!   a resource operation's glue is a free function that calls its payload
//! - Namespace traits (`IoNamespace{Ns}`) composing class traits + free functions
//! - Root trait (`IoPackageBaml`) composing all namespace traits
//! - `SysOps` struct with `get()`, `host_unavailable()`, `all_host_unavailable()`, `from_impl()`

use std::collections::{BTreeMap, BTreeSet};

use proc_macro2::TokenStream;
use quote::{format_ident, quote};

use crate::{
    rust_ident::{rust_class_type_ident, rust_field_ident},
    types::{BamlType, BuiltinPipeline, IoCallers, NativeBuiltin, NativeClassDef, Receiver},
};

// ============================================================================
// Path configuration for generated code
// ============================================================================

/// Controls the module path prefixes for `owned::` and `view::` references in
/// generated code. When structs and traits live in the same file, use
/// `CodegenPaths::inline()`. When structs are generated in a separate crate,
/// use `CodegenPaths::external("sys_types::generated")`.
struct CodegenPaths {
    owned: syn::Path,
    view: syn::Path,
}

impl CodegenPaths {
    /// Structs are emitted in the same file: `owned::ns::Type`, `view::ns::Type`.
    fn inline() -> Self {
        Self {
            owned: syn::parse_str("owned").unwrap(),
            view: syn::parse_str("view").unwrap(),
        }
    }

    /// Structs live in an external crate: `path::owned::ns::Type`, `path::view::ns::Type`.
    fn external(path: &str) -> Self {
        Self {
            owned: syn::parse_str(&format!("{path}::owned")).unwrap(),
            view: syn::parse_str(&format!("{path}::view")).unwrap(),
        }
    }
}

// ============================================================================
// Namespace tree for IO builtins
// ============================================================================

struct IoNamespaceNode<'a> {
    /// Stdlib package the builtins came from (`"baml"`, `"ai"`, …).
    package: String,
    /// Namespace segment inside that package (`"fs"`, `"internal"`, …).
    namespace: String,
    free_fns: Vec<&'a NativeBuiltin>,
    classes: BTreeMap<String, Vec<&'a NativeBuiltin>>,
}

impl IoNamespaceNode<'_> {
    fn new(package: &str, namespace: &str) -> Self {
        Self {
            package: package.to_string(),
            namespace: namespace.to_string(),
            free_fns: Vec::new(),
            classes: BTreeMap::new(),
        }
    }
}

/// Extract the package name from an IO builtin path (the first segment):
/// - `"baml.fs.open"` → `"baml"`
/// - `"ai.internal._gcp_access_token"` → `"ai"`
fn io_package_name(builtin: &NativeBuiltin) -> &str {
    builtin.path.split('.').next().unwrap_or("")
}

/// Extract the namespace name from an IO builtin path (the segments between
/// the package and the item):
/// - "baml.fs.open" → "fs"
/// - "baml.fs.File.read" → "fs"
/// - `"ai.internal._gcp_access_token"` → `"internal"`
/// - `"ai.OutputFormat._render"` -> `""` (top-level class method)
fn io_namespace_name(builtin: &NativeBuiltin) -> &str {
    // Carried structurally from extraction ([`NativeBuiltin::namespace`]):
    // the path alone cannot be split, because an impl-block class segment
    // embeds the interface target as the key spells it (a written `root.`
    // as the package's fixed name), which may itself be dotted
    // (`baml.io.Read$for$FileHandle`).
    &builtin.namespace
}

/// Key a namespace node (and every identifier derived from it) by package +
/// namespace.
///
/// The `baml` package keeps the bare namespace as its key, so all pre-existing
/// generated names (`IoNamespaceFs`, `__dispatch_fs`, `IoClassFsFile`, …) and
/// the `class_ns_map`-keyed lookups into the tree are unchanged. Any other
/// package is package-qualified (`ai` + `internal` → `ai_internal` →
/// `IoNamespaceAiInternal`), so two packages' `ns_internal` folders can never
/// collide.
fn io_ns_key(package: &str, namespace: &str) -> String {
    if package == "baml" {
        namespace.to_string()
    } else if namespace.is_empty() {
        // Top-level items of a non-`baml` package (e.g. `ai.Context`) key on
        // the bare package name: `owned::ai::Context`, `IoClassAiContext`.
        package.to_string()
    } else {
        format!("{package}_{namespace}")
    }
}

/// Extract the method name (last segment) from an IO builtin path.
fn io_method_name(builtin: &NativeBuiltin) -> &str {
    builtin.path.rsplit('.').next().unwrap_or("")
}

/// The class-dispatch match key for an IO method: the final path segment.
///
/// A method declared inside an `implements I { ... }` block carries its
/// interface in the class segment (`...{I}$for${Class}.method`), so the
/// method name alone keys the dispatch — same as a direct method.
fn io_class_dispatch_key(builtin: &NativeBuiltin) -> String {
    io_method_name(builtin).to_string()
}

/// The class segment of an IO method path (the second-to-last segment): the
/// receiver's class name for a direct method (`baml.fs.File.read` → `"File"`),
/// the synthetic `{Iface}$for${Class}` for an implements-block method
/// (`baml.random.Rng$for$SystemRandom.random` → `"Rng$for$SystemRandom"`).
/// The namespace router matches the routed path segment against these, so a
/// class reached through both spellings needs every one as an arm key.
fn io_class_segment(builtin: &NativeBuiltin) -> &str {
    // Structural, like [`io_namespace_name`] — a dotted interface qualifier
    // makes the path unsplittable. Only called for methods, which always
    // carry their segment; an empty-string fallback would mint a router
    // arm nothing can ever spell.
    builtin
        .class_segment
        .as_deref()
        .expect("a method builtin carries its class segment")
}

fn build_io_namespace_tree<'a>(
    io_builtins: &'a [NativeBuiltin],
) -> BTreeMap<String, IoNamespaceNode<'a>> {
    let mut tree: BTreeMap<String, IoNamespaceNode<'a>> = BTreeMap::new();

    for builtin in io_builtins {
        let package = io_package_name(builtin);
        let namespace = io_namespace_name(builtin);
        let node = tree
            .entry(io_ns_key(package, namespace))
            .or_insert_with(|| IoNamespaceNode::new(package, namespace));

        if let Some(ref receiver) = builtin.receiver {
            node.classes
                .entry(receiver.class_name.clone())
                .or_default()
                .push(builtin);
        } else {
            node.free_fns.push(builtin);
        }
    }

    tree
}

// ============================================================================
// IO class defs filtering
// ============================================================================

/// Collect the set of namespace prefixes that contain IO builtins.
/// Structural, like [`io_namespace_name`]: the path alone cannot be
/// dot-split once an impl-block class segment embeds a dotted interface
/// target (`baml.io.Read$for$File`).
fn io_namespace_prefixes(io_builtins: &[NativeBuiltin]) -> BTreeSet<String> {
    io_builtins.iter().map(io_scope).collect()
}

/// The dotted namespace `builtin` is declared in, which its signature's type
/// paths are written in: `baml.fs` for `baml.fs.File.read`, `ai` for
/// `ai.OutputFormat._render`.
fn io_scope(builtin: &NativeBuiltin) -> String {
    let package = io_package_name(builtin);
    if builtin.namespace.is_empty() {
        package.to_string()
    } else {
        format!("{package}.{}", builtin.namespace)
    }
}

/// Filter class defs to those in IO-relevant namespaces.
fn filter_io_class_defs<'a>(
    io_builtins: &[NativeBuiltin],
    class_defs: &'a [NativeClassDef],
) -> Vec<&'a NativeClassDef> {
    let ns_prefixes = io_namespace_prefixes(io_builtins);
    class_defs
        .iter()
        .filter(|cd| ns_prefixes.contains(&cd.namespace_prefix))
        .collect()
}

/// Build a map from class name → namespace segment (e.g., "File" → "fs").
fn build_class_ns_map(io_class_defs: &[&NativeClassDef]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for cd in io_class_defs {
        map.insert(cd.name.clone(), class_ns_segment(cd).to_string());
    }
    map
}

/// The namespace segment the IO structs of the class `cd` live under:
/// `fs` for `baml.fs.File`.
fn class_ns_segment(cd: &NativeClassDef) -> &str {
    cd.namespace_prefix
        .strip_prefix("baml.")
        .unwrap_or(&cd.namespace_prefix)
}

/// Group IO class defs by namespace segment.
fn group_class_defs_by_ns<'a>(
    io_class_defs: &[&'a NativeClassDef],
) -> BTreeMap<String, Vec<&'a NativeClassDef>> {
    let mut map: BTreeMap<String, Vec<&NativeClassDef>> = BTreeMap::new();
    for cd in io_class_defs {
        map.entry(class_ns_segment(cd).to_string())
            .or_default()
            .push(cd);
    }
    map
}

// ============================================================================
// Type mapping helpers
// ============================================================================

/// Map a `BamlType` to the Rust type tokens for an owned struct field.
fn owned_rust_type(
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    match ty {
        BamlType::String => quote! { String },
        BamlType::Int => quote! { i64 },
        BamlType::Bigint => quote! { std::sync::Arc<num_bigint::BigInt> },
        BamlType::Float => quote! { f64 },
        BamlType::Bool => quote! { bool },
        BamlType::Null => quote! { () },
        BamlType::List(inner) => {
            let inner_ty = owned_rust_type(inner, class_ns_map, paths);
            quote! { Vec<#inner_ty> }
        }
        BamlType::Map(k, v) => {
            let k_ty = owned_rust_type(k, class_ns_map, paths);
            let v_ty = owned_rust_type(v, class_ns_map, paths);
            quote! { indexmap::IndexMap<#k_ty, #v_ty> }
        }
        BamlType::Optional(inner) => {
            let inner_ty = owned_rust_type(inner, class_ns_map, paths);
            quote! { Option<#inner_ty> }
        }
        BamlType::Named(name) => {
            if let Some(ns) = class_ns_map.get(name.as_str()) {
                let owned = &paths.owned;
                let ns_ident = format_ident!("{}", ns);
                let name_ident = rust_class_type_ident(name);
                quote! { #owned::#ns_ident::#name_ident }
            } else {
                match name.as_str() {
                    "unknown" => quote! { BexExternalValue },
                    "type" => quote! { baml_type::RuntimeTy<baml_type::TaggedTypeName> },
                    "function" => quote! { BexExternalValue },
                    _ => quote! { BexExternalValue },
                }
            }
        }
        BamlType::Uint8Array => quote! { Vec<u8> },
        BamlType::Tuple(_)
        | BamlType::Generic(_)
        | BamlType::Media(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => {
            quote! { BexExternalValue }
        }
    }
}

/// Map a `BamlType` to the return type tokens for a view struct accessor.
fn view_return_type(ty: &BamlType, needs_heap: &mut bool) -> TokenStream {
    match ty {
        BamlType::Int => quote! { Result<i64, AccessError> },
        // A float may be heap-boxed (`Object::Float`: NaN, ±inf, extreme
        // magnitudes); the accessor needs a `PermitProof` to deref it soundly.
        BamlType::Float => {
            *needs_heap = true;
            quote! { Result<f64, AccessError> }
        }
        BamlType::Bool => quote! { Result<bool, AccessError> },
        // Bigints live behind a heap pointer (`Object::Bigint`) or by value in
        // an external value; either way `as_bigint` hands back an owned `Arc`,
        // so the accessor needs a `PermitProof` to deref the pointer soundly.
        BamlType::Bigint => {
            *needs_heap = true;
            quote! { Result<std::sync::Arc<num_bigint::BigInt>, AccessError> }
        }
        BamlType::String => {
            *needs_heap = true;
            quote! { Result<&'a bex_str::BexStr, AccessError> }
        }
        // The `type` metatype's owned representation is `RuntimeTy` (see the
        // owned-field mapping), so the accessor must return it too — not the
        // generic `BexExternalValue` fallback, which would not type-check.
        BamlType::Named(name) if name == "type" => {
            *needs_heap = true;
            quote! { Result<baml_type::RuntimeTy<baml_type::TaggedTypeName>, AccessError> }
        }
        _ => {
            *needs_heap = true;
            quote! { Result<BexExternalValue, AccessError> }
        }
    }
}

/// Generate the accessor body for a view struct field.
fn view_accessor_body(field_name: &str, ty: &BamlType) -> TokenStream {
    let field_lit = field_name;
    match ty {
        BamlType::Int => quote! { self.cls.field(#field_lit)?.as_int() },
        BamlType::Float => quote! { self.cls.field(#field_lit)?.as_float(heap, permit) },
        BamlType::Bool => quote! { self.cls.field(#field_lit)?.as_bool() },
        BamlType::Bigint => quote! { self.cls.field(#field_lit)?.as_bigint(heap, permit) },
        BamlType::String => quote! { self.cls.field(#field_lit)?.as_string(heap, permit) },
        BamlType::Named(name) if name == "type" => {
            quote! { self.cls.field(#field_lit)?.as_baml_type_owned(heap, permit) }
        }
        _ => quote! { self.cls.field(#field_lit)?.as_owned_but_very_slow(heap, permit) },
    }
}

/// Generate a Rust expression that converts a `BexExternalValue` (`val_expr`)
/// into the owned Rust type for `ty`, returning `Result<T, AccessError>`.
fn external_to_typed_expr(
    val_expr: &TokenStream,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    match ty {
        BamlType::String => quote! {
            match #val_expr {
                BexExternalValue::String(v) => Ok(v.to_string()),
                other => Err(AccessError::TypeMismatch {
                    expected: "string",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        BamlType::Int => quote! {
            match #val_expr {
                BexExternalValue::Int(v) => Ok(v),
                other => Err(AccessError::TypeMismatch {
                    expected: "int",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        BamlType::Bigint => quote! {
            match #val_expr {
                BexExternalValue::Bigint(v) => Ok(std::sync::Arc::new(v)),
                other => Err(AccessError::TypeMismatch {
                    expected: "bigint",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        BamlType::Float => quote! {
            match #val_expr {
                BexExternalValue::Float(v) => Ok(v),
                other => Err(AccessError::TypeMismatch {
                    expected: "float",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        BamlType::Bool => quote! {
            match #val_expr {
                BexExternalValue::Bool(v) => Ok(v),
                other => Err(AccessError::TypeMismatch {
                    expected: "bool",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        BamlType::List(inner) => {
            let inner_conv = external_to_typed_expr(&quote! { __v }, inner, class_ns_map, paths);
            quote! {
                match #val_expr {
                    BexExternalValue::Array { items, .. } => {
                        items.into_iter()
                            .map(|__v| { #inner_conv })
                            .collect::<Result<Vec<_>, AccessError>>()
                    }
                    other => Err(AccessError::TypeMismatch {
                        expected: "array",
                        actual: other.type_name().to_string(),
                    }),
                }
            }
        }
        BamlType::Map(_k, v) => {
            let v_conv = external_to_typed_expr(&quote! { __v }, v, class_ns_map, paths);
            quote! {
                match #val_expr {
                    BexExternalValue::Map { entries, .. } => {
                        entries.into_iter()
                            .map(|(__k, __v)| { Ok((__k, (#v_conv)?)) })
                            .collect::<Result<indexmap::IndexMap<_, _>, AccessError>>()
                    }
                    other => Err(AccessError::TypeMismatch {
                        expected: "map",
                        actual: other.type_name().to_string(),
                    }),
                }
            }
        }
        BamlType::Optional(inner) => {
            let inner_conv = external_to_typed_expr(&quote! { __v }, inner, class_ns_map, paths);
            quote! {
                match #val_expr {
                    BexExternalValue::Null => Ok(None),
                    __v => Ok(Some((#inner_conv)?)),
                }
            }
        }
        BamlType::Named(name) if class_ns_map.contains_key(name.as_str()) => {
            let ns = &class_ns_map[name.as_str()];
            let owned = &paths.owned;
            let ns_ident = format_ident!("{}", ns);
            let name_ident = rust_class_type_ident(name);
            quote! { #owned::#ns_ident::#name_ident::from_external(#val_expr) }
        }
        BamlType::Uint8Array => quote! {
            match #val_expr {
                BexExternalValue::Uint8Array(v) => Ok(v),
                other => Err(AccessError::TypeMismatch {
                    expected: "uint8array",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        // The `type` metatype's owned representation is `RuntimeTy`; unwrap it
        // from the external `Type` ADT rather than passing the raw
        // `BexExternalValue` through (which would not type-check against the
        // `RuntimeTy` owned field).
        BamlType::Named(name) if name == "type" => quote! {
            match #val_expr {
                BexExternalValue::Adt(bex_external_types::BexExternalAdt::Type(v)) => Ok(v),
                BexExternalValue::Adt(bex_external_types::BexExternalAdt::TypeDef(_)) => {
                    Err(AccessError::TypeMismatch {
                        expected: "a type value",
                        actual: "a portable type definition".to_string(),
                    })
                }
                other => Err(AccessError::TypeMismatch {
                    expected: "type",
                    actual: other.type_name().to_string(),
                }),
            }
        },
        _ => quote! { Ok(#val_expr) },
    }
}

/// Generate the `into_owned` conversion expression for a view field.
fn into_owned_expr(
    field_name: &str,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    let field_ident = rust_field_ident(field_name);
    match ty {
        BamlType::Int | BamlType::Bool => {
            quote! { self.#field_ident()? }
        }
        // Float accessor is heap-aware (a boxed `Object::Float` derefs).
        BamlType::Float => quote! { self.#field_ident(heap, permit)? },
        BamlType::String => quote! { self.#field_ident(heap, permit)?.to_string() },
        BamlType::Uint8Array | BamlType::List(_) | BamlType::Map(_, _) | BamlType::Optional(_) => {
            let val = quote! { self.#field_ident(heap, permit)? };
            let conv = external_to_typed_expr(&val, ty, class_ns_map, paths);
            quote! { (#conv)? }
        }
        BamlType::Named(name) if class_ns_map.contains_key(name.as_str()) => {
            let val = quote! { self.#field_ident(heap, permit)? };
            let conv = external_to_typed_expr(&val, ty, class_ns_map, paths);
            quote! { (#conv)? }
        }
        _ => quote! { self.#field_ident(heap, permit)? },
    }
}

/// Emit a `baml_type::RealizedTy` expression describing `ty`, for tagging a
/// `BexExternalValue::Array`/`Map` with its declared element/key/value type.
///
/// The owned→external conversion runs without a `vm` or call type-args in
/// scope, so a generic parameter cannot be resolved to its instantiation here
/// and degrades to `unknown`. Every concrete position — primitives, nested
/// containers, media, and named classes — is recovered exactly (never erased).
fn runtime_ty_tokens(ty: &BamlType) -> TokenStream {
    match ty {
        BamlType::String => quote! { baml_type::RealizedTy::string() },
        BamlType::Int => quote! { baml_type::RealizedTy::int() },
        BamlType::Bigint => quote! { baml_type::RealizedTy::Bigint },
        BamlType::Float => quote! { baml_type::RealizedTy::Float },
        BamlType::Bool => quote! { baml_type::RealizedTy::Bool },
        BamlType::Null => quote! { baml_type::RealizedTy::null() },
        BamlType::Uint8Array => quote! { baml_type::RealizedTy::Uint8Array },
        BamlType::List(inner) => {
            let inner = runtime_ty_tokens(inner);
            quote! { baml_type::RealizedTy::list(#inner) }
        }
        BamlType::Map(key, value) => {
            let key = runtime_ty_tokens(key);
            let value = runtime_ty_tokens(value);
            quote! { baml_type::RealizedTy::Map { key: Box::new(#key), value: Box::new(#value) } }
        }
        BamlType::Optional(inner) => {
            let inner = runtime_ty_tokens(inner);
            quote! { baml_type::RealizedTy::optional(#inner) }
        }
        BamlType::Media(kind) => {
            let kind = media_kind_tokens(kind);
            quote! { baml_type::RealizedTy::Media(#kind) }
        }
        BamlType::Tuple(slots) => {
            let slots = slots.iter().map(runtime_ty_tokens);
            quote! { baml_type::RealizedTy::Tuple(vec![#(#slots),*].into_boxed_slice()) }
        }
        // `Named` is lossy: the type parser discards a class's generic
        // arguments (`Box<int>` → `Named("Box")`) and also funnels the types it
        // has no form for through placeholder names (`Named("unknown")`,
        // `Named("function")`). Reconstructing a `RuntimeTy::class(name)` here
        // would both drop generics and fabricate a class for the placeholders,
        // so this static-`BamlType` path cannot recover a named type — the
        // complete type lives only on the runtime value's stored `element_ty`.
        BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_)
        | BamlType::Generic(_) => {
            quote! { baml_type::RealizedTy::unknown() }
        }
    }
}

/// The `baml_base::MediaKind` token for a `Media(name)` BAML type. Unknown names
/// degrade to the catch-all `Generic` media kind (never an erased type).
fn media_kind_tokens(name: &str) -> TokenStream {
    match name {
        "Image" => quote! { baml_base::MediaKind::Image },
        "Audio" => quote! { baml_base::MediaKind::Audio },
        "Video" => quote! { baml_base::MediaKind::Video },
        "Pdf" => quote! { baml_base::MediaKind::Pdf },
        _ => quote! { baml_base::MediaKind::Generic },
    }
}

/// Generate the `BexExternalValue` conversion expression for an owned field.
#[allow(clippy::only_used_in_recursion)]
fn owned_to_external_expr(
    field_expr: &TokenStream,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
) -> TokenStream {
    match ty {
        BamlType::Int => quote! { BexExternalValue::Int(#field_expr) },
        BamlType::Bigint => quote! {
            BexExternalValue::Bigint(std::sync::Arc::unwrap_or_clone(#field_expr))
        },
        BamlType::Float => quote! { BexExternalValue::Float(#field_expr) },
        BamlType::Bool => quote! { BexExternalValue::Bool(#field_expr) },
        BamlType::String => quote! { BexExternalValue::String((#field_expr).into()) },
        BamlType::Null => quote! { BexExternalValue::Null },
        BamlType::List(inner) => {
            let inner_conv = owned_to_external_expr(&quote! { __v }, inner, class_ns_map);
            let element_type = runtime_ty_tokens(inner);
            quote! {
                BexExternalValue::Array {
                    element_type: #element_type,
                    items: #field_expr.into_iter().map(|__v| #inner_conv).collect(),
                }
            }
        }
        BamlType::Map(k, v) => {
            let v_conv = owned_to_external_expr(&quote! { __v }, v, class_ns_map);
            let key_type = runtime_ty_tokens(k);
            let value_type = runtime_ty_tokens(v);
            quote! {
                BexExternalValue::Map {
                    key_type: #key_type,
                    value_type: #value_type,
                    entries: #field_expr.into_iter().map(|(__k, __v)| (__k, #v_conv)).collect(),
                }
            }
        }
        BamlType::Optional(inner) => {
            let inner_conv = owned_to_external_expr(&quote! { __v }, inner, class_ns_map);
            quote! { #field_expr.map(|__v| #inner_conv).unwrap_or(BexExternalValue::Null) }
        }
        BamlType::Named(_name) => {
            quote! { #field_expr.into_bex_external_value() }
        }
        _ => quote! { #field_expr.into_bex_external_value() },
    }
}

/// Map a `BamlType` to the Rust type for a clean trait method param/return.
fn clean_rust_type(
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    match ty {
        BamlType::String => quote! { String },
        BamlType::Int => quote! { i64 },
        BamlType::Bigint => quote! { std::sync::Arc<num_bigint::BigInt> },
        BamlType::Float => quote! { f64 },
        BamlType::Bool => quote! { bool },
        BamlType::Null => quote! { () },
        BamlType::List(inner) => {
            let inner_ty = clean_rust_type(inner, class_ns_map, paths);
            quote! { Vec<#inner_ty> }
        }
        BamlType::Map(k, v) => {
            let k_ty = clean_rust_type(k, class_ns_map, paths);
            let v_ty = clean_rust_type(v, class_ns_map, paths);
            quote! { indexmap::IndexMap<#k_ty, #v_ty> }
        }
        BamlType::Optional(inner) => {
            let inner_ty = clean_rust_type(inner, class_ns_map, paths);
            quote! { Option<#inner_ty> }
        }
        BamlType::Named(name) => {
            if let Some(ns) = class_ns_map.get(name.as_str()) {
                let owned = &paths.owned;
                let ns_ident = format_ident!("{}", ns);
                let name_ident = rust_class_type_ident(name);
                quote! { #owned::#ns_ident::#name_ident }
            } else {
                match name.as_str() {
                    "type" => quote! { baml_type::RuntimeTy<baml_type::TaggedTypeName> },
                    "unknown" => quote! { BexExternalValue },
                    "function" => quote! { BexExternalValue },
                    _ => quote! { BexExternalValue },
                }
            }
        }
        BamlType::Uint8Array => quote! { Vec<u8> },
        BamlType::Tuple(_)
        | BamlType::Generic(_)
        | BamlType::Media(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => {
            quote! { BexExternalValue }
        }
    }
}

/// True if `ty` is the builtin top-level `function` type — a callable BAML value
/// (function, closure, or bound method) passed to a sys-op, which crosses as a
/// rooted [`Handle`](bex_external_types::Handle) rather than a `BexExternalValue`.
///
/// Only matches a top-level `function` (and, via [`clean_param_type`], a
/// top-level-optional one). A `function` nested in a container (`list<…>` /
/// `map<…>`) or behind a type alias is NOT detected and would fall back to the
/// (closure-incompatible) `as_owned_but_very_slow` path — no such sys-op param
/// exists today; add handling here if one is introduced.
fn is_callable_param(ty: &BamlType, class_ns_map: &BTreeMap<String, String>) -> bool {
    matches!(ty, BamlType::Named(name) if name == "function" && !class_ns_map.contains_key(name.as_str()))
}

/// Like [`clean_rust_type`], but for a sys-op *parameter*. A `function`-typed
/// parameter is a callable BAML value passed into the op; it crosses as a rooted
/// heap [`Handle`](bex_external_types::Handle) (extracted via `as_callable_handle`)
/// that the op later invokes with `VmSpawner::spawn_with_callable`. An optional
/// callable (`((…) -> …)?`) becomes `Option<Handle>`. (A `function`-typed
/// *return*, by contrast, stays `BexExternalValue` — so this only diverges on
/// the parameter side.)
fn clean_param_type(
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    if is_callable_param(ty, class_ns_map) {
        return quote! { bex_external_types::Handle };
    }
    if let BamlType::Optional(inner) = ty {
        if is_callable_param(inner, class_ns_map) {
            return quote! { Option<bex_external_types::Handle> };
        }
    }
    clean_rust_type(ty, class_ns_map, paths)
}

/// Generate the arg extraction expression for a glue method parameter.
fn glue_extract_expr(
    arg_ident: &syn::Ident,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    is_receiver: bool,
    paths: &CodegenPaths,
) -> TokenStream {
    if is_receiver {
        return quote! { /* receiver extracted below */ };
    }
    match ty {
        BamlType::String => quote! { #arg_ident.as_string(heap.as_ref(), permit)?.to_string() },
        BamlType::Int => quote! { #arg_ident.as_int()? },
        BamlType::Bigint => quote! { #arg_ident.as_bigint(heap.as_ref(), permit)? },
        BamlType::Float => quote! { #arg_ident.as_float(heap.as_ref(), permit)? },
        BamlType::Bool => quote! { #arg_ident.as_bool()? },
        BamlType::Named(name) => {
            if let Some(ns) = class_ns_map.get(name.as_str()) {
                let view = &paths.view;
                let ns_ident = format_ident!("{}", ns);
                let name_ident = rust_class_type_ident(name);
                quote! {
                    #arg_ident.as_builtin_class::<#view::#ns_ident::#name_ident>(heap.as_ref(), permit)?.into_owned(heap.as_ref(), permit)?
                }
            } else {
                match name.as_str() {
                    "type" => quote! { #arg_ident.as_baml_type_owned(heap.as_ref(), permit)? },
                    "function" => quote! { #arg_ident.as_callable_handle(heap.as_ref(), permit)? },
                    _ => quote! { #arg_ident.as_owned_but_very_slow(heap.as_ref(), permit)? },
                }
            }
        }
        // An optional callable param (`((…) -> …)?`): `null` → `None`, else a
        // rooted handle. Must precede the general `Optional(_)` arm below.
        BamlType::Optional(inner) if is_callable_param(inner, class_ns_map) => {
            quote! { #arg_ident.as_optional_callable_handle(heap.as_ref(), permit)? }
        }
        BamlType::Uint8Array | BamlType::List(_) | BamlType::Map(_, _) | BamlType::Optional(_) => {
            let val = quote! { #arg_ident.as_owned_but_very_slow(heap.as_ref(), permit)? };
            let conv = external_to_typed_expr(&val, ty, class_ns_map, paths);
            quote! {{
                let __converted: Result<_, AccessError> = #conv;
                __converted?
            }}
        }
        _ => quote! { #arg_ident.as_owned_but_very_slow(heap.as_ref(), permit)? },
    }
}

// ============================================================================
// PascalCase helpers
// ============================================================================

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        None => String::new(),
        Some(c) => c.to_uppercase().to_string() + chars.as_str(),
    }
}

/// `PascalCase` a namespace key (`"fs"` → `"Fs"`, `"ai_internal"` → `"AiInternal"`).
/// No `baml` namespace contains an underscore, so this is identity-preserving
/// for every pre-existing generated name.
fn pascal_case_key(key: &str) -> String {
    key.split('_').map(capitalize_first).collect()
}

fn ns_trait_ident(ns_key: &str) -> syn::Ident {
    format_ident!("IoNamespace{}", pascal_case_key(ns_key))
}

fn class_trait_ident(ns_key: &str, class: &str) -> syn::Ident {
    format_ident!(
        "IoClass{}{}",
        pascal_case_key(ns_key),
        rust_class_type_ident(class)
    )
}

/// Whether the clean trait method and glue thread an *extracted* receiver value
/// to the impl.
///
/// True for a non-static receiver on an instance-backed (field-carrying) class:
/// the receiver is materialized as an `owned::{ns}::{Class}` and passed through.
///
/// A fieldless marker class (e.g. `random.SystemRandom`) still takes `self` in
/// BAML so it can satisfy an interface, but it carries no data and has no
/// generated `owned::`/`view::` struct. Its `self` arg slot is still consumed
/// by the glue (the VM pushes it), but the value is ignored and the clean
/// method takes no receiver parameter. `consumes_self_slot` covers that case.
fn receiver_is_extracted(receiver: &Receiver) -> bool {
    !receiver.receiver_type.is_static() && receiver.instance_backed
}

/// Whether the method consumes a leading `self` arg slot on the operand stack.
/// True for any non-static receiver, including fieldless marker classes whose
/// receiver value is consumed but ignored.
fn consumes_self_slot(receiver: &Receiver) -> bool {
    !receiver.receiver_type.is_static()
}

// ============================================================================
// Generate SysOp Enum
// ============================================================================

pub fn generate_sys_op_enum(io_builtins: &[NativeBuiltin]) -> String {
    let variant_idents: Vec<_> = io_builtins
        .iter()
        .map(|b| format_ident!("{}", b.sys_op_variant_name()))
        .collect();
    let paths: Vec<&str> = io_builtins.iter().map(|b| b.path.as_str()).collect();

    let error_cat_arms: Vec<TokenStream> = io_builtins
        .iter()
        .map(|b| {
            let variant = format_ident!("{}", b.sys_op_variant_name());
            // `None` (no clause) is rejected during extraction; `Some([])`
            // (`throws never`) and `None` both map to no error categories.
            // A `throws` entry that names one of the builtin's generic params
            // (e.g. `_call_host_value<T, E> ... throws E`) is a *dynamic* error
            // contract, not a fixed `SysOpErrorCategory`. The static category
            // list cannot represent a mix of "concrete X" + "dynamic E" — the
            // dynamic component would be silently dropped, and a category
            // check would wrongly reject any `E`-shaped throw as
            // off-contract. Apply an all-or-nothing rule: if *any* throws
            // entry is generic, emit an empty list ("accept any category")
            // and defer the entire contract check to runtime. Concrete-only
            // contracts still emit a precise category list. (The `throws`
            // clause stays non-empty either way, so the builtin remains
            // `is_fallible`.)
            match &b.throws {
                Some(cats) => {
                    let has_generic_throw = cats.iter().any(|t| b.generics.iter().any(|g| g == t));
                    if has_generic_throw {
                        quote! { SysOp::#variant => &[] }
                    } else {
                        let cats: Vec<_> = cats
                            .iter()
                            .map(|t| {
                                format_ident!(
                                    "{}",
                                    t.rsplit('.').next().expect("throw type has a name")
                                )
                            })
                            .collect();
                        if cats.is_empty() {
                            quote! { SysOp::#variant => &[] }
                        } else {
                            quote! { SysOp::#variant => &[#(SysOpErrorCategory::#cats),*] }
                        }
                    }
                }
                None => quote! { SysOp::#variant => &[] },
            }
        })
        .collect();

    let panic_cat_arms: Vec<TokenStream> = io_builtins
        .iter()
        .map(|b| {
            let variant = format_ident!("{}", b.sys_op_variant_name());
            if b.sys_op_variant_name() == "BamlSysPanic" {
                quote! { SysOp::#variant => &[SysOpPanicCategory::HostPanic] }
            } else {
                quote! { SysOp::#variant => &[] }
            }
        })
        .collect();

    let path_to_variant_arms: Vec<TokenStream> = io_builtins
        .iter()
        .map(|b| {
            let path = &b.path;
            let variant = format_ident!("{}", b.sys_op_variant_name());
            quote! { #path => Some(SysOp::#variant) }
        })
        .collect();

    let tokens = quote! {
        #[derive(
            Clone,
            Copy,
            Debug,
            PartialEq,
            Eq,
            ::borsh::BorshSerialize,
            ::borsh::BorshDeserialize,
        )]
        pub enum SysOp {
            #(#variant_idents,)*
        }

        impl SysOp {
            pub const fn path(&self) -> &'static str {
                match self {
                    #(SysOp::#variant_idents => #paths,)*
                }
            }

            pub fn allowed_error_categories(&self) -> &'static [SysOpErrorCategory] {
                match self {
                    #(#error_cat_arms,)*
                }
            }

            /// Hardcoded, not extracted from .baml
            pub fn allowed_panic_categories(&self) -> &'static [SysOpPanicCategory] {
                match self {
                    #(#panic_cat_arms,)*
                }
            }
        }

        impl std::fmt::Display for SysOp {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}", self.path())
            }
        }

        pub fn sys_op_for_path(path: &str) -> Option<SysOp> {
            match path {
                #(#path_to_variant_arms,)*
                // Legacy aliases (baml_builtins paths)
                "env.get" | "env.get_or_panic" => Some(SysOp::BamlEnvGet),
                _ => None,
            }
        }
    };

    crate::format_tokens(&tokens)
}

// ============================================================================
// Resource traits (bex_vm_types)
// ============================================================================

/// The kind of resource `builtin` operates on: `Some` for a method of a
/// `@@rust_type` class called on an instance. Such an operation is a method
/// of its kind's resource trait, which each platform implements on its own
/// handle, rather than an entry in the platform's sys-op table.
fn resource_kind(builtin: &NativeBuiltin) -> Option<baml_base::RustPayloadKind> {
    let receiver = builtin.receiver.as_ref()?;
    if receiver.receiver_type.is_static() {
        return None;
    }
    let kind = receiver.rust_type?;
    assert!(
        kind != baml_base::RustPayloadKind::Foreign,
        "`{}` is a sys-op on a `@@rust_type` class with no kind; a resource names its \
         kind, and its kind names the trait its operations belong to",
        builtin.path
    );
    Some(kind)
}

/// The dotted name of a method's receiver class: `baml.fs.File`.
fn receiver_class_path(builtin: &NativeBuiltin) -> String {
    let receiver = builtin
        .receiver
        .as_ref()
        .unwrap_or_else(|| unreachable!("`{}` is a method", builtin.path));
    let package = io_package_name(builtin);
    if receiver.namespace.is_empty() {
        format!("{package}.{}", receiver.class_name)
    } else {
        format!("{package}.{}.{}", receiver.namespace, receiver.class_name)
    }
}

/// How a resource kind is spelled, which names its trait and payload type.
fn resource_spelling(kind: baml_base::RustPayloadKind) -> &'static str {
    kind.spelling()
        .unwrap_or_else(|| unreachable!("`resource_kind` refuses a kind with no spelling"))
}

fn resource_trait_ident(kind: baml_base::RustPayloadKind) -> syn::Ident {
    format_ident!("{}Resource", resource_spelling(kind))
}

/// The typed enum standing for the union `param` of `builtin`:
/// `FileSeekFromWhence` for `whence` of `baml.fs.File.seek_from`.
fn resource_union_ident(
    kind: baml_base::RustPayloadKind,
    builtin: &NativeBuiltin,
    param: &str,
) -> syn::Ident {
    format_ident!(
        "{}{}{}",
        resource_spelling(kind),
        pascal_case_key(io_method_name(builtin)),
        pascal_case_key(param)
    )
}

/// The variant of a resource choice enum standing for `choice`.
fn resource_choice_variant(choice: &str) -> syn::Ident {
    let variant = pascal_case_key(choice);
    assert!(
        !variant.is_empty() && variant.chars().all(|c| c.is_ascii_alphanumeric()),
        "the string choice `{choice}` of a resource operation has no variant spelling"
    );
    format_ident!("{variant}")
}

/// Every IO class whose instance only the runtime builds whole, by its bare
/// name (the key the rest of the IO codegen looks classes up by): a class
/// tagged `@@rust_type`, and a class with fields one of which holds such a
/// class. Neither has an external form; a sys-op hands
/// one back as an [`OpValue`](sys_types::OpValue) tree.
fn runtime_built_io_classes<'a>(
    io_class_defs: &[&'a NativeClassDef],
) -> BTreeMap<String, &'a NativeClassDef> {
    let mut built: BTreeMap<String, &'a NativeClassDef> = io_class_defs
        .iter()
        .filter(|cd| is_tagged(cd))
        .map(|cd| (cd.name.clone(), *cd))
        .collect();
    // Mixed classes, to a fixed point: one may hold another.
    loop {
        let mixed: Vec<&'a NativeClassDef> = io_class_defs
            .iter()
            .copied()
            .filter(|cd| !built.contains_key(&cd.name))
            .filter(|cd| {
                cd.fields()
                    .iter()
                    .any(|field| mentions_runtime_built_ty(&field.field_type, &built))
            })
            .collect();
        if mixed.is_empty() {
            return built;
        }
        built.extend(mixed.into_iter().map(|cd| (cd.name.clone(), cd)));
    }
}

/// Whether `cd` is tagged `@@rust_type`, with a kind of its own or bare: an
/// instance is its state, which only the runtime builds an instance around.
fn is_tagged(cd: &NativeClassDef) -> bool {
    match cd.body {
        crate::types::NativeClassBody::RustType(_) => true,
        crate::types::NativeClassBody::Fields(_) => false,
    }
}

/// The kind of a class tagged `@@rust_type("Kind")`; `None` for a plain
/// class, or one tagged bare (whose payload has no variant of its own).
fn tagged_kind(cd: &NativeClassDef) -> Option<baml_base::RustPayloadKind> {
    match cd.body {
        crate::types::NativeClassBody::RustType(kind)
            if kind != baml_base::RustPayloadKind::Foreign =>
        {
            Some(kind)
        }
        crate::types::NativeClassBody::RustType(_) | crate::types::NativeClassBody::Fields(_) => {
            None
        }
    }
}

/// Whether `ty` names a class only the runtime builds anywhere.
fn mentions_runtime_built_ty(
    ty: &BamlType,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
) -> bool {
    match ty {
        BamlType::Named(name) => runtime_built.contains_key(name.as_str()),
        BamlType::Optional(inner) | BamlType::List(inner) => {
            mentions_runtime_built_ty(inner, runtime_built)
        }
        BamlType::Map(key, value) => {
            mentions_runtime_built_ty(key, runtime_built)
                || mentions_runtime_built_ty(value, runtime_built)
        }
        BamlType::Int
        | BamlType::Bigint
        | BamlType::Float
        | BamlType::Bool
        | BamlType::Null
        | BamlType::String
        | BamlType::Uint8Array
        | BamlType::Generic(_)
        | BamlType::Media(_)
        | BamlType::Enum(_)
        | BamlType::StringLiteral(_) => false,
        BamlType::Union(members) | BamlType::Tuple(members) => members
            .iter()
            .any(|member| mentions_runtime_built_ty(member, runtime_built)),
    }
}

/// What a resource operation's signature can state, in the vocabulary
/// `bex_vm_types` names: plain values, a tagged class's payload, and the
/// types emitted beside the traits for the rest — an enum for a union and a
/// struct for a plain data class.
struct ResourceVocab<'a> {
    /// Every tagged class with a kind of its own, by dotted path.
    tagged: BTreeMap<String, baml_base::RustPayloadKind>,
    /// Every class with fields, by dotted path: what a plain struct mirrors.
    plain: BTreeMap<String, &'a NativeClassDef>,
}

/// The items a resource signature needs emitted, each once.
#[derive(Default)]
struct ResourceItems {
    /// Each emitted item's Rust name, and the declaration it stands for.
    emitted: BTreeMap<String, String>,
    items: Vec<TokenStream>,
}

impl ResourceItems {
    /// Whether the item named `ident`, standing for `decl`, is still to emit.
    /// The items share one module, so two declarations may not share a name.
    fn claim(&mut self, ident: &syn::Ident, decl: &str) -> bool {
        match self.emitted.entry(ident.to_string()) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(decl.to_string());
                true
            }
            std::collections::btree_map::Entry::Occupied(entry) => {
                assert!(
                    entry.get() == decl,
                    "the resource items `{}` and `{decl}` are both named `{ident}`",
                    entry.get()
                );
                false
            }
        }
    }
}

/// The dotted path of the stdlib class `cd`: `baml.fs.File`.
fn class_path(cd: &NativeClassDef) -> String {
    format!("{}.{}", cd.namespace_prefix, cd.name)
}

/// The dotted path a type path written in the namespace `scope` names.
fn resolve_written(written: &str, scope: &str) -> String {
    let package = scope.split('.').next().unwrap_or(scope);
    crate::extract::written_path(written, package, scope)
}

impl<'a> ResourceVocab<'a> {
    fn new(class_defs: &'a [NativeClassDef]) -> Self {
        let tagged = class_defs
            .iter()
            .filter_map(|cd| Some((class_path(cd), tagged_kind(cd)?)))
            .collect();
        let plain = class_defs
            .iter()
            .filter(|cd| matches!(cd.body, crate::types::NativeClassBody::Fields(_)))
            .map(|cd| (class_path(cd), cd))
            .collect();
        Self { tagged, plain }
    }

    /// The Rust type for `ty`, written in the namespace `scope`, registering
    /// in `items` what it needs emitted. `named` names the enum a union
    /// becomes; `doc` says where it is used.
    fn ty(
        &self,
        ty: &BamlType,
        scope: &str,
        named: &dyn Fn() -> syn::Ident,
        doc: &dyn Fn() -> String,
        path: &str,
        items: &mut ResourceItems,
    ) -> TokenStream {
        match ty {
            BamlType::Int => quote! { i64 },
            BamlType::Bigint => quote! { std::sync::Arc<num_bigint::BigInt> },
            BamlType::Float => quote! { f64 },
            BamlType::Bool => quote! { bool },
            BamlType::Null => quote! { () },
            BamlType::String => quote! { String },
            BamlType::Uint8Array => quote! { Vec<u8> },
            BamlType::Optional(inner) => {
                let inner = self.ty(inner, scope, named, doc, path, items);
                quote! { Option<#inner> }
            }
            BamlType::List(inner) => {
                let inner = self.ty(inner, scope, named, doc, path, items);
                quote! { Vec<#inner> }
            }
            BamlType::Union(members) => {
                let ident = named();
                let doc = doc();
                if items.claim(&ident, &doc) {
                    let item = self.union_item(&ident, members, scope, &doc, path, items);
                    items.items.push(item);
                }
                quote! { #ident }
            }
            BamlType::Enum(enm) => {
                let ident = resource_enum_ident(enm);
                if items.claim(&ident, &enm.path) {
                    items.items.push(enum_item(&ident, enm));
                }
                quote! { #ident }
            }
            BamlType::Named(written) => {
                let class = resolve_written(written, scope);
                if let Some(&kind) = self.tagged.get(&class) {
                    let spelling = format_ident!("{}", resource_spelling(kind));
                    return quote! { crate::payload::#spelling };
                }
                let Some(&cd) = self.plain.get(&class) else {
                    panic!(
                        "`{path}`: a resource operation cannot state `{written}` yet; give the \
                         type a resource-trait form"
                    )
                };
                let ident = rust_class_type_ident(&cd.name);
                if items.claim(&ident, &class) {
                    let item = self.struct_item(cd, path, items);
                    items.items.push(item);
                }
                quote! { #ident }
            }
            BamlType::StringLiteral(_)
            | BamlType::Tuple(_)
            | BamlType::Map(..)
            | BamlType::Generic(_)
            | BamlType::Media(_) => panic!(
                "`{path}`: a resource operation cannot state `{ty:?}` yet; give the type a \
                 resource-trait form"
            ),
        }
    }

    /// The enum a union becomes: its string choices, or one variant per
    /// member type.
    fn union_item(
        &self,
        ident: &syn::Ident,
        members: &[BamlType],
        scope: &str,
        doc: &str,
        path: &str,
        items: &mut ResourceItems,
    ) -> TokenStream {
        if let Some(choices) = string_choices(members) {
            let doc = format!(" {doc}: one of its string choices.");
            let variants: Vec<syn::Ident> =
                choices.iter().map(|c| resource_choice_variant(c)).collect();
            let count = choices.len();
            return quote! {
                #[doc = #doc]
                #[derive(Clone, Copy, Debug, PartialEq, Eq)]
                pub enum #ident { #(#variants),* }

                impl #ident {
                    pub const ALL: [Self; #count] = [#(Self::#variants),*];

                    /// The string this choice is written as.
                    pub const fn spelling(self) -> &'static str {
                        match self { #(Self::#variants => #choices),* }
                    }

                    /// The choice written `spelling`.
                    pub fn from_spelling(spelling: &str) -> Option<Self> {
                        Self::ALL.into_iter().find(|choice| choice.spelling() == spelling)
                    }
                }
            };
        }
        check_union_members(members, path);
        let doc = format!(" {doc}: one of its members.");
        let variants: Vec<TokenStream> = members
            .iter()
            .map(|member| {
                let variant = union_variant(member, path);
                match member {
                    // A member that is one value is a variant with no data.
                    BamlType::Null | BamlType::StringLiteral(_) => quote! { #variant },
                    _ => {
                        let ty = self.ty(
                            member,
                            scope,
                            &|| {
                                panic!(
                                    "`{path}`: a union member of a resource operation is a union"
                                )
                            },
                            &|| unreachable!("a nested union is refused above"),
                            path,
                            items,
                        );
                        quote! { #variant(#ty) }
                    }
                }
            })
            .collect();
        quote! {
            #[doc = #doc]
            #[derive(Clone, Debug, PartialEq)]
            pub enum #ident { #(#variants),* }
        }
    }

    /// The struct a plain data class becomes, field for field.
    fn struct_item(
        &self,
        cd: &NativeClassDef,
        path: &str,
        items: &mut ResourceItems,
    ) -> TokenStream {
        let ident = rust_class_type_ident(&cd.name);
        let class = format!("{}.{}", cd.namespace_prefix, cd.name);
        let fields: Vec<TokenStream> = cd
            .fields()
            .iter()
            .map(|field| {
                let field_ident = rust_field_ident(&field.name);
                let ty = self.ty(
                    &field.field_type,
                    &cd.namespace_prefix,
                    &|| format_ident!("{}{}", ident, pascal_case_key(&field.name)),
                    &|| format!("`{}` of `{class}`", field.name),
                    path,
                    items,
                );
                quote! { pub #field_ident: #ty }
            })
            .collect();
        let doc = format!(" A `{class}`, as plain data.");
        quote! {
            #[doc = #doc]
            #[derive(Clone, Debug, PartialEq)]
            pub struct #ident { #(#fields),* }
        }
    }

    /// Every plain data class a resource signature written in the namespace
    /// `scope` states, by dotted path.
    fn plain_classes_of(&self, ty: &BamlType, scope: &str, out: &mut BTreeSet<String>) {
        match ty {
            BamlType::Optional(inner) | BamlType::List(inner) => {
                self.plain_classes_of(inner, scope, out);
            }
            BamlType::Union(members) | BamlType::Tuple(members) => {
                for member in members {
                    self.plain_classes_of(member, scope, out);
                }
            }
            BamlType::Named(written) => {
                let class = resolve_written(written, scope);
                if let Some(&cd) = self.plain.get(&class)
                    && out.insert(class)
                {
                    for field in cd.fields() {
                        self.plain_classes_of(&field.field_type, &cd.namespace_prefix, out);
                    }
                }
            }
            BamlType::Int
            | BamlType::Bigint
            | BamlType::Float
            | BamlType::Bool
            | BamlType::Null
            | BamlType::String
            | BamlType::Uint8Array
            | BamlType::StringLiteral(_)
            | BamlType::Map(..)
            | BamlType::Generic(_)
            | BamlType::Media(_)
            | BamlType::Enum(_) => {}
        }
    }
}

/// The plain data classes the resource traits state, by dotted path, which
/// the glue converts to and from their owned structs.
fn resource_plain_classes(
    io_builtins: &[NativeBuiltin],
    vocab: &ResourceVocab,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for op in io_builtins.iter().filter(|op| resource_kind(op).is_some()) {
        let scope = io_scope(op);
        for param in &op.params {
            vocab.plain_classes_of(&param.ty, &scope, &mut out);
        }
        vocab.plain_classes_of(&op.return_type, &scope, &mut out);
    }
    out
}

/// The string choices of a union whose every member is a string literal.
fn string_choices(members: &[BamlType]) -> Option<Vec<&str>> {
    members
        .iter()
        .map(|member| match member {
            BamlType::StringLiteral(choice) => Some(choice.as_str()),
            _ => None,
        })
        .collect()
}

/// The variant of a resource union enum standing for the member `ty`.
fn union_variant(ty: &BamlType, path: &str) -> syn::Ident {
    match ty {
        BamlType::String => format_ident!("String"),
        BamlType::Int => format_ident!("Int"),
        BamlType::Float => format_ident!("Float"),
        BamlType::Bool => format_ident!("Bool"),
        BamlType::Null => format_ident!("Null"),
        BamlType::Uint8Array => format_ident!("Uint8Array"),
        BamlType::StringLiteral(choice) => resource_choice_variant(choice),
        BamlType::List(inner) => format_ident!("{}List", union_variant(inner, path)),
        BamlType::Enum(enm) => resource_enum_ident(enm),
        BamlType::Named(name) => rust_class_type_ident(name),
        BamlType::Bigint
        | BamlType::Tuple(_)
        | BamlType::Map(..)
        | BamlType::Optional(_)
        | BamlType::Generic(_)
        | BamlType::Media(_)
        | BamlType::Union(_) => panic!("`{path}`: a resource union member `{ty:?}` has no variant"),
    }
}

/// Refuse a union whose members the glue cannot tell apart, or whose enum
/// would name two variants alike. The glue tries the members in order and
/// tells them apart by the kind of value alone, so:
/// - `string` and a string literal would both read a string;
/// - two lists, or two enums, would both read their kind of value.
fn check_union_members(members: &[BamlType], path: &str) {
    let mut variants = BTreeSet::new();
    for member in members {
        let variant = union_variant(member, path).to_string();
        assert!(
            variants.insert(variant.clone()),
            "`{path}`: two members of a resource union are both the variant `{variant}`"
        );
    }
    let count = |is: fn(&BamlType) -> bool| members.iter().filter(|m| is(m)).count();
    assert!(
        count(|m| matches!(m, BamlType::String)) == 0
            || count(|m| matches!(m, BamlType::StringLiteral(_))) == 0,
        "`{path}`: a resource union holds both `string` and a string literal"
    );
    assert!(
        count(|m| matches!(m, BamlType::List(_))) <= 1,
        "`{path}`: a resource union holds two lists"
    );
    assert!(
        count(|m| matches!(m, BamlType::Enum(_))) <= 1,
        "`{path}`: a resource union holds two enums"
    );
}

/// The Rust enum standing for the stdlib enum `enm`.
fn resource_enum_ident(enm: &crate::types::NativeEnum) -> syn::Ident {
    format_ident!("{}", enm.name())
}

/// The Rust enum standing for the stdlib enum `enm`, variant for variant.
fn enum_item(ident: &syn::Ident, enm: &crate::types::NativeEnum) -> TokenStream {
    let doc = format!(" A `{}`.", enm.path);
    let variants: Vec<syn::Ident> = enm
        .variants
        .iter()
        .map(|variant| format_ident!("{variant}"))
        .collect();
    let names = &enm.variants;
    let count = variants.len();
    quote! {
        #[doc = #doc]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum #ident { #(#variants),* }

        impl #ident {
            pub const ALL: [Self; #count] = [#(Self::#variants),*];

            /// The name of this variant.
            pub const fn name(self) -> &'static str {
                match self { #(Self::#variants => #names),* }
            }

            /// The variant named `name`.
            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.into_iter().find(|variant| variant.name() == name)
            }
        }
    }
}

/// Clippy's default `too_many_arguments` threshold, past which it lints.
const CLIPPY_TOO_MANY_ARGUMENTS: usize = 7;

/// The resource trait of every kind whose class has operations, and the
/// types their signatures state. Emitted into `bex_vm_types`, beside the
/// payload variant that holds each trait object.
pub fn generate_resource_traits(
    io_builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
) -> String {
    let vocab = ResourceVocab::new(class_defs);
    let mut by_kind: BTreeMap<baml_base::RustPayloadKind, Vec<&NativeBuiltin>> = BTreeMap::new();
    for builtin in io_builtins {
        if let Some(kind) = resource_kind(builtin) {
            by_kind.entry(kind).or_default().push(builtin);
        }
    }

    let mut items = ResourceItems::default();
    let mut traits = Vec::new();
    for (&kind, ops) in &by_kind {
        let trait_ident = resource_trait_ident(kind);
        let class = receiver_class_path(ops[0]);
        let trait_doc = format!(
            " The operations of a `{class}` (`@@rust_type(\"{}\")`), which each platform \
             implements on its own handle.",
            resource_spelling(kind)
        );
        let mut methods = Vec::new();
        for op in ops {
            let scope = io_scope(op);
            assert!(
                io_method_name(op) != "measure",
                "`{}` is named as the resource trait's own `measure`",
                op.path
            );
            assert!(
                fn_only_generic_count(op) == 0,
                "`{}`: a resource operation takes no type arguments",
                op.path
            );
            let method = io_method_name(op);
            let method_ident = format_ident!("{method}");
            let params: Vec<TokenStream> = op
                .params
                .iter()
                .map(|param| {
                    let param_ident = format_ident!("{}", param.name);
                    let param_ty = vocab.ty(
                        &param.ty,
                        &scope,
                        &|| resource_union_ident(kind, op, &param.name),
                        &|| format!("`{}` of `{class}.{method}`", param.name),
                        &op.path,
                        &mut items,
                    );
                    quote! { #param_ident: #param_ty }
                })
                .collect();
            let ret = vocab.ty(
                &op.return_type,
                &scope,
                &|| resource_union_ident(kind, op, "output"),
                &|| format!("The result of `{class}.{method}`"),
                &op.path,
                &mut items,
            );
            let doc = format!(" `{class}.{method}`.");
            // The method takes what its BAML signature does, and the receiver.
            let many_arguments = (op.params.len() + 1 > CLIPPY_TOO_MANY_ARGUMENTS)
                .then(|| quote! { #[expect(clippy::too_many_arguments)] });
            methods.push(quote! {
                #[doc = #doc]
                #many_arguments
                fn #method_ident(self: std::sync::Arc<Self> #(, #params)*) -> crate::OpOutput<#ret>;
            });
        }
        let embedding = embedding_methods(kind);
        traits.push(quote! {
            #[doc = #trait_doc]
            pub trait #trait_ident: Send + Sync + 'static {
                #(#methods)*

                #embedding

                /// The memory the resource holds, for the heap's accounting.
                fn measure(&self, meter: &mut crate::Meter);

                /// The traced request the resource belongs to, if it belongs
                /// to one: the engine ends its span when the resource is read
                /// to its end.
                fn network(&self) -> Option<&crate::network::NetworkContext> {
                    None
                }
            }
        });
    }
    let items = items.items;
    crate::format_tokens(&quote! { #(#items)* #(#traits)* })
}

/// A resource kind's operations that only the embedding calls, never BAML:
/// what the runtime itself does with the resource beyond its BAML methods.
fn embedding_methods(kind: baml_base::RustPayloadKind) -> TokenStream {
    match kind {
        baml_base::RustPayloadKind::HttpBody => quote! {
            /// The body as a server sends it: whole, or the chunks a handler
            /// writes, which one server takes. A body that is not written
            /// incrementally is read whole.
            fn take_stream(&self) -> crate::http::StreamTake {
                crate::http::StreamTake::Whole
            }
        },
        _ => TokenStream::new(),
    }
}

// ============================================================================
// Generate IO Traits (main entry point for sys_ops codegen)
// ============================================================================

/// Generate view + owned struct modules from IO class definitions.
///
/// This is the structs-only half of the codegen. Use this in crates that need
/// the data types but not the IO trait hierarchy (e.g. `sys_types`).
pub fn generate_io_structs(io_builtins: &[NativeBuiltin], class_defs: &[NativeClassDef]) -> String {
    let io_class_defs = filter_io_class_defs(io_builtins, class_defs);
    let class_ns_map = build_class_ns_map(&io_class_defs);
    let class_defs_by_ns = group_class_defs_by_ns(&io_class_defs);
    let paths = CodegenPaths::inline();

    let view_mod = emit_view_module(&io_class_defs, &class_ns_map, &class_defs_by_ns, &paths);
    let owned_mod = emit_owned_module(&io_class_defs, &class_ns_map, &class_defs_by_ns, &paths);
    let resource_conversions =
        emit_resource_conversions(io_builtins, class_defs, &io_class_defs, &paths);

    let tokens = quote! {
        #view_mod
        #owned_mod
        #resource_conversions
    };

    crate::format_tokens(&tokens)
}

/// The conversions between each plain data class a resource trait states and
/// the owned struct of that class: the glue converts an argument into the
/// trait's struct, and a result back.
fn emit_resource_conversions(
    io_builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
    io_class_defs: &[&NativeClassDef],
    paths: &CodegenPaths,
) -> TokenStream {
    let vocab = ResourceVocab::new(class_defs);
    let conversions = resource_plain_classes(io_builtins, &vocab)
        .into_iter()
        .map(|class| {
            let cd = vocab.plain[class.as_str()];
            assert!(
                io_class_defs.iter().any(|io| std::ptr::eq(*io, cd)),
                "the plain class `{class}` a resource states is in no sys-op namespace"
            );
            let owned = &paths.owned;
            let ns_ident = format_ident!("{}", class_ns_segment(cd));
            let name = &cd.name;
            let ident = rust_class_type_ident(name);
            let fields: Vec<syn::Ident> = cd
                .fields()
                .iter()
                .map(|field| {
                    assert!(
                        plain_value(&field.field_type),
                        "`{name}.{}`: a plain class a resource states holds only plain values so \
                     far, which both forms spell alike",
                        field.name
                    );
                    rust_field_ident(&field.name)
                })
                .collect();
            quote! {
                impl From<#owned::#ns_ident::#ident> for bex_vm_types::resource::#ident {
                    fn from(value: #owned::#ns_ident::#ident) -> Self {
                        Self { #(#fields: value.#fields),* }
                    }
                }

                impl From<bex_vm_types::resource::#ident> for #owned::#ns_ident::#ident {
                    fn from(value: bex_vm_types::resource::#ident) -> Self {
                        Self { #(#fields: value.#fields),* }
                    }
                }
            }
        });
    quote! { #(#conversions)* }
}

/// Whether `ty` is spelled alike by an owned struct and the resource
/// vocabulary: a primitive, or an optional or list of one.
fn plain_value(ty: &BamlType) -> bool {
    match ty {
        BamlType::Int
        | BamlType::Bigint
        | BamlType::Float
        | BamlType::Bool
        | BamlType::Null
        | BamlType::String
        | BamlType::Uint8Array => true,
        BamlType::Optional(inner) | BamlType::List(inner) => plain_value(inner),
        BamlType::Tuple(_)
        | BamlType::Map(..)
        | BamlType::Generic(_)
        | BamlType::Media(_)
        | BamlType::Named(_)
        | BamlType::Enum(_)
        | BamlType::Union(_)
        | BamlType::StringLiteral(_) => false,
    }
}

/// Generate IO trait hierarchy and `SysOps` dispatch struct.
///
/// `structs_path` controls where struct references (both `view::` and `owned::`)
/// point. Pass `"self"` to include the struct modules inline, or an external
/// path like `"sys_types::generated"` to reference structs from another crate.
pub fn generate_io_traits(
    io_builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
    structs_path: &str,
) -> String {
    let tree = build_io_namespace_tree(io_builtins);
    let io_class_defs = filter_io_class_defs(io_builtins, class_defs);
    let class_ns_map = build_class_ns_map(&io_class_defs);
    let class_defs_by_ns = group_class_defs_by_ns(&io_class_defs);

    let paths = if structs_path == "self" {
        CodegenPaths::inline()
    } else {
        CodegenPaths::external(structs_path)
    };

    let struct_mods = if structs_path == "self" {
        let view_mod = emit_view_module(&io_class_defs, &class_ns_map, &class_defs_by_ns, &paths);
        let owned_mod = emit_owned_module(&io_class_defs, &class_ns_map, &class_defs_by_ns, &paths);
        quote! { #view_mod #owned_mod }
    } else {
        quote! {}
    };

    let runtime_built = runtime_built_io_classes(&io_class_defs);
    let class_traits = emit_class_traits(&tree, &class_ns_map, &runtime_built, &paths);
    let ns_traits = emit_namespace_traits(&tree, &class_ns_map, &runtime_built, &paths);
    let root_trait = emit_root_trait(&tree);
    let sys_ops = emit_sys_ops_struct(io_builtins);
    let glue_error = emit_glue_error();

    let tokens = quote! {
        #struct_mods
        #glue_error
        #class_traits
        #ns_traits
        #root_trait
        #sys_ops
    };

    crate::format_tokens(&tokens)
}

/// Why a sys-op's glue could not read its arguments: a value of another
/// shape than the operation takes, which BAML can catch, or a heap that
/// breaks the runtime's own invariants.
fn emit_glue_error() -> TokenStream {
    quote! {
        enum __GlueError {
            Access(AccessError),
            Internal(bex_vm_types::errors::VmInternalError),
        }

        impl From<AccessError> for __GlueError {
            fn from(error: AccessError) -> Self {
                Self::Access(error)
            }
        }

        impl __GlueError {
            fn into_op_error(self, op: SysOp) -> OpError {
                match self {
                    Self::Access(error) => OpError::new(
                        op,
                        bex_vm_types::errors::VmBamlError::AccessError {
                            message: error.to_string(),
                        },
                    ),
                    Self::Internal(error) => OpError::new(op, error),
                }
            }
        }
    }
}

// ============================================================================
// View module
// ============================================================================

fn emit_view_module(
    io_class_defs: &[&NativeClassDef],
    class_ns_map: &BTreeMap<String, String>,
    class_defs_by_ns: &BTreeMap<String, Vec<&NativeClassDef>>,
    paths: &CodegenPaths,
) -> TokenStream {
    // A class only the runtime builds has no view: its sys-ops read their
    // receiver's payload, and nothing reads such a class's fields.
    let runtime_built = runtime_built_io_classes(io_class_defs);
    let ns_modules: Vec<TokenStream> = class_defs_by_ns
        .iter()
        .map(|(ns, classes)| {
            let ns_ident = format_ident!("{}", ns);
            let structs: Vec<TokenStream> = classes
                .iter()
                .filter(|cd| !runtime_built.contains_key(&cd.name))
                .map(|cd| emit_view_struct(cd, class_ns_map, ns, paths))
                .collect();
            quote! {
                pub mod #ns_ident {
                    use super::super::*;
                    #(#structs)*
                }
            }
        })
        .collect();

    quote! {
        pub mod view {
            #(#ns_modules)*
        }
    }
}

fn emit_view_struct(
    cd: &NativeClassDef,
    class_ns_map: &BTreeMap<String, String>,
    ns: &str,
    paths: &CodegenPaths,
) -> TokenStream {
    // A tagged instance has no fields to view: its sys-ops read the payload.
    if let crate::types::NativeClassBody::RustType(_) = cd.body {
        return quote! {};
    }
    let name_ident = rust_class_type_ident(&cd.name);
    let full_path = format!("{}.{}", cd.namespace_prefix, cd.name);
    let source_comment = format!("Generated from `{}`", cd.source_file);

    // Field accessors
    let accessors: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let mut needs_heap = false;
            let ret_type = view_return_type(&field.field_type, &mut needs_heap);
            let body = view_accessor_body(&field.name, &field.field_type);
            let field_ident = rust_field_ident(&field.name);

            if needs_heap {
                quote! {
                    pub fn #field_ident(
                        &self,
                        heap: &'a BexHeap,
                        permit: PermitProof<'a>,
                    ) -> #ret_type {
                        #body
                    }
                }
            } else {
                quote! {
                    pub fn #field_ident(&self) -> #ret_type {
                        #body
                    }
                }
            }
        })
        .collect();

    // into_owned()
    let owned = &paths.owned;
    let ns_ident = format_ident!("{}", ns);
    let owned_path = quote! { #owned::#ns_ident::#name_ident };

    let into_owned_fields: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            let expr = into_owned_expr(&field.name, &field.field_type, class_ns_map, paths);
            quote! { #field_ident: #expr }
        })
        .collect();

    quote! {
        #[doc = #source_comment]
        pub struct #name_ident<'a> {
            cls: BexClass<'a>,
        }

        impl<'a> From<BexClass<'a>> for #name_ident<'a> {
            fn from(cls: BexClass<'a>) -> Self {
                Self { cls }
            }
        }

        impl<'a> BuiltinClass<'a> for #name_ident<'a> {
            fn name() -> &'static str {
                #full_path
            }
        }

        impl<'a> #name_ident<'a> {
            #(#accessors)*

            pub fn into_owned(
                self,
                heap: &'a BexHeap,
                permit: PermitProof<'a>,
            ) -> Result<#owned_path, AccessError> {
                Ok(#owned_path {
                    #(#into_owned_fields,)*
                })
            }
        }
    }
}

// ============================================================================
// Owned module
// ============================================================================

/// Compute the set of class names that cannot derive `Default`.
///
/// A class is non-defaultable if it is tagged `@@rust_type`, directly holds a
/// `type` field, or has a field that transitively references a
/// non-defaultable class.
///
/// Both a fully-qualified name (for example `baml.sap._ParseCache`) and its
/// short name are stored, because field type references may use
/// either form depending on whether the path was single- or multi-segment.
fn compute_non_defaultable_classes(
    class_defs_by_ns: &BTreeMap<String, Vec<&NativeClassDef>>,
) -> std::collections::HashSet<String> {
    use crate::types::BamlType;

    fn references_non_defaultable(
        ty: &BamlType,
        non_defaultable: &std::collections::HashSet<String>,
    ) -> bool {
        match ty {
            BamlType::Named(name) => non_defaultable.contains(name),
            BamlType::List(inner) | BamlType::Optional(inner) => {
                references_non_defaultable(inner, non_defaultable)
            }
            BamlType::Map(k, v) => {
                references_non_defaultable(k, non_defaultable)
                    || references_non_defaultable(v, non_defaultable)
            }
            _ => false,
        }
    }

    // Collect all classes with both name forms.
    let all_classes: Vec<(&NativeClassDef, String)> = class_defs_by_ns
        .values()
        .flat_map(|classes| classes.iter().copied())
        .map(|cd| (cd, format!("{}.{}", cd.namespace_prefix, cd.name)))
        .collect();

    // Seed: tagged classes (whose owned form is their payload) and classes
    // with a direct non-`Default` field — insert both name forms.
    // The `type` metatype (`RuntimeTy`) is non-`Default`. (Container forms
    // like `list<reflect.Type>`/`reflect.Type?` stay
    // defaultable — `Vec`/`Option` are `Default` — so only direct fields seed.)
    let mut non_defaultable: std::collections::HashSet<String> = std::collections::HashSet::new();
    for (cd, full_name) in &all_classes {
        if matches!(cd.body, crate::types::NativeClassBody::RustType(_))
            || cd
                .fields()
                .iter()
                .any(|f| matches!(&f.field_type, BamlType::Named(name) if name == "type"))
        {
            non_defaultable.insert(full_name.clone());
            non_defaultable.insert(cd.name.clone());
        }
    }

    // Fixed-point: propagate through Named references until stable.
    loop {
        let mut changed = false;
        for (cd, full_name) in &all_classes {
            if non_defaultable.contains(full_name) {
                continue;
            }
            if cd
                .fields()
                .iter()
                .any(|f| references_non_defaultable(&f.field_type, &non_defaultable))
            {
                non_defaultable.insert(full_name.clone());
                non_defaultable.insert(cd.name.clone());
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    non_defaultable
}

fn emit_owned_module(
    io_class_defs: &[&NativeClassDef],
    class_ns_map: &BTreeMap<String, String>,
    class_defs_by_ns: &BTreeMap<String, Vec<&NativeClassDef>>,
    paths: &CodegenPaths,
) -> TokenStream {
    let non_defaultable = compute_non_defaultable_classes(class_defs_by_ns);
    let runtime_built = runtime_built_io_classes(io_class_defs);

    let ns_modules: Vec<TokenStream> = class_defs_by_ns
        .iter()
        .map(|(ns, classes)| {
            let ns_ident = format_ident!("{}", ns);
            let structs: Vec<TokenStream> = classes
                .iter()
                .map(|cd| {
                    emit_owned_struct(
                        cd,
                        class_ns_map,
                        ns,
                        paths,
                        &non_defaultable,
                        &runtime_built,
                    )
                })
                .collect();
            quote! {
                pub mod #ns_ident {
                    use super::super::*;
                    #(#structs)*
                }
            }
        })
        .collect();

    let runtime_built_items: Vec<TokenStream> = runtime_built
        .values()
        .map(|cd| crate::lang_item::lang_item_tokens(&cd.namespace_prefix, &cd.name))
        .collect();

    quote! {
        pub mod owned {
            #(#ns_modules)*
        }

        /// Every class the runtime builds: a `@@rust_type` class, and a
        /// class holding one. A value of one of these comes back to the
        /// runtime in its own form (an `OpValue`), never as a handle.
        pub const RUNTIME_BUILT_CLASSES: &[baml_base::LangItem] = &[#(#runtime_built_items),*];
    }
}

/// The owned struct of a mixed class: its fields, a tagged one as its
/// payload, and the instance as the `OpValue` tree the engine lands.
fn emit_mixed_owned_struct(
    cd: &NativeClassDef,
    full_path: &str,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
) -> TokenStream {
    let name_ident = rust_class_type_ident(&cd.name);
    let source_comment = format!("Generated from `{}`", cd.source_file);
    let struct_fields: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            let rust_ty = owned_rust_type(&field.field_type, class_ns_map, paths);
            quote! { pub #field_ident: #rust_ty }
        })
        .collect();
    let field_values: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            op_value_expr(
                &quote! { self.#field_ident },
                &field.field_type,
                class_ns_map,
                runtime_built,
                &format!("{full_path}.{}", field.name),
            )
        })
        .collect();
    let field_count = cd.fields().len();
    let field_reads: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            let read = from_op_value_expr(
                &quote! {
                    fields
                        .next()
                        .unwrap_or_else(|| unreachable!("the field count was checked"))
                },
                &field.field_type,
                class_ns_map,
                runtime_built,
                paths,
                &format!("{full_path}.{}", field.name),
            );
            quote! { #field_ident: #read }
        })
        .collect();
    let class = crate::lang_item::lang_item_tokens(&cd.namespace_prefix, &cd.name);
    quote! {
        #[doc = #source_comment]
        #[derive(Clone)]
        pub struct #name_ident {
            #(#struct_fields,)*
        }

        impl #name_ident {
            /// The BAML class this value is an instance of, as the engine
            /// resolves it.
            pub const BAML_CLASS: &'static str = #full_path;

            /// The instance as the engine lands it: its fields in
            /// declaration order.
            pub fn into_op_value(self) -> OpValue {
                OpValue::Instance {
                    class: #class,
                    fields: vec![#(#field_values),*],
                }
            }
        }

        /// An instance the runtime got back, by its fields.
        impl FromOpValue for #name_ident {
            fn from_op_value(value: OpValue) -> Result<Self, AccessError> {
                match value {
                    OpValue::Instance { class, fields } if class == #class && fields.len() == #field_count => {
                        let mut fields = fields.into_iter();
                        Ok(Self {
                            #(#field_reads,)*
                        })
                    }
                    other => Err(AccessError::TypeMismatch {
                        expected: #full_path,
                        actual: other.describe(),
                    }),
                }
            }
        }
    }
}

/// The owned value of `ty` read back from `value`, an `OpValue` the runtime
/// got from a callback: the inverse of [`op_value_expr`].
fn from_op_value_expr(
    value: &TokenStream,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
    path: &str,
) -> TokenStream {
    match ty {
        BamlType::Named(name) if runtime_built.contains_key(name.as_str()) => {
            quote! { FromOpValue::from_op_value(#value)? }
        }
        BamlType::Optional(inner) if mentions_runtime_built_ty(inner, runtime_built) => {
            let inner = from_op_value_expr(
                &quote! { __some },
                inner,
                class_ns_map,
                runtime_built,
                paths,
                path,
            );
            quote! {
                match #value {
                    OpValue::External(BexExternalValue::Null) => None,
                    __some => Some(#inner),
                }
            }
        }
        ty if mentions_runtime_built_ty(ty, runtime_built) => {
            panic!("`{path}`: `{ty:?}` has no form to read back from the runtime yet")
        }
        ty => {
            let typed = external_to_typed_expr(&quote! { __external }, ty, class_ns_map, paths);
            quote! {
                match #value {
                    OpValue::External(__external) => (#typed)?,
                    __other => {
                        return Err(AccessError::TypeMismatch {
                            expected: #path,
                            actual: __other.describe(),
                        });
                    }
                }
            }
        }
    }
}

/// The `OpValue` for `expr`, an owned value of `ty`: a tagged class's payload
/// as the instance it is the state of, a mixed class as its tree, anything
/// else as its external value.
fn op_value_expr(
    expr: &TokenStream,
    ty: &BamlType,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    path: &str,
) -> TokenStream {
    match ty {
        BamlType::Named(name) if runtime_built.contains_key(name.as_str()) => {
            if is_tagged(runtime_built[name.as_str()]) {
                quote! { OpValue::from(#expr) }
            } else {
                quote! { #expr.into_op_value() }
            }
        }
        BamlType::Optional(inner) if mentions_runtime_built_ty(inner, runtime_built) => {
            let inner = op_value_expr(&quote! { __some }, inner, class_ns_map, runtime_built, path);
            quote! {
                match #expr {
                    Some(__some) => #inner,
                    None => OpValue::External(BexExternalValue::Null),
                }
            }
        }
        ty if mentions_runtime_built_ty(ty, runtime_built) => {
            panic!("`{path}`: a sys-op result holds `{ty:?}`, which has no landing form yet")
        }
        ty => {
            let external = owned_to_external_expr(expr, ty, class_ns_map);
            quote! { OpValue::External(#external) }
        }
    }
}

fn emit_owned_struct(
    cd: &NativeClassDef,
    class_ns_map: &BTreeMap<String, String>,
    _ns: &str,
    paths: &CodegenPaths,
    non_defaultable: &std::collections::HashSet<String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
) -> TokenStream {
    let name_ident = rust_class_type_ident(&cd.name);
    let full_path = format!("{}.{}", cd.namespace_prefix, cd.name);
    let source_comment = format!("Generated from `{}`", cd.source_file);

    // A tagged instance is its payload: an operation that builds one returns
    // the state, and the glue builds the instance around it.
    match cd.body {
        crate::types::NativeClassBody::RustType(kind) => {
            let class = crate::lang_item::lang_item_tokens(&cd.namespace_prefix, &cd.name);
            let doc = format!(
                " The state of a `{full_path}`, which only the runtime builds an instance around."
            );
            // A bare tag's payload is foreign, which every bare-tagged class
            // shares, so each class wraps it to convert as itself.
            let Some(spelling) = kind.spelling() else {
                return quote! {
                    #[doc = #doc]
                    pub struct #name_ident(pub std::sync::Arc<dyn bex_vm_types::BexRustData>);

                    /// A new instance around this state, as the engine lands it.
                    impl From<#name_ident> for OpValue {
                        fn from(state: #name_ident) -> Self {
                            OpValue::RustInstance {
                                class: #class,
                                payload: bex_vm_types::RustPayload::Foreign(state.0),
                            }
                        }
                    }

                    /// The state of an instance the runtime got back.
                    impl FromOpValue for #name_ident {
                        fn from_op_value(value: OpValue) -> Result<Self, AccessError> {
                            match value {
                                OpValue::RustInstance {
                                    class,
                                    payload: bex_vm_types::RustPayload::Foreign(state),
                                } if class == #class => Ok(Self(state)),
                                other => Err(AccessError::TypeMismatch {
                                    expected: #full_path,
                                    actual: other.describe(),
                                }),
                            }
                        }
                    }
                };
            };
            let spelling = format_ident!("{spelling}");
            // One impl per kind: two classes sharing a payload type would
            // collide here rather than land as each other.
            return quote! {
                #[doc = #doc]
                pub type #name_ident = bex_vm_types::payload::#spelling;

                /// A new instance around this state, as the engine lands it.
                impl From<#name_ident> for OpValue {
                    fn from(state: #name_ident) -> Self {
                        OpValue::RustInstance {
                            class: #class,
                            payload: bex_vm_types::RustPayload::#spelling(state),
                        }
                    }
                }

                /// The state of an instance the runtime got back.
                impl FromOpValue for #name_ident {
                    fn from_op_value(value: OpValue) -> Result<Self, AccessError> {
                        match value {
                            OpValue::RustInstance {
                                class,
                                payload: bex_vm_types::RustPayload::#spelling(state),
                            } if class == #class => Ok(state),
                            other => Err(AccessError::TypeMismatch {
                                expected: #full_path,
                                actual: other.describe(),
                            }),
                        }
                    }
                }
            };
        }
        crate::types::NativeClassBody::Fields(_) => {}
    }

    // A mixed class holds a tagged class, which has no external form: the
    // struct hands the engine the whole instance as an `OpValue` tree.
    if runtime_built.contains_key(&cd.name) {
        return emit_mixed_owned_struct(cd, &full_path, class_ns_map, paths, runtime_built);
    }

    // Struct definition
    let derives = if non_defaultable.contains(&full_path) {
        quote! { #[derive(Clone, Debug)] }
    } else {
        quote! { #[derive(Clone, Debug, Default)] }
    };

    // Struct fields
    let struct_fields: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            let rust_ty = owned_rust_type(&field.field_type, class_ns_map, paths);
            quote! { pub #field_ident: #rust_ty }
        })
        .collect();

    // AsBexExternalValue impl — indexmap entries
    let as_bex_entries: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_name_str = &field.name;
            let field_ident = rust_field_ident(&field.name);
            let conv = owned_to_external_expr(
                &quote! { self.#field_ident },
                &field.field_type,
                class_ns_map,
            );
            quote! { #field_name_str.to_string() => #conv }
        })
        .collect();

    // from_external — field extraction
    let from_external_fields: Vec<TokenStream> = cd
        .fields()
        .iter()
        .map(|field| {
            let field_ident = rust_field_ident(&field.name);
            let field_name_str = &field.name;
            let field_val = quote! {
                fields.swap_remove(#field_name_str).unwrap_or(BexExternalValue::Null)
            };
            let conv = external_to_typed_expr(&field_val, &field.field_type, class_ns_map, paths);
            quote! { #field_ident: (#conv)? }
        })
        .collect();

    let name_str = &cd.name;

    quote! {
        #[doc = #source_comment]
        #derives
        pub struct #name_ident {
            #(#struct_fields,)*
        }

        impl AsBexExternalValue for #name_ident {
            fn into_bex_external_value(self) -> BexExternalValue {
                BexExternalValue::Instance {
                    class_name: #full_path.to_string(),
                    type_args: vec![],
                    fields: indexmap::indexmap! {
                        #(#as_bex_entries,)*
                    },
                }
            }
        }

        impl #name_ident {
            /// The BAML class this value is an instance of, as the engine
            /// resolves it.
            pub const BAML_CLASS: &'static str = #full_path;

            pub fn from_external(__val: BexExternalValue) -> Result<Self, AccessError> {
                match __val {
                    BexExternalValue::Instance { mut fields, .. } => Ok(Self {
                        #(#from_external_fields,)*
                    }),
                    __other => Err(AccessError::TypeMismatch {
                        expected: #name_str,
                        actual: __other.type_name().to_string(),
                    }),
                }
            }
        }
    }
}

// ============================================================================
// Class traits
// ============================================================================

fn emit_class_traits(
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let traits: Vec<TokenStream> = tree
        .iter()
        .flat_map(|(ns_key, node)| {
            node.classes.iter().map(move |(class_name, methods)| {
                emit_one_class_trait(
                    ns_key,
                    // Top-level classes of a non-`baml` package (empty
                    // namespace, e.g. `ai.Context`) live in the module named
                    // after the package, which equals their `ns_key`.
                    if node.namespace.is_empty() {
                        ns_key
                    } else {
                        &node.namespace
                    },
                    class_name,
                    methods,
                    class_ns_map,
                    runtime_built,
                    paths,
                )
            })
        })
        .collect();

    quote! { #(#traits)* }
}

/// Returns the count of *function-level* generic type parameters for a builtin.
///
/// For IO class methods, the `NativeBuiltin.generics` list merges the enclosing
/// class's generics with the function's own generics.  Only the function-level
/// ones (those NOT contributed by the class) generate synthetic type-arg value
/// slots on the operand stack: class-level generics are part of the instance
/// type and are not threaded as extra stack args.
///
/// This must stay in lockstep with the compiler's
/// `synthetic_type_arg_count_for_sys_op`, which counts a function's own
/// `generic_params` — so a *static* method on a generic class receives no type
/// args at all today. See `baml.sap._new_parse_cache` for why such a
/// constructor has to be a free function for now.
///
/// For free functions (no receiver), every generic is function-level, so this
/// just returns `generics.len()`.
fn fn_only_generic_count(builtin: &NativeBuiltin) -> usize {
    builtin.generics.len()
}

/// Whether some method of a class is an entry in the platform's sys-op table
/// rather than an operation of its resource: only then does the class have a
/// trait for platforms to implement.
fn has_table_ops(methods: &[&NativeBuiltin]) -> bool {
    methods.iter().any(|m| resource_kind(m).is_none())
}

fn emit_one_class_trait(
    ns_key: &str,
    ns: &str,
    class_name: &str,
    methods: &[&NativeBuiltin],
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let trait_ident = class_trait_ident(ns_key, class_name);
    let dispatch_fn_ident = format_ident!("__dispatch_{}_{}", ns_key, class_name.to_lowercase());

    let source_comment = methods
        .first()
        .map(|m| format!("Generated from `{}`", m.source_file))
        .unwrap_or_default();

    // An operation on a resource is a method of its kind's trait, which the
    // payload carries; the rest are the platform's to implement here.
    let (resource_methods, table_methods): (Vec<&NativeBuiltin>, Vec<&NativeBuiltin>) =
        methods.iter().partition(|m| resource_kind(m).is_some());
    let resource_glues: Vec<TokenStream> = resource_methods
        .iter()
        .map(|m| emit_resource_glue(m, class_ns_map, runtime_built, paths))
        .collect();

    // Clean methods
    let clean_methods: Vec<TokenStream> = table_methods
        .iter()
        .map(|m| {
            let method_ident = format_ident!("{}", io_method_name(m));
            let ret_ty = clean_rust_type(&m.return_type, class_ns_map, paths);
            let owned = &paths.owned;
            let ns_ident = format_ident!("{}", ns);
            let class_ident = rust_class_type_ident(class_name);
            let Some(receiver) = &m.receiver else {
                return quote! {
                    compile_error!(concat!("missing receiver for method ", stringify!(#method_ident)));
                };
            };
            let receiver_param = if receiver_is_extracted(receiver) {
                let receiver_param_ident = format_ident!("{}", class_name.to_lowercase());
                let receiver_ty = quote! { #owned::#ns_ident::#class_ident };
                Some(quote! { #receiver_param_ident: #receiver_ty,})
            } else {
                None
            };

            let extra_params: Vec<TokenStream> = m
                .params
                .iter()
                .map(|p| {
                    let p_ident = format_ident!("{}", p.name);
                    let p_ty = clean_param_type(&p.ty, class_ns_map, paths);
                    quote! { #p_ident: #p_ty }
                })
                .collect();

            // Synthetic type-arg params appended after value params.
            // Only function-level generics (those NOT from the enclosing
            // class) generate type-arg slots — class-level generics are
            // part of the instance type and are not threaded as stack args.
            let fn_type_arg_count = fn_only_generic_count(m);
            let type_arg_params: Vec<TokenStream> = (0..fn_type_arg_count)
                .map(|i| {
                    let p_ident = format_ident!("type_arg_{}", i);
                    quote! { #p_ident: baml_type::RuntimeTy<baml_type::TaggedTypeName> }
                })
                .collect();

            quote! {
                fn #method_ident(
                    &self,
                    heap: &std::sync::Arc<BexHeap>,
                    call_id: CallId,
                    #receiver_param
                    #(#extra_params,)*
                    #(#type_arg_params,)*
                    ctx: &SysOpContext,
                ) -> SysOpOutput<#ret_ty>;
            }
        })
        .collect();

    // Glue methods
    let glue_methods: Vec<TokenStream> = table_methods
        .iter()
        .map(|m| emit_glue_method(m, ns, class_name, class_ns_map, runtime_built, paths))
        .collect();

    // Dispatch method — match arms. The key is the bare method name, so it
    // must be INJECTIVE within the class node: the router strips the class
    // segment before dispatching here, and two builtins sharing a method
    // name (an inherent method plus an implements-block one, or two blocks)
    // would silently first-arm-win. No such pair exists in the stdlib;
    // enforce it instead of relying on that.
    {
        let mut seen = std::collections::BTreeMap::new();
        for m in methods {
            if let Some(prev) = seen.insert(io_class_dispatch_key(m), &m.path) {
                panic!(
                    "sys-op dispatch key `{}` is claimed by both `{prev}` and `{}`; \
                     the class dispatcher matches the bare method name, so the two \
                     cannot coexist on one class",
                    io_class_dispatch_key(m),
                    m.path,
                );
            }
        }
    }
    let dispatch_arms: Vec<TokenStream> = methods
        .iter()
        .map(|m| {
            let method_name_str = io_class_dispatch_key(m);
            let glue_ident = format_ident!("__glue_{}", m.fn_name);
            if resource_kind(m).is_some() {
                quote! { #method_name_str => Some(#glue_ident(heap, permit, args)) }
            } else {
                quote! {
                    #method_name_str => Some(self.#glue_ident(heap, permit, args, ctx, call_id))
                }
            }
        })
        .collect();

    if table_methods.is_empty() {
        // Every method is a resource operation: nothing for a platform to
        // implement, so the class routes through a free function.
        return quote! {
            #(#resource_glues)*

            #[doc = #source_comment]
            fn #dispatch_fn_ident<'a>(
                method: &str,
                heap: &std::sync::Arc<BexHeap>,
                permit: PermitProof<'a>,
                args: Vec<BexValue<'a>>,
            ) -> Option<SysOpResult> {
                match method {
                    #(#dispatch_arms,)*
                    _ => None,
                }
            }
        };
    }

    quote! {
        #(#resource_glues)*

        #[doc = #source_comment]
        pub trait #trait_ident {
            #(#clean_methods)*

            #(#glue_methods)*

            fn #dispatch_fn_ident<'a>(
                &self,
                method: &str,
                heap: &std::sync::Arc<BexHeap>,
                permit: PermitProof<'a>,
                args: Vec<BexValue<'a>>,
                ctx: &SysOpContext,
                call_id: CallId,
            ) -> Option<SysOpResult> {
                match method {
                    #(#dispatch_arms,)*
                    _ => None,
                }
            }
        }
    }
}

fn emit_glue_method(
    builtin: &NativeBuiltin,
    ns: &str,
    class_name: &str,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let glue_ident = format_ident!("__glue_{}", builtin.fn_name);
    let Some(receiver) = &builtin.receiver else {
        return quote! {
            compile_error!(concat!("missing receiver for glue method ", stringify!(#glue_ident)));
        };
    };
    let variant_ident = format_ident!("{}", builtin.sys_op_variant_name());
    let clean_method_ident = format_ident!("{}", io_method_name(builtin));

    let view = &paths.view;
    let ns_ident = format_ident!("{}", ns);
    let class_ident = rust_class_type_ident(class_name);

    // Arg extraction lets
    let arg_self = if !consumes_self_slot(receiver) {
        None
    } else if receiver_is_extracted(receiver) {
        Some(quote! { let __arg_self = __args.next().unwrap(); })
    } else {
        // Fieldless marker receiver: consume the `self` slot but discard it —
        // the clean method takes no receiver and there is no `view::` struct.
        Some(quote! { let _ = __args.next().unwrap(); })
    };

    let arg_idents: Vec<syn::Ident> = (0..builtin.params.len())
        .map(|i| format_ident!("__arg{}", i))
        .collect();
    let arg_lets: Vec<TokenStream> = arg_idents
        .iter()
        .map(|id| quote! { let #id = __args.next().unwrap(); })
        .collect();

    // Synthetic type-arg slots: appended after all value args by the compiler.
    // Only function-level generics generate these slots; class-level generics
    // (from the enclosing class definition) do not.
    let fn_type_arg_count = fn_only_generic_count(builtin);
    let type_arg_idents: Vec<syn::Ident> = (0..fn_type_arg_count)
        .map(|i| format_ident!("__type_arg{}", i))
        .collect();
    let type_arg_lets: Vec<TokenStream> = type_arg_idents
        .iter()
        .map(|id| quote! { let #id = __args.next().unwrap(); })
        .collect();

    let receiver_extraction = if receiver_is_extracted(receiver) {
        Some(quote! {
            let __receiver = __arg_self
                .as_builtin_class::<#view::#ns_ident::#class_ident>(heap.as_ref(), permit)?
                .into_owned(heap.as_ref(), permit)?;
        })
    } else {
        None
    };

    // Extraction inside gc protection
    let param_extractions: Vec<TokenStream> = builtin
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let arg_id = &arg_idents[i];
            let param_ident = format_ident!("__{}", p.name);
            let extract = tagged_arg_expr(arg_id, &p.ty, runtime_built, &builtin.path)
                .unwrap_or_else(|| glue_extract_expr(arg_id, &p.ty, class_ns_map, false, paths));
            quote! { let #param_ident = #extract; }
        })
        .collect();

    // Extract synthetic type-arg slots as baml_type::RuntimeTy.
    let type_arg_extractions: Vec<TokenStream> = type_arg_idents
        .iter()
        .enumerate()
        .map(|(i, raw_id)| {
            let extracted_ident = format_ident!("__type_arg_val{}", i);
            quote! { let #extracted_ident = #raw_id.as_baml_type_owned(heap.as_ref(), permit)?; }
        })
        .collect();
    let type_arg_val_idents: Vec<syn::Ident> = (0..fn_type_arg_count)
        .map(|i| format_ident!("__type_arg_val{}", i))
        .collect();

    // Tuple elements for Ok return
    let receiver_ident = if receiver_is_extracted(receiver) {
        Some(quote! { __receiver, })
    } else {
        None
    };
    let tuple_idents: Vec<syn::Ident> = builtin
        .params
        .iter()
        .map(|p| format_ident!("__{}", p.name))
        .collect();

    // Call args for clean method
    let call_param_idents: Vec<syn::Ident> = builtin
        .params
        .iter()
        .map(|p| format_ident!("__{}", p.name))
        .collect();

    // Clean method type-arg call params (positional: type_arg_0, type_arg_1, ...)
    let clean_type_arg_call_idents: Vec<syn::Ident> = (0..fn_type_arg_count)
        .map(|i| format_ident!("type_arg_{}", i))
        .collect();

    // Bind extracted type-arg vals to the clean param names inside the match arm.
    let type_arg_bind_stmts: Vec<TokenStream> = type_arg_val_idents
        .iter()
        .zip(clean_type_arg_call_idents.iter())
        .map(|(val_id, param_id)| quote! { let #param_id = #val_id; })
        .collect();

    let call_expr = quote! {
        self.#clean_method_ident(heap, call_id, #receiver_ident #(#call_param_idents,)* #(#clean_type_arg_call_idents,)* ctx)
    };
    // Use the shared helper so a class method returning a class array
    // (`Vec<owned::ns::Class>`) is converted via `into_result_mapped` — the same
    // path free functions use — instead of an unconditional `into_result`
    // (which requires an `AsBexExternalValue` impl that `Vec<ClassName>` lacks).
    let into_result = emit_into_result_call(
        &builtin.return_type,
        &variant_ident,
        &call_expr,
        class_ns_map,
        runtime_built,
        paths,
    );

    quote! {
        fn #glue_ident<'a>(
            &self,
            heap: &std::sync::Arc<BexHeap>,
            permit: PermitProof<'a>,
            args: Vec<BexValue<'a>>,
            ctx: &SysOpContext,
            call_id: CallId,
        ) -> SysOpResult {
            let mut __args = args.into_iter();
            #arg_self
            #(#arg_lets)*
            // Synthetic type-arg slots (appended by lower_call for generic IO functions).
            #(#type_arg_lets)*

            let __extraction = (|| {
                #receiver_extraction
                #(#param_extractions)*
                #(#type_arg_extractions)*
                Ok::<_, __GlueError>((#receiver_ident #(#tuple_idents,)* #(#type_arg_val_idents),*))
            })();

            match __extraction {
                Ok((#receiver_ident #(#tuple_idents,)* #(#type_arg_val_idents),*)) => {
                    #(#type_arg_bind_stmts)*
                    #into_result
                }
                Err(e) => SysOpResult::Ready(Err(e.into_op_error(SysOp::#variant_ident))),
            }
        }
    }
}

/// The glue's reading of the argument `arg` when `ty` is a tagged class (or an
/// optional one): the instance's state. `None` for any other type. A class
/// that merely holds a tagged one has no argument form yet.
fn tagged_arg_expr(
    arg: &syn::Ident,
    ty: &BamlType,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    path: &str,
) -> Option<TokenStream> {
    let state = |name: &str| {
        let kind = tagged_kind(runtime_built[name]).unwrap_or_else(|| {
            panic!(
                "`{path}`: an operation cannot take `{name}`, a bare `@@rust_type` class or a \
                 class holding a `@@rust_type` instance, yet"
            )
        });
        let spelling = format_ident!("{}", resource_spelling(kind));
        quote! {
            match #arg.as_rust_payload(heap.as_ref(), permit)? {
                bex_vm_types::RustPayload::#spelling(state) => state,
                __other => {
                    return Err(__GlueError::Internal(
                        bex_vm_types::errors::VmInternalError::RustPayloadMismatch {
                            class: #name,
                            expected: baml_base::RustPayloadKind::#spelling,
                            got: __other.kind(),
                        },
                    ));
                }
            }
        }
    };
    match ty {
        BamlType::Named(name) if runtime_built.contains_key(name.as_str()) => Some(state(name)),
        BamlType::Optional(inner) => match inner.as_ref() {
            BamlType::Named(name) if runtime_built.contains_key(name.as_str()) => {
                let state = state(name);
                Some(quote! {
                    if #arg.is_null() { None } else { Some(#state) }
                })
            }
            _ => None,
        },
        _ => None,
    }
}

/// The glue's conversion of the argument `arg` into the resource vocabulary's
/// form of `ty` (see [`ResourceVocab`]): a union into its enum, a plain data
/// class into the struct that mirrors it, anything else as any sys-op takes it.
fn resource_extract_expr(
    arg: &syn::Ident,
    ty: &BamlType,
    named: &dyn Fn() -> syn::Ident,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
    path: &str,
) -> TokenStream {
    if let Some(state) = tagged_arg_expr(arg, ty, runtime_built, path) {
        return state;
    }
    assert!(
        !mentions_runtime_built_ty(ty, runtime_built),
        "`{path}`: a resource operation cannot take `{ty:?}` yet"
    );
    let plain_view = |name: &str| {
        let ns = class_ns_map.get(name).unwrap_or_else(|| {
            panic!(
                "`{path}`: the plain class `{name}` is in no sys-op namespace, so it has no view"
            )
        });
        let view = &paths.view;
        let ns_ident = format_ident!("{ns}");
        let name_ident = rust_class_type_ident(name);
        quote! { #view::#ns_ident::#name_ident }
    };
    match ty {
        BamlType::Union(members) => {
            let ident = named();
            let expected = ident.to_string();
            if string_choices(members).is_some() {
                return quote! {{
                    let __choice = #arg.as_string(heap.as_ref(), permit)?;
                    bex_vm_types::resource::#ident::from_spelling(__choice.as_str())
                        .ok_or_else(|| AccessError::TypeMismatch {
                            expected: #expected,
                            actual: __choice.to_string(),
                        })?
                }};
            }
            // Members are tried in order; the VM admitted the argument to the
            // union, so one of them holds.
            let arms: Vec<TokenStream> = members
                .iter()
                .map(|member| {
                    let variant = union_variant(member, path);
                    match member {
                        BamlType::Null => quote! {
                            if #arg.is_null() {
                                bex_vm_types::resource::#ident::#variant
                            }
                        },
                        BamlType::Bool => quote! {
                            if let Ok(__member) = #arg.as_bool() {
                                bex_vm_types::resource::#ident::#variant(__member)
                            }
                        },
                        BamlType::Int => quote! {
                            if let Ok(__member) = #arg.as_int() {
                                bex_vm_types::resource::#ident::#variant(__member)
                            }
                        },
                        BamlType::StringLiteral(choice) => quote! {
                            if #arg
                                .as_string(heap.as_ref(), permit)
                                .is_ok_and(|__member| __member.as_str() == #choice)
                            {
                                bex_vm_types::resource::#ident::#variant
                            }
                        },
                        BamlType::Enum(enm) => {
                            let enum_ident = resource_enum_ident(enm);
                            let enum_path = &enm.path;
                            quote! {
                                if let Ok(__member) = #arg.as_variant_name(heap.as_ref(), permit) {
                                    bex_vm_types::resource::#ident::#variant(
                                        bex_vm_types::resource::#enum_ident::from_name(&__member)
                                            .ok_or_else(|| AccessError::TypeMismatch {
                                                expected: #enum_path,
                                                actual: __member,
                                            })?,
                                    )
                                }
                            }
                        }
                        BamlType::List(_) => {
                            let conv = external_to_typed_expr(
                                &quote! { __member },
                                member,
                                class_ns_map,
                                paths,
                            );
                            quote! {
                                if let Ok(__member @ BexExternalValue::Array { .. }) =
                                    #arg.as_owned_but_very_slow(heap.as_ref(), permit)
                                {
                                    bex_vm_types::resource::#ident::#variant({
                                        let __converted: Result<_, AccessError> = #conv;
                                        __converted?
                                    })
                                }
                            }
                        }
                        BamlType::String => quote! {
                            if let Ok(__member) = #arg.as_string(heap.as_ref(), permit) {
                                bex_vm_types::resource::#ident::#variant(__member.to_string())
                            }
                        },
                        BamlType::Uint8Array => quote! {
                            if let Ok(__member) = #arg.as_uint8array(heap.as_ref(), permit) {
                                bex_vm_types::resource::#ident::#variant(__member)
                            }
                        },
                        BamlType::Named(name) if class_ns_map.contains_key(name.as_str()) => {
                            let view = plain_view(name);
                            quote! {
                                if let Ok(__member) = #arg.as_builtin_class::<#view>(heap.as_ref(), permit) {
                                    bex_vm_types::resource::#ident::#variant(
                                        __member.into_owned(heap.as_ref(), permit)?.into(),
                                    )
                                }
                            }
                        }
                        _ => panic!("`{path}`: the union member `{member:?}` has no glue form yet"),
                    }
                })
                .collect();
            quote! {
                #(#arms else)* {
                    return Err(AccessError::TypeMismatch {
                        expected: #expected,
                        actual: #arg.type_name(),
                    }
                    .into());
                }
            }
        }
        BamlType::Enum(enm) => {
            let enum_ident = resource_enum_ident(enm);
            let enum_path = &enm.path;
            quote! {{
                let __name = #arg.as_variant_name(heap.as_ref(), permit)?;
                bex_vm_types::resource::#enum_ident::from_name(&__name).ok_or_else(|| {
                    AccessError::TypeMismatch { expected: #enum_path, actual: __name }
                })?
            }}
        }
        BamlType::Named(name) if class_ns_map.contains_key(name.as_str()) => {
            let view = plain_view(name);
            quote! {
                #arg.as_builtin_class::<#view>(heap.as_ref(), permit)?
                    .into_owned(heap.as_ref(), permit)?
                    .into()
            }
        }
        _ => glue_extract_expr(arg, ty, class_ns_map, false, paths),
    }
}

/// The glue of an operation on a resource: read the receiver's payload, call
/// its kind's trait, and settle as the sys-op. A free function, since the
/// platform's sys-op table has no part in it.
fn emit_resource_glue(
    builtin: &NativeBuiltin,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let kind = resource_kind(builtin)
        .unwrap_or_else(|| unreachable!("`{}` is a resource operation", builtin.path));
    let glue_ident = format_ident!("__glue_{}", builtin.fn_name);
    let variant_ident = format_ident!("{}", builtin.sys_op_variant_name());
    let method_ident = format_ident!("{}", io_method_name(builtin));
    let trait_ident = resource_trait_ident(kind);
    let spelling = format_ident!("{}", resource_spelling(kind));
    let class = receiver_class_path(builtin);

    let arg_idents: Vec<syn::Ident> = (0..builtin.params.len())
        .map(|i| format_ident!("__arg{}", i))
        .collect();
    let param_idents: Vec<syn::Ident> = builtin
        .params
        .iter()
        .map(|p| format_ident!("__{}", p.name))
        .collect();
    let param_extractions: Vec<TokenStream> = builtin
        .params
        .iter()
        .zip(&arg_idents)
        .zip(&param_idents)
        .map(|((param, arg), ident)| {
            let extract = resource_extract_expr(
                arg,
                &param.ty,
                &|| resource_union_ident(kind, builtin, &param.name),
                class_ns_map,
                runtime_built,
                paths,
                &builtin.path,
            );
            quote! { let #ident = #extract; }
        })
        .collect();

    let call_expr = quote! {
        SysOpOutput::from(bex_vm_types::resource::#trait_ident::#method_ident(
            __receiver #(, #param_idents)*
        ))
    };
    let owned = &paths.owned;
    let plain_owned = |name: &str| {
        let ns_ident = format_ident!("{}", class_ns_map[name]);
        let name_ident = rust_class_type_ident(name);
        quote! { #owned::#ns_ident::#name_ident }
    };
    // A plain data class comes back as the struct that mirrors it, which
    // the glue turns into the owned class it stands for; a union comes back
    // as its enum, whose member is the value.
    let into_result = match &builtin.return_type {
        BamlType::Union(members) if string_choices(members).is_none() => {
            let ident = resource_union_ident(kind, builtin, "output");
            let arms: Vec<TokenStream> = members
                .iter()
                .map(|member| {
                    let variant = union_variant(member, &builtin.path);
                    let value = match member {
                        BamlType::String => quote! { BexExternalValue::String(__member.into()) },
                        BamlType::Uint8Array => quote! { BexExternalValue::Uint8Array(__member) },
                        BamlType::Named(name)
                            if class_ns_map.contains_key(name.as_str())
                                && !runtime_built.contains_key(name.as_str()) =>
                        {
                            let owned = plain_owned(name);
                            quote! {
                                AsBexExternalValue::into_bex_external_value(#owned::from(__member))
                            }
                        }
                        _ => panic!(
                            "`{}`: the union member `{member:?}` has no result form yet",
                            builtin.path
                        ),
                    };
                    quote! { bex_vm_types::resource::#ident::#variant(__member) => #value }
                })
                .collect();
            quote! {
                #call_expr.into_result_mapped(SysOp::#variant_ident, |v| match v {
                    #(#arms,)*
                })
            }
        }
        BamlType::Named(name)
            if class_ns_map.contains_key(name.as_str())
                && !runtime_built.contains_key(name.as_str()) =>
        {
            let owned = plain_owned(name);
            quote! {
                #call_expr.into_result_mapped(SysOp::#variant_ident, |v| {
                    AsBexExternalValue::into_bex_external_value(#owned::from(v))
                })
            }
        }
        _ => emit_into_result_call(
            &builtin.return_type,
            &variant_ident,
            &call_expr,
            class_ns_map,
            runtime_built,
            paths,
        ),
    };

    quote! {
        fn #glue_ident<'a>(
            heap: &std::sync::Arc<BexHeap>,
            permit: PermitProof<'a>,
            args: Vec<BexValue<'a>>,
        ) -> SysOpResult {
            let mut __args = args.into_iter();
            let __arg_self = __args.next().unwrap();
            #(let #arg_idents = __args.next().unwrap();)*

            let __extraction = (|| {
                let __receiver = match __arg_self.as_rust_payload(heap.as_ref(), permit)? {
                    bex_vm_types::RustPayload::#spelling(resource) => resource,
                    __other => {
                        return Err(__GlueError::Internal(
                            bex_vm_types::errors::VmInternalError::RustPayloadMismatch {
                                class: #class,
                                expected: baml_base::RustPayloadKind::#spelling,
                                got: __other.kind(),
                            },
                        ));
                    }
                };
                #(#param_extractions)*
                Ok::<_, __GlueError>((__receiver #(, #param_idents)*))
            })();

            match __extraction {
                Ok((__receiver #(, #param_idents)*)) => #into_result,
                Err(e) => SysOpResult::Ready(Err(e.into_op_error(SysOp::#variant_ident))),
            }
        }
    }
}

// ============================================================================
// Namespace traits
// ============================================================================

fn emit_namespace_traits(
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let traits: Vec<TokenStream> = tree
        .iter()
        .map(|(ns_key, node)| {
            emit_one_namespace_trait(ns_key, node, class_ns_map, runtime_built, paths)
        })
        .collect();

    quote! { #(#traits)* }
}

fn emit_one_namespace_trait(
    ns_key: &str,
    node: &IoNamespaceNode,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let trait_ident = ns_trait_ident(ns_key);
    let dispatch_fn_ident = format_ident!("__dispatch_{}", ns_key);

    // Supertraits: the class traits in this namespace, which a class whose
    // every method is a resource operation does not have.
    let class_trait_idents: Vec<syn::Ident> = node
        .classes
        .iter()
        .filter(|(_, methods)| has_table_ops(methods))
        .map(|(cn, _)| class_trait_ident(ns_key, cn))
        .collect();

    let supertrait_bound = if class_trait_idents.is_empty() {
        quote! {}
    } else {
        quote! { : #(#class_trait_idents)+* }
    };

    // Clean methods for free functions
    let free_fn_clean: Vec<TokenStream> = node
        .free_fns
        .iter()
        .map(|f| {
            let fn_ident = format_ident!("{}", io_method_name(f));
            let ret_ty = clean_rust_type(&f.return_type, class_ns_map, paths);

            let extra_params: Vec<TokenStream> = f
                .params
                .iter()
                .map(|p| {
                    let p_ident = format_ident!("{}", p.name);
                    let p_ty = clean_param_type(&p.ty, class_ns_map, paths);
                    quote! { #p_ident: #p_ty }
                })
                .collect();

            // Synthetic type-arg params appended after value params.
            let type_arg_params: Vec<TokenStream> = f
                .generics
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    let p_ident = format_ident!("type_arg_{}", i);
                    quote! { #p_ident: baml_type::RuntimeTy<baml_type::TaggedTypeName> }
                })
                .collect();

            quote! {
                fn #fn_ident(
                    &self,
                    heap: &std::sync::Arc<BexHeap>,
                    call_id: CallId,
                    #(#extra_params,)*
                    #(#type_arg_params,)*
                    ctx: &SysOpContext,
                ) -> SysOpOutput<#ret_ty>;
            }
        })
        .collect();

    // Glue methods for free functions
    let free_fn_glues: Vec<TokenStream> = node
        .free_fns
        .iter()
        .map(|f| emit_free_fn_glue(f, &trait_ident, class_ns_map, runtime_built, paths))
        .collect();

    // Dispatch method body
    let dispatch_body = if node.classes.is_empty() {
        // Only free functions — match directly
        let arms: Vec<TokenStream> = node
            .free_fns
            .iter()
            .map(|f| {
                let fn_name_str = io_method_name(f);
                let glue_ident = format_ident!("__glue_{}", f.fn_name);
                quote! { #fn_name_str => Some(self.#glue_ident(heap, permit, args, ctx, call_id)) }
            })
            .collect();

        quote! {
            match rest {
                #(#arms,)*
                _ => None,
            }
        }
    } else {
        // Mix of classes and free functions. A class's methods route by
        // stripping the class-segment prefix (with its trailing dot): the
        // bare class name for direct methods, `{Iface}$for${Class}` for
        // implements-block methods — the latter may itself be DOTTED
        // (`baml.io.Read$for$File`), so a `split_once('.')` peel can never
        // match it and prefix-stripping is the one correct route. Longer
        // segments strip first so a segment that extends another
        // dot-for-dot cannot be shadowed.
        let mut segment_routes: Vec<(String, &str)> = Vec::new();
        for (cn, methods) in &node.classes {
            let segments: BTreeSet<&str> = methods.iter().map(|m| io_class_segment(m)).collect();
            for seg in segments {
                segment_routes.push((format!("{seg}."), cn.as_str()));
            }
        }
        sort_segment_routes(&mut segment_routes);
        let class_routes: Vec<TokenStream> = segment_routes
            .iter()
            .map(|(prefix, cn)| {
                let dispatch = format_ident!("__dispatch_{}_{}", ns_key, cn.to_lowercase());
                if has_table_ops(&node.classes[*cn]) {
                    quote! {
                        if let Some(method) = rest.strip_prefix(#prefix) {
                            return self.#dispatch(method, heap, permit, args, ctx, call_id);
                        }
                    }
                } else {
                    quote! {
                        if let Some(method) = rest.strip_prefix(#prefix) {
                            return #dispatch(method, heap, permit, args);
                        }
                    }
                }
            })
            .collect();

        let free_fn_arms: Vec<TokenStream> = node
            .free_fns
            .iter()
            .map(|f| {
                let fn_name_str = io_method_name(f);
                let glue_ident = format_ident!("__glue_{}", f.fn_name);
                quote! { #fn_name_str => Some(self.#glue_ident(heap, permit, args, ctx, call_id)) }
            })
            .collect();

        quote! {
            #(#class_routes)*
            match rest {
                #(#free_fn_arms,)*
                _ => None,
            }
        }
    };

    quote! {
        pub trait #trait_ident #supertrait_bound {
            #(#free_fn_clean)*

            #(#free_fn_glues)*

            fn #dispatch_fn_ident<'a>(
                &self,
                rest: &str,
                heap: &std::sync::Arc<BexHeap>,
                permit: PermitProof<'a>,
                args: Vec<BexValue<'a>>,
                ctx: &SysOpContext,
                call_id: CallId,
            ) -> Option<SysOpResult> {
                #dispatch_body
            }
        }
    }
}

/// Generate the `.into_result(...)` call for a given return type.
///
/// - Scalar types implementing `AsBexExternalValue` use `.into_result(op)`.
/// - `List(Named(...))` uses `.into_result_mapped(op, |v| ...)` because
///   `Vec<ClassName>` does not implement `AsBexExternalValue` (orphan rules
///   prevent it in the generated crate).
fn emit_into_result_call(
    return_type: &BamlType,
    variant_ident: &syn::Ident,
    call_expr: &TokenStream,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    // A new instance of a tagged class: the glue builds it around the state
    // the operation returns. A mixed class's is the tree its owned struct
    // builds.
    if let BamlType::Named(name) = return_type
        && let Some(cd) = runtime_built.get(name.as_str())
    {
        let owned = &paths.owned;
        let ns_ident = format_ident!("{}", class_ns_map[name.as_str()]);
        let name_ident = rust_class_type_ident(name);
        // A tagged class's payload converts itself.
        let into_op_value = if is_tagged(cd) {
            quote! { std::convert::identity }
        } else {
            quote! { #owned::#ns_ident::#name_ident::into_op_value }
        };
        return quote! {
            #call_expr.into_result_mapped(SysOp::#variant_ident, #into_op_value)
        };
    }
    assert!(
        !mentions_runtime_built_ty(return_type, runtime_built),
        "a sys-op result holds a `@@rust_type` instance below its top level: `{return_type:?}`"
    );
    if let BamlType::List(inner) = return_type {
        if let BamlType::Named(name) = inner.as_ref() {
            if let Some(ns) = class_ns_map.get(name.as_str()) {
                let owned = &paths.owned;
                let ns_ident = format_ident!("{}", ns);
                let name_ident = rust_class_type_ident(name);
                return quote! {
                    #call_expr
                        .into_result_mapped(SysOp::#variant_ident, |v| {
                            BexExternalValue::Array {
                                // The owned class states the class it is an
                                // instance of; an owned class is never generic.
                                element_type: baml_type::RealizedTy::Class(
                                    baml_type::WireHead::Static(baml_type::TypeName::from_dotted_path(
                                        <#owned::#ns_ident::#name_ident>::BAML_CLASS,
                                    )),
                                    Box::new([]),
                                ),
                                items: v.into_iter()
                                    .map(|item| <#owned::#ns_ident::#name_ident as AsBexExternalValue>::into_bex_external_value(item))
                                    .collect(),
                            }
                        })
                };
            }
        }
    }
    quote! {
        #call_expr.into_result(SysOp::#variant_ident)
    }
}

fn emit_free_fn_glue(
    builtin: &NativeBuiltin,
    ns_trait_ident: &syn::Ident,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let glue_ident = format_ident!("__glue_{}", builtin.fn_name);
    let variant_ident = format_ident!("{}", builtin.sys_op_variant_name());
    let clean_ident = format_ident!("{}", io_method_name(builtin));

    // Synthetic type-arg slots (appended after value args by the compiler).
    let type_arg_idents: Vec<syn::Ident> = (0..builtin.generics.len())
        .map(|i| format_ident!("__type_arg{}", i))
        .collect();
    let type_arg_lets: Vec<TokenStream> = type_arg_idents
        .iter()
        .map(|id| quote! { let #id = __args.next().unwrap(); })
        .collect();
    let type_arg_extractions: Vec<TokenStream> = type_arg_idents
        .iter()
        .enumerate()
        .map(|(i, raw_id)| {
            let extracted_ident = format_ident!("__type_arg_val{}", i);
            quote! { let #extracted_ident = #raw_id.as_baml_type_owned(heap.as_ref(), permit)?; }
        })
        .collect();
    let type_arg_val_idents: Vec<syn::Ident> = (0..builtin.generics.len())
        .map(|i| format_ident!("__type_arg_val{}", i))
        .collect();
    // Named params as passed to clean method: type_arg_0, type_arg_1, ...
    let clean_type_arg_params: Vec<syn::Ident> = (0..builtin.generics.len())
        .map(|i| format_ident!("type_arg_{}", i))
        .collect();
    let type_arg_bind_stmts: Vec<TokenStream> = type_arg_val_idents
        .iter()
        .zip(clean_type_arg_params.iter())
        .map(|(val_id, param_id)| quote! { let #param_id = #val_id; })
        .collect();

    if builtin.params.is_empty() && builtin.generics.is_empty() {
        let call_expr = quote! {
            #ns_trait_ident::#clean_ident(self, heap, call_id, ctx)
        };
        let into_result = emit_into_result_call(
            &builtin.return_type,
            &variant_ident,
            &call_expr,
            class_ns_map,
            runtime_built,
            paths,
        );
        return quote! {
            fn #glue_ident<'a>(
                &self,
                heap: &std::sync::Arc<BexHeap>,
                _permit: PermitProof<'a>,
                args: Vec<BexValue<'a>>,
                ctx: &SysOpContext,
                call_id: CallId,
            ) -> SysOpResult {
                #into_result
            }
        };
    }

    let arg_idents: Vec<syn::Ident> = (0..builtin.params.len())
        .map(|i| format_ident!("__arg{}", i))
        .collect();
    let arg_lets: Vec<TokenStream> = arg_idents
        .iter()
        .map(|id| quote! { let #id = __args.next().unwrap(); })
        .collect();

    let param_extractions: Vec<TokenStream> = builtin
        .params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let arg_id = &arg_idents[i];
            let param_ident = format_ident!("__{}", p.name);
            let extract = tagged_arg_expr(arg_id, &p.ty, runtime_built, &builtin.path)
                .unwrap_or_else(|| glue_extract_expr(arg_id, &p.ty, class_ns_map, false, paths));
            quote! { let #param_ident = #extract; }
        })
        .collect();

    let param_idents: Vec<syn::Ident> = builtin
        .params
        .iter()
        .map(|p| format_ident!("__{}", p.name))
        .collect();

    // Build ok_pattern and extraction_return accounting for type args.
    let all_extracted_idents: Vec<syn::Ident> = param_idents
        .iter()
        .chain(type_arg_val_idents.iter())
        .cloned()
        .collect();

    let ok_pattern = if all_extracted_idents.len() == 1 {
        let id = &all_extracted_idents[0];
        quote! { #id }
    } else {
        quote! { (#(#all_extracted_idents),*) }
    };

    let extraction_return = if all_extracted_idents.len() == 1 {
        let id = &all_extracted_idents[0];
        quote! { Ok::<_, __GlueError>(#id) }
    } else {
        quote! { Ok::<_, __GlueError>((#(#all_extracted_idents),*)) }
    };

    let call_expr = quote! {
        #ns_trait_ident::#clean_ident(self, heap, call_id, #(#param_idents,)* #(#clean_type_arg_params,)* ctx)
    };
    let into_result = emit_into_result_call(
        &builtin.return_type,
        &variant_ident,
        &call_expr,
        class_ns_map,
        runtime_built,
        paths,
    );

    quote! {
        fn #glue_ident<'a>(
            &self,
            heap: &std::sync::Arc<BexHeap>,
            permit: PermitProof<'a>,
            args: Vec<BexValue<'a>>,
            ctx: &SysOpContext,
            call_id: CallId,
        ) -> SysOpResult {
            let mut __args = args.into_iter();
            #(#arg_lets)*
            // Synthetic type-arg slots (appended by lower_call for generic IO functions).
            #(#type_arg_lets)*

            let __extraction = (|| {
                #(#param_extractions)*
                #(#type_arg_extractions)*
                #extraction_return
            })();

            match __extraction {
                Ok(#ok_pattern) => {
                    #(#type_arg_bind_stmts)*
                    #into_result
                }
                Err(e) => SysOpResult::Ready(Err(e.into_op_error(SysOp::#variant_ident))),
            }
        }
    }
}

// ============================================================================
// Root trait
// ============================================================================

/// Emit the root trait composing every namespace trait, with a
/// package-then-namespace router.
///
/// The trait keeps the name `IoPackageBaml` (it is implemented by every host
/// sys-op provider) even though it now also carries sys-ops declared in other
/// stdlib packages — `ai.internal.*` today.
fn emit_root_trait(tree: &BTreeMap<String, IoNamespaceNode>) -> TokenStream {
    let ns_trait_idents: Vec<syn::Ident> = tree.keys().map(|ns| ns_trait_ident(ns)).collect();

    // Group namespaces by package so the router matches `{package}.{ns}.{rest}`.
    let mut by_package: BTreeMap<&str, Vec<(&str, syn::Ident)>> = BTreeMap::new();
    for (ns_key, node) in tree {
        by_package.entry(node.package.as_str()).or_default().push((
            node.namespace.as_str(),
            format_ident!("__dispatch_{}", ns_key),
        ));
    }

    // The root router peels ONE dot-segment as the namespace before falling
    // back to the package-root dispatcher, so an empty-namespace class whose
    // segment is DOTTED (a relatively-written cross-namespace interface,
    // `implements io.Read` → segment `io.Read$for$X`) would misroute into a
    // same-named sibling namespace. The stdlib writes such targets
    // absolutely (`root.io.Read`, keyed `baml.io.Read`); enforce the convention instead of
    // relying on it.
    for node in tree.values() {
        if !node.namespace.is_empty() {
            continue;
        }
        for methods in node.classes.values() {
            for m in methods {
                let segment = io_class_segment(m);
                if let Some((first, _)) = segment.split_once('.')
                    && tree
                        .values()
                        .any(|n| n.package == node.package && n.namespace == first)
                {
                    panic!(
                        "package-top-level class segment `{segment}` (from `{}`) starts \
                         with sibling namespace `{first}`; the root router would peel \
                         `{first}.` off it and misroute — write the interface target \
                         absolutely (`root.{first}.…`)",
                        m.path,
                    );
                }
            }
        }
    }
    let package_arms: Vec<TokenStream> = by_package
        .iter()
        .map(|(package, namespaces)| {
            let ns_arms: Vec<TokenStream> = namespaces
                .iter()
                .filter(|(ns_str, _)| !ns_str.is_empty())
                .map(|(ns_str, dispatch_fn_ident)| {
                    quote! {
                        Some((#ns_str, rest)) => self.#dispatch_fn_ident(rest, heap, permit, args, ctx, call_id)
                    }
                })
                .collect();
            // A package's top-level classes (empty namespace, e.g.
            // `ai.OutputFormat._render`) have no namespace segment to
            // consume: route the full `{Class}.{method}` rest to the
            // package-root dispatcher instead of `None`.
            let fallback = namespaces
                .iter()
                .find(|(ns_str, _)| ns_str.is_empty())
                .map(|(_, dispatch_fn_ident)| {
                    quote! { _ => self.#dispatch_fn_ident(rest, heap, permit, args, ctx, call_id) }
                })
                .unwrap_or_else(|| quote! { _ => None });
            quote! {
                Some((#package, rest)) => {
                    match rest.split_once('.') {
                        #(#ns_arms,)*
                        #fallback,
                    }
                }
            }
        })
        .collect();

    quote! {
        pub trait IoPackageBaml: #(#ns_trait_idents)+* {
            fn get_sys_op_fn<'a>(
                &self,
                path: &str,
                heap: &std::sync::Arc<BexHeap>,
                permit: PermitProof<'a>,
                args: Vec<BexValue<'a>>,
                ctx: &SysOpContext,
                call_id: CallId,
            ) -> Option<SysOpResult> {
                match path.split_once('.') {
                    #(#package_arms,)*
                    _ => None,
                }
            }
        }
    }
}

// ============================================================================
// SysOps struct
// ============================================================================

fn emit_sys_ops_struct(io_builtins: &[NativeBuiltin]) -> TokenStream {
    let field_idents: Vec<syn::Ident> = io_builtins
        .iter()
        .map(|b| format_ident!("{}", b.fn_name))
        .collect();
    let variant_idents: Vec<syn::Ident> = io_builtins
        .iter()
        .map(|b| format_ident!("{}", b.sys_op_variant_name()))
        .collect();

    // An operation on a resource is its payload's own, whatever platform
    // built the payload: every table runs its glue.
    let resource_field = |b: &NativeBuiltin| {
        let glue_ident = format_ident!("__glue_{}", b.fn_name);
        quote! {
            std::sync::Arc::new(|heap, permit, args, _ctx, _call_id| #glue_ident(heap, permit, args))
        }
    };
    let unavailable_fields: Vec<TokenStream> = io_builtins
        .iter()
        .map(|b| {
            let field_ident = format_ident!("{}", b.fn_name);
            let variant_ident = format_ident!("{}", b.sys_op_variant_name());
            if resource_kind(b).is_some() {
                let field = resource_field(b);
                quote! { #field_ident: #field }
            } else {
                quote! { #field_ident: Self::host_unavailable(SysOp::#variant_ident) }
            }
        })
        .collect();
    let from_impl_fields: Vec<TokenStream> = io_builtins
        .iter()
        .map(|b| {
            let field_ident = format_ident!("{}", b.fn_name);
            let variant_ident = format_ident!("{}", b.sys_op_variant_name());
            let path_str = &b.path;
            if resource_kind(b).is_some() {
                let field = resource_field(b);
                return quote! { #field_ident: #field };
            }
            quote! {
                #field_ident: {
                    let t = t.clone();
                    std::sync::Arc::new(move |heap, permit, args, ctx, call_id| {
                        t.get_sys_op_fn(#path_str, heap, permit, args, ctx, call_id)
                            .unwrap_or_else(|| SysOpResult::Ready(Err(OpError::new(
                                SysOp::#variant_ident,
                                bex_vm_types::errors::VmPanic::HostUnavailable {
                                    resource: SysOp::#variant_ident.path().to_string(),
                                    message: "Operation not supported on this platform".to_string(),
                                },
                            ))))
                    })
                }
            }
        })
        .collect();

    quote! {
        #[derive(Clone)]
        pub struct SysOps {
            #(pub #field_idents: SysOpFn,)*
        }

        impl SysOps {
            pub fn get(&self, op: SysOp) -> &SysOpFn {
                match op {
                    #(SysOp::#variant_idents => &self.#field_idents,)*
                }
            }

            /// A stand-in for `operation` on a host that cannot perform it.
            ///
            /// An absent host facility is not a recoverable error value: no
            /// sysop's `throws` clause declares "this platform has no
            /// filesystem", so surfacing it as a `baml.errors.*` would escape
            /// every typed `catch` arm the caller can write. It panics with
            /// `baml.panics.HostUnavailable` instead, naming the operation as
            /// the missing resource.
            pub fn host_unavailable(operation: SysOp) -> SysOpFn {
                std::sync::Arc::new(move |_, _, _, _, _| {
                    SysOpResult::Ready(Err(OpError::new(
                        operation,
                        bex_vm_types::errors::VmPanic::HostUnavailable {
                            resource: operation.path().to_string(),
                            message: "Operation not supported on this platform".to_string(),
                        },
                    )))
                })
            }

            /// A table of a host with no facility of its own. An operation on
            /// a resource still runs: the resource carries it.
            pub fn all_host_unavailable() -> Self {
                Self {
                    #(#unavailable_fields,)*
                }
            }

            pub fn from_impl<T: IoPackageBaml + Send + Sync + 'static>(t: T) -> Self {
                let t = std::sync::Arc::new(t);
                Self {
                    #(#from_impl_fields,)*
                }
            }
        }
    }
}

// ============================================================================
// RuntimeIo trait generation (for sys_types)
// ============================================================================

/// Derive the `RuntimeIo` trait method name from a builtin path.
///
/// - Free functions: `{ns}_{method}` (e.g. `"baml.http.send"` -> `"http_send"`)
/// - Class methods: `{ns}_{class}_{method}` lowercase (e.g. `"baml.http.Response.text"` -> `"http_response_text"`)
///
/// Only the `baml` package prefix is stripped, so a sys-op from another stdlib
/// package keeps it (`"ai.internal._gcp_access_token"` ->
/// `"ai_internal__gcp_access_token"`) and can never collide with a `baml` one.
fn runtime_io_method_name(builtin: &NativeBuiltin) -> String {
    // `$` appears in impl-block method paths (`{iface}$for${Class}.method`)
    // and is not a valid identifier character.
    let after_baml = builtin.path.strip_prefix("baml.").unwrap_or(&builtin.path);
    after_baml.replace(['.', '$'], "_").to_lowercase()
}

/// Derive the handle type name for a class (e.g. `"Response"` in namespace `"http"` -> `"HttpResponseHandle"`).
fn handle_type_name(ns: &str, class: &str) -> syn::Ident {
    format_ident!("{}{}Handle", capitalize_first(ns), class)
}

/// Generate the `RuntimeIo` trait, handle types, `RuntimeIoError`, and `NoopRuntimeIo`.
///
/// This is included in `sys_types` so that `sys_ops` and `sys_auth` can use it.
pub fn generate_runtime_io(
    io_builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
    structs_path: &str,
) -> String {
    let tree = build_io_namespace_tree(io_builtins);
    let io_class_defs = filter_io_class_defs(io_builtins, class_defs);
    let class_ns_map = build_class_ns_map(&io_class_defs);
    let class_defs_by_ns = group_class_defs_by_ns(&io_class_defs);
    let runtime_built = runtime_built_io_classes(&io_class_defs);
    let surface = host_surface(io_builtins, &runtime_built);

    let paths = CodegenPaths::external(structs_path);

    let error_type = emit_runtime_io_error();
    let handles = emit_runtime_io_handles(
        &tree,
        &io_class_defs,
        &class_ns_map,
        &class_defs_by_ns,
        &runtime_built,
        &paths,
    );
    let trait_def = emit_runtime_io_trait(&surface, &tree, &class_ns_map, &runtime_built, &paths);
    let noop = emit_noop_runtime_io();

    let tokens = quote! {
        use std::pin::Pin;
        use std::future::Future;
        use std::sync::Arc;
        use std::panic::{UnwindSafe, RefUnwindSafe};

        #error_type
        #handles
        #trait_def
        #noop
    };

    crate::format_tokens(&tokens)
}

fn emit_runtime_io_error() -> TokenStream {
    quote! {
        #[derive(Debug, Clone)]
        pub enum RuntimeIoError {
            Unsupported,
            Other(String),
        }

        impl std::fmt::Display for RuntimeIoError {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self {
                    RuntimeIoError::Unsupported => write!(f, "unsupported operation"),
                    RuntimeIoError::Other(msg) => write!(f, "{msg}"),
                }
            }
        }

        impl std::error::Error for RuntimeIoError {}
    }
}

/// Where a host reaches an IO builtin.
enum HostReach {
    /// A method of `RuntimeIo`.
    RuntimeIo,
    /// A method of its kind's resource trait, called on the payload a
    /// `RuntimeIo` result holds.
    Resource(baml_base::RustPayloadKind),
    /// Only the running engine calls it (`//baml:runtime_only`): it takes the
    /// state of a `@@rust_type` class as an argument, and `RuntimeIo`
    /// arguments are external values, which runtime-owned state has none of.
    RuntimeOnly,
}

/// Where a host reaches `builtin`. Panics for a builtin no host can reach:
/// one whose signature names a class only the runtime builds somewhere
/// `RuntimeIo` has no form for. Panics, too, unless `//baml:runtime_only`
/// marks exactly the builtins that take runtime-owned state, so a new one is
/// never dropped from `RuntimeIo` unannounced.
fn host_reach(
    builtin: &NativeBuiltin,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
) -> HostReach {
    let callers = match builtin.pipeline {
        BuiltinPipeline::Io(callers) => callers,
        BuiltinPipeline::Vm => panic!(
            "`{}` is a `$rust_function`, which runs inside the VM and no host reaches",
            builtin.path
        ),
    };
    if let Some(kind) = resource_kind(builtin) {
        assert!(
            callers == IoCallers::Hosts,
            "`{}` is marked `//baml:runtime_only`, but is an operation of a resource trait",
            builtin.path
        );
        return HostReach::Resource(kind);
    }
    if let Some(receiver) = &builtin.receiver
        && consumes_self_slot(receiver)
        && runtime_built.contains_key(receiver.class_name.as_str())
    {
        panic!(
            "`{}` is called on an instance only the runtime builds, and is no operation of a \
             resource trait, so no host can reach it",
            builtin.path
        );
    }
    let state: BTreeMap<String, &NativeClassDef> = runtime_built
        .iter()
        .filter(|(_, cd)| is_tagged(cd))
        .map(|(name, cd)| (name.clone(), *cd))
        .collect();
    let mut takes_state = false;
    for param in &builtin.params {
        if mentions_runtime_built_ty(&param.ty, &state) {
            takes_state = true;
        } else if mentions_runtime_built_ty(&param.ty, runtime_built) {
            panic!(
                "`{}` takes `{}`, which holds state only the runtime builds; `RuntimeIo` has no \
                 argument form for it",
                builtin.path, param.name
            );
        }
    }
    if mentions_runtime_built_ty(&builtin.return_type, runtime_built)
        && runtime_built_result(builtin, runtime_built).is_none()
    {
        panic!(
            "`{}` returns a class only the runtime builds nested in its result; `RuntimeIo` reads \
             one back only as the whole result",
            builtin.path
        );
    }
    match (takes_state, callers) {
        (true, IoCallers::RuntimeOnly) => HostReach::RuntimeOnly,
        (false, IoCallers::Hosts) => HostReach::RuntimeIo,
        (true, IoCallers::Hosts) => panic!(
            "`{}` takes state only the runtime builds as an argument, so no `RuntimeIo` method \
             can stand for it; mark it `//baml:runtime_only` if only the running engine calls it",
            builtin.path
        ),
        (false, IoCallers::RuntimeOnly) => panic!(
            "`{}` is marked `//baml:runtime_only`, but takes no state only the runtime builds; \
             `RuntimeIo` can stand for it",
            builtin.path
        ),
    }
}

/// Every IO builtin, by where a host reaches it.
struct HostSurface<'a> {
    /// The methods of `RuntimeIo`.
    runtime_io: Vec<&'a NativeBuiltin>,
    /// The resource kinds whose traits hold the rest of the operations.
    resource_kinds: BTreeSet<baml_base::RustPayloadKind>,
    /// The `//baml:runtime_only` builtins, which no host reaches.
    runtime_only: Vec<&'a NativeBuiltin>,
}

fn host_surface<'a>(
    io_builtins: &'a [NativeBuiltin],
    runtime_built: &BTreeMap<String, &NativeClassDef>,
) -> HostSurface<'a> {
    let mut surface = HostSurface {
        runtime_io: Vec::new(),
        resource_kinds: BTreeSet::new(),
        runtime_only: Vec::new(),
    };
    for builtin in io_builtins {
        match host_reach(builtin, runtime_built) {
            HostReach::RuntimeIo => surface.runtime_io.push(builtin),
            HostReach::Resource(kind) => {
                surface.resource_kinds.insert(kind);
            }
            HostReach::RuntimeOnly => surface.runtime_only.push(builtin),
        }
    }
    surface
}

/// The docs of the `RuntimeIo` trait, which name where a host reaches the
/// builtins it does not cover.
fn runtime_io_docs(surface: &HostSurface<'_>) -> TokenStream {
    let resource_traits: Vec<String> = surface
        .resource_kinds
        .iter()
        .map(|&kind| format!("`{}`", resource_trait_ident(kind)))
        .collect();
    let mut docs = vec![
        " The IO builtins, typed and without the VM's plumbing.".to_owned(),
        String::new(),
        format!(
            " The operations of a `@@rust_type` class's instance are methods of its resource \
             trait ({}), called on the payload a result holds.",
            resource_traits.join(", ")
        ),
    ];
    if !surface.runtime_only.is_empty() {
        let runtime_only: Vec<String> = surface
            .runtime_only
            .iter()
            .map(|builtin| format!("`{}`", builtin.path))
            .collect();
        docs.push(format!(
            " Not here, as they take runtime-owned state, which has no external value: {}.",
            runtime_only.join(", ")
        ));
    }
    quote! { #(#[doc = #docs])* }
}

/// The class `builtin` returns when it is one only the runtime builds.
fn runtime_built_result<'a>(
    builtin: &NativeBuiltin,
    runtime_built: &BTreeMap<String, &'a NativeClassDef>,
) -> Option<&'a NativeClassDef> {
    match &builtin.return_type {
        BamlType::Named(name) => runtime_built.get(name.as_str()).copied(),
        _ => None,
    }
}

/// Emit handle structs for classes that have `$rust_io_function` methods.
fn emit_runtime_io_handles(
    tree: &BTreeMap<String, IoNamespaceNode>,
    _io_class_defs: &[&NativeClassDef],
    class_ns_map: &BTreeMap<String, String>,
    class_defs_by_ns: &BTreeMap<String, Vec<&NativeClassDef>>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let mut handles = Vec::new();

    for (ns, node) in tree {
        for (class_name, methods) in &node.classes {
            // A class only the runtime builds has no external form for a handle to hold.
            if runtime_built.contains_key(class_name.as_str()) {
                continue;
            }
            // Fieldless marker classes (e.g. `random.SystemRandom`) have no
            // generated `owned::` struct, so there is nothing to wrap in a
            // handle and `from_external` would not resolve. They are never used
            // as a receiver handle in the `RuntimeIo` trait either (see
            // `emit_runtime_io_trait`), so skip them entirely.
            let instance_backed = methods
                .first()
                .and_then(|m| m.receiver.as_ref())
                .is_none_or(|r| r.instance_backed);
            if !instance_backed {
                continue;
            }
            let handle_ident = handle_type_name(ns, class_name);

            // Find the class def to get non-opaque fields.
            let class_def = class_defs_by_ns
                .get(ns.as_str())
                .and_then(|defs| defs.iter().find(|cd| cd.name == *class_name));

            // Build public fields.
            let mut pub_fields = Vec::new();
            let mut from_raw_fields = Vec::new();
            if let Some(cd) = class_def {
                for field in cd.fields() {
                    let field_ident = rust_field_ident(&field.name);
                    let field_ty = owned_rust_type(&field.field_type, class_ns_map, paths);
                    pub_fields.push(quote! { pub #field_ident: #field_ty });

                    let val_expr = quote! { __owned.#field_ident };
                    from_raw_fields.push(quote! { #field_ident: #val_expr });
                }
            }

            let owned = &paths.owned;
            let ns_ident = format_ident!("{}", ns);
            let class_ident = rust_class_type_ident(class_name);
            let owned_ty = quote! { #owned::#ns_ident::#class_ident };

            handles.push(quote! {
                pub struct #handle_ident {
                    pub raw: BexExternalValue,
                    #(#pub_fields,)*
                }

                impl #handle_ident {
                    pub fn from_raw(raw: BexExternalValue) -> Result<Self, RuntimeIoError> {
                        let __owned = #owned_ty::from_external(raw.clone())
                            .map_err(|e| RuntimeIoError::Other(format!("{e:?}")))?;
                        Ok(Self {
                            raw,
                            #(#from_raw_fields,)*
                        })
                    }
                }
            });
        }
    }

    quote! { #(#handles)* }
}

/// For a given builtin's return type, produce the `RuntimeIo` trait return type.
/// If the return type is a class that has a handle type, return the handle type instead.
fn runtime_io_return_type(
    builtin: &NativeBuiltin,
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    if let Some(cd) = runtime_built_result(builtin, runtime_built) {
        return owned_rust_type(&BamlType::Named(cd.name.clone()), class_ns_map, paths);
    }
    if let BamlType::Named(name) = &builtin.return_type {
        if let Some(ns) = class_ns_map.get(name.as_str()) {
            if let Some(node) = tree.get(ns) {
                if node.classes.contains_key(name.as_str()) {
                    let handle = handle_type_name(ns, name);
                    return quote! { #handle };
                }
            }
        }
    }
    clean_rust_type(&builtin.return_type, class_ns_map, paths)
}

fn emit_runtime_io_trait(
    surface: &HostSurface<'_>,
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let mut methods = Vec::new();

    for builtin in &surface.runtime_io {
        let method_name = runtime_io_method_name(builtin);
        let method_ident = format_ident!("{}", method_name);
        let ret_ty = runtime_io_return_type(builtin, tree, class_ns_map, runtime_built, paths);

        let mut params: Vec<TokenStream> = Vec::new();

        // For instance methods, the first param is a handle reference. A
        // static method takes no receiver, and neither does a fieldless
        // marker receiver (e.g. `random.SystemRandom`), which has no handle
        // type: the adapter synthesizes the marker's `self`.
        if let Some(ref receiver) = builtin.receiver {
            if receiver_is_extracted(receiver) {
                // Key by package+namespace so top-level classes of non-`baml`
                // packages (`ai.Context` → `AiContextHandle`) match the
                // handle-definition loop, which iterates tree keys.
                let ns = io_ns_key(io_package_name(builtin), io_namespace_name(builtin));
                let handle = handle_type_name(&ns, &receiver.class_name);
                let param_ident = format_ident!("{}", receiver.class_name.to_lowercase());
                params.push(quote! { #param_ident: &#handle });
            }
        }

        for p in &builtin.params {
            let p_ident = format_ident!("{}", p.name);
            // The host-facing `RuntimeIo` path uses `clean_rust_type` (not
            // `clean_param_type`): a `function` param stays `BexExternalValue`
            // here on purpose. A host can't synthesize a VM closure `Handle`, so
            // this path is never used for callbacks — don't "unify" it with the
            // VM-facing trait's `Handle` mapping.
            let p_ty = clean_rust_type(&p.ty, class_ns_map, paths);
            params.push(quote! { #p_ident: #p_ty });
        }

        methods.push(quote! {
            fn #method_ident(&self, #(#params),*)
                -> Pin<Box<dyn Future<Output = Result<#ret_ty, RuntimeIoError>> + Send + '_>>
            {
                Box::pin(std::future::ready(Err(RuntimeIoError::Unsupported)))
            }
        });
    }

    let docs = runtime_io_docs(surface);
    quote! {
        #docs
        pub trait RuntimeIo: Send + Sync + UnwindSafe + RefUnwindSafe {
            #(#methods)*
        }
    }
}

fn emit_noop_runtime_io() -> TokenStream {
    quote! {
        pub struct NoopRuntimeIo;
        impl RuntimeIo for NoopRuntimeIo {}
    }
}

// ============================================================================
// RuntimeIoAdapter generation (for sys_ops)
// ============================================================================

/// Generate the `RuntimeIoAdapter` struct, `RuntimeIo` impl, and `build_runtime_io()`.
///
/// This is included in `sys_ops` and bridges the `SysOpFn` pointers to the `RuntimeIo` trait.
pub fn generate_io_adapter(
    io_builtins: &[NativeBuiltin],
    class_defs: &[NativeClassDef],
    structs_path: &str,
) -> String {
    let tree = build_io_namespace_tree(io_builtins);
    let io_class_defs = filter_io_class_defs(io_builtins, class_defs);
    let class_ns_map = build_class_ns_map(&io_class_defs);
    let runtime_built = runtime_built_io_classes(&io_class_defs);
    let surface = host_surface(io_builtins, &runtime_built);

    let paths = CodegenPaths::external(structs_path);

    let adapter_struct = emit_adapter_struct();
    let adapter_impl = emit_adapter_impl(
        &surface.runtime_io,
        &tree,
        &class_ns_map,
        &runtime_built,
        &paths,
    );
    let build_fn = emit_build_runtime_io();
    let resolve_fn = emit_resolve_helper();

    let tokens = quote! {
        // Bring `HeapPermit::proof()` into scope for the adapter impl below.
        use ::bex_heap::HeapPermit as _;

        #resolve_fn
        #adapter_struct
        #adapter_impl
        #build_fn
    };

    crate::format_tokens(&tokens)
}

fn emit_resolve_helper() -> TokenStream {
    quote! {
        async fn __resolve_sys_op_result(result: SysOpResult) -> Result<OpValue, RuntimeIoError> {
            match result {
                SysOpResult::Ready(result) => result,
                SysOpResult::Async(fut) => fut.await,
            }
            .map_err(|e| RuntimeIoError::Other(format!("{e:?}")))
        }

        /// The external form of an operation's result that names no class
        /// only the runtime builds.
        fn __external(value: OpValue) -> Result<BexExternalValue, RuntimeIoError> {
            match value {
                OpValue::External(value) => Ok(value),
                OpValue::RustInstance { class, .. } | OpValue::Instance { class, .. } => {
                    Err(RuntimeIoError::Other(format!(
                        "an instance of `{class}` has no external form"
                    )))
                }
            }
        }
    }
}

fn emit_adapter_struct() -> TokenStream {
    quote! {
        pub struct RuntimeIoAdapter {
            heap: Arc<BexHeap>,
            permit_manager: Arc<HeapPermitManager>,
            ctx: SysOpContext,
            // An adapter is created for every sys-op, even one that never calls
            // back into RuntimeIo. Share the table instead of cloning every
            // operation's Arc on each construction and dropping them afterward.
            sys_ops: Arc<SysOps>,
        }

        /// SAFETY: We never catch panics across the `SysOpFn` boundaries.
        /// The bounds are required by the `RuntimeIo` trait (for AWS SDK compatibility).
        impl std::panic::UnwindSafe for RuntimeIoAdapter {}
        impl std::panic::RefUnwindSafe for RuntimeIoAdapter {}
    }
}

fn emit_adapter_impl(
    io_builtins: &[&NativeBuiltin],
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    runtime_built: &BTreeMap<String, &NativeClassDef>,
    paths: &CodegenPaths,
) -> TokenStream {
    let mut methods = Vec::new();

    for builtin in io_builtins {
        let method_name = runtime_io_method_name(builtin);
        let method_ident = format_ident!("{}", method_name);
        let ret_ty = runtime_io_return_type(builtin, tree, class_ns_map, runtime_built, paths);

        let mut params: Vec<TokenStream> = Vec::new();

        // Build the marshaling: convert typed args to BexExternalValue, then to BexValue refs.
        let mut ext_bindings = Vec::new();
        let mut arg_exprs = Vec::new();

        if let Some(ref receiver) = builtin.receiver {
            let ns = io_ns_key(io_package_name(builtin), io_namespace_name(builtin));
            if receiver_is_extracted(receiver) {
                let handle = handle_type_name(&ns, &receiver.class_name);
                let param_ident = format_ident!("{}", receiver.class_name.to_lowercase());
                params.push(quote! { #param_ident: &#handle });
                ext_bindings.push(quote! { let __recv_raw = #param_ident.raw.clone(); });
                arg_exprs.push(quote! { BexValue::ExternalValue(&__recv_raw) });
            } else if consumes_self_slot(receiver) {
                // Fieldless marker receiver: the SysOpFn glue still consumes a
                // leading `self` slot, so synthesize an empty instance for it.
                // The `RuntimeIo` method itself takes no receiver param.
                let class_fqn = format!(
                    "{}.{}.{}",
                    io_package_name(builtin),
                    ns,
                    receiver.class_name
                );
                ext_bindings.push(quote! {
                    let __recv_raw =
                        BexExternalValue::instance(#class_fqn, indexmap::IndexMap::new());
                });
                arg_exprs.push(quote! { BexValue::ExternalValue(&__recv_raw) });
            }
        }

        for (i, p) in builtin.params.iter().enumerate() {
            let p_ident = format_ident!("{}", p.name);
            let p_ty = clean_rust_type(&p.ty, class_ns_map, paths);
            params.push(quote! { #p_ident: #p_ty });

            let ext_ident = format_ident!("__ext_{}", i);
            let ext_expr = owned_to_external_expr(&quote! { #p_ident }, &p.ty, class_ns_map);
            ext_bindings.push(quote! { let #ext_ident: BexExternalValue = #ext_expr; });
            arg_exprs.push(quote! { BexValue::ExternalValue(&#ext_ident) });
        }

        // A class the runtime builds comes back in the runtime's own form;
        // anything else has an external one.
        let result_conversion = match runtime_built_result(builtin, runtime_built) {
            Some(cd) => {
                let owned_ty =
                    owned_rust_type(&BamlType::Named(cd.name.clone()), class_ns_map, paths);
                quote! {
                    <#owned_ty as sys_types::FromOpValue>::from_op_value(__op)
                        .map_err(|e| RuntimeIoError::Other(e.to_string()))
                }
            }
            None => {
                let conversion = emit_result_conversion(builtin, tree, class_ns_map, paths);
                quote! {
                    let __val = __external(__op)?;
                    #conversion
                }
            }
        };
        let sys_ops_field = format_ident!("{}", builtin.fn_name);

        let body = quote! {
            let fn_ptr = self.sys_ops.#sys_ops_field.clone();
            let heap = self.heap.clone();
            let permit_manager = self.permit_manager.clone();
            let ctx = self.ctx.clone();
            #(#ext_bindings)*
            Box::pin(async move {
                // Acquire a `()`-backed permit so the SysOpFn has a valid GC-exclusion
                // proof for arg extraction. RuntimeIoAdapter callers run outside the VM
                // event loop, so no other permit is in scope here.
                let permit = permit_manager.new_permit(()).await.acquire().await;
                let result = fn_ptr(
                    &heap,
                    permit.proof(),
                    vec![#(#arg_exprs),*],
                    &ctx,
                    CallId::next(),
                );
                drop(permit);
                let __op = __resolve_sys_op_result(result).await?;
                #result_conversion
            })
        };

        methods.push(quote! {
            fn #method_ident(&self, #(#params),*)
                -> Pin<Box<dyn Future<Output = Result<#ret_ty, RuntimeIoError>> + Send + '_>>
            {
                #body
            }
        });
    }

    quote! {
        impl RuntimeIo for RuntimeIoAdapter {
            #(#methods)*
        }
    }
}

/// Generate the expression that converts `__val: BexExternalValue` to the method's return type.
///
/// Top-level entry: looks up handle classes in `tree` and supports `Null`
/// (returning unit). Recursive calls into containers pass `tree = None` and
/// override the error suffix so messages reflect the nesting context.
fn emit_result_conversion(
    builtin: &NativeBuiltin,
    tree: &BTreeMap<String, IoNamespaceNode>,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
) -> TokenStream {
    emit_result_conversion_for_ty(&builtin.return_type, Some(tree), class_ns_map, paths, "")
}

fn emit_result_conversion_for_ty(
    ty: &BamlType,
    tree: Option<&BTreeMap<String, IoNamespaceNode>>,
    class_ns_map: &BTreeMap<String, String>,
    paths: &CodegenPaths,
    ctx: &str,
) -> TokenStream {
    // Handle-class shortcut: only at the top level (lists/maps of handles
    // aren't supported).
    if let (Some(tree), BamlType::Named(name)) = (tree, ty) {
        if let Some(ns) = class_ns_map.get(name.as_str()) {
            if let Some(node) = tree.get(ns) {
                if node.classes.contains_key(name.as_str()) {
                    let handle = handle_type_name(ns, name);
                    return quote! { #handle::from_raw(__val) };
                }
            }
        }
    }

    match ty {
        BamlType::String => {
            let msg = format!("expected string{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::String(s) => Ok(s.to_string()),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Int => {
            let msg = format!("expected int{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Int(v) => Ok(v),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Bigint => {
            let msg = format!("expected bigint{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Bigint(v) => Ok(std::sync::Arc::new(v)),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Float => {
            let msg = format!("expected float{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Float(v) => Ok(v),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Bool => {
            let msg = format!("expected bool{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Bool(v) => Ok(v),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Uint8Array => {
            let msg = format!("expected uint8array{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Uint8Array(v) => Ok(v),
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        // `Null` as a return type means unit; only meaningful at the top level.
        BamlType::Null if tree.is_some() => quote! { Ok(()) },
        BamlType::Optional(inner) => {
            let inner_conv = emit_result_conversion_for_ty(inner, None, class_ns_map, paths, ctx);
            quote! {
                match __val {
                    BexExternalValue::Null => Ok(None),
                    other => {
                        let __val = other;
                        Ok(Some({ #inner_conv }?))
                    }
                }
            }
        }
        BamlType::List(inner) => {
            let inner_conv =
                emit_result_conversion_for_ty(inner, None, class_ns_map, paths, " in list");
            let msg = format!("expected array{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Array { items, .. } => {
                        items.into_iter()
                            .map(|__val| { #inner_conv })
                            .collect::<Result<Vec<_>, _>>()
                    }
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Map(key, value) if matches!(key.as_ref(), BamlType::String) => {
            let value_conv =
                emit_result_conversion_for_ty(value, None, class_ns_map, paths, " in map");
            let msg = format!("expected map{ctx}, got {{}}");
            quote! {
                match __val {
                    BexExternalValue::Map { entries, .. } => {
                        entries.into_iter()
                            .map(|(__key, __val)| Ok((__key, { #value_conv }?)))
                            .collect::<Result<indexmap::IndexMap<_, _>, _>>()
                    }
                    other => Err(RuntimeIoError::Other(
                        format!(#msg, other.type_name()),
                    )),
                }
            }
        }
        BamlType::Named(name) => match name.as_str() {
            "type" => {
                let msg = format!("expected type{ctx}, got {{}}");
                quote! {
                    match __val {
                        BexExternalValue::Adt(
                            bex_external_types::BexExternalAdt::Type(ty),
                        ) => Ok(ty),
                        other => Err(RuntimeIoError::Other(
                            format!(#msg, other.type_name()),
                        )),
                    }
                }
            }
            _ => {
                if let Some(ns) = class_ns_map.get(name.as_str()) {
                    let owned = &paths.owned;
                    let ns_ident = format_ident!("{}", ns);
                    let name_ident = rust_class_type_ident(name);
                    quote! {
                        #owned::#ns_ident::#name_ident::from_external(__val)
                            .map_err(|e| RuntimeIoError::Other(format!("{e:?}")))
                    }
                } else {
                    quote! { Ok(__val) }
                }
            }
        },
        _ => quote! { Ok(__val) },
    }
}

fn emit_build_runtime_io() -> TokenStream {
    quote! {
        pub fn build_runtime_io(
            sys_ops: &Arc<SysOps>,
            heap: &Arc<BexHeap>,
            permit_manager: &Arc<HeapPermitManager>,
            ctx: &SysOpContext,
        ) -> Arc<dyn RuntimeIo> {
            Arc::new(RuntimeIoAdapter {
                heap: heap.clone(),
                permit_manager: permit_manager.clone(),
                ctx: ctx.clone(),
                sys_ops: Arc::clone(sys_ops),
            })
        }
    }
}

/// Order class-segment routes LONGEST-FIRST (ties lexicographic): the
/// dispatcher tries `strip_prefix` in this order, so a segment that extends
/// another dot-for-dot (`baml.io.Read$for$File` vs a hypothetical `baml`)
/// cannot be shadowed by its prefix.
fn sort_segment_routes(routes: &mut [(String, &str)]) {
    routes.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then(a.0.cmp(&b.0)));
}

#[cfg(test)]
mod tests {
    #[test]
    fn segment_routes_sort_longest_first() {
        let mut routes = vec![
            ("File.".to_string(), "File"),
            ("baml.io.Read$for$File.".to_string(), "File"),
            ("baml.io.Write$for$File.".to_string(), "File"),
            ("Rng$for$SystemRandom.".to_string(), "SystemRandom"),
        ];
        super::sort_segment_routes(&mut routes);
        let order: Vec<&str> = routes.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            order,
            [
                "baml.io.Write$for$File.",
                "baml.io.Read$for$File.",
                "Rng$for$SystemRandom.",
                "File.",
            ]
        );
    }

    use std::collections::{BTreeMap, HashSet};

    use super::{CodegenPaths, emit_owned_struct, emit_view_struct};
    use crate::{
        rust_ident::rust_field_ident,
        types::{BamlType, NativeClassBody, NativeClassDef, NativeClassField},
    };

    #[test]
    fn generated_keyword_fields_keep_original_vm_keys() {
        const BAML_FIELD_NAMES: &[&str] = &[
            "type",
            "match",
            "move",
            "self",
            "self_",
            "Self",
            "super",
            "crate",
            "_",
            "dash-name",
            "$data",
            "__baml_field_73656c66",
        ];
        let class = NativeClassDef {
            name: "KeywordFields".to_string(),
            namespace_prefix: "baml.test".to_string(),
            generic_params: Vec::new(),
            body: NativeClassBody::Fields(
                BAML_FIELD_NAMES
                    .iter()
                    .copied()
                    .enumerate()
                    .map(|(index, name)| NativeClassField {
                        name: name.to_string(),
                        field_type: BamlType::Bool,
                        index,
                    })
                    .collect(),
            ),
            source_file: "<test>/keywords.baml".to_string(),
        };
        let class_ns_map = BTreeMap::new();
        let paths = CodegenPaths::inline();

        let owned = crate::format_tokens(&emit_owned_struct(
            &class,
            &class_ns_map,
            "test",
            &paths,
            &HashSet::new(),
            &BTreeMap::new(),
        ));
        let view = crate::format_tokens(&emit_view_struct(&class, &class_ns_map, "test", &paths));
        let compact_owned: String = owned.chars().filter(|c| !c.is_whitespace()).collect();
        let compact_view: String = view.chars().filter(|c| !c.is_whitespace()).collect();

        for baml_name in BAML_FIELD_NAMES {
            let rust_name = rust_field_ident(baml_name);
            assert!(
                compact_owned.contains(&format!("pub{rust_name}:bool")),
                "missing escaped owned field `{rust_name}`:\n{owned}"
            );
            assert!(
                compact_view.contains(&format!("pubfn{rust_name}(")),
                "missing escaped view accessor `{rust_name}`:\n{view}"
            );
        }

        for baml_name in BAML_FIELD_NAMES {
            assert!(
                compact_owned.contains(&format!("\"{baml_name}\".to_string()")),
                "external conversion changed the BAML key `{baml_name}`:\n{owned}"
            );
            assert!(
                compact_owned.contains(&format!("fields.swap_remove(\"{baml_name}\")")),
                "external lookup changed the BAML key `{baml_name}`:\n{owned}"
            );
            assert!(
                compact_view.contains(&format!("self.cls.field(\"{baml_name}\")")),
                "VM lookup changed the BAML key `{baml_name}`:\n{view}"
            );
        }
    }

    /// The IO builtins and the classes only the runtime builds, from the stdlib.
    fn io_surface_inputs() -> (
        Vec<crate::types::NativeBuiltin>,
        Vec<crate::types::NativeClassDef>,
    ) {
        let (_vm, io_builtins, class_defs) = crate::extract_native_builtins().unwrap();
        (io_builtins, class_defs)
    }

    #[test]
    fn runtime_io_covers_static_constructors_of_runtime_built_classes() {
        let (io_builtins, class_defs) = io_surface_inputs();
        let io_class_defs = super::filter_io_class_defs(&io_builtins, &class_defs);
        let runtime_built = super::runtime_built_io_classes(&io_class_defs);
        let surface = super::host_surface(&io_builtins, &runtime_built);
        let runtime_io: HashSet<&str> = surface
            .runtime_io
            .iter()
            .map(|builtin| builtin.path.as_str())
            .collect();
        for constructor in [
            "baml.http.Response.new",
            "baml.http.Response.new_streaming",
            "baml.http.Server.bind",
            "baml.http.TlsConfig._new",
            "baml.net.TcpStream._connect",
            "baml.net.TcpListener.bind",
            "baml.net.UdpSocket.bind",
            "baml.time.Instant.now",
        ] {
            assert!(
                runtime_io.contains(constructor),
                "`{constructor}` is not in `RuntimeIo`"
            );
        }
        let runtime_only: Vec<&str> = surface
            .runtime_only
            .iter()
            .map(|builtin| builtin.path.as_str())
            .collect();
        assert_eq!(
            runtime_only,
            [
                "baml.http.Server._serve",
                "baml.sync._wait",
                "baml.sync._wait_permit",
            ]
        );
    }

    /// `builtin` with its first parameter's type replaced by `ty`.
    fn with_param(
        mut builtin: crate::types::NativeBuiltin,
        ty: crate::types::BamlType,
    ) -> crate::types::NativeBuiltin {
        builtin.params[0].ty = ty;
        builtin
    }

    fn reach_of(edit: impl FnOnce(crate::types::NativeBuiltin) -> crate::types::NativeBuiltin) {
        let (io_builtins, class_defs) = io_surface_inputs();
        let io_class_defs = super::filter_io_class_defs(&io_builtins, &class_defs);
        let runtime_built = super::runtime_built_io_classes(&io_class_defs);
        let fetch = io_builtins
            .into_iter()
            .find(|builtin| builtin.path == "baml.http._fetch")
            .unwrap();
        super::host_reach(&edit(fetch), &runtime_built);
    }

    #[test]
    #[should_panic(expected = "holds state only the runtime builds")]
    fn runtime_io_refuses_a_mixed_class_argument() {
        reach_of(|fetch| with_param(fetch, crate::types::BamlType::Named("Response".into())));
    }

    #[test]
    #[should_panic(expected = "nested in its result")]
    fn runtime_io_refuses_a_nested_runtime_built_result() {
        reach_of(|mut fetch| {
            fetch.return_type = crate::types::BamlType::Optional(Box::new(
                crate::types::BamlType::Named("Response".into()),
            ));
            fetch
        });
    }

    #[test]
    #[should_panic(expected = "nested in its result")]
    fn runtime_io_refuses_runtime_state_in_a_tuple_result() {
        reach_of(|mut fetch| {
            fetch.return_type = crate::types::BamlType::Tuple(vec![
                crate::types::BamlType::String,
                crate::types::BamlType::Named("Response".into()),
            ]);
            fetch
        });
    }

    /// A builtin taking a resource as an ordinary argument is no method of
    /// `RuntimeIo`; codegen stops rather than drop it unannounced.
    #[test]
    #[should_panic(expected = "mark it `//baml:runtime_only`")]
    fn runtime_io_refuses_unmarked_runtime_state() {
        reach_of(|fetch| with_param(fetch, crate::types::BamlType::Named("File".into())));
    }

    #[test]
    fn runtime_only_admits_a_tagged_argument() {
        let (io_builtins, class_defs) = io_surface_inputs();
        let io_class_defs = super::filter_io_class_defs(&io_builtins, &class_defs);
        let runtime_built = super::runtime_built_io_classes(&io_class_defs);
        let fetch = io_builtins
            .into_iter()
            .find(|builtin| builtin.path == "baml.http._fetch")
            .unwrap();
        let mut edited = with_param(fetch, crate::types::BamlType::Named("File".into()));
        edited.pipeline = crate::types::BuiltinPipeline::Io(crate::types::IoCallers::RuntimeOnly);
        assert!(matches!(
            super::host_reach(&edited, &runtime_built),
            super::HostReach::RuntimeOnly
        ));
    }

    #[test]
    #[should_panic(expected = "`RuntimeIo` can stand for it")]
    fn runtime_only_refuses_a_builtin_runtime_io_stands_for() {
        reach_of(|mut fetch| {
            fetch.pipeline =
                crate::types::BuiltinPipeline::Io(crate::types::IoCallers::RuntimeOnly);
            fetch
        });
    }
}
