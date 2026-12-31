//! Deployment and runtime recipes for `baml build --recipe`,
//! `baml run --recipe`, and `baml test --recipe`.
//!
//! A recipe couples a compilation target (for example WebAssembly) with a
//! platform-specific entrypoint and host adapter so BAML programs can be built,
//! run, and tested directly in environments such as Cloudflare Workers or
//! Node.js WebAssembly.

#![allow(clippy::print_stderr)]

use std::{
    fmt, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow};
use baml_bcu::mir::TyTemplate;
use baml_cranelift::CompileRoots;
use baml_db::{ProjectDatabase, SourceRoot};
use baml_mir_linker::LinkedMirProgram;
use clap::ValueEnum;

use crate::{
    native_build::NativeBuildProfile,
    native_link::WASM_TARGET_TRIPLE,
    pack_command::NativeBuildFlags,
    reporter::Reporter,
    wasm_build::{
        LOADER_MJS, create_umask_temp_file, generate_dts, publish_staged_file_if_absent,
        publish_staged_files, stage_temp_file, validate_wasm_export_signatures,
    },
};

/// Named deployment/runtime recipes supported by `baml build`, `baml run`, and `baml test`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Recipe {
    /// Cloudflare Workers bundle (`<stem>.wasm`, `index.mjs`, `index.d.mts`,
    /// starter `worker.mjs` with `export default { async fetch(...) }`, and
    /// starter `wrangler.jsonc`).
    #[value(name = "cloudflare-workers")]
    CloudflareWorkers,
    /// Node.js WebAssembly bundle/runtime (`<stem>.wasm`, `<stem>.mjs`,
    /// `<stem>.d.mts` running inside Node.js 22+ via WebAssembly).
    #[value(name = "node-wasm")]
    NodeWasm,
}

impl Recipe {
    pub const ALL: &'static [Recipe] = &[Recipe::CloudflareWorkers, Recipe::NodeWasm];

    pub const fn as_str(self) -> &'static str {
        match self {
            Recipe::CloudflareWorkers => "cloudflare-workers",
            Recipe::NodeWasm => "node-wasm",
        }
    }

    pub const fn default_destination(self) -> &'static str {
        match self {
            Recipe::CloudflareWorkers => "./cloudflare-worker",
            Recipe::NodeWasm => "./node-wasm",
        }
    }
}

impl fmt::Display for Recipe {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Recipe {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "cloudflare-workers" => Ok(Recipe::CloudflareWorkers),
            "node-wasm" => Ok(Recipe::NodeWasm),
            other => {
                let expected = Self::ALL
                    .iter()
                    .map(|r| format!("\"{}\"", r.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ");
                Err(format!(
                    "unknown recipe `{other}`; expected one of: {expected}"
                ))
            }
        }
    }
}

/// Outcome of building a recipe bundle.
pub(crate) struct RecipeBuildOutcome {
    pub(crate) dest_dir: PathBuf,
    pub(crate) entrypoint: PathBuf,
    pub(crate) wasm_path: PathBuf,
    #[allow(dead_code)]
    pub(crate) written_files: Vec<PathBuf>,
    pub(crate) size_bytes: u64,
}

/// Collects the functions exported by a recipe when no explicit `-f` / target
/// list was supplied: all callable root-package user functions.
pub(crate) fn collect_recipe_roots(
    linked: &LinkedMirProgram,
    recipe: Recipe,
    target: Option<&str>,
    functions: &[String],
) -> Result<CompileRoots> {
    if target.is_none() && functions.is_empty() {
        let callables = crate::pack_command::collect_native_callables(linked);
        let funcs: Vec<_> = callables
            .into_iter()
            .filter(|c| c.is_root_pkg)
            .map(|c| c.func_id)
            .collect();
        if funcs.is_empty() {
            anyhow::bail!(
                "no root-package BAML functions found to export for the recipe; \
                 define at least one `function` in your project"
            );
        }
        return Ok(CompileRoots {
            funcs,
            types: Vec::new(),
            globals: Vec::new(),
        });
    }

    let require_unique_subcommands = matches!(recipe, Recipe::NodeWasm);
    let (_, resolved) = crate::pack_command::resolve_native_targets_with_options(
        linked,
        target,
        functions,
        require_unique_subcommands,
    )?;
    if matches!(recipe, Recipe::CloudflareWorkers) {
        let mut seen_routes: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(resolved.len());
        for r in &resolved {
            let (pkg, lf) = linked.func(r.func_id);
            let route = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
            if let Some(prev) = seen_routes.insert(route.clone(), r.display_name.clone()) {
                crate::usage_bail!(
                    "functions `{prev}` and `{}` both map to the Cloudflare Workers route `/{route}`; \
                     select only one of them.",
                    r.display_name
                );
            }
        }
    }
    Ok(CompileRoots {
        funcs: resolved.iter().map(|r| r.func_id).collect(),
        types: Vec::new(),
        globals: Vec::new(),
    })
}

/// Sanitize a package or project name into a Cloudflare Worker / filename stem.
fn sanitize_worker_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches(['-', '_']);
    if trimmed.is_empty() {
        "baml-worker".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Build the `cloudflare-workers` recipe into `dest_dir`.
///
/// Always updates atomically:
/// - `<stem>.wasm` — compiled WebAssembly module
/// - `index.mjs` — pure Workers ESM runtime with static `import wasmModule from "./<stem>.wasm"`
/// - `index.d.mts` — TypeScript declarations for exported BAML functions and `instantiate`
///
/// Created only when absent (preserving user customizations across rebuilds):
/// - `worker.mjs` — Cloudflare Workers `export default { async fetch(request, env, ctx) { ... } }`
/// - `wrangler.jsonc` — Wrangler config with `CompiledWasm` module rule
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_cloudflare_workers_recipe(
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    dest_dir: &Path,
    project_name: &str,
    default_fn: Option<&str>,
    profile: NativeBuildProfile,
    opt_level: Option<baml_bcu::mir::OptLevel>,
    run_wasm_opt: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<RecipeBuildOutcome> {
    validate_wasm_export_signatures(linked, roots)?;
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("failed to create directory {}", dest_dir.display()))?;

    let stem = sanitize_worker_stem(project_name);
    let wasm_filename = format!("{stem}.wasm");
    let wasm_path = dest_dir.join(&wasm_filename);
    let index_mjs_path = dest_dir.join("index.mjs");
    let index_dts_path = dest_dir.join("index.d.mts");
    let worker_mjs_path = dest_dir.join("worker.mjs");
    let wrangler_path = dest_dir.join("wrangler.jsonc");

    let (staged_wasm_file, staged_wasm_path) =
        create_umask_temp_file(dest_dir, ".baml-cf-wasm-", ".wasm", false)?;
    drop(staged_wasm_file);

    let mut config = native_flags.build_config(WASM_TARGET_TRIPLE, profile, reporter);
    if let Some(opt_level) = opt_level {
        config.opt_level = opt_level;
    }
    crate::native_build::build_wasm_linked_module(
        db,
        package,
        linked,
        roots,
        None,
        &staged_wasm_path,
        &config,
        run_wasm_opt,
    )?;

    let exported_names: Vec<String> = roots
        .funcs
        .iter()
        .map(|&fid| {
            let (pkg, lf) = linked.func(fid);
            baml_wasm::format_func_display_name(linked, *pkg, &lf.key)
        })
        .collect();

    let resolved_default = default_fn.map(str::to_string).or_else(|| {
        if exported_names.iter().any(|n| n == "main") {
            Some("main".to_string())
        } else if exported_names.len() == 1 {
            exported_names.first().cloned()
        } else {
            None
        }
    });

    let query_schemas = collect_query_param_schemas(linked, roots);
    let index_mjs_src = render_workers_index_mjs(
        &wasm_filename,
        &exported_names,
        resolved_default.as_deref(),
        &query_schemas,
    );
    let index_dts_src = render_workers_index_dts(linked, roots);

    let staged_index = stage_temp_file(dest_dir, index_mjs_src.as_bytes(), false)?;
    let staged_dts = stage_temp_file(dest_dir, index_dts_src.as_bytes(), false)?;

    let wasm_len = fs::metadata(&staged_wasm_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let index_len = fs::metadata(&staged_index).map(|m| m.len()).unwrap_or(0);

    let to_publish = vec![
        (wasm_path.clone(), staged_wasm_path),
        (index_mjs_path.clone(), staged_index),
        (index_dts_path.clone(), staged_dts),
    ];
    let mut written_files = vec![wasm_path.clone(), index_mjs_path, index_dts_path];

    publish_staged_files(dest_dir, to_publish)?;

    // Install starter files with atomic no-clobber (`persist_noclobber`) so
    // concurrent or repeated builds can never overwrite user customizations.
    let worker_src = render_starter_worker_mjs(&exported_names, resolved_default.as_deref());
    let staged_worker = stage_temp_file(dest_dir, worker_src.as_bytes(), false)?;
    if publish_staged_file_if_absent(dest_dir, &worker_mjs_path, staged_worker)? {
        written_files.push(worker_mjs_path.clone());
    }

    let wrangler_src = render_starter_wrangler_jsonc(&stem);
    let staged_wrangler = stage_temp_file(dest_dir, wrangler_src.as_bytes(), false)?;
    if publish_staged_file_if_absent(dest_dir, &wrangler_path, staged_wrangler)? {
        written_files.push(wrangler_path);
    }

    Ok(RecipeBuildOutcome {
        dest_dir: dest_dir.to_path_buf(),
        entrypoint: worker_mjs_path,
        wasm_path,
        written_files,
        size_bytes: wasm_len + index_len,
    })
}

/// Classifies a BAML parameter type into a compact query-string coercion kind
/// for `index.mjs`. Returns `None` when the parameter should remain a verbatim
/// string (e.g. `string`, enums, or unions containing `string`).
fn query_param_kind(ty: &TyTemplate) -> Option<String> {
    match ty {
        TyTemplate::String
        | TyTemplate::Enum(_)
        | TyTemplate::EnumVariant(_, _)
        | TyTemplate::Literal(baml_db::Literal::String(_), _) => None,
        TyTemplate::Int
        | TyTemplate::Bigint
        | TyTemplate::Literal(baml_db::Literal::Int(_) | baml_db::Literal::Bigint(_), _) => {
            Some("int".to_string())
        }
        TyTemplate::Float | TyTemplate::Literal(baml_db::Literal::Float(_), _) => {
            Some("float".to_string())
        }
        TyTemplate::Bool | TyTemplate::Literal(baml_db::Literal::Bool(_), _) => {
            Some("bool".to_string())
        }
        TyTemplate::Null => Some("null".to_string()),
        TyTemplate::List(inner) => Some(format!(
            "list:{}",
            query_param_kind(inner).unwrap_or_else(|| "string".to_string())
        )),
        TyTemplate::Union(members) => {
            let nullable = members.iter().any(|m| matches!(m, TyTemplate::Null));
            let non_null: Vec<&TyTemplate> = members
                .iter()
                .filter(|m| !matches!(m, TyTemplate::Null))
                .collect();
            if non_null.is_empty() {
                return Some("null".to_string());
            }
            if non_null.len() == 1 {
                let inner = query_param_kind(non_null[0])?;
                return Some(if nullable {
                    if let Some(elem) = inner.strip_prefix("list:") {
                        format!("list?:{elem}")
                    } else {
                        format!("{inner}?")
                    }
                } else {
                    inner
                });
            }
            if non_null.iter().any(|m| query_param_kind(m).is_none()) {
                return None;
            }
            Some(if nullable {
                "json?".to_string()
            } else {
                "json".to_string()
            })
        }
        _ => Some("json".to_string()),
    }
}

fn collect_query_param_schemas(
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
) -> std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>> {
    let mut schemas = std::collections::BTreeMap::new();
    for &fid in &roots.funcs {
        let (pkg, lf) = linked.func(fid);
        let Some(sig) = &lf.body.signature else {
            continue;
        };
        let mut params = std::collections::BTreeMap::new();
        for (i, pname) in sig.param_names.iter().enumerate() {
            if let Some(kind) = sig.param_types.get(i).and_then(query_param_kind) {
                params.insert(pname.clone(), kind);
            }
        }
        if !params.is_empty() {
            let fn_name = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
            schemas.insert(fn_name, params);
        }
    }
    schemas
}

/// Renders the pure Cloudflare Workers ESM module (`index.mjs`) with zero
/// `node:*` imports and static `import wasmModule from "./<stem>.wasm"`.
fn render_workers_index_mjs(
    wasm_filename: &str,
    exported_names: &[String],
    default_fn: Option<&str>,
    query_schemas: &std::collections::BTreeMap<String, std::collections::BTreeMap<String, String>>,
) -> String {
    let wasm_spec = format!("./{wasm_filename}");
    let wasm_spec_json = serde_json::to_string(&wasm_spec).expect("json");
    let functions_json = serde_json::to_string(exported_names).expect("json");
    let default_fn_json = match default_fn {
        Some(name) => serde_json::to_string(name).expect("json"),
        None => "null".to_string(),
    };
    let query_schemas_json = serde_json::to_string(query_schemas).expect("json");
    // Quote the JSON text and parse it at runtime so keys like `__proto__`
    // remain own data properties rather than invoking JS object-literal
    // prototype mutation.
    let query_schemas_json_literal = serde_json::to_string(&query_schemas_json).expect("json");

    let mut out = String::with_capacity(LOADER_MJS.len() + 4096);
    out.push_str("// Generated by BAML (`cloudflare-workers` recipe).\n");
    out.push_str("// Pure Cloudflare Workers ESM — zero `node:*` imports.\n\n");
    out.push_str("import wasmModule from ");
    out.push_str(&wasm_spec_json);
    out.push_str(";\n\n");
    out.push_str(LOADER_MJS);
    out.push_str("\nexport const functions = Object.freeze(");
    out.push_str(&functions_json);
    out.push_str(");\nexport const defaultFunction = ");
    out.push_str(&default_fn_json);
    out.push_str(";\nconst functionQueryParams = Object.freeze(JSON.parse(");
    out.push_str(&query_schemas_json_literal);
    out.push_str("));\n");
    out.push_str(
        r#"
function extractStringEnv(env) {
  const out = {};
  if (env && typeof env === "object") {
    for (const [key, value] of Object.entries(env)) {
      if (typeof value === "string") {
        out[key] = value;
      }
    }
  }
  return out;
}

// Sized for the smallest Cloudflare Workers isolate (128 MiB total, shared with
// V8, compiled Wasm code, Rust stack/dlmalloc, and request buffers). Override via
// `options.maxHeapBytes` / `options.initialHeapBytes` when needed.
export const DEFAULT_MAX_HEAP_BYTES = 64 * 1024 * 1024;
export const DEFAULT_INITIAL_HEAP_BYTES = 512 * 1024;

/**
 * Instantiate the compiled BAML WebAssembly runtime inside a Cloudflare Worker.
 *
 * String bindings from `env` (secrets and vars) are forwarded to `baml.env.*`;
 * non-string bindings (KV, D1, R2, Durable Objects) are ignored automatically.
 * Defaults to a 1 MiB initial Nursery (512 KiB semi-space) and 64 MiB max heap
 * so instances fit comfortably within a 128 MiB Workers isolate.
 */
export async function instantiate(env = {}, options = {}) {
  const own = extractStringEnv(env);
  const extra = options.env;
  const mergedEnv =
    typeof extra === "function"
      ? (key) => extra(key) ?? (Object.hasOwn(own, key) ? own[key] : undefined)
      : { ...own, ...(extra ?? {}) };
  return BamlRuntime.instantiate(options.module ?? wasmModule, {
    maxHeapBytes: DEFAULT_MAX_HEAP_BYTES,
    initialHeapBytes: DEFAULT_INITIAL_HEAP_BYTES,
    ...options,
    env: mergedEnv,
  });
}

function resolveFunctionName(pathname) {
  const trimmed = pathname.replace(/^\/+|\/+$/g, "");
  if (trimmed === "") {
    return defaultFunction;
  }
  if (functions.includes(trimmed)) {
    return trimmed;
  }
  const byLeaf = functions.filter((name) => {
    const idx = name.lastIndexOf(".");
    return idx >= 0 ? name.slice(idx + 1) === trimmed : name === trimmed;
  });
  return byLeaf.length === 1 ? byLeaf[0] : null;
}

const JSON_INT_RE = /^-?(?:0|[1-9][0-9]*)$/;
const JSON_FLOAT_RE = /^-?(?:0|[1-9][0-9]*)(?:\.[0-9]+)?(?:[eE][+-]?[0-9]+)?$/;

function coerceQueryScalarToJson(raw, kind) {
  if (!kind || kind === "string") return JSON.stringify(raw);
  if (kind.startsWith("list:") || kind.startsWith("list?:")) {
    const listNullable = kind.startsWith("list?:");
    if (listNullable && raw === "null") return "null";
    try {
      if (Array.isArray(JSON.parse(raw))) return raw;
    } catch {
      // Fall through to string fallback below.
    }
    return JSON.stringify(raw);
  }
  const nullable = kind.endsWith("?");
  const base = nullable ? kind.slice(0, -1) : kind;
  if (nullable && raw === "null") return "null";
  if (base === "null") return raw === "null" || raw === "" ? "null" : JSON.stringify(raw);
  if (base === "int") return JSON_INT_RE.test(raw) ? raw : JSON.stringify(raw);
  if (base === "float") {
    return JSON_FLOAT_RE.test(raw) && Number.isFinite(Number(raw)) ? raw : JSON.stringify(raw);
  }
  if (base === "bool") {
    if (raw === "true" || raw === "false") return raw;
    return JSON.stringify(raw);
  }
  if (base === "json") {
    try {
      JSON.parse(raw);
      return raw;
    } catch {
      return JSON.stringify(raw);
    }
  }
  return JSON.stringify(raw);
}

function parseQueryArgs(url, fnName) {
  const schema = Object.hasOwn(functionQueryParams, fnName) ? functionQueryParams[fnName] : null;
  const grouped = new Map();
  for (const [key, value] of url.searchParams) {
    const existing = grouped.get(key);
    if (existing) {
      existing.push(value);
    } else {
      grouped.set(key, [value]);
    }
  }
  const parts = [];
  for (const [key, values] of grouped) {
    const kind = schema && Object.hasOwn(schema, key) ? schema[key] : undefined;
    let jsonVal;
    if (kind && (kind.startsWith("list:") || kind.startsWith("list?:"))) {
      const nullable = kind.startsWith("list?:");
      const elemKind = kind.slice(nullable ? "list?:".length : "list:".length);
      if (values.length === 1 && nullable && values[0] === "null") {
        jsonVal = "null";
      } else if (values.length === 1 && values[0].trimStart().startsWith("[")) {
        try {
          if (Array.isArray(JSON.parse(values[0]))) {
            jsonVal = values[0];
          }
        } catch {
          // Fall through to single-element list coercion below.
        }
      }
      if (jsonVal === undefined) {
        jsonVal = `[${values.map((v) => coerceQueryScalarToJson(v, elemKind)).join(",")}]`;
      }
    } else {
      jsonVal = coerceQueryScalarToJson(values[values.length - 1], kind);
    }
    parts.push(`${JSON.stringify(key)}:${jsonVal}`);
  }
  return `{${parts.join(",")}}`;
}

async function parseRequestArgs(request, url, fnName) {
  const method = request.method.toUpperCase();
  if (method === "GET" || method === "HEAD") {
    return parseQueryArgs(url, fnName);
  }
  const text = await request.text();
  if (text.trim() === "") {
    return parseQueryArgs(url, fnName);
  }
  try {
    // Validate JSON syntax up front, but return the raw JSON text so large
    // 64-bit integers (> 2^53 - 1) are parsed directly by BAML without JS
    // Number rounding.
    JSON.parse(text);
    return text;
  } catch (err) {
    throw new BamlError({
      kind: "arguments",
      message: `invalid JSON request body: ${err?.message ?? err}`,
    });
  }
}

/**
 * Build a Cloudflare Workers `fetch(request, env, ctx)` handler that dispatches:
 * - `GET /` -> default function (when present) or `{ functions }`
 * - `GET|POST /<function>` -> invokes the exported BAML function and returns JSON
 */
export function createFetchHandler(handlerOptions = {}) {
  return async function fetch(request, env = {}, _ctx = undefined) {
    const url = new URL(request.url);
    const fnName = resolveFunctionName(url.pathname);
    if (!fnName) {
      if (url.pathname === "/" || url.pathname === "") {
        return Response.json({ functions });
      }
      return Response.json(
        { error: `unknown BAML function route: ${url.pathname}`, functions },
        { status: 404 },
      );
    }

    let args;
    try {
      args = await parseRequestArgs(request, url, fnName);
    } catch (err) {
      return Response.json(
        { error: err?.message ?? String(err), kind: err?.kind ?? "arguments" },
        { status: 400 },
      );
    }

    const rt = await instantiate(env, handlerOptions);
    try {
      const outcome = await rt.callRaw(fnName, args);
      if (outcome.status === "returned") {
        return new Response(outcome.json, {
          status: 200,
          headers: { "content-type": "application/json; charset=utf-8" },
        });
      }
      const kind = outcome.kind ?? "internal";
      const status = kind === "arguments" ? 400 : 500;
      const message =
        kind === "exit"
          ? `program exited with code ${outcome.exit_code}`
          : (outcome.message ?? "BAML call failed");
      const body =
        kind === "exit"
          ? { error: message, kind, exit_code: outcome.exit_code }
          : { error: message, kind };
      return Response.json(body, { status });
    } catch (err) {
      const kind = err instanceof BamlError ? err.kind : "internal";
      const status = kind === "arguments" ? 400 : 500;
      return Response.json(
        { error: err?.message ?? String(err), kind },
        { status },
      );
    } finally {
      rt.close();
    }
  };
}
"#,
    );
    out
}

fn render_workers_index_dts(linked: &LinkedMirProgram, roots: &CompileRoots) -> String {
    let mut out = generate_dts(linked, roots);
    out.push_str(
        r#"
export declare const functions: readonly string[];
export declare const defaultFunction: string | null;
export declare const DEFAULT_MAX_HEAP_BYTES: number;
export declare const DEFAULT_INITIAL_HEAP_BYTES: number;

export declare function instantiate(
  env?: Record<string, unknown>,
  options?: BamlInstantiateOptions,
): Promise<BamlRuntime>;

export declare function createFetchHandler(
  options?: BamlInstantiateOptions,
): (request: Request, env?: Record<string, unknown>, ctx?: unknown) => Promise<Response>;
"#,
    );
    out
}

fn render_starter_worker_mjs(exported_names: &[String], default_fn: Option<&str>) -> String {
    let mut doc_routes = String::new();
    if let Some(def) = default_fn {
        doc_routes.push_str(&format!("//   GET  /            -> {def}\n"));
    }
    for name in exported_names {
        doc_routes.push_str(&format!("//   POST /{name} -> {name}(...)\n"));
    }
    format!(
        "// Cloudflare Workers entrypoint generated by BAML (`cloudflare-workers` recipe).\n\
         // Customize this file freely — subsequent builds update `index.mjs` and the\n\
         // `.wasm` module without overwriting `worker.mjs`.\n\
         //\n\
         // SECURITY: `createFetchHandler()` exposes every exported BAML function listed\n\
         // below over HTTP without built-in authentication. Before deploying to a\n\
         // public endpoint, enforce authentication/authorization in `fetch()` below and\n\
         // restrict exports with `-f <function>` if only specific routes should be exposed.\n\
         //\n\
         // Default routes:\n\
         {doc_routes}\
         import {{ createFetchHandler }} from \"./index.mjs\";\n\
         \n\
         const handler = createFetchHandler();\n\
         \n\
         export default {{\n\
         \x20 async fetch(request, env, ctx) {{\n\
         \x20   return handler(request, env, ctx);\n\
         \x20 }},\n\
         }};\n"
    )
}

fn render_starter_wrangler_jsonc(worker_name: &str) -> String {
    let name_json = serde_json::to_string(worker_name).expect("json");
    format!(
        "{{\n\
         \x20 // Generated by BAML (`cloudflare-workers` recipe).\n\
         \x20 // Customize freely — subsequent builds will not overwrite this file.\n\
         \x20 \"name\": {name_json},\n\
         \x20 \"main\": \"worker.mjs\",\n\
         \x20 \"compatibility_date\": \"2025-01-01\",\n\
         \x20 \"rules\": [\n\
         \x20   {{\n\
         \x20     \"type\": \"CompiledWasm\",\n\
         \x20     \"globs\": [\"**/*.wasm\"],\n\
         \x20     \"fallthrough\": true\n\
         \x20   }}\n\
         \x20 ]\n\
         }}\n"
    )
}

/// A compiled temporary Cloudflare Workers bundle + V8 isolate runner cleaned
/// up on drop, shared by `baml run --recipe cloudflare-workers` and
/// `baml test --recipe cloudflare-workers`.
pub(crate) struct TempWorkersRun {
    _temp_dir: tempfile::TempDir,
    pub(crate) runner_mjs: PathBuf,
}

/// Compiles a temporary Cloudflare Workers recipe bundle (`Dev` profile) and
/// writes the V8 isolate harness script (`_run_worker_isolate.mjs`) that
/// executes `target_display_name` with `request_body` inside a Workers-shaped
/// isolate (no `node:*`, no `fs`/`net`/`process`, no dynamic `WebAssembly.compile`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn compile_temp_cloudflare_workers_runner(
    prefix: &str,
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    target_display_name: &str,
    request_body: &serde_json::Value,
    guest_argv: Option<&[String]>,
    output_format_json: bool,
    opt_level: Option<baml_bcu::mir::OptLevel>,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<TempWorkersRun> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for cloudflare-workers run")?;

    let built = build_cloudflare_workers_recipe(
        db,
        package,
        linked,
        roots,
        temp_dir.path(),
        "baml-worker",
        Some(target_display_name),
        NativeBuildProfile::Dev,
        opt_level,
        false,
        native_flags,
        reporter,
    )?
    .wasm_path;

    if let Some(argv) = guest_argv {
        let argv_json = serde_json::to_string(argv).expect("json");
        let worker_path = temp_dir.path().join("worker.mjs");
        fs::write(
            &worker_path,
            format!(
                "import {{ createFetchHandler }} from \"./index.mjs\";\n\
                 const handler = createFetchHandler({{ args: {argv_json} }});\n\
                 export default {{\n\
                 \x20 async fetch(request, env, ctx) {{\n\
                 \x20   return handler(request, env, ctx);\n\
                 \x20 }},\n\
                 }};\n"
            ),
        )?;
    }

    let body_json = serde_json::to_string(request_body).expect("json");
    let body_json_str = serde_json::to_string(&body_json).expect("json string");
    let fn_json = serde_json::to_string(target_display_name).expect("json");
    let wasm_filename = built
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("invalid wasm filename: {}", built.display()))?;
    let wasm_file_json = serde_json::to_string(wasm_filename).expect("json");
    let index_path_json =
        serde_json::to_string(temp_dir.path().join("index.mjs").to_str().unwrap()).expect("json");
    let worker_path_json =
        serde_json::to_string(temp_dir.path().join("worker.mjs").to_str().unwrap()).expect("json");
    let wasm_path_json = serde_json::to_string(built.to_str().unwrap()).expect("json");
    let format_json = if output_format_json {
        "\"json\""
    } else {
        "\"text\""
    };

    let runner_mjs = temp_dir.path().join("_run_worker_isolate.mjs");
    fs::write(
        &runner_mjs,
        format!(
            r#"import * as fs from "node:fs";
import * as vm from "node:vm";

const indexSrc = fs.readFileSync({index_path_json}, "utf8");
const workerSrc = fs.readFileSync({worker_path_json}, "utf8");
const wasmBytes = fs.readFileSync({wasm_path_json});
const wasmSpecifier = "./" + {wasm_file_json};
const targetFn = {fn_json};
const requestBodyText = {body_json_str};
const outputFormat = {format_json};

let inGlobalScope = true;
function forbidGlobalScope(api) {{
  if (inGlobalScope) {{
    throw new Error(`Disallowed operation called within global scope in Cloudflare Workers: ${{api}}`);
  }}
}}

const sandbox = {{
  console,
  TextEncoder,
  TextDecoder,
  URL,
  URLSearchParams,
  Headers,
  Request,
  Response,
  ReadableStream,
  WritableStream,
  TransformStream,
  CompressionStream,
  DecompressionStream,
  AbortController,
  AbortSignal,
  Intl,
  atob,
  btoa,
  structuredClone,
  queueMicrotask,
  performance: {{
    now() {{
      return performance.now();
    }},
  }},
  crypto: {{
    getRandomValues(arr) {{
      forbidGlobalScope("crypto.getRandomValues");
      return globalThis.crypto.getRandomValues(arr);
    }},
    randomUUID() {{
      forbidGlobalScope("crypto.randomUUID");
      return globalThis.crypto.randomUUID();
    }},
  }},
  setTimeout(fn, ms, ...args) {{
    forbidGlobalScope("setTimeout");
    return globalThis.setTimeout(fn, ms, ...args);
  }},
  clearTimeout(id) {{
    return globalThis.clearTimeout(id);
  }},
  WebSocket: globalThis.WebSocket,
  fetch(url, init) {{
    forbidGlobalScope("fetch");
    return globalThis.fetch(url, init);
  }},
}};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;

const ctx = vm.createContext(sandbox);

// Precompile the `.wasm` module before locking down dynamic Wasm codegen,
// matching Cloudflare Workers (`workerd`) `CompiledWasm` static module binding.
const wasmModule = vm.runInContext(
  "(bytes) => new WebAssembly.Module(bytes)",
  ctx,
)(new Uint8Array(wasmBytes));

vm.runInContext(`
  const _OrigWA = WebAssembly;
  const _OrigInstantiate = _OrigWA.instantiate.bind(_OrigWA);
  const _Module = _OrigWA.Module;
  const _CompileError = _OrigWA.CompileError;
  globalThis.WebAssembly = {{
    Module: _Module,
    Instance: _OrigWA.Instance,
    Memory: _OrigWA.Memory,
    Table: _OrigWA.Table,
    Global: _OrigWA.Global,
    CompileError: _CompileError,
    LinkError: _OrigWA.LinkError,
    RuntimeError: _OrigWA.RuntimeError,
    compile() {{
      throw new _CompileError("WebAssembly.compile(): Wasm code generation disallowed by Cloudflare Workers");
    }},
    compileStreaming() {{
      throw new _CompileError("WebAssembly.compileStreaming(): Wasm code generation disallowed by Cloudflare Workers");
    }},
    instantiateStreaming() {{
      throw new _CompileError("WebAssembly.instantiateStreaming(): Wasm code generation disallowed by Cloudflare Workers");
    }},
    instantiate(source, imports) {{
      if (!(source instanceof _Module)) {{
        return Promise.reject(
          new _CompileError("WebAssembly.instantiate(): Wasm code generation disallowed by Cloudflare Workers"),
        );
      }}
      return _OrigInstantiate(source, imports);
    }},
  }};
`, ctx);

const wasmSynthMod = new vm.SyntheticModule(
  ["default"],
  function () {{
    this.setExport("default", wasmModule);
  }},
  {{ context: ctx, identifier: wasmSpecifier }},
);
const indexMod = new vm.SourceTextModule(indexSrc, {{
  context: ctx,
  identifier: "./index.mjs",
  initializeImportMeta(meta) {{
    meta.url = "https://worker.local/index.mjs";
  }},
}});
await indexMod.link(async (specifier) => {{
  if (specifier === wasmSpecifier) return wasmSynthMod;
  throw new Error(`disallowed import in Cloudflare Workers bundle: ${{specifier}}`);
}});
await indexMod.evaluate();

const workerMod = new vm.SourceTextModule(workerSrc, {{
  context: ctx,
  identifier: "./worker.mjs",
  initializeImportMeta(meta) {{
    meta.url = "https://worker.local/worker.mjs";
  }},
}});
await workerMod.link(async (specifier) => {{
  if (specifier === "./index.mjs") return indexMod;
  if (specifier === wasmSpecifier) return wasmSynthMod;
  throw new Error(`disallowed import in Cloudflare Workers entrypoint: ${{specifier}}`);
}});
await workerMod.evaluate();

inGlobalScope = false;

const worker = workerMod.namespace.default;
if (!worker || typeof worker.fetch !== "function") {{
  throw new Error("worker.mjs does not export a default object with a `fetch` handler");
}}

const env = {{}};
for (const [k, v] of Object.entries(process.env)) {{
  if (typeof v === "string") env[k] = v;
}}

const url = "https://worker.local/" + encodeURIComponent(targetFn);
const req = new Request(url, {{
  method: "POST",
  headers: {{ "content-type": "application/json" }},
  body: requestBodyText,
}});
const waitUntilPromises = [];
const executionCtx = {{
  waitUntil(p) {{
    waitUntilPromises.push(Promise.resolve(p));
  }},
  passThroughOnException() {{}},
}};

const response = await worker.fetch(req, env, executionCtx);
await Promise.all(waitUntilPromises);

const text = await response.text();
if (response.status >= 400) {{
  let msg = text;
  let parsed = null;
  try {{
    parsed = JSON.parse(text);
    if (parsed && typeof parsed.error === "string") msg = parsed.error;
  }} catch {{}}
  if (parsed && parsed.kind === "exit" && typeof parsed.exit_code === "number") {{
    process.exitCode = parsed.exit_code;
  }} else {{
    process.stderr.write(`error: ${{msg}}\n`);
    process.exitCode = response.status === 400 ? 2 : 1;
  }}
}} else if (outputFormat === "json") {{
  process.stdout.write(text + "\n");
}} else {{
  const trimmed = text.trim();
  if (trimmed === "null" || trimmed === "") {{
    // void / null produces no extra stdout, matching `baml run`.
  }} else if (trimmed.startsWith('"')) {{
    try {{
      const value = JSON.parse(trimmed);
      process.stdout.write((typeof value === "string" ? value : text) + "\n");
    }} catch {{
      process.stdout.write(text + "\n");
    }}
  }} else {{
    // Emit raw JSON text directly so integers beyond Number.MAX_SAFE_INTEGER
    // (top-level or nested) never lose precision through JSON.parse / Number.
    process.stdout.write(text + "\n");
  }}
}}
"#
        ),
    )?;

    Ok(TempWorkersRun {
        _temp_dir: temp_dir,
        runner_mjs,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cloudflare_workers_recipe(
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    target_display_name: &str,
    target_func_id: baml_bcu::FuncId,
    child_args: &[String],
    guest_argv: &[String],
    output_format_json: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<crate::ExitCode> {
    let request_body = parse_worker_cli_args(linked, target_func_id, child_args)?;
    let runner = compile_temp_cloudflare_workers_runner(
        "baml-run-cf-worker-",
        db,
        package,
        linked,
        roots,
        target_display_name,
        &request_body,
        Some(guest_argv),
        output_format_json,
        None,
        native_flags,
        reporter,
    )?;

    let status = Command::new("node")
        .args(["--experimental-vm-modules", "--no-warnings"])
        .arg(&runner.runner_mjs)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| {
            format!(
                "failed to execute `node --experimental-vm-modules {}` (ensure Node.js 22+ is installed on PATH)",
                runner.runner_mjs.display()
            )
        })?;

    drop(runner);
    if status.success() {
        return Ok(crate::ExitCode::Success);
    }
    match status.code() {
        Some(1) => Ok(crate::ExitCode::Failure),
        Some(2) => Ok(crate::ExitCode::Usage),
        Some(code) => std::process::exit(code),
        None => Ok(crate::ExitCode::Failure),
    }
}

/// Convert `baml run --recipe cloudflare-workers <target> -- ...` arguments into
/// a JSON request body object matching the target BAML function's parameters.
fn parse_worker_cli_args(
    linked: &LinkedMirProgram,
    func_id: baml_bcu::FuncId,
    args: &[String],
) -> Result<serde_json::Value> {
    if args.is_empty() {
        return Ok(serde_json::Value::Object(serde_json::Map::new()));
    }

    let (_, lf) = linked.func(func_id);
    let sig = lf.body.signature.as_ref();
    let mut map = serde_json::Map::new();
    let mut i = 0;

    while i < args.len() {
        let token = args[i].as_str();
        if token == "--json-args" {
            let raw = args
                .get(i + 1)
                .ok_or_else(|| crate::UsageError::new("`--json-args` requires a JSON value"))?;
            let parsed: serde_json::Value = serde_json::from_str(raw)
                .with_context(|| format!("invalid JSON for `--json-args`: {raw}"))?;
            match parsed {
                serde_json::Value::Object(obj) => {
                    for (k, v) in obj {
                        map.insert(k, v);
                    }
                }
                other => return Ok(other),
            }
            i += 2;
            continue;
        }
        if let Some(rest) = token.strip_prefix("--") {
            let (raw_key, raw_val) = if let Some((k, v)) = rest.split_once('=') {
                (k, Some(v.to_string()))
            } else {
                let next = args.get(i + 1).cloned();
                i += 1;
                (rest, next)
            };
            let param_name = match sig {
                Some(s) => s
                    .param_names
                    .iter()
                    .find(|p| p.as_str() == raw_key || p.replace('_', "-") == raw_key)
                    .cloned()
                    .unwrap_or_else(|| raw_key.replace('-', "_")),
                None => raw_key.replace('-', "_"),
            };
            let param_ty = sig.and_then(|s| {
                s.param_names
                    .iter()
                    .position(|p| p == &param_name)
                    .and_then(|idx| s.param_types.get(idx))
            });
            let val = match raw_val {
                Some(v) => coerce_cli_value(&v, param_ty)?,
                None => serde_json::Value::Bool(true),
            };
            map.insert(param_name, val);
            i += 1;
            continue;
        }
        crate::usage_bail!(
            "unexpected argument `{token}` for `--recipe cloudflare-workers`; \
             pass named flags like `--param value` or `--json-args '{{...}}'`"
        );
    }

    Ok(serde_json::Value::Object(map))
}

fn coerce_cli_value(raw: &str, ty: Option<&TyTemplate>) -> Result<serde_json::Value> {
    match ty {
        Some(TyTemplate::String) => Ok(serde_json::Value::String(raw.to_string())),
        Some(TyTemplate::Int) => {
            let n: i64 = raw
                .parse()
                .map_err(|_| crate::UsageError::new(format!("expected integer, got `{raw}`")))?;
            Ok(serde_json::Value::Number(n.into()))
        }
        Some(TyTemplate::Float) => {
            let n: f64 = raw
                .parse()
                .map_err(|_| crate::UsageError::new(format!("expected float, got `{raw}`")))?;
            serde_json::Number::from_f64(n)
                .map(serde_json::Value::Number)
                .ok_or_else(|| anyhow!("non-finite float `{raw}`"))
        }
        Some(TyTemplate::Bool) => match raw {
            "true" | "1" => Ok(serde_json::Value::Bool(true)),
            "false" | "0" => Ok(serde_json::Value::Bool(false)),
            _ => crate::usage_bail!("expected boolean (`true` or `false`), got `{raw}`"),
        },
        _ => Ok(serde_json::from_str(raw)
            .unwrap_or_else(|_| serde_json::Value::String(raw.to_string()))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipe_roundtrips_and_sanitizes_worker_stem() {
        assert_eq!(
            "cloudflare-workers".parse::<Recipe>().unwrap(),
            Recipe::CloudflareWorkers
        );
        assert_eq!(Recipe::CloudflareWorkers.to_string(), "cloudflare-workers");
        assert_eq!("node-wasm".parse::<Recipe>().unwrap(), Recipe::NodeWasm);
        assert_eq!(Recipe::NodeWasm.to_string(), "node-wasm");
        assert!("unknown".parse::<Recipe>().is_err());
        assert_eq!(sanitize_worker_stem("My App!"), "my-app");
        assert_eq!(sanitize_worker_stem("hello_worker"), "hello_worker");
        assert_eq!(sanitize_worker_stem("///"), "baml-worker");
    }

    #[test]
    fn query_param_kind_classifies_baml_types() {
        assert_eq!(query_param_kind(&TyTemplate::String), None);
        assert_eq!(query_param_kind(&TyTemplate::Int).as_deref(), Some("int"));
        assert_eq!(
            query_param_kind(&TyTemplate::Bigint).as_deref(),
            Some("int")
        );
        assert_eq!(
            query_param_kind(&TyTemplate::Float).as_deref(),
            Some("float")
        );
        assert_eq!(query_param_kind(&TyTemplate::Bool).as_deref(), Some("bool"));
        assert_eq!(query_param_kind(&TyTemplate::Null).as_deref(), Some("null"));
        assert_eq!(
            query_param_kind(&TyTemplate::List(Box::new(TyTemplate::Int))).as_deref(),
            Some("list:int")
        );
        // Container nullability (`int[]?`) is encoded separately from element nullability (`int?[]`).
        assert_eq!(
            query_param_kind(&TyTemplate::List(Box::new(TyTemplate::Union(Box::new([
                TyTemplate::Int,
                TyTemplate::Null
            ])))))
            .as_deref(),
            Some("list:int?")
        );
        assert_eq!(
            query_param_kind(&TyTemplate::Union(Box::new([
                TyTemplate::List(Box::new(TyTemplate::Int)),
                TyTemplate::Null
            ])))
            .as_deref(),
            Some("list?:int")
        );
        assert_eq!(
            query_param_kind(&TyTemplate::Union(Box::new([
                TyTemplate::List(Box::new(TyTemplate::Union(Box::new([
                    TyTemplate::Int,
                    TyTemplate::Null
                ])))),
                TyTemplate::Null
            ])))
            .as_deref(),
            Some("list?:int?")
        );
        assert_eq!(
            query_param_kind(&TyTemplate::Union(Box::new([
                TyTemplate::Bool,
                TyTemplate::Null
            ])))
            .as_deref(),
            Some("bool?")
        );
        // Optional strings stay strings so `"123"` / `"null"` are never mangled.
        assert_eq!(
            query_param_kind(&TyTemplate::Union(Box::new([
                TyTemplate::String,
                TyTemplate::Null
            ]))),
            None
        );
    }
}
