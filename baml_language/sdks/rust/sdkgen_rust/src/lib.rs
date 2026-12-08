//! Rust SDK code generator for BAML.
//!
//! Consumes the language-agnostic [`baml_sdkgen_types::SymbolPool`] and
//! emits a standalone Cargo crate — the generated SDK, `baml_sdk` unless
//! configured otherwise — whose code links against the `baml_bridge` runtime
//! crate.
//!
//! The emitter surface mirrors `sdkgen_python_pydantic2` /
//! `sdkgen_typescript_node`: one entry point returning a map of
//! output-root-relative paths to file contents. Unlike those two, the
//! generated artifact is a complete Cargo *crate* (`Cargo.toml` + `src/`
//! tree): a Rust SDK cannot exist as a bare source tree because it needs a
//! manifest to carry its dependency on the runtime. Callers inject the
//! `baml_bridge` dependency spec via [`RustGenOptions::runtime_dep`] — the
//! CLI pins the release version, while `sdk_tests` uses a path dependency.
//!
//! The generated module tree mirrors the BAML namespace tree: one module
//! (directory + `mod.rs`) per namespace, user symbols from the crate root
//! down, stdlib under `baml/`, vendor packages under `vendor/<pkg>/`.
//! Container modules only re-export their children as modules — symbols
//! are never flattened into a parent. The crate root also declares items of
//! its own (`init`, the `baml_bridge` re-export, `BamlOptions`, and the
//! `experimental` and `invocation` modules); root BAML names yield to them.
//!
//! Symbols that reference BAML types the Rust SDK cannot represent yet are
//! skipped rather than failing codegen: each skip is reported through
//! [`Generated::warnings`] so callers can surface them, and the rest of the
//! SDK still compiles.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
};

pub use baml_sdkgen_types::NamingConvention;
use baml_sdkgen_types::{Symbol, SymbolPool};
use proc_macro2::TokenStream;
use quote::quote;

mod analyze;
mod effect_rename;
mod emit;
mod host_types;
mod idents;
mod names;
mod native;
#[cfg(test)]
mod native_tests;
mod projections;
mod translate_ty;
mod unions;
mod wire_ty;

/// Caller-provided knobs for the generated crate.
pub struct RustGenOptions {
    /// How BAML names are spelled in Rust; the wire keeps the BAML names
    /// under either convention.
    pub naming_convention: NamingConvention,
    /// Cargo package name for the generated crate.
    pub package_name: String,
    /// Library target name: the name user code imports the SDK by. Kept
    /// separate from `package_name` so callers can de-collide package names
    /// without changing how user code imports the SDK. `baml generate` sets
    /// both to the generator's `package_name` ([`DEFAULT_LIB_NAME`] unless
    /// configured).
    pub lib_name: String,
    /// Dependency spec for the `baml_bridge` runtime crate, verbatim TOML
    /// to the right of the `=`: e.g. `"1.2.3"` or
    /// `{ path = "../../sdks/rust/bridge_rust" }`.
    pub runtime_dep: String,
    /// Extra TOML appended verbatim at the end of the generated
    /// `Cargo.toml`. Must only introduce new tables (TOML cannot reopen
    /// earlier ones). The `sdk_tests` harness uses this for
    /// `[dev-dependencies]` of the ported test suite.
    pub manifest_extra: Option<String>,
    /// Rust edition stamped into the generated crate's `[package]`.
    pub edition: String,
}

/// How the generated SDK calls BAML: the `backend` key of a
/// `[generator.x]` section in `baml.toml`.
///
/// - `"bridge"` (the default): today's back end. The SDK embeds the
///   program's bytecode and calls an embedded engine through `baml_bridge`,
///   with values encoded as protobuf.
/// - `"native"`: the SDK calls the program compiled to a shared library by
///   `baml pack --native --shared`, through the `baml_native` runtime, with
///   values encoded by generated straight-line code in the library's byte
///   format. The public surface (names, types, `_sync` twins, errors) is the
///   bridge's; what the native library cannot run yet is skipped with a
///   reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    #[default]
    Bridge,
    Native,
}

impl Backend {
    /// The values the `backend` key accepts.
    pub const VALUES: &'static str = r#""bridge" or "native""#;

    /// The name of the Cargo package of this back end's runtime crate. The
    /// generated manifest always names the dependency `baml_bridge`, so
    /// generated code and user code reach the runtime by the same path.
    pub fn runtime_package(self) -> &'static str {
        match self {
            Backend::Bridge => "baml_bridge",
            Backend::Native => "baml_native",
        }
    }
}

impl std::str::FromStr for Backend {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "bridge" => Ok(Backend::Bridge),
            "native" => Ok(Backend::Native),
            _ => Err(()),
        }
    }
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Backend::Bridge => "bridge",
            Backend::Native => "native",
        })
    }
}

/// Library name of a generated SDK whose generator sets no `package_name`.
pub const DEFAULT_LIB_NAME: &str = baml_sdkgen_types::DEFAULT_PACKAGE_NAME;

/// Crates a generated SDK cannot share a name with: the sysroot crates every
/// crate can name, and the crates the generated manifest depends on.
const RESERVED_CRATE_NAMES: &[&str] = &[
    "std",
    "core",
    "alloc",
    "proc_macro",
    "baml_bridge",
    "baml_rs",
    "serde",
];

/// Keywords `syn` accepts as identifiers but newer editions reserve. The
/// crate's edition is configurable (default 2024, where `gen` is reserved),
/// and the name must work for consumers on any edition.
const NEWER_EDITION_KEYWORDS: &[&str] = &["gen"];

/// Whether `name` can name a generated SDK crate (its Cargo package and
/// library): `[a-z_][a-z0-9_]*`, not a Rust keyword, and not a crate the SDK
/// itself depends on.
pub fn is_valid_crate_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first == '_')
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        // syn refuses keywords (and `_`) in identifier position.
        && syn::parse_str::<proc_macro2::Ident>(name).is_ok()
        && !NEWER_EDITION_KEYWORDS.contains(&name)
        && !RESERVED_CRATE_NAMES.contains(&name)
}

/// A symbol the emitter skipped because it references a BAML type the Rust
/// SDK cannot represent yet (media, non-null unions, generics, …).
pub use baml_sdkgen_types::SkipWarning;

/// Contents of one generated file. Nearly everything is text; the
/// embedded bytecode ships as a sibling binary file so the source module
/// can `include_bytes!` it instead of parsing a multi-megabyte byte-string
/// literal.
#[derive(Debug, PartialEq, Eq)]
pub enum FileContent {
    Text(String),
    Binary(Vec<u8>),
}

impl FileContent {
    pub fn into_bytes(self) -> Vec<u8> {
        match self {
            FileContent::Text(s) => s.into_bytes(),
            FileContent::Binary(b) => b,
        }
    }
}

/// Emitter output: the generated file tree plus any skip warnings.
pub struct Generated {
    /// Output-root-relative path → file contents. Includes `Cargo.toml`
    /// at the root and the source tree under `src/`.
    pub files: HashMap<PathBuf, FileContent>,
    /// Symbols that were skipped, for the caller to surface.
    pub warnings: Vec<SkipWarning>,
    /// Names the generator spelled differently than the BAML source for a
    /// reason the caller should surface (today: root functions the native
    /// back end renames around its own root items).
    pub renames: Vec<Rename>,
}

/// A BAML name spelled differently in the generated crate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rename {
    pub fqn: String,
    pub original: String,
    pub generated: String,
    pub reason: String,
}

const RUST_BANNER: &str = "\
// ----------------------------------------------------------------------------
//
//  Welcome to Baml! This crate is your generated SDK: add it to your
//  project as a path dependency and call your BAML functions from Rust.
//
// ----------------------------------------------------------------------------

// This file was generated by BAML: please do not edit it. Instead, edit the
// BAML files and re-generate this code using: baml-cli generate

";

/// Render a Rust source file from structured tokens.
///
/// All Rust code this generator (and the `sdk_tests` harness) produces is
/// built as a `TokenStream` via `quote` — never by string interpolation —
/// so malformed output fails here, at generation time, instead of
/// surfacing as a rustc error in a file the user didn't write. The tokens
/// are parsed back as a full file and pretty-printed; `prettyplease` is
/// the canonical format for generated code (it is not guaranteed to be
/// rustfmt-identical).
///
/// `header` is prepended verbatim: plain `//` comments are the one thing
/// a `TokenStream` cannot carry, so banners and per-file notes travel as
/// a string block above the code.
///
/// Panics when the tokens do not parse as a Rust file — that is a bug in
/// the emitter, never an input-dependent condition.
pub fn render_rust_file(header: &str, tokens: proc_macro2::TokenStream) -> String {
    let file: syn::File = syn::parse2(tokens)
        .unwrap_or_else(|e| panic!("generated tokens do not parse as a Rust file: {e}"));
    format!("{header}{}", prettyplease::unparse(&file))
}

/// Generate the SDK crate for `pool`, embedding `baml_bytecode` (the
/// borsh-encoded `Program` the runtime boots from).
pub fn to_source_code_with_bytecode(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    options: &RustGenOptions,
) -> Generated {
    to_source_code_with_optional_metadata(pool, baml_bytecode, None, options)
}

pub fn to_source_code_with_bytecode_and_metadata(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: &str,
    options: &RustGenOptions,
) -> Generated {
    to_source_code_with_optional_metadata(pool, baml_bytecode, Some(embedded_baml_toml), options)
}

fn to_source_code_with_optional_metadata(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
    options: &RustGenOptions,
) -> Generated {
    to_source_code_for_backend(
        pool,
        baml_bytecode,
        embedded_baml_toml,
        options,
        Backend::Bridge,
    )
}

/// Generate the SDK crate for `pool` with the given back end. The bytecode
/// and embedded manifest are used by the bridge back end only: a native SDK
/// calls a library packed from the same sources instead.
pub fn to_source_code_for_backend(
    pool: &SymbolPool,
    baml_bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
    options: &RustGenOptions,
    backend: Backend,
) -> Generated {
    // `T.Item` is typed where this SDK can (`projections`); every other
    // projection reads as `unknown`.
    let native_backend = backend == Backend::Native;
    let mut view = projections::rust_view(pool);
    // Natively, the methods of interface implementations that are plain
    // methods of their class (`reader.next()`).
    let impl_library_names = if native_backend {
        projections::add_plain_interface_methods(&mut view, pool)
    } else {
        std::collections::HashMap::new()
    };
    let pool = &view;
    // Give each callback's synthetic effect param a readable Rust name before
    // anything else looks at the pool, so the generic, its error union, and
    // that union's variant all read `CbError` rather than `__effect_param_0`.
    let pool = effect_rename::rename_effect_params(pool);
    let pool = &host_types::lower_unrepresentable_literals(&pool);

    let (mut analysis, mut warnings) =
        analyze::analyze_for(pool, options.naming_convention, backend);
    if native_backend {
        analysis.native = native::Tables::new(&analysis, pool);
        analysis.impl_library_names = impl_library_names;
    }
    let analysis = analysis;
    let union_registry = unions::collect(pool, &analysis);

    // Items per module path, keyed for a deterministic tree. Iterate the
    // pool in Name order so both output and warnings are stable. Placement
    // uses the projected module paths (see `names`).
    let mut leaves: BTreeMap<Vec<String>, Vec<LeafItem>> = BTreeMap::new();
    // The stdlib module always exists, even when everything in it is
    // currently skipped — structural parity with the python emitter.
    leaves.entry(vec!["baml".to_string()]).or_default();
    // Every namespace in the pool gets a module, even when all of its
    // symbols are currently skipped: the BAML namespace *tree* is part of
    // the SDK's shape, and an empty module is honest about a namespace
    // whose contents aren't representable yet.
    for name in pool.keys() {
        leaves
            .entry(analysis.names.module_path(name).to_vec())
            .or_default();
    }

    let mut symbols: Vec<_> = pool.iter().collect();
    symbols.sort_by_key(|(name, _)| *name);
    for (name, symbol) in symbols {
        let placement = |analysis: &analyze::Analysis| analysis.names.module_path(name).to_vec();
        match symbol {
            Symbol::Function(function) => {
                let leaf = placement(&analysis);
                let ctx = translate_ty::TyCtx {
                    analysis: &analysis,
                    unions: &union_registry,
                    leaf: &leaf,
                    boxing_for: None,
                    generic_params: &[],
                };
                match emit::function::emit(name, function, &ctx) {
                    Ok(tokens) => leaves
                        .entry(placement(&analysis))
                        .or_default()
                        .push(LeafItem {
                            rank: 0,
                            source_file_path: function.origin.source_file_path.clone(),
                            span_start: function.origin.span_start,
                            tokens,
                        }),
                    Err(warning) => warnings.push(warning),
                }
            }
            Symbol::Class(class) => {
                if !analysis.is_emitted(name) {
                    // Skip warning already recorded by the analysis.
                    continue;
                }
                let leaf = placement(&analysis);
                let ctx = translate_ty::TyCtx {
                    analysis: &analysis,
                    unions: &union_registry,
                    leaf: &leaf,
                    boxing_for: Some(name),
                    generic_params: &[],
                };
                match emit::class::emit(name, class, &ctx) {
                    Ok((tokens, class_warnings)) => {
                        warnings.extend(class_warnings);
                        leaves
                            .entry(placement(&analysis))
                            .or_default()
                            .push(LeafItem {
                                rank: 0,
                                source_file_path: class.origin.source_file_path.clone(),
                                span_start: class.origin.span_start,
                                tokens,
                            });
                    }
                    Err(warning) => warnings.push(warning),
                }
            }
            Symbol::Enum(enum_) => {
                if !analysis.is_emitted(name) {
                    // Skip warning already recorded by the analysis.
                    continue;
                }
                let tokens = if native_backend {
                    emit::enum_::emit_native(name, enum_, &analysis)
                } else {
                    emit::enum_::emit(name, enum_, &analysis.names)
                };
                leaves
                    .entry(placement(&analysis))
                    .or_default()
                    .push(LeafItem {
                        rank: 0,
                        source_file_path: enum_.origin.source_file_path.clone(),
                        span_start: enum_.origin.span_start,
                        tokens,
                    });
            }
            Symbol::TypeAlias(alias) => {
                if !analysis.is_emitted(name) {
                    // Skip warning already recorded by the analysis.
                    continue;
                }
                let leaf = placement(&analysis);
                let ctx = translate_ty::TyCtx {
                    analysis: &analysis,
                    unions: &union_registry,
                    leaf: &leaf,
                    boxing_for: None,
                    generic_params: &[],
                };
                match emit::type_alias::emit(name, alias, &ctx) {
                    Ok(tokens) => leaves
                        .entry(placement(&analysis))
                        .or_default()
                        .push(LeafItem {
                            rank: 0,
                            source_file_path: alias.origin.source_file_path.clone(),
                            span_start: alias.origin.span_start,
                            tokens,
                        }),
                    Err(warning) => warnings.push(warning),
                }
            }
            // The trait of an interface a typed projection names.
            Symbol::Interface(interface) => {
                let leaf = placement(&analysis);
                let ctx = translate_ty::TyCtx {
                    analysis: &analysis,
                    unions: &union_registry,
                    leaf: &leaf,
                    boxing_for: None,
                    generic_params: &[],
                };
                leaves.entry(leaf.clone()).or_default().push(LeafItem {
                    rank: 0,
                    source_file_path: interface.origin.source_file_path.clone(),
                    span_start: interface.origin.span_start,
                    tokens: emit::interface::emit(name, interface, &ctx),
                });
            }
        }
    }

    // Synthesized union enums land after their leaf's own symbols, in
    // shape order.
    for (leaf, union_enum) in union_registry.iter() {
        // A generic union enum's own `<...>` params come into scope so its
        // `TypeVar` arm payloads translate to those Rust generic params.
        let ctx = translate_ty::TyCtx {
            analysis: &analysis,
            unions: &union_registry,
            leaf,
            boxing_for: None,
            generic_params: &union_enum.generic_params,
        };
        match emit::union::emit(union_enum, &ctx) {
            Ok(tokens) => leaves.entry(leaf.clone()).or_default().push(LeafItem {
                rank: 1,
                source_file_path: union_enum.rust_name.clone(),
                span_start: 0,
                tokens,
            }),
            Err(warning) => warnings.push(warning),
        }
    }

    // Rule 6: an alias of a union spliced into a wider union converts into
    // it, once per pair of enums.
    let leaf_paths: Vec<Vec<String>> = leaves.keys().cloned().collect();
    for leaf in leaf_paths {
        for conversion in union_registry.conversions_into(&leaf) {
            if let Some(tokens) = emit::union::conversion(&conversion) {
                leaves.entry(leaf.clone()).or_default().push(LeafItem {
                    rank: 2,
                    source_file_path: conversion.into.rust_name.clone(),
                    span_start: 0,
                    tokens,
                });
            }
        }
    }

    // Close the tree over ancestors so interior namespaces get a module
    // even when no symbol routes directly to them.
    let paths: Vec<Vec<String>> = leaves.keys().cloned().collect();
    for path in paths {
        for depth in 0..path.len() {
            leaves.entry(path[..depth].to_vec()).or_default();
        }
    }

    // Direct children per module, for the `pub mod` declarations.
    let mut children: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
    for path in leaves.keys() {
        if let Some((child, parent)) = path.split_last() {
            children
                .entry(parent.to_vec())
                .or_default()
                .insert(child.clone());
        }
    }

    let has_invocation_types = !native_backend
        && analysis
            .emitted
            .iter()
            .any(|name| name.to_string() == "baml.spawn.CancelToken")
        && analysis
            .emitted
            .iter()
            .any(|name| name.to_string() == "trace.Options");
    let invocation_root = if has_invocation_types {
        quote! {
            mod _invocation;
            pub use _invocation::BamlOptions;
            pub use vendor::trace;
            /// Experimental APIs: these may change independently of the stable SDK.
            pub mod experimental {
                pub use ::baml_bridge::dynamic::{Arguments, Input, Target, Type, TypeBindings, Value};
                /// Call a BAML function or method chosen at runtime, binding its type
                /// parameters from `types`.
                pub async fn invoke(target: Target, args: Arguments, types: TypeBindings, baml: impl ::std::convert::Into<crate::BamlOptions>) -> ::std::result::Result<Value, ::baml_bridge::Error<Value>> {
                    crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
                    ::baml_bridge::dynamic::invoke(target, args, types, ::std::convert::Into::<crate::BamlOptions>::into(baml).into()).await
                }
                /// The blocking twin of [`invoke`].
                pub fn invoke_sync(target: Target, args: Arguments, types: TypeBindings, baml: impl ::std::convert::Into<crate::BamlOptions>) -> ::std::result::Result<Value, ::baml_bridge::Error<Value>> {
                    crate::_runtime::ensure_init().map_err(::baml_bridge::Error::Sdk)?;
                    ::baml_bridge::dynamic::invoke_sync(target, args, types, ::std::convert::Into::<crate::BamlOptions>::into(baml).into())
                }
            }
            pub mod invocation {
                #[derive(Clone)]
                pub struct Invocation(::baml_bridge::host_value::Invocation);
                /// The invocation the running host callback was called in, captured so work it
                /// spawns can inherit it; `None` outside a callback.
                ///
                /// # Errors
                ///
                /// The runtime refused to capture the callback's invocation (it shut down).
                pub fn current() -> ::std::result::Result<::std::option::Option<Invocation>, ::baml_bridge::SdkError> {
                    ::baml_bridge::host_value::Invocation::current().map(|current| current.map(Invocation))
                }
                impl Invocation {
                    /// The invocation's effective cancel token.
                    ///
                    /// # Errors
                    ///
                    /// The token's handle could not be cloned (the runtime shut down).
                    pub fn cancel(&self) -> ::std::result::Result<crate::baml::spawn::CancelToken, ::baml_bridge::DecodeError> { self.0.cancel() }
                    pub fn run<T>(&self, body: impl FnOnce() -> T) -> T { self.0.run(body) }
                    pub fn scope<F: ::std::future::Future>(&self, future: F) -> impl ::std::future::Future<Output = F::Output> + use<F> { self.0.scope(future) }
                }
            }
        }
    } else {
        // Minimal unit-test pools omit bundled stdlib declarations.
        quote! { pub type BamlOptions = ::baml_bridge::invocation::InvocationOptions; }
    };
    if has_invocation_types {
        let trace_leaf = vec!["vendor".to_string(), "trace".to_string()];
        leaves.entry(trace_leaf).or_default().push(LeafItem {
            rank: 0, source_file_path: String::new(), span_start: 0,
            tokens: quote! {
                #[derive(Debug, Clone)]
                pub enum Selection { Options(Options), ReservedSpan(ReservedSpan) }
                impl From<Options> for Selection { fn from(value: Options) -> Self { Self::Options(value) } }
                impl From<ReservedSpan> for Selection { fn from(value: ReservedSpan) -> Self { Self::ReservedSpan(value) } }
            },
        });
    }
    let mut files = HashMap::new();
    if has_invocation_types {
        files.insert(
            PathBuf::from("src/_invocation.rs"),
            FileContent::Text(include_str!("invocation_facade.rs").to_string()),
        );
    }

    files.insert(
        PathBuf::from("Cargo.toml"),
        FileContent::Text(render_manifest_for(options, backend)),
    );
    if !native_backend {
        files.insert(
            PathBuf::from("src/_inlinedbaml.bin"),
            FileContent::Binary(baml_bytecode.to_vec()),
        );
        files.insert(
            PathBuf::from("src/_inlinedbaml.rs"),
            FileContent::Text(render_inlinedbaml_module(embedded_baml_toml)),
        );
        files.insert(
            PathBuf::from("src/_runtime.rs"),
            FileContent::Text(render_runtime_module()),
        );
    }

    for (path, mut items) in leaves {
        items.sort_by(|a, b| {
            (a.rank, &a.source_file_path, a.span_start).cmp(&(
                b.rank,
                &b.source_file_path,
                b.span_start,
            ))
        });
        let mod_decls: Vec<TokenStream> = children
            .get(&path)
            .into_iter()
            .flatten()
            .map(|child| {
                let child = idents::ident(child);
                quote! { pub mod #child; }
            })
            .collect();
        let item_tokens: Vec<TokenStream> = items.into_iter().map(|i| i.tokens).collect();

        let (file_path, tokens) = if path.is_empty() && native_backend {
            let native_root = native::root_items(&analysis);
            (
                PathBuf::from("src/lib.rs"),
                quote! {
                    #![allow(
                        non_camel_case_types,
                        non_snake_case,
                        clippy::doc_lazy_continuation,
                        clippy::type_complexity
                    )]

                    #native_root

                    #(#mod_decls)*
                    #(#item_tokens)*
                },
            )
        } else if path.is_empty() {
            (
                PathBuf::from("src/lib.rs"),
                // BAML names keep their spelling, and docstrings are copied
                // verbatim from BAML sources: their prose need not follow
                quote! {
                    #![allow(
                        non_camel_case_types,
                        non_snake_case,
                        clippy::doc_lazy_continuation,
                        clippy::type_complexity
                    )]

                    // Root BAML names yield to every name this root binds
                    // itself (`names::ROOT_TYPE_NAMES`,
                    // `names::ROOT_VALUE_NAMES`), and root BAML types also to
                    // the modules dependencies live in (`baml`, `vendor`, ...).
                    mod _inlinedbaml;
                    mod _runtime;

                    pub use _runtime::init;
                    /// The `baml_bridge` runtime this SDK calls into. Name the bridge types in
                    /// this SDK's signatures (`Error`, `OptionalArg`, …) through this re-export,
                    /// so they always match the bridge the SDK was built with.
                    #[doc(inline)]
                    pub use ::baml_bridge;
                    #invocation_root

                    #(#mod_decls)*
                    #(#item_tokens)*
                },
            )
        } else {
            // Join with `/` explicitly rather than `PathBuf::push`, which uses
            // the host separator (`\` on Windows) and would make the generated
            // file map keys differ by platform. These are logical output paths
            // (matching the forward-slash literals above), not host paths.
            let file_path = PathBuf::from(format!("src/{}/mod.rs", path.join("/")));
            (
                file_path,
                quote! {
                    #(#mod_decls)*
                    #(#item_tokens)*
                },
            )
        };
        files.insert(
            file_path,
            FileContent::Text(render_rust_file(RUST_BANNER, tokens)),
        );
    }

    if native_backend {
        files.insert(
            PathBuf::from("src/_native.rs"),
            FileContent::Text(native::render_native_module(&analysis, &options.lib_name)),
        );
    }

    // The native crate root declares `init_with_path`, `library_path` and
    // `library_handle` itself, so root functions with those names are
    // renamed on the native back end only: say so.
    let mut renames = Vec::new();
    if native_backend {
        let mut roots: Vec<_> = pool
            .iter()
            .filter(|(name, symbol)| {
                matches!(symbol, Symbol::Function(_))
                    && name.is_local()
                    && name.namespace().is_empty()
                    && names::NATIVE_ROOT_VALUE_NAMES[1..].contains(&name.name().as_str())
            })
            .map(|(name, _)| name)
            .collect();
        roots.sort();
        for name in roots {
            let callable = names::CallableId::Function(name.clone());
            if let Some(generated) = analysis
                .names
                .binding_if_any(&callable, names::Binding::Async)
                && generated != name.name().as_str()
            {
                renames.push(Rename {
                    fqn: name.to_string(),
                    original: name.name().to_string(),
                    generated: generated.to_string(),
                    reason: "the native SDK's crate root declares this name itself".to_string(),
                });
            }
        }
    }

    Generated {
        files,
        warnings,
        renames,
    }
}

struct LeafItem {
    /// Synthesized items (union enums) sort after a leaf's own symbols.
    rank: u8,
    source_file_path: String,
    span_start: u32,
    tokens: TokenStream,
}

/// The embedded bytecode module. The bytes live in the sibling
/// `_inlinedbaml.bin` (`include_bytes!` resolves relative to the
/// containing source file) so rustc never has to parse the program as a
/// byte-string literal.
fn render_inlinedbaml_module(embedded_baml_toml: Option<&str>) -> String {
    let embedded_baml_toml = match embedded_baml_toml {
        Some(manifest) => quote!(::core::option::Option::Some(#manifest)),
        None => quote!(::core::option::Option::None),
    };
    render_rust_file(
        RUST_BANNER,
        quote! {
            /// The compiled BAML program this SDK was generated from, as
            /// borsh-encoded bytecode. The runtime boots from this on the
            /// first call.
            pub(crate) static BYTECODE: &[u8] =
                ::core::include_bytes!("_inlinedbaml.bin");
            pub(crate) static EMBEDDED_BAML_TOML: ::core::option::Option<&str> =
                #embedded_baml_toml;
        },
    )
}

/// The lazy-initialization module: the runtime boots from the embedded
/// bytecode on first call; a failed boot is stored and returned from
/// every subsequent call.
fn render_runtime_module() -> String {
    render_rust_file(
        RUST_BANNER,
        quote! {
            static INIT: ::std::sync::OnceLock<
                ::std::result::Result<(), ::baml_bridge::SdkError>,
            > = ::std::sync::OnceLock::new();

            pub(crate) fn ensure_init() -> ::std::result::Result<(), ::baml_bridge::SdkError> {
                INIT.get_or_init(|| {
                    ::baml_bridge::runtime::initialize_from_bytecode_with_metadata(
                        crate::_inlinedbaml::BYTECODE,
                        crate::_inlinedbaml::EMBEDDED_BAML_TOML,
                    )
                })
                .clone()
            }

            /// Eagerly initialize the BAML runtime this SDK calls into.
            ///
            /// Optional: every generated function initializes lazily on
            /// first call. Call this at startup to surface initialization
            /// failures early and at a predictable point.
            pub fn init() -> ::std::result::Result<(), ::baml_bridge::Error> {
                ensure_init().map_err(::baml_bridge::Error::Sdk)
            }
        },
    )
}

#[cfg_attr(not(test), allow(dead_code))]
fn render_manifest(options: &RustGenOptions) -> String {
    render_manifest_for(options, Backend::Bridge)
}

fn render_manifest_for(options: &RustGenOptions, backend: Backend) -> String {
    let RustGenOptions {
        naming_convention: _,
        package_name,
        lib_name,
        runtime_dep,
        manifest_extra,
        edition,
    } = options;
    // The native runtime is a different package under the same dependency
    // name, so `::baml_bridge::…` paths in generated and user code resolve
    // to whichever runtime the back end uses.
    let runtime_dep = match backend {
        Backend::Bridge => runtime_dep.clone(),
        Backend::Native => {
            let package = backend.runtime_package();
            match runtime_dep.trim().strip_prefix('{') {
                Some(rest) => format!("{{ package = \"{package}\", {}", rest.trim_start()),
                None => format!("{{ package = \"{package}\", version = {runtime_dep} }}"),
            }
        }
    };
    let mut manifest = format!(
        r#"# This file was generated by BAML: please do not edit it. Instead, edit the
# BAML files and re-generate this code using: baml-cli generate

[package]
name = "{package_name}"
version = "0.1.0"
edition = "{edition}"
publish = false
# A BAML namespace `bin` is the module `src/bin/`, which Cargo would
# otherwise build as binaries.
autobins = false

[lib]
name = "{lib_name}"
path = "src/lib.rs"
doctest = false

# The generated crate is its own workspace root. Without this, a cargo
# invocation inside the crate walks up the directory tree, finds an
# unrelated enclosing workspace, and refuses to build because this
# package is not one of its members. Consume the crate as a *path
# dependency*, not a workspace member.
[workspace]

[dependencies]
baml_bridge = {runtime_dep}
serde = {{ version = "1", features = ["derive"], optional = true }}

[features]
# `serde::Serialize` and `serde::Deserialize` for the generated classes,
# enums and unions, in the JSON shape of BAML's own `baml.json`: keys are
# the `@json.rename` or BAML field names, an enum is its variant name, and a
# union is untagged (deserializing takes the first arm that fits, or the arm
# whose literals match when the union has a `@json.fallback` member). A
# `baml.ToJson` or `baml.FromJson` override on one of your classes is not
# applied: `@json` attributes are. BAML standard-library classes, and any class holding a `bigint`,
# `uint8array`, function or handle, directly or nested, get no impls; the
# class docs name the field.
serde = ["dep:serde"]
"#
    );
    if let Some(extra) = manifest_extra {
        manifest.push('\n');
        manifest.push_str(extra);
        if !extra.ends_with('\n') {
            manifest.push('\n');
        }
    }
    manifest
}

#[cfg(test)]
mod tests {
    use baml_sdkgen_types::{Function, Name, Origin, Ty};
    use pretty_assertions::assert_eq;

    use super::*;

    fn options() -> RustGenOptions {
        RustGenOptions {
            naming_convention: NamingConvention::PreserveCase,
            package_name: "baml_sdk".to_string(),
            lib_name: DEFAULT_LIB_NAME.to_string(),
            runtime_dep: "{ path = \"../bridge_rust\" }".to_string(),
            manifest_extra: None,
            edition: "2024".to_string(),
        }
    }

    fn name(pkg: &str, ns: &[&str], leaf: &str) -> Name {
        Name::new(
            baml_base::Name::new(pkg),
            ns.iter().map(|s| baml_base::Name::new(*s)).collect(),
            baml_base::Name::new(leaf),
        )
    }

    /// The generated file at `path`, asserted to be text.
    fn text<'a>(generated: &'a Generated, path: &str) -> &'a str {
        match &generated.files[&PathBuf::from(path)] {
            FileContent::Text(s) => s,
            FileContent::Binary(_) => panic!("{path} is binary, expected text"),
        }
    }

    fn nullary_string_fn(n: &Name) -> Function {
        Function {
            name: n.name().clone(),
            generic_params: Vec::new(),
            docstring: None,
            arguments: Vec::new(),
            return_type: Ty::String,
            throws: None,
            watchers: Vec::new(),
            origin: Origin {
                source_file_path: "main.baml".to_string(),
                span_start: 0,
            },
        }
    }

    fn unary_fn(n: &Name, arg_ty: Ty, return_type: Ty) -> Function {
        let mut function = nullary_string_fn(n);
        function
            .arguments
            .push(baml_sdkgen_types::FunctionArgument {
                injected: false,
                name: baml_base::Name::new("u"),
                docstring: None,
                ty: arg_ty,
                default: None,
            });
        function.return_type = return_type;
        function
    }

    fn class_symbol(
        n: &Name,
        properties: Vec<baml_sdkgen_types::ClassProperty>,
        static_methods: Vec<Function>,
        instance_methods: Vec<Function>,
    ) -> Symbol {
        Symbol::Class(baml_sdkgen_types::Class {
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            name: n.clone(),
            generic_params: Vec::new(),
            docstring: None,
            properties,
            static_methods,
            instance_methods,
            origin: Origin {
                source_file_path: "main.baml".to_string(),
                span_start: 0,
            },
            json_omit_nulls: false,
        })
    }

    /// A generic class with the given `<...>` params and properties (no
    /// methods).
    fn generic_class(n: &Name, params: &[&str], properties: Vec<(&str, Ty)>) -> Symbol {
        Symbol::Class(baml_sdkgen_types::Class {
            crossing: baml_sdkgen_types::ClassCrossing::Fields,
            name: n.clone(),
            generic_params: params.iter().map(|p| baml_base::Name::new(*p)).collect(),
            docstring: None,
            properties: properties
                .into_iter()
                .map(|(field, ty)| baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new(field),
                    docstring: None,
                    ty,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                })
                .collect(),
            static_methods: Vec::new(),
            instance_methods: Vec::new(),
            origin: Origin {
                source_file_path: "main.baml".to_string(),
                span_start: 0,
            },
            json_omit_nulls: false,
        })
    }

    /// `src` with every whitespace character removed — signature
    /// assertions stay stable against the pretty-printer's line wrapping.
    fn flat(src: &str) -> String {
        src.chars().filter(|c| !c.is_whitespace()).collect()
    }

    fn tight(src: &str) -> String {
        flat(src).replace(",)", ")").replace(",>", ">")
    }

    #[test]
    fn multi_arm_unions_synthesize_an_enum_with_from_and_into_params() {
        let n = name("user", &[], "f");
        let union = Ty::Union(Box::new([Ty::Int, Ty::String]));
        let pool = SymbolPool::from([(
            n.clone(),
            Symbol::Function(unary_fn(&n, union.clone(), union)),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub enum IntOrString"), "{lib}");
        assert!(
            lib.contains("impl ::std::convert::From<::core::primitive::i64> for IntOrString"),
            "{lib}"
        );
        assert!(
            lib.contains("u: impl ::std::convert::Into<crate::IntOrString>"),
            "{lib}"
        );
    }

    #[test]
    fn nullable_multi_arm_unions_wrap_the_enum_in_option() {
        let n = name("user", &[], "f");
        let union = Ty::Union(Box::new([Ty::Int, Ty::String, Ty::Null]));
        let pool = SymbolPool::from([(
            n.clone(),
            Symbol::Function(unary_fn(&n, union.clone(), union)),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(
            lib.contains("::std::option::Option<crate::IntOrString>"),
            "{lib}"
        );
    }

    #[test]
    fn string_arm_with_string_literal_arm_matches_in_written_order() {
        // `string | "draft"`: one value fits both members; it is matched to
        // the first in the order written, as BAML matches it (rule 9).
        let n = name("user", &[], "f");
        let union = Ty::Union(Box::new([
            Ty::String,
            Ty::Literal(
                baml_base::Literal::String("draft".to_string()),
                baml_sdkgen_types::Freshness::Regular,
            ),
        ]));
        let pool =
            SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, union, Ty::String)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(
            lib.contains("pubenumDraftOrString{Draft,String(::std::string::String),}"),
            "{lib}"
        );
    }

    #[test]
    fn recursion_through_a_union_boxes_the_enum_reference() {
        let a = name("user", &[], "A");
        let union_field = Ty::Union(Box::new([Ty::Class(a.clone(), Box::new([])), Ty::Int]));
        let pool = SymbolPool::from([(
            a.clone(),
            Symbol::Class(baml_sdkgen_types::Class {
                crossing: baml_sdkgen_types::ClassCrossing::Fields,
                name: a,
                generic_params: Vec::new(),
                docstring: None,
                properties: vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("x"),
                    docstring: None,
                    ty: union_field,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                static_methods: Vec::new(),
                instance_methods: Vec::new(),
                origin: Origin {
                    source_file_path: "main.baml".to_string(),
                    span_start: 0,
                },
                json_omit_nulls: false,
            }),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(
            lib.contains("pub x: ::std::boxed::Box<crate::AOrInt>"),
            "{lib}"
        );
    }

    #[test]
    fn recursion_through_a_type_alias_boxes_the_alias_reference() {
        // type Part = Text | Extra; type Outer = Part
        // class Extra { part Part, maybe Part?, alt Part | string, outer Outer, parts Part[] }
        // class Holder { part Part } -- outside the cycle
        let part = name("user", &[], "Part");
        let outer = name("user", &[], "Outer");
        let text_class = name("user", &[], "Text");
        let extra = name("user", &[], "Extra");
        let holder = name("user", &[], "Holder");
        let alias = |n: &Name, resolves_to| {
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: n.clone(),
                resolves_to,
                recursive: false,
                origin: Origin {
                    source_file_path: "main.baml".to_string(),
                    span_start: 0,
                },
            })
        };
        let field = |field: &str, ty| baml_sdkgen_types::ClassProperty {
            name: baml_base::Name::new(field),
            docstring: None,
            ty,
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
        };
        let part_ref = Ty::TypeAlias(part.clone());
        let pool = SymbolPool::from([
            (
                part.clone(),
                alias(
                    &part,
                    Ty::Union(Box::new([
                        Ty::Class(text_class.clone(), Box::new([])),
                        Ty::Class(extra.clone(), Box::new([])),
                    ])),
                ),
            ),
            (outer.clone(), alias(&outer, part_ref.clone())),
            (
                text_class.clone(),
                class_symbol(
                    &text_class,
                    vec![field("text", Ty::String)],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                extra.clone(),
                class_symbol(
                    &extra,
                    vec![
                        field("part", part_ref.clone()),
                        field("maybe", Ty::Union(Box::new([part_ref.clone(), Ty::Null]))),
                        field("alt", Ty::Union(Box::new([part_ref.clone(), Ty::String]))),
                        field("outer", Ty::TypeAlias(outer.clone())),
                        field("parts", Ty::List(Box::new(part_ref.clone()))),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                holder.clone(),
                class_symbol(
                    &holder,
                    vec![field("part", part_ref)],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        for expected in [
            "pubstructExtra{pubpart:::std::boxed::Box<crate::Part>,\
             pubmaybe:::std::option::Option<::std::boxed::Box<crate::Part>>,\
             pubalt:::std::boxed::Box<crate::ExtraOrStringOrText>,\
             pubouter:::std::boxed::Box<crate::Outer>,\
             pubparts:::std::vec::Vec<crate::Part>,}",
            "pubstructHolder{pubpart:crate::Part,}",
        ] {
            assert!(lib.contains(expected), "missing `{expected}` in:\n{lib}");
        }
    }

    #[test]
    fn recursion_through_a_tuple_boxes_the_inline_element() {
        let node = name("user", &[], "Node");
        let node_ty = Ty::Class(node.clone(), Box::new([]));
        let next = Ty::Union(Box::new([
            Ty::Tuple(Box::new([node_ty.clone(), Ty::Int])),
            Ty::Null,
        ]));
        let kids = Ty::Tuple(Box::new([Ty::List(Box::new(node_ty))]));
        let pool = SymbolPool::from([(
            node.clone(),
            class_symbol(
                &node,
                vec![
                    baml_sdkgen_types::ClassProperty {
                        name: baml_base::Name::new("next"),
                        docstring: None,
                        ty: next,
                        json_fallback: false,
                        json_flatten: false,
                        json_rename: None,
                    },
                    baml_sdkgen_types::ClassProperty {
                        name: baml_base::Name::new("kids"),
                        docstring: None,
                        ty: kids,
                        json_fallback: false,
                        json_flatten: false,
                        json_rename: None,
                    },
                ],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        assert!(
            flat.contains(
                "pubnext:::std::option::Option<(::std::boxed::Box<crate::Node>,::core::primitive::i64),>"
            ),
            "{lib}"
        );
        assert!(
            lib.contains("pub kids: (::std::vec::Vec<crate::Node>,)"),
            "{lib}"
        );
    }

    #[test]
    fn recursion_through_a_tuple_union_arm_boxes_the_enum_reference() {
        let a = name("user", &[], "A");
        let union_field = Ty::Union(Box::new([
            Ty::Tuple(Box::new([Ty::Class(a.clone(), Box::new([])), Ty::String])),
            Ty::Int,
        ]));
        let pool = SymbolPool::from([(
            a.clone(),
            class_symbol(
                &a,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("x"),
                    docstring: None,
                    ty: union_field,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        assert!(
            lib.contains("pub x: ::std::boxed::Box<crate::AStringTupleOrInt>"),
            "{lib}"
        );
        assert!(
            lib.contains("AStringTuple((crate::A, ::std::string::String))"),
            "{lib}"
        );
    }

    #[test]
    fn recursion_through_a_nullable_tuple_element_boxes_the_enum_reference() {
        let a = name("user", &[], "A");
        let union_field = Ty::Union(Box::new([
            Ty::Tuple(Box::new([
                Ty::Union(Box::new([Ty::Class(a.clone(), Box::new([])), Ty::Null])),
                Ty::Int,
            ])),
            Ty::Bool,
        ]));
        let pool = SymbolPool::from([(
            a.clone(),
            class_symbol(
                &a,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("x"),
                    docstring: None,
                    ty: union_field,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        assert!(
            flat(lib).contains("pubx:::std::boxed::Box<crate::BoolOrOptionalAIntTuple>"),
            "{lib}"
        );
    }

    #[test]
    fn a_null_tuple_element_in_a_union_arm_is_unit() {
        let n = name("user", &[], "f");
        let arg = Ty::Union(Box::new([Ty::Tuple(Box::new([Ty::Null])), Ty::Int]));
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, arg, Ty::String)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        assert!(flat(lib).contains("NullTuple(((),))"), "{lib}");
    }

    #[test]
    fn tuples_wider_than_std_impls_are_native_tuples() {
        for arity in [13, 20, crate::translate_ty::MAX_BRIDGE_TUPLE_ARITY] {
            let n = name("user", &[], "f");
            let mut slots = vec![Ty::Int; arity - 1];
            slots.push(Ty::String);
            let arg = Ty::Tuple(slots.into_boxed_slice());
            let pool =
                SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, arg.clone(), arg)))]);
            let generated = to_source_code_with_bytecode(&pool, &[], &options());
            assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
            let lib = tight(text(&generated, "src/lib.rs"));
            let native = format!(
                "({}::std::string::String)",
                "::core::primitive::i64,".repeat(arity - 1)
            );
            assert!(lib.contains(&format!("u:{native}")), "{lib}");
            assert!(!lib.contains("structTuple"), "{lib}");
        }
    }

    #[test]
    fn a_tuple_wider_than_the_bridge_skips_its_symbol() {
        let n = name("user", &[], "f");
        let arity = crate::translate_ty::MAX_BRIDGE_TUPLE_ARITY + 1;
        let arg = Ty::Tuple(vec![Ty::Int; arity].into_boxed_slice());
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, arg, Ty::String)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert_eq!(generated.warnings.len(), 1, "{:?}", generated.warnings);
        assert!(
            generated.warnings[0]
                .reason
                .contains(&format!("tuple of {arity} slots")),
            "{:?}",
            generated.warnings
        );
        let wide = name("user", &[], "Wide");
        let pool = SymbolPool::from([(
            wide.clone(),
            class_symbol(
                &wide,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("t"),
                    docstring: None,
                    ty: Ty::Tuple(vec![Ty::Int; arity].into_boxed_slice()),
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated
                .warnings
                .iter()
                .any(|w| w.fqn == "user.Wide" && w.reason.contains("tuple of")),
            "{:?}",
            generated.warnings
        );
    }

    #[test]
    fn a_class_with_a_wide_tuple_field_derives_only_clone() {
        let wide = name("user", &[], "Wide");
        let outer = name("user", &[], "Outer");
        let narrow = name("user", &[], "Narrow");
        let field = |field: &str, ty: Ty| baml_sdkgen_types::ClassProperty {
            name: baml_base::Name::new(field),
            docstring: None,
            ty,
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
        };
        let pool = SymbolPool::from([
            (
                wide.clone(),
                class_symbol(
                    &wide,
                    vec![field("t", Ty::Tuple(vec![Ty::Int; 13].into_boxed_slice()))],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                outer.clone(),
                class_symbol(
                    &outer,
                    vec![field(
                        "w",
                        Ty::List(Box::new(Ty::Class(wide.clone(), Box::new([])))),
                    )],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                narrow.clone(),
                class_symbol(
                    &narrow,
                    vec![field("t", Ty::Tuple(vec![Ty::Int; 12].into_boxed_slice()))],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        let serde =
            "#[cfg_attr(feature=\"serde\",derive(::serde::Serialize,::serde::Deserialize))]";
        assert!(
            lib.contains(&format!("#[derive(Clone)]{serde}pubstructWide{{")),
            "{lib}"
        );
        assert!(
            lib.contains("field`t`holdsatupleofmorethan12slots"),
            "{lib}"
        );
        assert!(lib.contains("#[derive(Clone)]"), "{lib}");
        assert!(lib.contains("pubstructOuter{"), "{lib}");
        assert!(
            !lib.contains("#[derive(Debug,Clone,PartialEq)]#[cfg_attr(feature=\"serde\",derive(::serde::Serialize,::serde::Deserialize))]pubstructOuter"),
            "{lib}"
        );
        assert!(
            lib.contains(&format!(
                "#[derive(Debug,Clone,PartialEq)]{serde}pubstructNarrow{{"
            )),
            "{lib}"
        );
    }

    #[test]
    fn a_tuple_wider_than_serde_impls_has_no_serde_form() {
        let wide = name("user", &[], "Wide");
        let pool = SymbolPool::from([(
            wide.clone(),
            class_symbol(
                &wide,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("t"),
                    docstring: None,
                    ty: Ty::Tuple(vec![Ty::Int; 17].into_boxed_slice()),
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(!lib.contains("derive(::serde::Serialize"), "{lib}");
        assert!(lib.contains("tupleofmorethan16slots"), "{lib}");
    }

    #[test]
    fn a_union_with_a_wide_tuple_arm_derives_only_clone() {
        let n = name("user", &[], "f");
        let wide = Ty::Tuple(vec![Ty::Bool; 13].into_boxed_slice());
        let ret = Ty::Union(Box::new([wide, Ty::Int]));
        let narrow = Ty::Union(Box::new([
            Ty::Tuple(vec![Ty::Bool; 12].into_boxed_slice()),
            Ty::String,
        ]));
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, narrow, ret)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        let wide_arm = format!("{}Tuple", "Bool".repeat(13));
        assert!(
            lib.contains(&format!("#[derive(Clone)]pubenum{wide_arm}OrInt{{")),
            "{lib}"
        );
        assert!(
            lib.contains(&format!("arm`{wide_arm}`holdsatupleofmorethan12slots")),
            "{lib}"
        );
        let narrow_arm = format!("{}Tuple", "Bool".repeat(12));
        assert!(
            lib.contains(&format!(
                "#[derive(Debug,Clone,PartialEq)]pubenum{narrow_arm}OrString{{"
            )),
            "{lib}"
        );
    }

    #[test]
    fn wide_and_native_tuples_nest_in_each_other_and_in_unions() {
        let n = name("user", &[], "f");
        let a = name("user", &[], "A");
        let a_ty = Ty::Class(a.clone(), Box::new([]));
        let mut slots = vec![
            Ty::Tuple(Box::new([Ty::Int, Ty::String])),
            Ty::Union(Box::new([Ty::Int, Ty::String, Ty::Null])),
            a_ty,
        ];
        slots.extend(vec![Ty::Bool; 10]);
        let wide = Ty::Tuple(slots.into_boxed_slice());
        let arg = Ty::Tuple(Box::new([wide, Ty::Int]));
        let pool = SymbolPool::from([
            (
                a.clone(),
                class_symbol(&a, Vec::new(), Vec::new(), Vec::new()),
            ),
            (n.clone(), Symbol::Function(unary_fn(&n, arg, Ty::String))),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = tight(text(&generated, "src/lib.rs"));
        assert!(
            lib.contains(&format!(
                "u:(((::core::primitive::i64,::std::string::String),\
                 ::std::option::Option<crate::IntOrString>,crate::A,{}::core::primitive::bool),\
                 ::core::primitive::i64)",
                "::core::primitive::bool,".repeat(9)
            )),
            "{lib}"
        );
    }

    #[test]
    fn recursion_through_a_wide_tuple_boxes_the_inline_element() {
        let node = name("user", &[], "Node");
        let mut slots = vec![Ty::Class(node.clone(), Box::new([]))];
        slots.extend(vec![Ty::Int; 12]);
        let next = Ty::Union(Box::new([Ty::Tuple(slots.into_boxed_slice()), Ty::Null]));
        let pool = SymbolPool::from([(
            node.clone(),
            class_symbol(
                &node,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("next"),
                    docstring: None,
                    ty: next,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                Vec::new(),
            ),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = tight(text(&generated, "src/lib.rs"));
        assert!(
            lib.contains(&format!(
                "pubnext:::std::option::Option<(::std::boxed::Box<crate::Node>,{}::core::primitive::i64)>",
                "::core::primitive::i64,".repeat(11)
            )),
            "{lib}"
        );
        assert!(lib.contains("#[derive(Clone)]"), "{lib}");
        assert!(!lib.contains("#[derive(Debug,Clone,PartialEq)]"), "{lib}");
    }

    #[test]
    fn a_tuple_slot_follows_the_slot_types_own_rules() {
        let unsupported = [
            Ty::Unknown,
            Ty::Media(baml_base::MediaKind::Image),
            Ty::Tuple(Box::new([])),
        ];
        for slot in unsupported {
            for arg in [
                Ty::Tuple(Box::new([Ty::Int, slot.clone()])),
                Ty::Tuple(Box::new([Ty::Tuple(Box::new([slot.clone()])), Ty::Int])),
                Ty::List(Box::new(Ty::Tuple(Box::new([slot.clone(), Ty::Int])))),
                Ty::Union(Box::new([
                    Ty::Tuple(Box::new([slot.clone(), Ty::Int])),
                    Ty::String,
                ])),
            ] {
                let n = name("user", &[], "f");
                let pool = SymbolPool::from([(
                    n.clone(),
                    Symbol::Function(unary_fn(&n, arg, Ty::String)),
                )]);
                let generated = to_source_code_with_bytecode(&pool, &[], &options());
                assert_eq!(
                    generated.warnings.len(),
                    1,
                    "{slot}: {:?}",
                    generated.warnings
                );
                assert_eq!(generated.warnings[0].fqn, "user.f");
                let lib = flat(text(&generated, "src/lib.rs"));
                assert!(!lib.contains("dynamic::Value>"), "{lib}");
            }
            let n = name("user", &[], "f");
            let pool = SymbolPool::from([(
                n.clone(),
                Symbol::Function(unary_fn(&n, Ty::List(Box::new(slot)), Ty::String)),
            )]);
            let generated = to_source_code_with_bytecode(&pool, &[], &options());
            assert!(
                matches!(&generated.warnings[..], [w] if w.fqn == "user.f"),
                "{:?}",
                generated.warnings
            );
        }
    }

    #[test]
    fn unions_inside_tuples_register_in_the_leaf() {
        let n = name("user", &[], "f");
        let arg = Ty::Tuple(Box::new([
            Ty::Union(Box::new([Ty::Int, Ty::String])),
            Ty::Bool,
        ]));
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(unary_fn(&n, arg, Ty::String)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub enum IntOrString"), "{lib}");
        assert!(
            lib.contains("(crate::IntOrString, ::core::primitive::bool)"),
            "{lib}"
        );
    }

    #[test]
    fn empty_pool_emits_crate_skeleton_with_stdlib_module() {
        let generated = to_source_code_with_bytecode(&SymbolPool::default(), &[], &options());
        assert!(generated.warnings.is_empty());
        let mut paths: Vec<_> = generated
            .files
            .keys()
            .map(|p| p.display().to_string())
            .collect();
        paths.sort();
        assert_eq!(
            paths,
            [
                "Cargo.toml",
                "src/_inlinedbaml.bin",
                "src/_inlinedbaml.rs",
                "src/_runtime.rs",
                "src/baml/mod.rs",
                "src/lib.rs",
            ]
        );
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub mod baml;"));
        assert!(lib.contains("pub use ::baml_bridge;"));
        assert!(lib.contains("pub use _runtime::init;"));
    }

    /// The stdlib declarations that turn on the root's invocation API.
    fn facade_pool() -> SymbolPool {
        [
            name("baml", &["spawn"], "CancelToken"),
            name("trace", &[], "Options"),
        ]
        .into_iter()
        .map(|n| {
            let class = class_symbol(&n, Vec::new(), Vec::new(), Vec::new());
            (n, class)
        })
        .collect()
    }

    /// One of Rust's namespaces.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum RustNamespace {
        /// Types, modules and crates.
        Type,
        /// Functions and constructors.
        Value,
    }

    /// The namespace each import of the generated crate root binds its name
    /// in, which the syntax does not say. Written out here rather than read
    /// from `names`, whose tables these tests check.
    const ROOT_IMPORTS: &[(&str, RustNamespace)] = &[
        ("init", RustNamespace::Value),
        ("baml_bridge", RustNamespace::Type),
        ("BamlOptions", RustNamespace::Type),
        ("trace", RustNamespace::Type),
    ];

    /// A name the generated crate root binds.
    #[derive(Debug)]
    enum RootName {
        /// An item: the root's own, or a root BAML symbol's.
        Item(RustNamespace, String),
        /// A namespace's module: a file module with a `mod.rs` of its own.
        Namespace(String),
    }

    fn root_names(generated: &Generated) -> Vec<RootName> {
        use syn::ext::IdentExt;

        fn imports(tree: &syn::UseTree, names: &mut Vec<RootName>) {
            let ident = match tree {
                syn::UseTree::Path(path) => return imports(&path.tree, names),
                syn::UseTree::Group(group) => {
                    for tree in &group.items {
                        imports(tree, names);
                    }
                    return;
                }
                syn::UseTree::Name(name) => name.ident.unraw().to_string(),
                syn::UseTree::Rename(rename) => rename.rename.unraw().to_string(),
                syn::UseTree::Glob(glob) => panic!("the root glob-imports: {}", quote!(#glob)),
            };
            let (_, namespace) = ROOT_IMPORTS
                .iter()
                .find(|(name, _)| *name == ident)
                .unwrap_or_else(|| panic!("add the root's import `{ident}` to `ROOT_IMPORTS`"));
            names.push(RootName::Item(*namespace, ident));
        }

        let lib: syn::File = syn::parse_str(text(generated, "src/lib.rs")).expect("lib.rs parses");
        let mut names = Vec::new();
        for item in &lib.items {
            let bind = |namespace, ident: &syn::Ident| {
                RootName::Item(namespace, ident.unraw().to_string())
            };
            match item {
                syn::Item::Mod(module) => {
                    let ident = module.ident.unraw().to_string();
                    let own_file = PathBuf::from(format!("src/{ident}/mod.rs"));
                    names.push(
                        if module.content.is_none() && generated.files.contains_key(&own_file) {
                            RootName::Namespace(ident)
                        } else {
                            RootName::Item(RustNamespace::Type, ident)
                        },
                    );
                }
                syn::Item::Struct(syn_struct) => {
                    names.push(bind(RustNamespace::Type, &syn_struct.ident));
                    // A tuple or unit struct's constructor is a value.
                    if !matches!(syn_struct.fields, syn::Fields::Named(_)) {
                        names.push(bind(RustNamespace::Value, &syn_struct.ident));
                    }
                }
                syn::Item::Enum(syn_enum) => names.push(bind(RustNamespace::Type, &syn_enum.ident)),
                syn::Item::Type(alias) => names.push(bind(RustNamespace::Type, &alias.ident)),
                syn::Item::Fn(function) => {
                    names.push(bind(RustNamespace::Value, &function.sig.ident));
                }
                syn::Item::Const(constant) => {
                    names.push(bind(RustNamespace::Value, &constant.ident));
                }
                syn::Item::Static(statik) => names.push(bind(RustNamespace::Value, &statik.ident)),
                syn::Item::Use(import) => imports(&import.tree, &mut names),
                syn::Item::Impl(_) => {}
                other => panic!("unexpected root item: {}", quote!(#other)),
            }
        }
        names
    }

    #[test]
    fn the_root_reserves_every_name_it_binds_itself() {
        // The root's own names, and the namespaces it declares modules for.
        let own_names = |pool: &SymbolPool| {
            let generated = to_source_code_with_bytecode(pool, &[], &options());
            let mut items = BTreeSet::new();
            let mut namespaces = Vec::new();
            for root_name in root_names(&generated) {
                match root_name {
                    RootName::Item(namespace, name) => {
                        items.insert((namespace, name));
                    }
                    RootName::Namespace(name) => namespaces.push(name),
                }
            }
            (items, namespaces)
        };
        let reserved: BTreeSet<(RustNamespace, String)> = [
            (RustNamespace::Type, names::ROOT_TYPE_NAMES),
            (RustNamespace::Value, names::ROOT_VALUE_NAMES),
        ]
        .into_iter()
        .flat_map(|(namespace, table)| table.iter().map(move |name| (namespace, name.to_string())))
        .collect();

        let (items, namespaces) = own_names(&facade_pool());
        assert_eq!(namespaces, ["baml", "vendor"]);
        assert_eq!(items, reserved);
        // Without the stdlib's invocation types the root binds fewer names.
        let (items, namespaces) = own_names(&SymbolPool::default());
        assert_eq!(namespaces, ["baml"]);
        assert!(items.is_subset(&reserved), "{items:?}");
    }

    #[test]
    fn root_names_never_clash_with_the_roots_own() {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Declared {
            Class,
            Function,
            Namespace,
        }
        // Spelled like a name the root binds itself, a dependency's module,
        // or a module name rustc treats specially.
        let spellings: Vec<&str> = names::ROOT_TYPE_NAMES
            .iter()
            .chain(names::ROOT_VALUE_NAMES)
            .copied()
            .chain(baml_sdkgen_types::dependency_root_segments())
            .chain(["lib", "main"])
            .collect();
        for naming_convention in [NamingConvention::PreserveCase, NamingConvention::Language] {
            let options = RustGenOptions {
                naming_convention,
                ..options()
            };
            for &spelling in &spellings {
                for declared in [Declared::Class, Declared::Function, Declared::Namespace] {
                    if declared == Declared::Namespace
                        && baml_sdkgen_types::dependency_root_segments()
                            .any(|root| root == spelling)
                    {
                        // BUG: a local namespace spelled like a dependency's
                        // module merges into it (see `namespace_segments`).
                        continue;
                    }
                    let mut pool = facade_pool();
                    match declared {
                        Declared::Class | Declared::Namespace => {
                            let n = if declared == Declared::Class {
                                name("user", &[], spelling)
                            } else {
                                name("user", &[spelling], "Thing")
                            };
                            let class = class_symbol(&n, Vec::new(), Vec::new(), Vec::new());
                            pool.insert(n, class);
                        }
                        Declared::Function => {
                            let n = name("user", &[], spelling);
                            let function = nullary_string_fn(&n);
                            pool.insert(n, Symbol::Function(function));
                        }
                    }
                    let case = format!("{naming_convention}: {declared:?} `{spelling}`");
                    let generated = to_source_code_with_bytecode(&pool, &[], &options);
                    assert!(generated.warnings.is_empty(), "{case}");

                    let mut bound = BTreeMap::<_, usize>::new();
                    for root_name in root_names(&generated) {
                        let key = match root_name {
                            RootName::Item(namespace, name) => (namespace, name),
                            RootName::Namespace(name) => {
                                assert!(
                                    !["lib", "main"].contains(&name.as_str()),
                                    "{case}: `mod {name};`"
                                );
                                (RustNamespace::Type, name)
                            }
                        };
                        *bound.entry(key).or_default() += 1;
                    }
                    let clashes: Vec<_> =
                        bound.into_iter().filter(|(_, count)| *count > 1).collect();
                    assert!(clashes.is_empty(), "{case}: {clashes:?}");
                    // The root's own paths into the stdlib still reach its types.
                    assert!(
                        text(&generated, "src/baml/spawn/mod.rs")
                            .contains("pub struct CancelToken"),
                        "{case}"
                    );
                    assert!(
                        text(&generated, "src/vendor/trace/mod.rs").contains("pub struct Options"),
                        "{case}"
                    );
                }
            }
        }
    }

    #[test]
    fn root_function_emits_sync_and_async_bindings() {
        let n = name("user", &[], "hello_world");
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(nullary_string_fn(&n)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub async fn hello_world()"), "{lib}");
        assert!(lib.contains("pub fn hello_world_sync()"), "{lib}");
        assert!(lib.contains(r#""user.hello_world""#), "{lib}");
    }

    #[test]
    fn functions_with_many_arguments_allow_the_clippy_lint() {
        let n = name("user", &[], "wide_function");
        let mut function = nullary_string_fn(&n);
        function.arguments = (0..8)
            .map(|index| baml_sdkgen_types::FunctionArgument {
                injected: false,
                name: baml_base::Name::new(format!("arg_{index}")),
                docstring: None,
                ty: Ty::String,
                default: None,
            })
            .collect();
        let pool = SymbolPool::from([(n, Symbol::Function(function))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert_eq!(
            lib.matches("#[allow(clippy::too_many_arguments)]").count(),
            4,
            "both sync and async wrappers need the generated-code allowance:\n{lib}"
        );
    }

    #[test]
    fn stream_with_options_counts_options_for_the_clippy_lint() {
        let n = name("user", &[], "wide_function@stream");
        let mut function = nullary_string_fn(&n);
        function.arguments = (0..7)
            .map(|index| baml_sdkgen_types::FunctionArgument {
                injected: false,
                name: baml_base::Name::new(format!("arg_{index}")),
                docstring: None,
                ty: Ty::String,
                default: None,
            })
            .collect();
        let pool = SymbolPool::from([(n, Symbol::Function(function))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert_eq!(
            lib.matches("#[allow(clippy::too_many_arguments)]").count(),
            6,
            "the sync/async stream bindings and their options variants need the allowance:\n{lib}"
        );
    }

    #[test]
    fn functions_with_arguments_carry_the_by_value_note() {
        let with_args = name("user", &[], "takes_one");
        let mut function = nullary_string_fn(&with_args);
        function.docstring = Some("Frobnicates the input.".to_string());
        function.arguments = vec![baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new("x"),
            docstring: None,
            ty: Ty::String,
            default: None,
        }];
        let nullary = name("user", &[], "takes_none");
        let pool = SymbolPool::from([
            (with_args, Symbol::Function(function)),
            (
                nullary.clone(),
                Symbol::Function(nullary_string_fn(&nullary)),
            ),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        // The note follows the BAML docstring after a blank `///` line.
        let note_head = "/// Arguments are passed to the BAML runtime by value:";
        assert!(
            lib.contains(&format!("/// Frobnicates the input.\n///\n{note_head}")),
            "{lib}"
        );
        // Exactly the sync + async bindings of `takes_one` carry the note;
        // `takes_none` has no arguments to mutate, so a count of 2 also
        // proves its absence there.
        assert_eq!(lib.matches(note_head).count(), 4, "{lib}");
    }

    fn typevar(index: u32, name: &str) -> Ty {
        Ty::TypeVar(baml_sdkgen_types::ParamTy::new(
            index,
            baml_base::Name::new(name),
        ))
    }

    #[test]
    fn same_named_union_arms_are_qualified_by_namespace_until_unique() {
        let errors = name("baml", &["errors"], "ParseError");
        let json = name("baml", &["json"], "ParseError");
        let root = name("user", &[], "ParseError");
        let item = name("user", &[], "Item");
        let f = name("user", &[], "f");
        let mut function = unary_fn(
            &f,
            Ty::Union(Box::new([
                Ty::Class(root.clone(), Box::new([])),
                Ty::Class(item.clone(), Box::new([])),
            ])),
            Ty::String,
        );
        function.throws = Some(Ty::Union(Box::new([
            Ty::Class(errors.clone(), Box::new([])),
            Ty::Class(json.clone(), Box::new([])),
            Ty::Class(root.clone(), Box::new([])),
        ])));
        let pool = SymbolPool::from([
            (errors.clone(), generic_class(&errors, &[], vec![])),
            (json.clone(), generic_class(&json, &[], vec![])),
            (root.clone(), generic_class(&root, &[], vec![])),
            (item.clone(), generic_class(&item, &[], vec![])),
            (f, Symbol::Function(function)),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        // Only clashing arms are qualified, and only as far as needed: the
        // root `ParseError` has no namespace to add and keeps its short name.
        assert!(
            lib.contains(
                "pubenumErrorsParseErrorOrJsonParseErrorOrParseError{\
                 ErrorsParseError(crate::baml::errors::ParseError),\
                 JsonParseError(crate::baml::json::ParseError),\
                 ParseError(crate::ParseError),"
            ),
            "{lib}"
        );
        // A union without a clash keeps short names.
        assert!(lib.contains("pubenumItemOrParseError{"), "{lib}");
    }

    #[test]
    fn qualification_continues_past_a_namespace_segment_that_renders_empty() {
        // `_` renders as an empty prefix; the segment above it separates the arms.
        let a = name("user", &["a", "_"], "Foo");
        let b = name("user", &["b", "_"], "Foo");
        let f = name("user", &[], "f");
        let union = Ty::Union(Box::new([
            Ty::Class(a.clone(), Box::new([])),
            Ty::Class(b.clone(), Box::new([])),
        ]));
        let pool = SymbolPool::from([
            (a.clone(), generic_class(&a, &[], vec![])),
            (b.clone(), generic_class(&b, &[], vec![])),
            (f.clone(), Symbol::Function(unary_fn(&f, union, Ty::String))),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(lib.contains("pubenumAFooOrBFoo{"), "{lib}");
    }

    #[test]
    fn union_arms_still_clashing_when_fully_qualified_are_numbered() {
        // `a_b` and `aB` both render as the `AB` prefix: the shared rule
        // numbers the later member.
        let snake = name("user", &["a_b"], "Foo");
        let camel = name("user", &["aB"], "Foo");
        let f = name("user", &[], "f");
        let union = Ty::Union(Box::new([
            Ty::Class(snake.clone(), Box::new([])),
            Ty::Class(camel.clone(), Box::new([])),
        ]));
        let pool = SymbolPool::from([
            (snake.clone(), generic_class(&snake, &[], vec![])),
            (camel.clone(), generic_class(&camel, &[], vec![])),
            (f.clone(), Symbol::Function(unary_fn(&f, union, Ty::String))),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(lib.contains("pubenumABFooOrABFoo2{"), "{lib}");
    }

    #[test]
    fn throwing_functions_carry_an_errors_doc_section() {
        let e = name("user", &[], "ParseError");
        let f = name("user", &[], "load");
        let mut function = nullary_string_fn(&f);
        function.docstring = Some("Load a document.".to_string());
        function.arguments = vec![arg("path", Ty::String)];
        function.throws = Some(Ty::Class(e.clone(), Box::new([])));
        let pool = SymbolPool::from([
            (e.clone(), generic_class(&e, &[], vec![])),
            (f, Symbol::Function(function)),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        // The section comes LAST (after the by-value note — rustdoc folds
        // everything after a heading into that section), on both bindings.
        let section = "/// # Errors\n///\n/// Throws `ParseError`.\npub";
        assert_eq!(lib.matches(section).count(), 2, "{lib}");
        assert!(
            lib.contains("/// are never written back to the caller's values.\n///\n/// # Errors"),
            "{lib}"
        );
    }

    fn arg(name: &str, ty: Ty) -> baml_sdkgen_types::FunctionArgument {
        baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new(name),
            docstring: None,
            ty,
            default: None,
        }
    }

    #[test]
    fn generic_function_binds_type_params_and_sends_type_args() {
        // identity<T>(x: T) -> T
        let n = name("user", &[], "identity");
        let mut f = nullary_string_fn(&n);
        f.generic_params = vec![baml_base::Name::new("T")];
        f.arguments = vec![arg("x", typevar(0, "T"))];
        f.return_type = typevar(0, "T");
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        // The TypeVar becomes a `BamlValue`-bounded Rust generic on both the
        // sync and async bindings; the arg and return position resolve to it.
        assert!(
            flat.contains("pubasyncfnidentity<T:::baml_bridge::BamlValue>"),
            "{lib}"
        );
        assert!(
            flat.contains("pubfnidentity_sync<T:::baml_bridge::BamlValue>"),
            "{lib}"
        );
        assert!(
            flat.contains("x:T"),
            "arg resolves to the type param:\n{lib}"
        );
        assert_eq!(
            flat.matches(
                "->::std::result::Result<T,::baml_bridge::Error<::core::convert::Infallible>>"
            )
            .count(),
            4,
            "return resolves to the type param on both bindings:\n{lib}"
        );
        // The concrete binding is sent explicitly, keyed by the TypeVar
        // name, on both the sync and async bindings.
        let type_arg = concat!(
            "::baml_bridge::encode::type_args(::std::vec![(\"T\",",
            "<Tas::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty()"
        );
        assert_eq!(flat.matches(type_arg).count(), 4, "{lib}");
    }

    #[test]
    fn generic_function_with_return_only_type_params_still_binds_them() {
        // two_type_args<A, B>() -> string : A and B appear only in the body
        // (via the wire type args), never in the Rust signature — so the
        // only thing that keeps them "used" is the explicit binding.
        let n = name("user", &[], "two_type_args");
        let mut f = nullary_string_fn(&n);
        f.generic_params = vec![baml_base::Name::new("A"), baml_base::Name::new("B")];
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let flat = flat(text(&generated, "src/lib.rs"));
        assert!(
            flat.contains(
                "pubasyncfntwo_type_args<A:::baml_bridge::BamlValue,B:::baml_bridge::BamlValue>()"
            ),
            "{flat}"
        );
        assert!(flat.contains("(\"A\",<Aas"), "{flat}");
        assert!(flat.contains("(\"B\",<Bas"), "{flat}");
    }

    #[test]
    fn typevar_in_a_union_synthesizes_a_generic_union_enum() {
        // tag_or_value<T>(x: T | string | null) -> string : `T` in a union
        // synthesizes a generic enum `TOrString<T>`, wrapped in `Option` for
        // the null arm. The function's param accepts it via `impl Into<_>`.
        let n = name("user", &[], "tag_or_value");
        let mut f = nullary_string_fn(&n);
        f.generic_params = vec![baml_base::Name::new("T")];
        f.arguments = vec![arg(
            "x",
            Ty::Union(Box::new([typevar(0, "T"), Ty::String, Ty::Null])),
        )];
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        // The generic enum: `T` variant holds `T`, `String` holds a String.
        assert!(
            flat.contains(
                "pubenumStringOrT<T:::baml_bridge::BamlValue>{String(::std::string::String),T(T),}"
            ),
            "{lib}"
        );
        // The concrete arm gets a `From`; the `TypeVar` arm does not
        // (coherence) — so exactly one `From` impl on the enum.
        assert!(
            flat.contains(
                "impl<T:::baml_bridge::BamlValue>::std::convert::From<::std::string::String>forStringOrT<T>"
            ),
            "{lib}"
        );
        assert_eq!(flat.matches("::std::convert::From").count(), 1, "{lib}");
        // The param references the generic enum wrapped in `Option`.
        assert!(
            flat.contains("x:impl::std::convert::Into<::std::option::Option<crate::StringOrT<T>>>"),
            "{lib}"
        );
    }

    #[test]
    fn generic_union_field_makes_the_enclosing_class_representable() {
        // ContainerShapes<T> { mixed: T | string | null } — the union field
        // becomes `Option<TOrString<T>>`, and the class now emits (it used
        // to skip on the TypeVar-union field). The enum shares the class's
        // `T`.
        let c = name("user", &[], "ContainerShapes");
        let mixed = Ty::Union(Box::new([typevar(0, "T"), Ty::String, Ty::Null]));
        let pool =
            SymbolPool::from([(c.clone(), generic_class(&c, &["T"], vec![("mixed", mixed)]))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let flat = flat(text(&generated, "src/lib.rs"));
        assert!(
            flat.contains("pubstructContainerShapes<T:::baml_bridge::BamlValue>"),
            "{flat}"
        );
        assert!(
            flat.contains("pubmixed:::std::option::Option<crate::StringOrT<T>>"),
            "{flat}"
        );
        assert!(
            flat.contains("pubenumStringOrT<T:::baml_bridge::BamlValue>"),
            "{flat}"
        );
    }

    #[test]
    fn multiple_typevars_in_a_union_parameterize_the_enum() {
        // two_in_union<T, U>(x: T | U | int) -> string : the enum is generic
        // over both, in first-appearance order; only the concrete `int` arm
        // gets a `From`.
        let n = name("user", &[], "two_in_union");
        let mut f = nullary_string_fn(&n);
        f.generic_params = vec![baml_base::Name::new("T"), baml_base::Name::new("U")];
        f.arguments = vec![arg(
            "x",
            Ty::Union(Box::new([typevar(0, "T"), typevar(1, "U"), Ty::Int])),
        )];
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let flat = flat(text(&generated, "src/lib.rs"));
        assert!(
            flat.contains(
                "pubenumIntOrTOrU<T:::baml_bridge::BamlValue,U:::baml_bridge::BamlValue>"
            ),
            "{flat}"
        );
        assert!(
            flat.contains("Int(::core::primitive::i64),T(T),U(U),"),
            "{flat}"
        );
        // Only the `int` arm converts; `T` and `U` do not.
        assert_eq!(flat.matches("::std::convert::From<").count(), 1, "{flat}");
        assert!(
            flat.contains("From<::core::primitive::i64>forIntOrTOrU<T,U>"),
            "{flat}"
        );
    }

    #[test]
    fn generic_class_emits_bounded_struct_and_wire_type_args() {
        // GenericBox<T> { value: T }
        let b = name("user", &[], "GenericBox");
        let pool = SymbolPool::from([(
            b.clone(),
            generic_class(&b, &["T"], vec![("value", typevar(0, "T"))]),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "{:?}",
            generated.warnings.first().map(|w| &w.reason)
        );
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        // Struct + impl carry the `BamlValue`-bounded param; the field
        // resolves to it.
        assert!(
            flat.contains("pubstructGenericBox<T:::baml_bridge::BamlValue>{pubvalue:T,}"),
            "{lib}"
        );
        assert!(
            flat.contains(
                "impl<T:::baml_bridge::BamlValue>::baml_bridge::baml_value::internal::__BamlValuePrivateforGenericBox<T>"
            ),
            "{lib}"
        );
        // The type descriptor carries the concrete type arg; an instance is
        // stated with the type args of the slot it fills (which defaults to
        // that descriptor), and its `T` field fills the slot of the first.
        let type_args = concat!(
            "::std::vec![<Tas::baml_bridge::baml_value::internal::__BamlValuePrivate>",
            "::baml_ty()]"
        );
        assert_eq!(flat.matches(type_args).count(), 1, "{lib}");
        assert!(
            flat.contains(concat!(
                "let__baml_type_args=::baml_bridge::baml_value::internal::class_slot_args::",
                "<Self,>(slot,\"user.GenericBox\",1usize);"
            )),
            "{lib}"
        );
        assert!(flat.contains("&__baml_type_args[0usize].clone(),"), "{lib}");
    }

    /// A literal or enum-variant type translates to its base Rust type, but
    /// a value is stated under the type its slot declares: `"a"[]` is a
    /// `Vec<String>` stated `"a"[]`, never `string[]`, which a value of the
    /// slot's type does not inhabit.
    #[test]
    fn literal_and_variant_slots_are_stated_as_declared() {
        let color = name("user", &[], "Color");
        let generic_box = name("user", &[], "Box");
        let tagged = name("user", &[], "Tagged");
        let f = name("user", &[], "f");
        let lit_a = || {
            Ty::Literal(
                baml_base::Literal::String("a".into()),
                baml_sdkgen_types::Freshness::Regular,
            )
        };
        let lit_a_list = || Ty::List(Box::new(lit_a()));
        let red = Ty::EnumVariant(color.clone(), baml_base::Name::new("Red"));
        let variant = |variant: &str| baml_sdkgen_types::EnumVariant {
            name: baml_base::Name::new(variant),
            docstring: None,
            value: variant.to_string(),
            json_rename: None,
        };
        let mut function = nullary_string_fn(&f);
        function.arguments = vec![
            arg("tags", lit_a_list()),
            arg("reds", Ty::List(Box::new(red.clone()))),
            arg("boxed", Ty::Class(generic_box.clone(), Box::new([lit_a()]))),
            arg(
                "choice",
                Ty::Union(Box::new([Ty::List(Box::new(red)), Ty::Int])),
            ),
            arg(
                "cb",
                Ty::Function {
                    params: Box::new([]),
                    ret: Box::new(lit_a_list()),
                    throws: Box::new(Ty::Never),
                },
            ),
        ];
        let pool = SymbolPool::from([
            (
                color.clone(),
                Symbol::Enum(baml_sdkgen_types::Enum {
                    name: color,
                    docstring: None,
                    variants: vec![variant("Red"), variant("Green")],
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            ),
            (
                generic_box.clone(),
                generic_class(&generic_box, &["T"], vec![("value", typevar(0, "T"))]),
            ),
            (
                tagged.clone(),
                generic_class(&tagged, &[], vec![("tags", lit_a_list())]),
            ),
            (f, Symbol::Function(function)),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "{:?}",
            generated.warnings.first().map(|w| &w.reason)
        );
        let lib = text(&generated, "src/lib.rs");
        // The pretty-printer adds a trailing comma wherever it wraps a list.
        let canonical = |src: &str| {
            flat(src)
                .replace(",)", ")")
                .replace(",]", "]")
                .replace(",>", ">")
        };
        let flat = canonical(lib);
        let internal = "::baml_bridge::baml_value::internal::";
        let literal_a = format!(
            "{internal}literal_ty(::baml_bridge::wire::baml_ty_literal::Literal::StringValue(\"a\".to_string()))"
        );
        let literal_a_list = format!("{internal}list_ty({literal_a})");
        let red_list =
            format!("{internal}list_ty({internal}enum_variant_ty(\"user.Color\",\"Red\"))");
        // The Rust types are the base types.
        assert!(
            flat.contains("tags:::std::vec::Vec<::std::string::String>"),
            "{lib}"
        );
        assert!(flat.contains("reds:::std::vec::Vec<crate::Color>"), "{lib}");
        assert!(
            flat.contains("boxed:impl::std::borrow::Borrow<crate::Box<::std::string::String>>"),
            "{lib}"
        );
        // Each argument is stated as declared.
        // A class-typed parameter is taken by `Borrow` and encoded through it.
        for (param, value, slot) in [
            ("tags", "&tags".to_string(), literal_a_list.clone()),
            ("reds", "&reds".to_string(), red_list.clone()),
            (
                "boxed",
                "::std::borrow::Borrow::<crate::Box<::std::string::String>>::borrow(&boxed)"
                    .to_string(),
                format!("{internal}class_ty(\"user.Box\",::std::vec![{literal_a}])"),
            ),
            (
                "choice",
                "&choice".to_string(),
                format!("{internal}union_ty(::std::vec![{red_list},{internal}primitive_ty("),
            ),
        ] {
            assert!(
                flat.contains(&canonical(&format!(
                    "__baml_arguments.value(\"{param}\",{value},&{slot}"
                ))),
                "`{param}` is not stated as declared:\n{lib}"
            );
        }
        // The callback states its declared return type, which its results fill.
        assert!(
            flat.contains(&canonical(&format!(
                "__baml_arguments.callable(\"cb\",cb,&[],::baml_bridge::host_value::CallableTy::new(::std::vec![],{literal_a_list},"
            ))),
            "{lib}"
        );
        // A field is stated as declared, and a union arm is its declared type.
        assert!(
            flat.contains(&canonical(&format!(
                "(\"tags\",{internal}__BamlValuePrivate::to_baml_in(&self.tags,&{literal_a_list},encoder,)?,)"
            ))),
            "{lib}"
        );
        assert!(
            flat.contains(&canonical(&format!(
                "::baml_bridge::decode::selected_type_matches(&{red_list},&selected_type)"
            ))),
            "{lib}"
        );
    }

    #[test]
    fn recursive_generic_class_boxes_the_self_reference() {
        // GenericRecursive<T> { value: T, next: GenericRecursive<T>? }
        let r = name("user", &[], "GenericRecursive");
        let next_ty = Ty::Union(Box::new([
            Ty::Class(r.clone(), Box::new([typevar(0, "T")])),
            Ty::Null,
        ]));
        let pool = SymbolPool::from([(
            r.clone(),
            generic_class(
                &r,
                &["T"],
                vec![("value", typevar(0, "T")), ("next", next_ty)],
            ),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "{:?}",
            generated.warnings.first().map(|w| &w.reason)
        );
        let lib = text(&generated, "src/lib.rs");
        // The self-referential field boxes, and the box wraps the fully
        // parameterized `GenericRecursive<T>`.
        assert!(
            flat(lib).contains(
                "pubnext:::std::option::Option<::std::boxed::Box<crate::GenericRecursive<T>>>"
            ),
            "{lib}"
        );
    }

    #[test]
    fn generic_class_resolves_in_function_signatures() {
        // GenericBox<T>; wrap<T>(x: T) -> GenericBox<T>; consume(x: GenericBox<int>) -> int
        let b = name("user", &[], "GenericBox");
        let mut wrap = nullary_string_fn(&name("user", &[], "wrap"));
        wrap.generic_params = vec![baml_base::Name::new("T")];
        wrap.arguments = vec![arg("x", typevar(0, "T"))];
        wrap.return_type = Ty::Class(b.clone(), Box::new([typevar(0, "T")]));
        let mut consume = nullary_string_fn(&name("user", &[], "consume"));
        consume.arguments = vec![arg("x", Ty::Class(b.clone(), Box::new([Ty::Int])))];
        consume.return_type = Ty::Int;
        let pool = SymbolPool::from([
            (
                b.clone(),
                generic_class(&b, &["T"], vec![("value", typevar(0, "T"))]),
            ),
            (name("user", &[], "wrap"), Symbol::Function(wrap)),
            (name("user", &[], "consume"), Symbol::Function(consume)),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "{:?}",
            generated.warnings.first().map(|w| &w.reason)
        );
        let flat = flat(text(&generated, "src/lib.rs"));
        // A generic instantiation over the fn's own param, and a concrete one.
        assert!(
            flat.contains("->::std::result::Result<crate::GenericBox<T>,"),
            "{flat}"
        );
        assert!(
            flat.contains("x:impl::std::borrow::Borrow<crate::GenericBox<::core::primitive::i64>>"),
            "{flat}"
        );
    }

    #[test]
    fn class_arguments_accept_a_value_or_a_reference() {
        // class Client { url string; merge(self, other: Client) -> string }
        // call(client: Client, n: int, s: string, many: Client[],
        //      maybe: Client?, fallback: Client = <expr>) -> string
        let c = name("user", &[], "Client");
        let client = Ty::Class(c.clone(), Box::new([]));
        let mut merge = nullary_string_fn(&name("user", &[], "merge"));
        merge.arguments = vec![arg("other", client.clone())];
        let mut call = nullary_string_fn(&name("user", &[], "call"));
        let mut fallback = arg("fallback", client.clone());
        fallback.default =
            Some(baml_sdkgen_types::FunctionArgumentDefault::Expression { source: None });
        call.arguments = vec![
            arg("client", client.clone()),
            arg("n", Ty::Int),
            arg("s", Ty::String),
            arg("many", Ty::List(Box::new(client.clone()))),
            arg("maybe", Ty::Union(Box::new([client, Ty::Null]))),
            fallback,
        ];
        let pool = SymbolPool::from([
            (
                c.clone(),
                class_symbol(
                    &c,
                    vec![baml_sdkgen_types::ClassProperty {
                        name: baml_base::Name::new("url"),
                        docstring: None,
                        ty: Ty::String,
                        json_fallback: false,
                        json_flatten: false,
                        json_rename: None,
                    }],
                    Vec::new(),
                    vec![merge],
                ),
            ),
            (name("user", &[], "call"), Symbol::Function(call)),
        ]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        // A direct class parameter takes `impl Borrow<Class>` and is encoded
        // through it, on all four bindings of the function and the method.
        for param in ["client", "other"] {
            assert_eq!(
                flat.matches(&format!("{param}:impl::std::borrow::Borrow<crate::Client>"))
                    .count(),
                4,
                "{lib}"
            );
            assert_eq!(
                flat.matches(&format!(
                    "(\"{param}\",::std::borrow::Borrow::<crate::Client>::borrow(&{param}),"
                ))
                .count(),
                4,
                "{lib}"
            );
        }
        // Everything else keeps its shape: primitives, strings, lists and
        // optionals by value; defaulted parameters through `OptionalArg`.
        for param in [
            "n:::core::primitive::i64",
            "s:::std::string::String",
            "many:::std::vec::Vec<crate::Client>",
            "maybe:::std::option::Option<crate::Client>",
            "fallback:impl::std::convert::Into<::baml_bridge::OptionalArg<crate::Client>>",
        ] {
            assert_eq!(flat.matches(param).count(), 4, "{param}:\n{lib}");
        }
        // Nothing else borrows: 8 parameters plus 8 encodings.
        assert_eq!(flat.matches("::std::borrow::Borrow").count(), 16, "{lib}");
    }

    #[test]
    fn generic_class_instance_methods_bind_class_params_first() {
        // GenericBox<T> with `get(self) -> string` and
        // `pair_with<U>(self, other: U) -> string`: methods land in a
        // generic `impl` block; the wire bindings send the class params
        // ahead of the method's own (De Bruijn order).
        let b = name("user", &[], "GenericBox");
        let Symbol::Class(mut class) = generic_class(&b, &["T"], vec![("value", typevar(0, "T"))])
        else {
            unreachable!("generic_class builds a class")
        };
        class
            .instance_methods
            .push(nullary_string_fn(&name("user", &[], "get")));
        class.instance_methods.push({
            let mut m = nullary_string_fn(&name("user", &[], "pair_with"));
            m.generic_params = vec![baml_base::Name::new("U")];
            m.arguments = vec![arg("other", typevar(1, "U"))];
            m
        });
        let pool = SymbolPool::from([(b, Symbol::Class(class))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        // Methods live in a generic impl block; only the method's own
        // params appear on the fn (the class's come from the header).
        assert!(
            flat.contains("impl<T:::baml_bridge::BamlValue>GenericBox<T>{"),
            "{lib}"
        );
        assert!(flat.contains("pubasyncfnget(&self"), "{lib}");
        assert!(
            flat.contains("pubasyncfnpair_with<U:::baml_bridge::BamlValue>(&self,other:U"),
            "{lib}"
        );
        // `pair_with` binds the class `T` first, then its own `U`.
        assert!(
            flat.contains(concat!(
                "(\"T\",<Tas::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty(),),",
                "(\"U\",<Uas::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty(),)"
            )),
            "{lib}"
        );
        // `get` has no own params but still binds the class `T`:
        // 2 bindings each (sync + async) for `get` and `pair_with`.
        assert_eq!(flat.matches("(\"T\",<Tas").count(), 8, "{lib}");
    }

    #[test]
    fn generic_class_statics_bind_only_their_own_params() {
        // GenericBox<T> with static `make_box<V>(value: V) -> GenericBox<V>`:
        // no receiver exists, so no class TypeVars ride the call — the wire
        // carries only the static's own `V` ("no phantom class params").
        let b = name("user", &[], "GenericBox");
        let Symbol::Class(mut class) = generic_class(&b, &["T"], vec![("value", typevar(0, "T"))])
        else {
            unreachable!("generic_class builds a class")
        };
        class.static_methods.push({
            let mut m = nullary_string_fn(&name("user", &[], "make_box"));
            m.generic_params = vec![baml_base::Name::new("V")];
            m.arguments = vec![arg("value", typevar(0, "V"))];
            m.return_type = Ty::Class(b.clone(), Box::new([typevar(0, "V")]));
            m
        });
        let pool = SymbolPool::from([(b, Symbol::Class(class))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        assert!(
            flat.contains("pubasyncfnmake_box<V:::baml_bridge::BamlValue>(value:V"),
            "{lib}"
        );
        assert!(
            flat.contains("Result<crate::GenericBox<V>,"),
            "the static's own param instantiates the return:\n{lib}"
        );
        // Sync + async each bind exactly `V`; the class `T` is never sent.
        assert_eq!(flat.matches("(\"V\",<Vas").count(), 4, "{lib}");
        assert_eq!(flat.matches("(\"T\",<Tas").count(), 0, "{lib}");
    }

    #[test]
    fn generic_class_with_a_param_unused_by_fields_skips() {
        // Phantom<T> { x: int } — `T` appears in no field, so the emitted
        // struct would be an E0392 "unused parameter". Skip, fail closed.
        let p = name("user", &[], "Phantom");
        let pool = SymbolPool::from([(p.clone(), generic_class(&p, &["T"], vec![("x", Ty::Int)]))]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            !flat(text(&generated, "src/lib.rs")).contains("structPhantom"),
            "must skip"
        );
        assert!(
            generated
                .warnings
                .iter()
                .any(|w| w.fqn == "user.Phantom" && w.reason.contains("non-recursive")),
            "{:?}",
            generated.warnings
        );
    }

    #[test]
    fn generic_class_using_its_param_only_recursively_skips() {
        // GNode<T> { children: GNode<T>[] } — `T` appears only as the arg of
        // the recursive self-reference, so Rust would reject the struct with
        // "type parameter T is only used recursively". Skip, fail closed.
        let g = name("user", &[], "GNode");
        let children = Ty::List(Box::new(Ty::Class(g.clone(), Box::new([typevar(0, "T")]))));
        let pool = SymbolPool::from([(
            g.clone(),
            generic_class(&g, &["T"], vec![("children", children)]),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            !flat(text(&generated, "src/lib.rs")).contains("structGNode"),
            "must skip"
        );
        assert!(
            generated
                .warnings
                .iter()
                .any(|w| w.fqn == "user.GNode" && w.reason.contains("non-recursive")),
            "{:?}",
            generated.warnings
        );
    }

    #[test]
    fn methods_emit_static_and_instance_bindings() {
        let g = name("user", &[], "Greeter");
        let mut create = nullary_string_fn(&name("user", &[], "create"));
        create.arguments.push(baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new("name"),
            docstring: None,
            ty: Ty::String,
            default: None,
        });
        create.return_type = Ty::Class(g.clone(), Box::new([]));
        let who = nullary_string_fn(&name("user", &[], "who"));
        let mut greet = nullary_string_fn(&name("user", &[], "greet"));
        greet.arguments.push(baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new("greeting"),
            docstring: None,
            ty: Ty::String,
            default: None,
        });
        let pool = SymbolPool::from([(
            g.clone(),
            class_symbol(
                &g,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("name"),
                    docstring: None,
                    ty: Ty::String,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                vec![create],
                vec![who, greet],
            ),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("impl Greeter {"), "{lib}");
        // Wire FQNs are `<class fqn>.<method>` — the engine resolves a
        // method like any other function.
        assert!(lib.contains(r#""user.Greeter.create""#), "{lib}");
        assert!(lib.contains(r#""user.Greeter.who""#), "{lib}");
        assert!(lib.contains(r#""user.Greeter.greet""#), "{lib}");
        let flat = flat(lib);
        // Static: plain associated fn. Instance: `&self` receiver.
        assert!(
            flat.contains("pubasyncfncreate(name:::std::string::String"),
            "{lib}"
        );
        assert!(flat.contains("pubfncreate_sync("), "{lib}");
        assert!(flat.contains("pubasyncfnwho(&self"), "{lib}");
        assert!(flat.contains("pubfnwho_sync(&self"), "{lib}");
        assert!(
            flat.contains("pubasyncfngreet(&self,greeting:::std::string::String"),
            "{lib}"
        );
        // The receiver rides the wire as the `"self"` argument, encoded by
        // value like every other argument.
        assert!(flat.contains("__baml_arguments.receiver(self)?;"), "{lib}");
        // Instance methods carry the receiver-aware by-value note (even
        // with no non-receiver arguments); the static factory gets the
        // arguments wording.
        assert!(
            lib.contains("/// The receiver and any arguments are passed to the BAML runtime by"),
            "{lib}"
        );
        assert!(
            lib.contains("/// Arguments are passed to the BAML runtime by value:"),
            "{lib}"
        );
    }

    fn optional(ty: Ty) -> Ty {
        Ty::Union(Box::new([ty, Ty::Null]))
    }

    /// The generated `lib.rs` for one class, flattened, asserting no
    /// warnings.
    fn class_lib(class: Symbol, convention: NamingConvention) -> String {
        let Symbol::Class(ref decl) = class else {
            unreachable!("`class_lib` takes a class");
        };
        let pool = SymbolPool::from([(decl.name.clone(), class)]);
        let generated = to_source_code_with_bytecode(
            &pool,
            &[],
            &RustGenOptions {
                naming_convention: convention,
                ..options()
            },
        );
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        text(&generated, "src/lib.rs").to_string()
    }

    #[test]
    fn constructor_takes_required_fields_and_leaves_optionals_none() {
        // class CreateSetupLinkRequest {
        //   projectId string, maxDeployments int?, name string, type string?
        // }
        let n = name("user", &[], "CreateSetupLinkRequest");
        let lib = class_lib(
            class_symbol(
                &n,
                vec![
                    property("projectId", Ty::String),
                    property("maxDeployments", optional(Ty::Int)),
                    property("name", Ty::String),
                    property("type", optional(Ty::String)),
                ],
                Vec::new(),
                Vec::new(),
            ),
            NamingConvention::Language,
        );
        let flat_lib = flat(&lib);
        // Required fields in declaration order under their Rust names;
        // every optional field `None`.
        assert!(
            flat_lib.contains(concat!(
                "implCreateSetupLinkRequest{",
                "///A`CreateSetupLinkRequest`fromitsrequiredfields,indeclarationorder,",
                "everyoptionalfield`None`.",
            )),
            "{lib}"
        );
        assert!(
            flat_lib.contains(concat!(
                "pubfnnew(project_id:::std::string::String,name:::std::string::String)->Self{",
                "Self{project_id,name,",
                "max_deployments:::std::option::Option::None,",
                "r#type:::std::option::Option::None,}}",
            )),
            "{lib}"
        );
        // The doc shows the struct-update pattern with the real names.
        assert!(
            lib.contains(
                "/// let value = CreateSetupLinkRequest { max_deployments: Some(/* ... */), \
                 ..CreateSetupLinkRequest::new(project_id, name) };"
            ),
            "{lib}"
        );
        // No `Default`: a forgotten required field must not compile.
        assert!(!lib.contains("Default"), "{lib}");
        assert!(!lib.contains("new_without_default"), "{lib}");
    }

    #[test]
    fn constructor_of_an_all_optional_class_takes_no_arguments() {
        let n = name("user", &[], "Filters");
        let lib = class_lib(
            class_symbol(
                &n,
                vec![
                    property("limit", optional(Ty::Int)),
                    property("cursor", optional(Ty::String)),
                ],
                Vec::new(),
                Vec::new(),
            ),
            NamingConvention::PreserveCase,
        );
        let flat_lib = flat(&lib);
        assert!(
            flat_lib.contains(concat!(
                "#[allow(clippy::new_without_default)]pubfnnew()->Self{Self{",
                "limit:::std::option::Option::None,cursor:::std::option::Option::None,}}",
            )),
            "{lib}"
        );
        assert!(
            lib.contains("/// let value = Filters { limit: Some(/* ... */), ..Filters::new() };"),
            "{lib}"
        );
        assert!(!lib.contains("impl ::std::default::Default"), "{lib}");
        assert!(!lib.contains("derive(Default"), "{lib}");
    }

    #[test]
    fn constructor_of_an_all_required_class_takes_every_field() {
        let n = name("user", &[], "Point");
        let empty = name("user", &[], "Empty");
        let lib = class_lib(
            class_symbol(
                &n,
                vec![
                    property("x", Ty::Int),
                    property("label", Ty::String),
                    // A `json` field admits null but is no `Option`.
                    property(
                        "meta",
                        Ty::TypeAlias(Name::from_dotted_path(
                            baml_base::qualified_name::BAML_JSON_JSON,
                        )),
                    ),
                ],
                Vec::new(),
                Vec::new(),
            ),
            NamingConvention::PreserveCase,
        );
        let flat_lib = flat(&lib);
        assert!(
            flat_lib.contains(concat!(
                "pubfnnew(x:::core::primitive::i64,label:::std::string::String,",
                "meta:::baml_bridge::Json,)->Self{Self{x,label,meta}}",
            )),
            "{lib}"
        );
        assert!(
            lib.contains("/// A `Point` from its fields, in declaration order."),
            "{lib}"
        );
        assert!(
            lib.contains("/// let value = Point::new(x, label, meta);"),
            "{lib}"
        );
        assert!(!lib.contains("new_without_default"), "{lib}");

        // A field-less class gets the no-argument constructor too.
        let lib = class_lib(
            class_symbol(&empty, Vec::new(), Vec::new(), Vec::new()),
            NamingConvention::PreserveCase,
        );
        assert!(
            flat(&lib).contains("#[allow(clippy::new_without_default)]pubfnnew()->Self{Self{}}"),
            "{lib}"
        );
    }

    #[test]
    fn constructor_leaves_unboxed_nullable_alias_fields_none() {
        // type MaybeInt = int?; type AlsoMaybeInt = MaybeInt; type Label = string
        // class Holder { a MaybeInt, b AlsoMaybeInt, c Label }
        // type MaybeNode = Node?; class Node { value int, next MaybeNode }
        let alias = |n: &Name, resolves_to| {
            (
                n.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: n.clone(),
                    resolves_to,
                    recursive: false,
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            )
        };
        let maybe_int = name("user", &[], "MaybeInt");
        let also_maybe_int = name("user", &[], "AlsoMaybeInt");
        let label = name("user", &[], "Label");
        let holder = name("user", &[], "Holder");
        let maybe_node = name("user", &[], "MaybeNode");
        let node = name("user", &[], "Node");
        let pool = SymbolPool::from([
            alias(&maybe_int, optional(Ty::Int)),
            alias(&also_maybe_int, Ty::TypeAlias(maybe_int.clone())),
            alias(&label, Ty::String),
            (
                holder.clone(),
                class_symbol(
                    &holder,
                    vec![
                        property("a", Ty::TypeAlias(maybe_int.clone())),
                        property("b", Ty::TypeAlias(also_maybe_int.clone())),
                        property("c", Ty::TypeAlias(label.clone())),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            alias(&maybe_node, optional(Ty::Class(node.clone(), Box::new([])))),
            (
                node.clone(),
                class_symbol(
                    &node,
                    vec![
                        property("value", Ty::Int),
                        property("next", Ty::TypeAlias(maybe_node.clone())),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat_lib = flat(lib);
        assert!(
            flat_lib.contains(concat!(
                "pubfnnew(c:crate::Label)->Self{Self{c,",
                "a:::std::option::Option::None,b:::std::option::Option::None,}}",
            )),
            "{lib}"
        );
        // A boxed alias field is a `Box<_>`, never `None`.
        assert!(
            flat_lib.contains("pubnext:::std::boxed::Box<crate::MaybeNode>"),
            "{lib}"
        );
        assert!(
            flat_lib.contains("next:::std::boxed::Box<crate::MaybeNode>,)->Self{Self{value,next}}"),
            "{lib}"
        );
    }

    #[test]
    fn constructor_of_a_wide_class_allows_the_clippy_lint() {
        let n = name("user", &[], "Wide");
        let lib = class_lib(
            class_symbol(
                &n,
                (0..8)
                    .map(|index| property(&format!("f{index}"), Ty::String))
                    .chain([property("extra", optional(Ty::String))])
                    .collect(),
                Vec::new(),
                Vec::new(),
            ),
            NamingConvention::PreserveCase,
        );
        assert!(
            flat(&lib).contains("#[allow(clippy::too_many_arguments)]pubfnnew(f0:"),
            "{lib}"
        );
    }

    #[test]
    fn generic_class_constructor_is_on_the_generic_impl() {
        // Page<T> { items T[], next T? }
        let n = name("user", &[], "Page");
        let lib = class_lib(
            generic_class(
                &n,
                &["T"],
                vec![
                    ("items", Ty::List(Box::new(typevar(0, "T")))),
                    ("next", optional(typevar(0, "T"))),
                ],
            ),
            NamingConvention::PreserveCase,
        );
        assert!(
            flat(&lib).contains("impl<T:::baml_bridge::BamlValue>Page<T>{"),
            "{lib}"
        );
        assert!(
            flat(&lib).contains(concat!(
                "pubfnnew(items:::std::vec::Vec<T>)->Self{",
                "Self{items,next:::std::option::Option::None,}}",
            )),
            "{lib}"
        );
    }

    #[test]
    fn constructor_yields_new_to_a_baml_method_spelled_new() {
        // class Account { new string, id string?
        //   static function new(...) -> Account; function new_(...) }
        // A field `new` is in the struct's field namespace, so it does not
        // move the constructor; a method binding `new` is in the `impl`
        // namespace, so the BAML method keeps `new` and the constructor
        // takes the next free spelling.
        let n = name("user", &[], "Account");
        let mut factory = nullary_string_fn(&name("user", &[], "new"));
        factory.return_type = Ty::Class(n.clone(), Box::new([]));
        let instance = nullary_string_fn(&name("user", &[], "new_"));
        let lib = class_lib(
            class_symbol(
                &n,
                vec![
                    property("new", Ty::String),
                    property("id", optional(Ty::String)),
                ],
                vec![factory],
                vec![instance],
            ),
            NamingConvention::PreserveCase,
        );
        let flat_lib = flat(&lib);
        assert!(
            flat_lib.contains("pubasyncfnnew()->::std::result::Result<"),
            "{lib}"
        );
        assert!(flat_lib.contains("pubasyncfnnew_(&self"), "{lib}");
        assert!(
            flat_lib.contains(concat!(
                "pubfnnew__(new:::std::string::String)->Self{",
                "Self{new,id:::std::option::Option::None,}}",
            )),
            "{lib}"
        );
        assert!(
            lib.contains("..Account::new__(new) };"),
            "the doc names the allocated spelling:\n{lib}"
        );

        // Without a method in the way, a `new` field leaves `new` free.
        let plain = name("user", &[], "Plain");
        let lib = class_lib(
            class_symbol(
                &plain,
                vec![property("new", Ty::String)],
                Vec::new(),
                Vec::new(),
            ),
            NamingConvention::PreserveCase,
        );
        assert!(
            flat(&lib).contains("pubfnnew(new:::std::string::String)->Self{Self{new}}"),
            "{lib}"
        );
    }

    /// A `reflect.Package`-shaped pool under `crossing`: the declared
    /// `_inner: unknown` field, a static factory, an instance method, and a
    /// user function taking and returning the class.
    fn package_pool(crossing: baml_sdkgen_types::ClassCrossing) -> SymbolPool {
        let package = name("reflect", &[], "Package");
        let package_ty = Ty::Class(package.clone(), Box::new([]));
        let mut current = nullary_string_fn(&name("reflect", &[], "current"));
        current.return_type = package_ty.clone();
        let diagnostics = nullary_string_fn(&name("reflect", &[], "diagnostics"));
        let Symbol::Class(class) = class_symbol(
            &package,
            vec![baml_sdkgen_types::ClassProperty {
                name: baml_base::Name::new("_inner"),
                docstring: None,
                ty: Ty::Unknown,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            vec![current],
            vec![diagnostics],
        ) else {
            unreachable!("class_symbol builds a class")
        };
        let rt = name("user", &[], "rt");
        SymbolPool::from([
            (
                package,
                Symbol::Class(baml_sdkgen_types::Class { crossing, ..class }),
            ),
            (
                rt.clone(),
                Symbol::Function(unary_fn(&rt, package_ty.clone(), package_ty)),
            ),
        ])
    }

    #[test]
    fn opaque_classes_emit_a_handle_wrapper_without_fields() {
        let generated = to_source_code_with_bytecode(
            &package_pool(baml_sdkgen_types::ClassCrossing::Opaque),
            &[],
            &options(),
        );
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let reflect = text(&generated, "src/reflect/mod.rs");
        let flat_reflect = flat(reflect);
        // A private engine handle: no public constructor, no fields (the
        // declared `_inner` is the runtime's own).
        assert!(
            flat_reflect.contains(
                "pubstructPackage(::baml_bridge::baml_value::internal::RuntimeInstance);"
            ),
            "{reflect}"
        );
        // Equal and hashed as the instance it references.
        assert!(
            flat_reflect.contains("impl::std::cmp::PartialEqforPackage{fneq(&self,other:&Self)->bool{self.0==other.0}}"),
            "{reflect}"
        );
        assert!(!reflect.contains("_inner"), "{reflect}");
        assert!(!flat_reflect.contains("pubfnnew("), "{reflect}");
        // Decodes the `ADT_RUNTIME_VALUE` handle naming the class, encodes
        // as the handle.
        assert!(
            flat_reflect.contains(
                r#"::baml_bridge::baml_value::internal::RuntimeInstance::decode(v,"reflect.Package""#
            ),
            "{reflect}"
        );
        assert!(
            flat_reflect.contains("{self.0.to_baml(encoder)}"),
            "{reflect}"
        );
        assert!(!reflect.contains("encode::class"), "{reflect}");
        assert!(!reflect.contains("ClassFields"), "{reflect}");
        // Methods bind as on any class; the receiver is sent as the handle.
        assert!(flat_reflect.contains("pubasyncfncurrent()"), "{reflect}");
        assert!(
            flat_reflect.contains("pubasyncfndiagnostics(&self"),
            "{reflect}"
        );
        assert!(flat_reflect.contains(".receiver(self)?;"), "{reflect}");
        // A typed position names the wrapper, taken by `Borrow` as any class is.
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(
            lib.contains("u:impl::std::borrow::Borrow<crate::reflect::Package>"),
            "{lib}"
        );
    }

    /// A generic opaque class with an instance method over `T`, and a
    /// function returning one at its own `T`.
    fn generic_cache_pool(crossing: baml_sdkgen_types::ClassCrossing) -> SymbolPool {
        let cache = name("user", &[], "Cache");
        let mut get = nullary_string_fn(&name("user", &[], "get"));
        get.return_type = typevar(0, "T");
        let Symbol::Class(class) = class_symbol(&cache, Vec::new(), Vec::new(), vec![get]) else {
            unreachable!("class_symbol builds a class")
        };
        let make = name("user", &[], "make");
        let mut make_fn = nullary_string_fn(&make);
        make_fn.generic_params.push(baml_base::Name::new("T"));
        make_fn.return_type = Ty::Class(cache.clone(), Box::new([typevar(0, "T")]));
        SymbolPool::from([
            (
                cache,
                Symbol::Class(baml_sdkgen_types::Class {
                    crossing,
                    generic_params: vec![baml_base::Name::new("T")],
                    ..class
                }),
            ),
            (make, Symbol::Function(make_fn)),
        ])
    }

    #[test]
    fn a_generic_opaque_class_is_a_wrapper_at_its_type_arguments() {
        let generated = to_source_code_with_bytecode(
            &generic_cache_pool(baml_sdkgen_types::ClassCrossing::Opaque),
            &[],
            &options(),
        );
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat_lib = flat(lib);
        let type_arg = "<Tas::baml_bridge::baml_value::internal::__BamlValuePrivate>::baml_ty()";
        for expected in [
            // The parameter names what the instance is; the wrapper holds no `T`.
            "pubstructCache<T:::baml_bridge::BamlValue>(::baml_bridge::baml_value::internal::RuntimeInstance,::std::marker::PhantomData<fn()->(T,)>,);".to_string(),
            // Decodes the handle naming the class, and states its type arguments.
            r#"RuntimeInstance::decode(v,"user.Cache""#.to_string(),
            format!(r#"class_ty("user.Cache",::std::vec![{type_arg}],)"#),
            // Its methods bind `T` from the receiver's Rust type.
            "impl<T:::baml_bridge::BamlValue>Cache<T>{".to_string(),
            "pubasyncfnget(&self".to_string(),
            "pubfnget_sync(&self".to_string(),
        ] {
            assert!(flat_lib.contains(&expected), "missing {expected} in:\n{lib}");
        }
    }

    /// Negative control: a generic class crossing by its fields with no field
    /// over `T` cannot be a Rust struct, so it skips.
    #[test]
    fn a_generic_class_of_fields_needs_a_field_over_each_parameter() {
        let generated = to_source_code_with_bytecode(
            &generic_cache_pool(baml_sdkgen_types::ClassCrossing::Fields),
            &[],
            &options(),
        );
        assert!(
            generated
                .warnings
                .iter()
                .any(|warning| warning.fqn == "user.Cache"
                    && warning.reason.contains("generic type parameter `T`")),
            "{:?}",
            generated.warnings
        );
    }

    /// Negative control: the same declaration crossing by its fields keeps
    /// the field-by-field shape, so the crossing alone selects the opaque
    /// one (here its `unknown` field is unrepresentable, which skips it).
    #[test]
    fn the_crossing_selects_the_opaque_shape() {
        let generated = to_source_code_with_bytecode(
            &package_pool(baml_sdkgen_types::ClassCrossing::Fields),
            &[],
            &options(),
        );
        assert!(
            generated
                .warnings
                .iter()
                .any(|warning| warning.fqn == "reflect.Package"
                    && warning.reason.contains("field `_inner`")),
            "{:?}",
            generated.warnings
        );
        let reflect = text(&generated, "src/reflect/mod.rs");
        assert!(!reflect.contains("RuntimeInstance"), "{reflect}");
    }

    #[test]
    fn unsupported_methods_skip_individually_without_poisoning_the_class() {
        let w = name("user", &[], "Widget");
        let ok = nullary_string_fn(&name("user", &[], "ok"));
        let mut snap = nullary_string_fn(&name("user", &[], "snap"));
        snap.return_type = Ty::Media(baml_base::MediaKind::Image);
        // A generic method on a non-generic class emits (its own `<T>`),
        // proving `snap`'s skip is per-method, not per-vec.
        let mut pick = nullary_string_fn(&name("user", &[], "pick"));
        pick.generic_params.push(baml_base::Name::new("T"));
        let pool = SymbolPool::from([(
            w.clone(),
            class_symbol(&w, Vec::new(), Vec::new(), vec![ok, snap, pick]),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub struct Widget"), "{lib}");
        let flat = flat(lib);
        assert!(flat.contains("pubasyncfnok(&self"), "{lib}");
        assert!(!flat.contains("fnsnap"), "{lib}");
        assert!(
            flat.contains("pubasyncfnpick<T:::baml_bridge::BamlValue>(&self"),
            "{lib}"
        );
        assert_eq!(generated.warnings.len(), 1, "{:?}", generated.warnings);
        assert_eq!(generated.warnings[0].fqn, "user.Widget.snap");
        assert!(
            generated.warnings[0].reason.contains("media"),
            "{}",
            generated.warnings[0].reason
        );
    }

    #[test]
    fn method_signatures_do_not_box_recursive_class_references() {
        let node = name("user", &[], "Node");
        let next_field = Ty::Union(Box::new([Ty::Class(node.clone(), Box::new([])), Ty::Null]));
        let mut next_or_self = nullary_string_fn(&name("user", &[], "next_or_self"));
        next_or_self.return_type = Ty::Class(node.clone(), Box::new([]));
        let pool = SymbolPool::from([(
            node.clone(),
            class_symbol(
                &node,
                vec![baml_sdkgen_types::ClassProperty {
                    name: baml_base::Name::new("next"),
                    docstring: None,
                    ty: next_field,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                }],
                Vec::new(),
                vec![next_or_self],
            ),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        // The recursive field boxes…
        assert!(
            lib.contains("::std::option::Option<::std::boxed::Box<crate::Node>>"),
            "{lib}"
        );
        // …but a method signature is not a containment site: the field is
        // the only `Box` in the module, so the method's `crate::Node`
        // return stays plain.
        assert_eq!(lib.matches("Box<").count(), 1, "{lib}");
    }

    #[test]
    fn method_union_signatures_register_in_the_leaf_registry() {
        let h = name("user", &[], "Holder");
        let union = Ty::Union(Box::new([Ty::Int, Ty::String]));
        let mut pick = nullary_string_fn(&name("user", &[], "pick"));
        pick.arguments.push(baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new("u"),
            docstring: None,
            ty: union,
            default: None,
        });
        let pool = SymbolPool::from([(
            h.clone(),
            class_symbol(&h, Vec::new(), Vec::new(), vec![pick]),
        )]);

        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty());
        let lib = text(&generated, "src/lib.rs");
        assert!(lib.contains("pub enum IntOrString"), "{lib}");
        assert!(
            lib.contains("u: impl ::std::convert::Into<crate::IntOrString>"),
            "{lib}"
        );
    }

    #[test]
    fn namespaced_function_lands_in_its_module_with_ancestors_closed() {
        let n = name("user", &["a", "b"], "f");
        let pool = SymbolPool::from([(n.clone(), Symbol::Function(nullary_string_fn(&n)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(text(&generated, "src/a/mod.rs").contains("pub mod b;"));
        assert!(text(&generated, "src/a/b/mod.rs").contains("pub async fn f()"));
        assert!(text(&generated, "src/lib.rs").contains("pub mod a;"));
    }

    #[test]
    fn language_naming_respells_bindings_and_keeps_wire_names() {
        let page = name("user", &["deploymentGroups"], "page_result");
        let status = name("user", &["deploymentGroups"], "Status");
        let create_token = name("user", &["deploymentGroups"], "createToken");
        let mut function = nullary_string_fn(&create_token);
        function
            .arguments
            .push(baml_sdkgen_types::FunctionArgument {
                injected: false,
                name: baml_base::Name::new("groupId"),
                docstring: None,
                ty: Ty::String,
                default: None,
            });
        function.return_type = Ty::Class(page.clone(), Box::new([]));
        let mut refresh = nullary_string_fn(&name("user", &[], "refreshToken"));
        refresh.return_type = Ty::Enum(status.clone());
        let pool = SymbolPool::from([
            (create_token, Symbol::Function(function)),
            (
                page.clone(),
                class_symbol(
                    &page,
                    vec![
                        property("nextCursor", Ty::Union(Box::new([Ty::String, Ty::Null]))),
                        property("type", Ty::String),
                    ],
                    Vec::new(),
                    vec![refresh],
                ),
            ),
            (
                status.clone(),
                Symbol::Enum(baml_sdkgen_types::Enum {
                    name: status,
                    docstring: None,
                    variants: vec![baml_sdkgen_types::EnumVariant {
                        name: baml_base::Name::new("NOT_FOUND"),
                        docstring: None,
                        value: "NOT_FOUND".to_string(),
                        json_rename: None,
                    }],
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            ),
        ]);
        let generated = to_source_code_with_bytecode(
            &pool,
            &[],
            &RustGenOptions {
                naming_convention: NamingConvention::Language,
                ..options()
            },
        );
        assert!(text(&generated, "src/lib.rs").contains("pub mod deployment_groups;"));
        let module = flat(text(&generated, "src/deployment_groups/mod.rs"));

        // Bindings take Rust casing; the wire keeps every BAML name.
        assert!(
            module.contains("pubasyncfncreate_token(group_id:"),
            "{module}"
        );
        assert!(module.contains("pubfncreate_token_sync("), "{module}");
        assert!(
            module.contains("pubasyncfncreate_token_with_options("),
            "{module}"
        );
        assert!(
            module.contains("invoke_sync_with_options(\"user.deploymentGroups.createToken\""),
            "{module}"
        );
        assert!(module.contains(".value(\"groupId\",&group_id,"), "{module}");
        assert!(
            module.contains("->::std::result::Result<crate::deployment_groups::PageResult,"),
            "{module}"
        );

        assert!(module.contains("pubstructPageResult{"), "{module}");
        assert!(
            module.contains(
                "#[cfg_attr(feature=\"serde\",serde(rename=\"nextCursor\"))]pubnext_cursor:"
            ),
            "{module}"
        );
        assert!(module.contains("pubr#type:"), "{module}");
        assert!(module.contains("(\"nextCursor\","), "{module}");
        assert!(
            module.contains("next_cursor:fields.take(\"nextCursor\")?"),
            "{module}"
        );
        assert!(
            module.contains("pubasyncfnrefresh_token(&self,"),
            "{module}"
        );

        assert!(
            module.contains("#[cfg_attr(feature=\"serde\",serde(rename=\"NOT_FOUND\"))]NotFound"),
            "{module}"
        );
        assert!(module.contains("Self::NotFound=>\"NOT_FOUND\""), "{module}");
    }

    #[test]
    fn unsupported_symbols_skip_with_a_warning() {
        let n = name("user", &[], "needs_media");
        let mut f = nullary_string_fn(&n);
        f.return_type = Ty::Media(baml_base::MediaKind::Image);
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert_eq!(generated.warnings.len(), 1);
        assert_eq!(generated.warnings[0].fqn, "user.needs_media");
        assert!(generated.warnings[0].reason.contains("media"));
    }

    #[test]
    fn bytecode_ships_as_a_binary_file_pulled_in_by_include_bytes() {
        let generated =
            to_source_code_with_bytecode(&SymbolPool::default(), &[0, 1, 255], &options());
        assert_eq!(
            generated.files[&PathBuf::from("src/_inlinedbaml.bin")],
            FileContent::Binary(vec![0, 1, 255])
        );
        let module = text(&generated, "src/_inlinedbaml.rs");
        assert!(module.contains("BYTECODE"), "{module}");
        assert!(
            module.contains(r#"include_bytes!("_inlinedbaml.bin")"#),
            "{module}"
        );
    }

    #[test]
    fn manifest_is_standalone_workspace_with_injected_dep() {
        let manifest = render_manifest(&options());
        assert!(manifest.contains("[workspace]"));
        assert!(manifest.contains("name = \"baml_sdk\""));
        assert!(manifest.contains("baml_bridge = { path = \"../bridge_rust\" }"));
    }

    #[test]
    fn manifest_names_the_library_after_lib_name() {
        let default = render_manifest(&options());
        assert!(
            default.contains("[lib]\nname = \"baml_sdk\"\n"),
            "{default}"
        );

        let manifest = render_manifest(&RustGenOptions {
            package_name: "alien-api".to_string(),
            lib_name: "alien_api".to_string(),
            ..options()
        });
        assert!(
            manifest.contains("[package]\nname = \"alien-api\"\n"),
            "{manifest}"
        );
        assert!(
            manifest.contains("[lib]\nname = \"alien_api\"\n"),
            "{manifest}"
        );
        assert!(!manifest.contains("baml_sdk"), "{manifest}");
    }

    #[test]
    fn crate_names_exclude_keywords_and_the_crates_the_sdk_depends_on() {
        for valid in ["alien_api", "_private", "sdk2", "baml_sdk"] {
            assert!(is_valid_crate_name(valid), "{valid}");
        }
        for invalid in [
            "",
            "_",
            "AlienApi",
            "alien-api",
            "2sdk",
            "type",
            "crate",
            "self",
            "async",
            "gen",
            "std",
            "core",
            "alloc",
            "baml_bridge",
            "baml_rs",
            "serde",
        ] {
            assert!(!is_valid_crate_name(invalid), "{invalid}");
        }
    }

    #[test]
    fn manifest_extra_is_appended_with_trailing_newline() {
        let mut opts = options();
        opts.manifest_extra = Some("[dev-dependencies]\ntokio = \"1\"".to_string());
        let manifest = render_manifest(&opts);
        assert!(manifest.ends_with("[dev-dependencies]\ntokio = \"1\"\n"));
    }

    fn json_ref() -> Ty {
        Ty::TypeAlias(Name::from_dotted_path(
            baml_base::qualified_name::BAML_JSON_JSON,
        ))
    }

    /// A recursive alias symbol `name = null | bool | … | name[] | map<string, name>`,
    /// the shape of the stdlib's `json`.
    fn json_shaped_alias(name: &Name) -> Symbol {
        let this = Ty::TypeAlias(name.clone());
        Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
            name: name.clone(),
            resolves_to: Ty::Union(Box::new([
                Ty::Null,
                Ty::Bool,
                Ty::Int,
                Ty::Bigint,
                Ty::Float,
                Ty::String,
                Ty::List(Box::new(this.clone())),
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(this),
                },
            ])),
            recursive: true,
            origin: Origin {
                source_file_path: "json.baml".to_string(),
                span_start: 0,
            },
        })
    }

    fn property(field: &str, ty: Ty) -> baml_sdkgen_types::ClassProperty {
        baml_sdkgen_types::ClassProperty {
            name: baml_base::Name::new(field),
            docstring: None,
            ty,
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
        }
    }

    #[test]
    fn canonical_json_emits_as_bridge_json_in_fields_and_signatures() {
        let json_alias = Name::from_dotted_path(baml_base::qualified_name::BAML_JSON_JSON);
        let event = name("user", &[], "Event");
        let echo = name("user", &[], "echo");
        let rt = name("user", &[], "rt");
        let count = name("user", &[], "count");
        let event_ty = Ty::Class(event.clone(), Box::new([]));
        let pool = SymbolPool::from([
            (json_alias.clone(), json_shaped_alias(&json_alias)),
            (
                event.clone(),
                class_symbol(
                    &event,
                    vec![
                        property("payload", json_ref()),
                        property("items", Ty::List(Box::new(json_ref()))),
                        property(
                            "attrs",
                            Ty::Map {
                                key: Box::new(Ty::String),
                                value: Box::new(json_ref()),
                            },
                        ),
                        property("maybe", Ty::Union(Box::new([json_ref(), Ty::Null]))),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                echo.clone(),
                Symbol::Function(unary_fn(&echo, event_ty.clone(), event_ty)),
            ),
            (
                rt.clone(),
                Symbol::Function(unary_fn(&rt, json_ref(), json_ref())),
            ),
            (
                count.clone(),
                Symbol::Function(unary_fn(&count, Ty::List(Box::new(json_ref())), Ty::Int)),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "nothing may be skipped: {:?}",
            generated.warnings
        );

        let lib = flat(text(&generated, "src/lib.rs"));
        for expected in [
            "pubpayload:::baml_bridge::Json,",
            "pubitems:::std::vec::Vec<::baml_bridge::Json>,",
            "pubattrs:::baml_bridge::Map<::std::string::String,::baml_bridge::Json>,",
            "pubmaybe:::std::option::Option<::baml_bridge::Json>,",
            "pubasyncfnecho(u:impl::std::borrow::Borrow<crate::Event>,)->::std::result::Result<crate::Event,",
            "pubasyncfnrt(u:::baml_bridge::Json,)->::std::result::Result<::baml_bridge::Json,",
            "pubasyncfncount(u:::std::vec::Vec<::baml_bridge::Json>,)->::std::result::Result<::core::primitive::i64,",
        ] {
            assert!(lib.contains(expected), "missing `{expected}` in:\n{lib}");
        }
        let json_mod = text(&generated, "src/baml/json/mod.rs");
        assert!(
            flat(json_mod).contains("pubtypejson=::baml_bridge::Json;"),
            "{json_mod}"
        );
    }

    #[test]
    fn json_fields_read_a_missing_key_as_null_through_aliases() {
        let json_alias = Name::from_dotted_path(baml_base::qualified_name::BAML_JSON_JSON);
        let blob = name("user", &[], "Blob");
        let event = name("user", &[], "Event");
        let pool = SymbolPool::from([
            (json_alias.clone(), json_shaped_alias(&json_alias)),
            (
                blob.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: blob.clone(),
                    resolves_to: json_ref(),
                    recursive: false,
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            ),
            (
                event.clone(),
                class_symbol(
                    &event,
                    vec![
                        property("payload", json_ref()),
                        property("aliased", Ty::TypeAlias(blob)),
                        property("maybe", Ty::Union(Box::new([json_ref(), Ty::Null]))),
                        property("count", Ty::Int),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(
            generated.warnings.is_empty(),
            "nothing may be skipped: {:?}",
            generated.warnings
        );
        let lib = flat(text(&generated, "src/lib.rs"));
        let default = "#[cfg_attr(feature=\"serde\",serde(default))]";
        for field in ["payload", "aliased"] {
            assert!(
                lib.contains(&format!("{default}pub{field}:")),
                "`{field}` must read a missing key as null:\n{lib}"
            );
        }
        // `Option` reads a missing key as `None` on its own; a scalar must be present.
        assert_eq!(lib.matches("serde(default)").count(), 2, "{lib}");
    }

    #[test]
    fn canonical_json_needs_no_alias_item_in_the_pool() {
        let rt = name("user", &[], "rt");
        let pool = SymbolPool::from([(
            rt.clone(),
            Symbol::Function(unary_fn(&rt, json_ref(), json_ref())),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        assert!(
            flat(text(&generated, "src/lib.rs")).contains("pubasyncfnrt(u:::baml_bridge::Json,)"),
            "{}",
            text(&generated, "src/lib.rs")
        );
    }

    #[test]
    fn user_aliases_of_canonical_json_resolve_to_bridge_json() {
        let alias = name("user", &[], "Payload");
        let pool = SymbolPool::from([(
            alias.clone(),
            Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                name: alias,
                resolves_to: json_ref(),
                recursive: false,
                origin: Origin {
                    source_file_path: "main.baml".to_string(),
                    span_start: 0,
                },
            }),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        assert!(
            flat(text(&generated, "src/lib.rs")).contains("pubtypePayload=::baml_bridge::Json;"),
            "{}",
            text(&generated, "src/lib.rs")
        );
    }

    #[test]
    fn json_shaped_user_aliases_are_ordinary_recursive_aliases() {
        // Only the stdlib FQN is special: a user alias with the same name
        // and expansion is an ordinary recursive alias, the `pub type` of
        // its union's enum.
        let look_alike = name("user", &["json"], "json");
        let holder = name("user", &[], "Holder");
        let pool = SymbolPool::from([
            (look_alike.clone(), json_shaped_alias(&look_alike)),
            (
                holder.clone(),
                class_symbol(
                    &holder,
                    vec![property("value", Ty::TypeAlias(look_alike.clone()))],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let module = flat(text(&generated, "src/json/mod.rs"));
        assert!(
            module.contains("pubtypejson=::std::option::Option<"),
            "{module}"
        );
        assert!(!module.contains("::baml_bridge::Json"), "{module}");
    }

    #[test]
    fn bare_json_beside_other_union_arms_skips_fail_closed() {
        let f = name("user", &[], "f");
        let union = Ty::Union(Box::new([json_ref(), Ty::Int]));
        let pool = SymbolPool::from([(f.clone(), Symbol::Function(unary_fn(&f, union, Ty::Int)))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert_eq!(generated.warnings.len(), 1, "{:?}", generated.warnings);
        assert_eq!(generated.warnings[0].fqn, "user.f");
        assert!(
            generated.warnings[0]
                .reason
                .contains("overlaps them on the wire"),
            "{}",
            generated.warnings[0].reason
        );
    }

    #[test]
    fn json_container_arms_stay_discriminable_union_arms() {
        let f = name("user", &[], "f");
        let union = Ty::Union(Box::new([Ty::List(Box::new(json_ref())), Ty::String]));
        let pool = SymbolPool::from([(
            f.clone(),
            Symbol::Function(unary_fn(&f, union.clone(), union)),
        )]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = flat(text(&generated, "src/lib.rs"));
        assert!(
            lib.contains("pubenumJsonListOrString{JsonList(::std::vec::Vec<::baml_bridge::Json>),String(::std::string::String),}"),
            "{lib}"
        );
    }

    #[test]
    fn serde_is_an_opt_in_feature_of_the_generated_crate() {
        let manifest = render_manifest(&options());
        assert!(
            manifest.contains(
                "serde = { version = \"1\", features = [\"derive\"], optional = true }\n\n"
            ),
            "{manifest}"
        );
        assert!(
            manifest.contains("[features]\n#") && manifest.contains("\nserde = [\"dep:serde\"]\n"),
            "{manifest}"
        );
    }

    fn string_literal(value: &str) -> Ty {
        Ty::Literal(
            baml_base::Literal::String(value.to_string()),
            baml_sdkgen_types::Freshness::Regular,
        )
    }

    #[test]
    fn json_attributes_shape_the_serde_impls() {
        let vpc = name("user", &[], "Vpc");
        let other = name("user", &[], "Other");
        let config = name("user", &[], "Config");
        let vpc_id = baml_sdkgen_types::ClassProperty {
            json_rename: Some("vpc_id".to_string()),
            ..property("vpcId", Ty::String)
        };
        let mut vpc_symbol = class_symbol(
            &vpc,
            vec![
                property("type", string_literal("byo-vpc")),
                vpc_id,
                property("note", Ty::Union(vec![Ty::String, Ty::Null].into())),
            ],
            vec![],
            vec![],
        );
        if let Symbol::Class(class) = &mut vpc_symbol {
            class.json_omit_nulls = true;
        }
        let raw = baml_sdkgen_types::ClassProperty {
            json_fallback: true,
            ..property(
                "raw",
                Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(json_ref()),
                },
            )
        };
        let extra = baml_sdkgen_types::ClassProperty {
            name: baml_base::Name::new("extra"),
            json_flatten: true,
            json_fallback: false,
            ..raw.clone()
        };
        let network = Ty::Union(
            vec![
                Ty::Class(vpc.clone(), Vec::new().into()),
                Ty::Class(other.clone(), Vec::new().into()),
            ]
            .into(),
        );
        let pool = SymbolPool::from([
            (vpc, vpc_symbol),
            (
                other.clone(),
                class_symbol(
                    &other,
                    vec![property("type", string_literal("UNKNOWN")), raw],
                    vec![],
                    vec![],
                ),
            ),
            (
                config.clone(),
                class_symbol(
                    &config,
                    vec![
                        property("id", Ty::String),
                        property("network", network),
                        extra,
                    ],
                    vec![],
                    vec![],
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        let lib = flat(text(&generated, "src/lib.rs"));
        for expected in [
            // A rename, and an optional field of a `@@json.omit_nulls` class.
            "serde(rename=\"vpc_id\")",
            "serde(default=\"::std::default::Default::default\",skip_serializing_if=\"::std::option::Option::is_none\")",
            // A literal is checked.
            "serde(deserialize_with=\"__baml_literal_3_Vpc_type\")",
            "fn__baml_literal_3_Vpc_type",
            // `@json.flatten` reads with serde and writes declared keys first.
            "serde(flatten)",
            "declared.push(\"id\");declared.push(\"network\");",
            // `@json.fallback` reads and writes the whole object.
            "::serde::Serialize::serialize(&self.raw,serializer)",
            "raw:__baml_raw",
            "__baml_raw.get(\"type\").is_some_and(::baml_bridge::serde_json::Value::is_string)",
            // The union picks by tag, and the fallback takes the rest.
            "ifjson.is_object(){matchjson.get(\"type\"){",
        ] {
            assert!(lib.contains(expected), "missing {expected}: {lib}");
        }
    }

    #[test]
    fn serde_impls_follow_baml_json_behind_the_serde_feature() {
        let doc = name("user", &[], "Doc");
        let shade = name("user", &[], "Shade");
        let variant = |variant: &str| baml_sdkgen_types::EnumVariant {
            name: baml_base::Name::new(variant),
            docstring: None,
            value: variant.to_string(),
            json_rename: None,
        };
        let pool = SymbolPool::from([
            (
                doc.clone(),
                class_symbol(
                    &doc,
                    vec![
                        property("title", Ty::String),
                        property("type", Ty::String),
                        property("crate", Ty::Int),
                        property("shade", Ty::Enum(shade.clone())),
                        property(
                            "speed",
                            Ty::Union(Box::new([string_literal("fast"), Ty::Int, Ty::Null])),
                        ),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
            (
                shade.clone(),
                Symbol::Enum(baml_sdkgen_types::Enum {
                    name: shade,
                    docstring: None,
                    variants: vec![variant("Light"), variant("Self")],
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        let derive =
            "#[cfg_attr(feature=\"serde\",derive(::serde::Serialize,::serde::Deserialize))]";

        // Class keys are the BAML field names: a rename only where the Rust
        // name differs.
        assert!(
            flat.contains(&format!(
                "#[derive(Debug,Clone,PartialEq)]{derive}pubstructDoc{{pubtitle:"
            )),
            "{lib}"
        );
        assert!(
            flat.contains("#[cfg_attr(feature=\"serde\",serde(rename=\"type\"))]pubr#type:"),
            "{lib}"
        );
        assert!(
            flat.contains("#[cfg_attr(feature=\"serde\",serde(rename=\"crate\"))]pubcrate_:"),
            "{lib}"
        );
        // An enum is its variant name.
        assert!(
            flat.contains(&format!(
                "#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]{derive}pubenumShade{{Light,\
                 #[cfg_attr(feature=\"serde\",serde(rename=\"Self\"))]Self_,}}"
            )),
            "{lib}"
        );
        assert_eq!(flat.matches("serde(rename=").count(), 3, "{lib}");
        // A union is untagged: arms serialize as themselves, and
        // deserializing tries them in declaration order.
        assert!(
            flat.contains(
                "#[cfg(feature=\"serde\")]impl::serde::SerializeforFastOrInt{\
                 fnserialize<__S:::serde::Serializer>(&self,serializer:__S,)\
                 ->::std::result::Result<__S::Ok,__S::Error>{matchself{\
                 Self::Fast=>serializer.serialize_str(\"fast\"),\
                 Self::Int(value)=>::serde::Serialize::serialize(value,serializer),}}}"
            ),
            "{lib}"
        );
        let fast = flat.find("ifjson.as_str()==::std::option::Option::Some(\"fast\")");
        let int = flat.find("<::core::primitive::i64as::serde::Deserialize<'de");
        assert!(fast.is_some() && int.is_some() && fast < int, "{lib}");
        assert!(
            flat.contains(
                "#[cfg(feature=\"serde\")]impl<'de>::serde::Deserialize<'de>forFastOrInt"
            ),
            "{lib}"
        );
        // Each impl exactly once: a second copy is a compile error in the
        // generated crate, not a generator warning.
        assert_eq!(
            flat.matches("impl::serde::SerializeforFastOrInt").count(),
            1,
            "{lib}"
        );
        assert_eq!(
            flat.matches("::serde::Deserialize<'de>forFastOrInt")
                .count(),
            1,
            "{lib}"
        );
    }

    #[test]
    fn types_without_a_baml_json_form_get_no_serde_impls() {
        let bytes = name("user", &[], "Bytes");
        let holder = name("user", &[], "Holder");
        let tree = name("user", &[], "Tree");
        let plain_date = name("baml", &["time"], "PlainDate");
        let dated = name("user", &[], "Dated");
        let tree_ty = Ty::Class(tree.clone(), Box::new([]));
        let class = |n: &Name, properties| class_symbol(n, properties, Vec::new(), Vec::new());
        let pool = SymbolPool::from([
            (
                bytes.clone(),
                class(
                    &bytes,
                    vec![property("id", Ty::Int), property("data", Ty::Uint8Array)],
                ),
            ),
            // Lacks impls through `Bytes`, inside a union arm.
            (
                holder.clone(),
                class(
                    &holder,
                    vec![property(
                        "item",
                        Ty::Union(Box::new([Ty::Class(bytes, Box::new([])), Ty::Bigint])),
                    )],
                ),
            ),
            (
                plain_date.clone(),
                class(&plain_date, vec![property("_days", Ty::Int)]),
            ),
            (
                dated.clone(),
                class(
                    &dated,
                    vec![property("on", Ty::Class(plain_date, Box::new([])))],
                ),
            ),
            // Recursion alone keeps them.
            (
                tree.clone(),
                class(
                    &tree,
                    vec![
                        property("children", Ty::List(Box::new(tree_ty.clone()))),
                        property("parent", Ty::Union(Box::new([tree_ty, Ty::Null]))),
                    ],
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let time = flat(text(&generated, "src/baml/time/mod.rs"));
        let flat = flat(lib);
        let note = |field: &str| {
            format!(
                "#[cfg_attr(feature=\"serde\",doc=\"\",doc=\"Notserializablewiththe`serde`feature:\
                 field`{field}`holdsa`bigint`,`uint8array`,function,handle,BAMLstandard-libraryclass,\
                 ortupleofmorethan16slots.\")]"
            )
        };
        assert!(
            flat.contains(&format!("{}pubstructBytes", note("data"))),
            "{lib}"
        );
        assert!(
            flat.contains(&format!("{}pubstructHolder", note("item"))),
            "{lib}"
        );
        assert!(
            flat.contains(&format!("{}pubstructDated", note("on"))),
            "{lib}"
        );
        assert!(
            flat.contains(
                "#[cfg_attr(feature=\"serde\",derive(::serde::Serialize,::serde::Deserialize))]pubstructTree"
            ),
            "{lib}"
        );
        assert_eq!(flat.matches("::serde::Serialize").count(), 1, "{lib}");
        // A standard-library class may render through a `baml.ToJson`
        // override, which a derive cannot follow.
        assert!(
            time.contains(
                "#[cfg_attr(feature=\"serde\",doc=\"\",doc=\"Notserializablewiththe`serde`feature:\
                 BAMLstandard-libraryclasseshavenoserdeimpls.\")]pubstructPlainDate"
            ),
            "{time}"
        );
    }

    #[test]
    fn generic_unions_need_only_the_bounds_serde_derive_infers() {
        // ContainerShapes<T> { mixed: T | string | null }: serde's derive
        // bounds the class's `T` by `Deserialize<'de>`, so the union must
        // not ask for more.
        let c = name("user", &[], "ContainerShapes");
        let mixed = Ty::Union(Box::new([typevar(0, "T"), Ty::String, Ty::Null]));
        let pool =
            SymbolPool::from([(c.clone(), generic_class(&c, &["T"], vec![("mixed", mixed)]))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        assert!(
            flat.contains(
                "impl<T:::baml_bridge::BamlValue+::serde::Serialize>::serde::SerializeforStringOrT<T>"
            ),
            "{lib}"
        );
        assert!(
            flat.contains("impl<'de,T:::baml_bridge::BamlValue+::serde::Deserialize<'de>,>")
                && flat.contains(",>::serde::Deserialize<'de>forStringOrT<T>"),
            "{lib}"
        );
    }

    #[test]
    fn json_values_have_serde_impls() {
        // `baml_bridge::Json` is `serde_json::Value`. The stdlib alias item's
        // expansion has a `bigint` arm, which must not count against it.
        let json_alias = Name::from_dotted_path(baml_base::qualified_name::BAML_JSON_JSON);
        let payload = name("user", &[], "Payload");
        let event = name("user", &[], "Event");
        let pool = SymbolPool::from([
            (json_alias.clone(), json_shaped_alias(&json_alias)),
            (
                payload.clone(),
                Symbol::TypeAlias(baml_sdkgen_types::TypeAlias {
                    name: payload.clone(),
                    resolves_to: json_ref(),
                    recursive: false,
                    origin: Origin {
                        source_file_path: "main.baml".to_string(),
                        span_start: 0,
                    },
                }),
            ),
            (
                event.clone(),
                class_symbol(
                    &event,
                    vec![
                        property("payload", json_ref()),
                        property("maybe", Ty::Union(Box::new([json_ref(), Ty::Null]))),
                        property(
                            "items",
                            Ty::Union(Box::new([Ty::List(Box::new(json_ref())), Ty::String])),
                        ),
                        property("aliased", Ty::TypeAlias(payload)),
                    ],
                    Vec::new(),
                    Vec::new(),
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let lib = text(&generated, "src/lib.rs");
        let flat = flat(lib);
        assert!(
            flat.contains(
                "#[cfg_attr(feature=\"serde\",derive(::serde::Serialize,::serde::Deserialize))]pubstructEvent"
            ),
            "{lib}"
        );
        assert!(
            flat.contains("#[cfg(feature=\"serde\")]impl::serde::SerializeforJsonListOrString"),
            "{lib}"
        );
    }

    /// A callback's open effect is the caller's closure's to decide: its
    /// function type states the effect `unknown`, while the outer binding's
    /// error type is still the closure's.
    #[test]
    fn a_callbacks_open_effect_is_stated_unknown() {
        let n = name("user", &[], "apply");
        let effect = typevar(0, "__effect_param_0");
        let mut f = nullary_string_fn(&n);
        f.return_type = Ty::Int;
        f.throws = Some(effect.clone());
        f.arguments = vec![baml_sdkgen_types::FunctionArgument {
            injected: false,
            name: baml_base::Name::new("cb"),
            docstring: None,
            ty: Ty::Function {
                params: Box::new([]),
                ret: Box::new(Ty::Int),
                throws: Box::new(effect),
            },
            default: None,
        }];
        let pool = SymbolPool::from([(n, Symbol::Function(f))]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        // The pretty-printer adds a trailing comma wherever it wraps a list.
        let lib = flat(text(&generated, "src/lib.rs")).replace(",)", ")");
        let internal = "::baml_bridge::baml_value::internal::";
        assert!(
            lib.contains(&format!(
                "::baml_bridge::host_value::CallableTy::new(::std::vec![],{internal}primitive_ty(::baml_bridge::wire::BamlTyPrimitiveKind::BamlTyPrimitiveInt),{internal}leaf_ty(::baml_bridge::wire::baml_ty::Ty::Unknown(::baml_bridge::wire::BamlTyUnknown{{}})))"
            )),
            "{lib}"
        );
        assert!(lib.contains("Throws=CbError"), "{lib}");
    }

    /// A host's own value is the `baml_bridge::HostValue` handle, stated as the
    /// `baml.host.Value` class, and its class emits nothing.
    #[test]
    fn host_value_class_is_the_host_value_handle() {
        let host_value = name("baml", &["host"], "Value");
        let holder = name("user", &[], "Holder");
        let round_trip = name("user", &[], "round_trip");
        let handle = Ty::Class(host_value.clone(), Box::new([]));
        let mut f = nullary_string_fn(&round_trip);
        f.arguments = vec![arg("handle", handle.clone())];
        f.return_type = handle.clone();
        let Symbol::Class(class) = generic_class(&host_value, &[], Vec::new()) else {
            unreachable!("generic_class builds a class");
        };
        let pool = SymbolPool::from([
            (
                holder.clone(),
                generic_class(&holder, &[], vec![("handle", handle)]),
            ),
            (round_trip, Symbol::Function(f)),
            (
                host_value,
                Symbol::Class(baml_sdkgen_types::Class {
                    crossing: baml_sdkgen_types::ClassCrossing::HostValue,
                    ..class
                }),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        assert!(generated.warnings.is_empty(), "{:?}", generated.warnings);
        let files = generated
            .files
            .into_iter()
            .filter_map(|(path, file)| match file {
                FileContent::Text(text) => Some((path, text)),
                FileContent::Binary(_) => None,
            })
            .collect::<std::collections::BTreeMap<_, _>>();
        let flat_lib = flat(&files[std::path::Path::new("src/lib.rs")]);
        assert!(
            flat_lib.contains("pubhandle:::baml_bridge::HostValue"),
            "{flat_lib}"
        );
        assert!(
            flat_lib.contains("class_ty(\"baml.host.Value\""),
            "{flat_lib}"
        );
        let host = &files[std::path::Path::new("src/baml/host/mod.rs")];
        assert!(!flat(host).contains("structValue"), "{host}");
    }

    /// A class with a crossing of its own emits nothing: a capability is the
    /// `baml_bridge` type wherever a type names it (and a class holding one
    /// is emitted), and a media wrapper, which no Rust type represents yet,
    /// skips with its referrers.
    #[test]
    fn classes_with_a_crossing_of_their_own_emit_nothing() {
        let stream = name("ai", &["stream"], "Stream");
        let pdf = name("baml", &["media"], "Pdf");
        let holder = name("user", &[], "Holder");
        let media_holder = name("user", &[], "MediaHolder");
        let class = |n: &Name, crossing, params: &[&str], properties: Vec<(&str, Ty)>| {
            let Symbol::Class(class) = generic_class(n, params, properties) else {
                unreachable!("generic_class builds a class");
            };
            Symbol::Class(baml_sdkgen_types::Class { crossing, ..class })
        };
        let pool = SymbolPool::from([
            (
                stream.clone(),
                class(
                    &stream,
                    baml_sdkgen_types::ClassCrossing::Stream,
                    &["T"],
                    Vec::new(),
                ),
            ),
            (
                pdf.clone(),
                class(
                    &pdf,
                    baml_sdkgen_types::ClassCrossing::Media(baml_base::ConcreteMediaKind::Pdf),
                    &[],
                    Vec::new(),
                ),
            ),
            (
                holder.clone(),
                class(
                    &holder,
                    baml_sdkgen_types::ClassCrossing::Fields,
                    &[],
                    vec![("stream", Ty::Class(stream.clone(), Box::new([Ty::String])))],
                ),
            ),
            (
                media_holder.clone(),
                class(
                    &media_holder,
                    baml_sdkgen_types::ClassCrossing::Fields,
                    &[],
                    vec![("pdf", Ty::Class(pdf.clone(), Box::new([])))],
                ),
            ),
        ]);
        let generated = to_source_code_with_bytecode(&pool, &[], &options());
        let all: String = generated
            .files
            .values()
            .filter_map(|file| match file {
                FileContent::Text(text) => Some(flat(text)),
                FileContent::Binary(_) => None,
            })
            .collect();
        assert!(!all.contains("pubstructStream"), "{all}");
        assert!(!all.contains("pubstructPdf"), "{all}");
        assert!(
            all.contains("pubstream:::baml_bridge::Stream<::std::string::String>"),
            "{all}"
        );
        assert!(!all.contains("pubstructMediaHolder"), "{all}");
        let skipped: Vec<_> = generated
            .warnings
            .iter()
            .map(|warning| warning.fqn.as_str())
            .collect();
        assert!(skipped.contains(&"baml.media.Pdf"), "{skipped:?}");
        assert!(skipped.contains(&"user.MediaHolder"), "{skipped:?}");
        assert!(!skipped.contains(&"ai.stream.Stream"), "{skipped:?}");
    }
}
