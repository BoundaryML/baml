//! Shared TypeScript SDK emitter. Produces a structurally correct
//! `baml_sdk/` tree from a `SymbolPool`: one `index.ts` per namespace
//! directory, plus the native runtime and codec modules at the SDK root.
//!
//! Every BAML top renders to real TS: `export class` with a typed
//! constructor, `export enum`, `export type` aliases, and
//! `defineFunction(...)` / `defineInstanceFunction(...)` bindings (sync +
//! async). Types come from `translate_ty`; cross-leaf
//! references resolve through namespace imports. The five runtime-owned
//! stdlib types (media + `Stream`) re-export from the configured runtime
//! package rather than getting a generated body.
//!
//! This is a close port of `sdkgen_python_pydantic2`, with two structural
//! differences: the in-directory filename (`__init__.py` → `index.ts`), and
//! that TypeScript emits no declaration file — the Python `__init__.pyi` stub has
//! no `.d.ts` counterpart, because the generated `.ts` is already fully
//! typed. Re-exports use TS syntax (`export * as child from "./child/index.js"`).

pub mod sdkgen_typescript;

mod emit;
mod leaf;
mod native;
mod routing;
mod translate_ty;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    path::PathBuf,
};

pub use baml_sdkgen_types::{Backend, ClientMode, NamingConvention, OutputType, SkipWarning};
use baml_sdkgen_types::{Name, RuntimeImport, SymbolPool, public_interface_tokens};

use crate::{
    emit::build_emitted,
    leaf::{LeafBody, group_and_sort, render_index_ts_with},
    routing::{LeafPath, route},
};

fn render_interface_tokens(
    tokens: impl Iterator<Item = Name>,
    pool: &SymbolPool,
    is_native: bool,
    client_mode: ClientMode,
    runtime_spec: &str,
    existing: &str,
) -> String {
    let mut out = String::new();
    let mut body = String::new();
    let mut needs_iface_import = false;
    for name in tokens {
        let bare = name.name();
        let fqn = name.render_dotted(false);
        let _ = writeln!(
            body,
            "\n/** Erased runtime token for BAML interface `{fqn}`. */\nexport const {bare} = Object.freeze({{ __baml_interface_fqn__: {} }} as const);",
            ts_string(&fqn),
        );
        if is_native
            && let Some(baml_sdkgen_types::Symbol::Interface(iface)) = pool.get(&name)
            && iface.generic_params.is_empty()
            && iface.associated_types.is_empty()
        {
            needs_iface_import = true;
            let ref_name = format!("{bare}Ref");
            let qn = baml_sdkgen_types::describe_name(&name);
            let _ = writeln!(body, "\nexport class {ref_name} extends _InterfaceRef {{");
            let _ = writeln!(body, "  static override $bamlQn = {};", ts_string(&qn));
            for field in &iface.fields {
                let fname = field.name.as_str();
                let _ = writeln!(body, "  get {fname}(): any {{");
                let _ = writeln!(
                    body,
                    "    return this._fieldGetByName({});",
                    ts_string(fname)
                );
                let _ = writeln!(body, "  }}");
                let _ = writeln!(body, "  set {fname}(value: any) {{");
                let _ = writeln!(
                    body,
                    "    this._fieldSetByName({}, value);",
                    ts_string(fname)
                );
                let _ = writeln!(body, "  }}");
            }
            for method in &iface.methods {
                if !method.is_instance || !method.function.generic_params.is_empty() {
                    continue;
                }
                let mname = method.function.name.as_str();
                let params: Vec<String> = method
                    .function
                    .arguments
                    .iter()
                    .map(|a| format!("{}: any", a.name.as_str()))
                    .collect();
                let args: Vec<&str> = method
                    .function
                    .arguments
                    .iter()
                    .map(|a| a.name.as_str())
                    .collect();
                match client_mode {
                    ClientMode::Async => {
                        let _ = writeln!(
                            body,
                            "  async {mname}({}): Promise<any> {{\n    return this._callIfaceMethod({}, [{}], true);\n  }}",
                            params.join(", "),
                            ts_string(mname),
                            args.join(", "),
                        );
                    }
                    ClientMode::Sync => {
                        let _ = writeln!(
                            body,
                            "  {mname}({}): any {{\n    return this._callIfaceMethod({}, [{}], false);\n  }}",
                            params.join(", "),
                            ts_string(mname),
                            args.join(", "),
                        );
                    }
                }
            }
            body.push_str("}\n");
        }
    }
    if needs_iface_import && !existing.contains("InterfaceRef as _InterfaceRef") {
        let _ = writeln!(
            out,
            "\nimport {{ InterfaceRef as _InterfaceRef }} from \"{runtime_spec}\";"
        );
    }
    out.push_str(&body);
    out
}

/// Target-specific settings supplied by the SDK generator modules.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GeneratorConfig {
    runtime_package: &'static str,
    backend: Backend,
    client_mode: ClientMode,
}

impl GeneratorConfig {
    pub const fn new(runtime_package: &'static str) -> Self {
        Self {
            runtime_package,
            backend: Backend::Native,
            client_mode: ClientMode::Async,
        }
    }

    /// The same target with another back end (`native`: the program as a
    /// shared library, see `native.rs`).
    #[must_use]
    pub const fn with_backend(self, backend: Backend) -> Self {
        Self { backend, ..self }
    }

    /// The same target with another calling mode (`async` or `sync`).
    #[must_use]
    pub const fn with_client_mode(self, client_mode: ClientMode) -> Self {
        Self {
            client_mode,
            ..self
        }
    }
}

/// Banner prepended to every generated `.ts` file. Mirrors the Python
/// `PYTHON_BANNER` (and the legacy TS emitter's `CONTENT_PREFIX`).
/// `@ts-nocheck` is intentionally NOT included — the generated `.ts`
/// is meant to typecheck cleanly under `tsc --noEmit`, and a blanket
/// `@ts-nocheck` would gut that type-checking.
fn banner(runtime_package: &str) -> String {
    format!(
        "\
/* eslint-disable */
// prettier-ignore
// ----------------------------------------------------------------------------
//
//  Welcome to Baml! To use this generated code, please run the following:
//
//  $ pnpm add {runtime_package}
//  $ npm install {runtime_package}
//  $ yarn add {runtime_package}
//
// ----------------------------------------------------------------------------
// This file was generated by BAML: please do not edit it. Instead, edit the
// BAML files and re-generate this code using: baml-cli generate

"
    )
}

/// Generated TypeScript file tree, plus the functions the native back end
/// left to a throwing binding.
pub struct GeneratedTypeScriptSdk {
    pub files: HashMap<PathBuf, String>,
    pub skipped: Vec<SkipWarning>,
}

/// Build the TypeScript SDK with any back end (`config.with_backend`). The
/// returned paths are relative to the `baml_sdk/` output root.
pub fn generate(
    pool: &SymbolPool,
    naming_convention: NamingConvention,
    config: GeneratorConfig,
) -> GeneratedTypeScriptSdk {
    // Only `PreserveCase` is wired up so far.
    let projected = pool;
    let erased = baml_sdkgen_types::without_projections(pool);
    // Native back end: the methods of interface implementations, the plain
    // ones among each class's own methods. The default back end's bridge
    // does not call them.
    let exported = if config.backend == Backend::Native {
        baml_sdkgen_types::exported_methods(projected)
    } else {
        Vec::new()
    };
    let pool = &baml_sdkgen_types::with_plain_methods(&erased, &exported).0;
    assert!(
        matches!(naming_convention, NamingConvention::PreserveCase),
        "sdkgen_typescript only supports naming_convention = PreserveCase \
         (got {naming_convention})",
    );
    let mut out: HashMap<PathBuf, String> = HashMap::new();
    let mut interface_tokens = public_interface_tokens(pool);
    // `upcast` takes the token of each interface a class implements.
    interface_tokens.extend(exported.iter().map(|m| m.interface.clone()));

    // Every symbol routes to exactly one leaf. Dedup via `BTreeSet`.
    let mut leaves: BTreeSet<LeafPath> = BTreeSet::new();
    for key in pool.keys() {
        leaves.insert(route(key));
    }
    for name in &interface_tokens {
        leaves.insert(route(name));
    }

    // `baml/` and the root leaf are always emitted.
    leaves.insert(LeafPath {
        segments: vec!["baml".to_string()],
    });
    leaves.insert(LeafPath {
        segments: vec!["reflect".to_string()],
    });
    leaves.insert(LeafPath {
        segments: Vec::new(),
    });

    // Walk every leaf's ancestor chain to discover all directories that
    // need an `index.ts` and the set of immediate subdirectory children.
    let mut all_dirs: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut children: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();

    children.entry(Vec::new()).or_default();
    all_dirs.insert(Vec::new());

    for leaf in &leaves {
        all_dirs.insert(leaf.segments.clone());
        for i in 0..leaf.segments.len() {
            let prefix: Vec<String> = leaf.segments[..i].to_vec();
            children
                .entry(prefix.clone())
                .or_default()
                .insert(leaf.segments[i].clone());
            all_dirs.insert(prefix);
        }
    }

    // Build the populated-leaf bodies.
    let triples = build_emitted(pool, Some(projected), &exported, config.client_mode);
    let mut bodies: BTreeMap<LeafPath, LeafBody> = group_and_sort(triples);
    let native =
        (config.backend == Backend::Native).then(|| native::NativeCtx::build(pool, &exported));
    if native.is_some() {
        let root_kids = children.get(&Vec::new()).cloned().unwrap_or_default();
        for body in bodies.values_mut() {
            native::reserve_root_names(body, &root_kids);
        }
    }

    let runtime_import = if native.is_some() {
        RuntimeImport::RelativeFromRoot("_baml_native".to_string())
    } else {
        RuntimeImport::Package(config.runtime_package.to_string())
    };

    // Emit every directory's `index.ts`. No sibling `index.d.ts`: the
    // generated `.ts` is fully typed, so a declaration file is redundant.
    for dir in &all_dirs {
        let kids = children.get(dir).cloned().unwrap_or_default();
        let leaf_path = LeafPath {
            segments: dir.clone(),
        };
        let empty_body = LeafBody {
            leaf: leaf_path.clone(),
            symbols: Vec::new(),
        };
        let body = bodies.get(&leaf_path).unwrap_or(&empty_body);
        let is_root = dir.is_empty();
        let runtime_spec = runtime_import.ts_specifier(dir.len());

        let mut content = render_index_ts_with(
            body,
            &kids,
            is_root,
            &runtime_spec,
            projected,
            native.as_ref(),
        );
        if dir == &["vendor", "trace"] {
            let _ = write!(
                content,
                "\nimport {{ _currentCancelToken }} from \"{runtime_spec}\";\nimport type {{ CancelToken }} from \"../../baml/spawn/index.js\";\nexport const current_cancel_token = _currentCancelToken as () => CancelToken | null;\n",
            );
        }
        if dir == &["vendor", "trace"] && config.runtime_package == "@boundaryml/baml-bridge" {
            let _ = write!(
                content,
                "\nimport {{ _instrument }} from \"{runtime_spec}\";\nexport {{ TraceUsageError, registerCapture, captureFor }} from \"{runtime_spec}\";\nexport const instrument: {{\n  <F extends (...args: any[]) => any>(body: F): F;\n  <F extends (...args: any[]) => any>(options: Options | null | undefined, body: F, display?: {{ readonly name?: string }}): F;\n}} = _instrument;\n",
            );
        }
        content.push_str(&render_interface_tokens(
            interface_tokens
                .iter()
                .filter(|name| route(name) == leaf_path)
                .cloned(),
            projected,
            native.is_some(),
            config.client_mode,
            &runtime_import.ts_specifier(dir.len()),
            &content,
        ));
        out.insert(init_ts_path(dir), content);
    }

    let root_runtime_spec = runtime_import.ts_specifier(0);
    out.insert(
        PathBuf::from("_invocation.ts"),
        include_str!("invocation_facade.ts").replace("__RUNTIME__", &root_runtime_spec),
    );
    let exp_ts = match config.client_mode {
        ClientMode::Async => {
            include_str!("experimental_facade.ts").replace("__RUNTIME__", &root_runtime_spec)
        }
        ClientMode::Sync => include_str!("experimental_facade.ts")
            .replace("__RUNTIME__", &root_runtime_spec)
            .replace("_invoke", "_invokeSync")
            .replace("=> Promise<unknown>;", "=> unknown;"),
    };
    out.insert(PathBuf::from("experimental.ts"), exp_ts);
    let root = out
        .get_mut(&PathBuf::from("index.ts"))
        .expect("root module");
    root.push_str("\nexport * as experimental from \"./experimental.js\";\nexport type { BamlOptions } from \"./_invocation.js\";\nexport * as trace from \"./vendor/trace/index.js\";\n");

    // Root-only data modules.
    if let Some(ctx) = &native {
        out.insert(
            PathBuf::from("_baml_rt.ts"),
            include_str!("native_rt.ts").into(),
        );
        out.insert(
            PathBuf::from("_baml_ffi.ts"),
            include_str!("native_ffi.ts").into(),
        );
        out.insert(
            PathBuf::from("_baml_native.ts"),
            include_str!("native_runtime.ts").into(),
        );
        out.insert(
            PathBuf::from("_baml_codecs.ts"),
            native::render_codecs(ctx, &bodies, projected, &interface_tokens),
        );
    }

    // Prepend the do-not-edit banner to every `.ts` file.
    let banner = if native.is_some() {
        native::BANNER.to_string()
    } else {
        banner(config.runtime_package)
    };
    for (path, content) in &mut out {
        let is_ts = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e == "ts");
        if is_ts {
            content.insert_str(0, &banner);
        }
    }

    let skipped = native
        .as_ref()
        .map(|ctx| {
            ctx.unsupported()
                .into_iter()
                .map(|(fqn, local, reason)| SkipWarning { fqn, local, reason })
                .collect()
        })
        .unwrap_or_default();
    GeneratedTypeScriptSdk {
        files: out,
        skipped,
    }
}

fn init_ts_path(dir: &[String]) -> PathBuf {
    let mut path = PathBuf::new();
    for seg in dir {
        path.push(seg);
    }
    path.push("index.ts");
    path
}

/// Render `s` as a TypeScript double-quoted string literal. JS escaping
/// rules are byte-compatible with Python's for the ASCII range.
pub(crate) use baml_sdkgen_types::quoted_string as ts_string;
