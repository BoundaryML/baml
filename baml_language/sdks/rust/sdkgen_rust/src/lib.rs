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

pub use baml_sdkgen_types::{Backend, ClientMode, NamingConvention};
use baml_sdkgen_types::{Symbol, SymbolPool};
use proc_macro2::TokenStream;
use quote::quote;

mod analyze;
mod bridge3;
mod effect_rename;
mod embedded_runtime;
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
    /// Whether generated functions and methods are async or sync.
    pub client_mode: ClientMode,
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

/// The name of the Cargo package of `backend`'s runtime crate. The generated
/// manifest always names the dependency `baml_bridge`, so generated code and
/// user code reach the runtime by the same path.
pub fn runtime_package(backend: Backend) -> &'static str {
    match backend {
        Backend::Native => "baml_native",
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
        Backend::Native,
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
    let original_pool = pool;
    let mut view = projections::rust_view(pool);
    // Natively, the methods of interface implementations that are plain
    // methods of their class (`reader.next()`).
    let interface_methods = if native_backend {
        projections::add_interface_methods(&mut view, pool)
    } else {
        projections::InterfaceMethods::default()
    };
    let pool = &view;
    // Give each callback's synthetic effect param a readable Rust name before
    // anything else looks at the pool, so the generic, its error union, and
    // that union's variant all read `CbError` rather than `__effect_param_0`.
    let pool = effect_rename::rename_effect_params(pool);
    let pool = &host_types::lower_unrepresentable_literals(&pool);

    let (mut analysis, mut warnings) = analyze::analyze_for(
        pool,
        options.naming_convention,
        options.client_mode,
        backend,
    );
    if native_backend {
        analysis.native = native::Tables::new(&analysis, pool);
        analysis.impl_library_names = interface_methods.library_names;
        analysis.hidden_methods = interface_methods.hidden;
        analysis.interface_traits = interface_methods.traits;
        let pub_ifaces = baml_sdkgen_types::public_interface_tokens(original_pool);
        for name in pub_ifaces {
            if let Some(Symbol::Interface(iface)) = original_pool.get(&name)
                && iface.generic_params.is_empty()
                && iface.associated_types.is_empty()
            {
                analysis.interface_refs.insert(name, iface.clone());
            }
        }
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
                    fallback_leaves: &[],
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
                    fallback_leaves: &[],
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
                    fallback_leaves: &[],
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
                    fallback_leaves: &[],
                    boxing_for: None,
                    generic_params: &[],
                };
                let (tokens, iface_warnings) = emit::interface::emit(name, interface, &ctx);
                warnings.extend(iface_warnings);
                leaves.entry(leaf.clone()).or_default().push(LeafItem {
                    rank: 0,
                    source_file_path: interface.origin.source_file_path.clone(),
                    span_start: interface.origin.span_start,
                    tokens,
                });
            }
        }
    }

    // Bridge3 non-generic interface handle structs (`NamedRef`).
    if native_backend {
        for (name, iface) in &analysis.interface_refs {
            let leaf = bridge3::interface_ref_leaf(name);
            let ctx = translate_ty::TyCtx {
                analysis: &analysis,
                unions: &union_registry,
                leaf: &leaf,
                fallback_leaves: &[],
                boxing_for: None,
                generic_params: &[],
            };
            let tokens = bridge3::emit_interface_ref(name, iface, &ctx);
            if !tokens.is_empty() {
                leaves.entry(leaf).or_default().push(LeafItem {
                    rank: 0,
                    source_file_path: iface.origin.source_file_path.clone(),
                    span_start: iface.origin.span_start,
                    tokens,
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
            fallback_leaves: &[],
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
    let experimental_invoke = match options.client_mode {
        ClientMode::Async => quote! {
            /// Call a BAML function or method chosen at runtime, binding its type
            /// parameters from `types`.
            pub async fn invoke(target: Target, args: Arguments, types: TypeBindings, baml: impl ::std::convert::Into<crate::BamlOptions>) -> ::std::result::Result<Value, crate::baml_bridge::Error<Value>> {
                crate::_runtime::ensure_init().map_err(crate::baml_bridge::Error::Sdk)?;
                crate::baml_bridge::dynamic::invoke(target, args, types, ::std::convert::Into::<crate::BamlOptions>::into(baml).into()).await
            }
        },
        ClientMode::Sync => quote! {
            /// Call a BAML function or method chosen at runtime, binding its type
            /// parameters from `types`.
            pub fn invoke(target: Target, args: Arguments, types: TypeBindings, baml: impl ::std::convert::Into<crate::BamlOptions>) -> ::std::result::Result<Value, crate::baml_bridge::Error<Value>> {
                crate::_runtime::ensure_init().map_err(crate::baml_bridge::Error::Sdk)?;
                crate::baml_bridge::dynamic::invoke_sync(target, args, types, ::std::convert::Into::<crate::BamlOptions>::into(baml).into())
            }
        },
    };
    let invocation_root = if has_invocation_types {
        quote! {
            mod _invocation;
            pub use _invocation::BamlOptions;
            pub use vendor::trace;
            /// Experimental APIs: these may change independently of the stable SDK.
            pub mod experimental {
                pub use crate::baml_bridge::dynamic::{Arguments, Input, Target, Type, TypeBindings, Value};
                #experimental_invoke
            }
            pub mod invocation {
                #[derive(Clone)]
                pub struct Invocation(crate::baml_bridge::host_value::Invocation);
                /// The invocation the running host callback was called in, captured so work it
                /// spawns can inherit it; `None` outside a callback.
                ///
                /// # Errors
                ///
                /// The runtime refused to capture the callback's invocation (it shut down).
                pub fn current() -> ::std::result::Result<::std::option::Option<Invocation>, crate::baml_bridge::SdkError> {
                    crate::baml_bridge::host_value::Invocation::current().map(|current| current.map(Invocation))
                }
                impl Invocation {
                    /// The invocation's effective cancel token.
                    ///
                    /// # Errors
                    ///
                    /// The token's handle could not be cloned (the runtime shut down).
                    pub fn cancel(&self) -> ::std::result::Result<crate::baml::spawn::CancelToken, crate::baml_bridge::DecodeError> { self.0.cancel() }
                    pub fn run<T>(&self, body: impl FnOnce() -> T) -> T { self.0.run(body) }
                    pub fn scope<F: ::std::future::Future>(&self, future: F) -> impl ::std::future::Future<Output = F::Output> + use<F> { self.0.scope(future) }
                }
            }
        }
    } else {
        // Minimal unit-test pools omit bundled stdlib declarations.
        quote! { pub type BamlOptions = crate::baml_bridge::invocation::InvocationOptions; }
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
        for (path, content) in embedded_runtime::files() {
            files.insert(path, content);
        }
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
                .binding_if_any(&callable, names::Binding::Direct)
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
                ::std::result::Result<(), crate::baml_bridge::SdkError>,
            > = ::std::sync::OnceLock::new();

            pub(crate) fn ensure_init() -> ::std::result::Result<(), crate::baml_bridge::SdkError> {
                INIT.get_or_init(|| {
                    crate::baml_bridge::runtime::initialize_from_bytecode_with_metadata(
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
            pub fn init() -> ::std::result::Result<(), crate::baml_bridge::Error> {
                ensure_init().map_err(crate::baml_bridge::Error::Sdk)
            }
        },
    )
}

fn render_manifest_for(options: &RustGenOptions, backend: Backend) -> String {
    let RustGenOptions {
        naming_convention: _,
        client_mode: _,
        package_name,
        lib_name,
        runtime_dep: _,
        manifest_extra,
        edition,
    } = options;
    let _ = backend;
    let mut manifest = format!(
        r#"# This file was generated by BAML: please do not edit it. Instead, edit the
# BAML files and re-generate this code using: baml bridge build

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
indexmap = "2"
libloading = "0.8"
num-bigint = "0.4"
serde = {{ version = "1", features = ["derive"], optional = true }}
serde_json = "1"

[target.'cfg(unix)'.dependencies]
libc = "0.2"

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
serde = ["dep:serde", "indexmap/serde"]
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
