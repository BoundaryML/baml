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
use baml_cranelift::{CompileRoots, PackMode};
use baml_mir_linker::LinkedMirProgram;
use clap::ValueEnum;

use crate::{
    native_build::{NativeBuildProfile, Program, function_roots},
    pack_command::NativeBuildFlags,
    reporter::Reporter,
    wasm_build::{
        LOADER_MJS, generate_dts, publish_staged_file_if_absent, publish_staged_files,
        stage_temp_file, stage_wasm,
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
    pub(crate) entrypoint: PathBuf,
    pub(crate) wasm_path: PathBuf,
    pub(crate) size_bytes: u64,
}

/// The functions that a recipe exports, and what its command line runs if it has
/// one. Without an explicit `-f` or target, these are all the functions of the
/// root package.
pub(crate) fn recipe_targets(
    linked: &LinkedMirProgram,
    recipe: Recipe,
    target: Option<&str>,
    functions: &[String],
) -> Result<(CompileRoots, Option<PackMode>)> {
    let has_command_line = recipe == Recipe::NodeWasm;
    let (entry, exported) = if target.is_none() && functions.is_empty() {
        let mut callables = crate::pack_command::collect_native_callables(linked);
        callables.retain(|c| c.is_root_pkg);
        if callables.is_empty() {
            anyhow::bail!(
                "no root-package BAML functions found to export for the recipe; \
                 define at least one `function` in your project"
            );
        }
        let main = callables.iter().find(|c| c.display_name == "main");
        let entry = match main {
            Some(main) => main.entry(),
            None => crate::pack_command::subcommands(&callables, has_command_line)?,
        };
        (entry, callables)
    } else {
        crate::pack_command::resolve_native_targets_with_options(
            linked,
            target,
            functions,
            has_command_line,
        )?
    };
    if recipe == Recipe::CloudflareWorkers {
        let mut seen_routes = std::collections::HashMap::with_capacity(exported.len());
        for r in &exported {
            let (pkg, lf) = linked.func(r.func_id);
            let route = baml_wasm::format_func_display_name(linked, *pkg, &lf.key);
            if let Some(prev) = seen_routes.insert(route.clone(), &r.display_name) {
                crate::usage_bail!(
                    "functions `{prev}` and `{}` both map to the Cloudflare Workers route `/{route}`; \
                     select only one of them.",
                    r.display_name
                );
            }
        }
    }
    let roots = function_roots(exported.iter().map(|r| r.func_id).collect());
    Ok((roots, has_command_line.then_some(entry)))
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
    program: &Program<'_>,
    dest_dir: &Path,
    project_name: &str,
    default_fn: Option<&str>,
    profile: NativeBuildProfile,
    run_wasm_opt: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<RecipeBuildOutcome> {
    let Program { linked, roots, .. } = program;
    let (staged_wasm_path, built) = stage_wasm(
        program,
        dest_dir,
        profile,
        run_wasm_opt,
        native_flags,
        reporter,
    )?;

    let stem = sanitize_worker_stem(project_name);
    let wasm_filename = format!("{stem}.wasm");
    let wasm_path = dest_dir.join(&wasm_filename);
    let index_mjs_path = dest_dir.join("index.mjs");
    let index_dts_path = dest_dir.join("index.d.mts");
    let worker_mjs_path = dest_dir.join("worker.mjs");
    let wrangler_path = dest_dir.join("wrangler.jsonc");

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

    publish_staged_files(
        dest_dir,
        vec![
            (wasm_path.clone(), staged_wasm_path),
            (index_mjs_path, staged_index),
            (index_dts_path, staged_dts),
        ],
    )?;

    // Install starter files with atomic no-clobber (`persist_noclobber`) so
    // concurrent or repeated builds can never overwrite user customizations.
    let worker_src = render_starter_worker_mjs(&exported_names, resolved_default.as_deref());
    let staged_worker = stage_temp_file(dest_dir, worker_src.as_bytes(), false)?;
    publish_staged_file_if_absent(dest_dir, &worker_mjs_path, staged_worker)?;

    let wrangler_src = render_starter_wrangler_jsonc(&stem);
    let staged_wrangler = stage_temp_file(dest_dir, wrangler_src.as_bytes(), false)?;
    publish_staged_file_if_absent(dest_dir, &wrangler_path, staged_wrangler)?;

    Ok(RecipeBuildOutcome {
        entrypoint: worker_mjs_path,
        wasm_path,
        size_bytes: built.size_bytes + index_mjs_src.len() as u64,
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
  const mergedEnv = { ...extractStringEnv(env), ...(options.env ?? {}) };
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
    program: &Program<'_>,
    target_display_name: &str,
    request_body: &serde_json::Value,
    guest_argv: Option<&[String]>,
    output_format_json: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<TempWorkersRun> {
    let temp_dir = tempfile::Builder::new()
        .prefix(prefix)
        .tempdir()
        .context("failed to create temporary directory for cloudflare-workers run")?;

    let built = build_cloudflare_workers_recipe(
        program,
        temp_dir.path(),
        "baml-worker",
        Some(target_display_name),
        NativeBuildProfile::Dev,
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
    program: &Program<'_>,
    target_display_name: &str,
    target_func_id: baml_bcu::FuncId,
    child_args: &[String],
    guest_argv: &[String],
    output_format_json: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<crate::ExitCode> {
    let request_body = parse_worker_cli_args(&program.linked, target_func_id, child_args)?;
    let runner = compile_temp_cloudflare_workers_runner(
        "baml-run-cf-worker-",
        program,
        target_display_name,
        &request_body,
        Some(guest_argv),
        output_format_json,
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

/// Converts the arguments after `baml run --recipe cloudflare-workers <target> --`
/// to the JSON body of the request. The rules are those of `cli_nodes` in
/// `bex2_runtime`, which other runs use. A parameter may also be spelled with
/// `-` for `_`.
fn parse_worker_cli_args(
    linked: &LinkedMirProgram,
    func_id: baml_bcu::FuncId,
    args: &[String],
) -> Result<serde_json::Value> {
    let (_, lf) = linked.func(func_id);
    let params: Vec<(&str, &TyTemplate)> = lf
        .body
        .signature
        .iter()
        .flat_map(|sig| sig.param_names.iter().zip(&sig.param_types))
        .map(|(name, ty)| (name.as_str(), ty))
        .collect();
    worker_args(&params, args)
}

fn worker_args(params: &[(&str, &TyTemplate)], args: &[String]) -> Result<serde_json::Value> {
    let mut flags = serde_json::Map::new();
    let mut json_args = None;
    // A function without parameters reads its arguments itself.
    let mut args = if params.is_empty() { &[] } else { args }.iter().peekable();
    while let Some(arg) = args.next() {
        let Some(body) = arg.strip_prefix("--") else {
            crate::usage_bail!(
                "unexpected argument `{arg}` for `--recipe cloudflare-workers`; \
                 pass named flags like `--param value` or `--json-args '{{...}}'`"
            );
        };
        let (flag, inline) = match body.split_once('=') {
            Some((flag, value)) => (flag, Some(value)),
            None => (body, None),
        };
        let param = params
            .iter()
            .find(|(name, _)| *name == flag || name.replace('_', "-") == flag);
        if param.is_none() && flag != "json-args" {
            crate::usage_bail!("unknown argument `--{flag}`");
        }
        let value = match inline.or_else(|| {
            args.next_if(|next| !next.starts_with("--"))
                .map(String::as_str)
        }) {
            Some(value) => value,
            None if param.is_some_and(|(_, ty)| matches!(without_null(ty), TyTemplate::Bool)) => {
                "true"
            }
            None => crate::usage_bail!("missing value for `--{flag}`"),
        };
        let duplicate = if flag == "json-args" {
            let parsed = serde_json::from_str(value)
                .with_context(|| format!("invalid JSON for `--json-args`: {value}"))?;
            let serde_json::Value::Object(object) = parsed else {
                crate::usage_bail!("`--json-args` must be a JSON object");
            };
            if let Some(name) = object
                .keys()
                .find(|key| params.iter().all(|(name, _)| name != key))
            {
                crate::usage_bail!("unknown parameter `{name}` in `--json-args`");
            }
            json_args.replace(object).is_some()
        } else if let Some((name, ty)) = param {
            let value = coerce_cli_value(value, ty)
                .map_err(|error| crate::UsageError::new(format!("`--{flag}`: {error}")))?;
            flags.insert((*name).to_string(), value).is_some()
        } else {
            false
        };
        if duplicate {
            crate::usage_bail!("duplicate argument `--{flag}`");
        }
    }
    let mut body = json_args.unwrap_or_default();
    body.extend(flags);
    Ok(serde_json::Value::Object(body))
}

/// The type that `ty` is when it is not `null`, if that is one type.
fn without_null(ty: &TyTemplate) -> &TyTemplate {
    let TyTemplate::Union(members) = ty else {
        return ty;
    };
    let mut others = members.iter().filter(|ty| !matches!(ty, TyTemplate::Null));
    match (others.next(), others.next()) {
        (Some(only), None) => without_null(only),
        _ => ty,
    }
}

fn coerce_cli_value(raw: &str, ty: &TyTemplate) -> Result<serde_json::Value> {
    if raw == "null"
        && let TyTemplate::Union(members) = ty
        && members.iter().any(|ty| matches!(ty, TyTemplate::Null))
    {
        return Ok(serde_json::Value::Null);
    }
    match without_null(ty) {
        TyTemplate::String
        | TyTemplate::Enum(_)
        | TyTemplate::Literal(baml_db::Literal::String(_), _) => {
            Ok(serde_json::Value::String(raw.to_string()))
        }
        TyTemplate::Int => {
            let n: i64 = raw
                .parse()
                .map_err(|_| crate::UsageError::new(format!("expected integer, got `{raw}`")))?;
            Ok(serde_json::Value::Number(n.into()))
        }
        TyTemplate::Float => {
            let n: f64 = raw
                .parse()
                .map_err(|_| crate::UsageError::new(format!("expected float, got `{raw}`")))?;
            serde_json::Number::from_f64(n)
                .map(serde_json::Value::Number)
                .ok_or_else(|| anyhow!("non-finite float `{raw}`"))
        }
        TyTemplate::Bool => match raw {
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
    fn worker_arguments_follow_the_rules_of_other_runs() {
        let nullable = |ty| TyTemplate::Union(Box::new([ty, TyTemplate::Null]));
        let (name, count) = (nullable(TyTemplate::String), nullable(TyTemplate::Int));
        let params = [
            ("verbose", &TyTemplate::Bool),
            ("user_name", &name),
            ("count", &count),
        ];
        let parse = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(ToString::to_string).collect();
            worker_args(&params, &args).map_err(|error| error.to_string())
        };

        assert_eq!(
            parse(&["--verbose", "--user_name", "123", "--count=4"]).unwrap(),
            serde_json::json!({ "verbose": true, "user_name": "123", "count": 4 })
        );
        assert_eq!(
            parse(&["--user-name", "null", "--json-args", r#"{"count": 1}"#]).unwrap(),
            serde_json::json!({ "user_name": null, "count": 1 })
        );
        for (args, message) in [
            (&["--nme", "x"][..], "unknown argument `--nme`"),
            (
                &["--user_name", "--verbose"],
                "missing value for `--user_name`",
            ),
            (
                &["--count", "1", "--count", "2"],
                "duplicate argument `--count`",
            ),
            (
                &["--count", "many"],
                "`--count`: expected integer, got `many`",
            ),
            (
                &["--json-args", "[1]"],
                "`--json-args` must be a JSON object",
            ),
            (
                &["--json-args", r#"{"nme": 1}"#],
                "unknown parameter `nme` in `--json-args`",
            ),
        ] {
            assert_eq!(parse(args).unwrap_err(), message);
        }
        let args = ["anything".to_string(), "--at-all".to_string()];
        assert_eq!(worker_args(&[], &args).unwrap(), serde_json::json!({}));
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
