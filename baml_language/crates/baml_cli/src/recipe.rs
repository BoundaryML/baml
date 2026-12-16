//! Deployment and runtime recipes for `baml build --recipe`, `baml bridge`,
//! and `baml run --recipe`.
//!
//! A recipe couples a compilation target (for example WebAssembly) with a
//! platform-specific entrypoint and host adapter so BAML programs can be built,
//! bridged, and run directly in environments such as Cloudflare Workers.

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
    native_build::{NativeBuildOutcome, NativeBuildProfile},
    native_link::WASM_TARGET_TRIPLE,
    pack_command::NativeBuildFlags,
    reporter::Reporter,
    wasm_build::{
        LOADER_MJS, create_umask_temp_file, generate_dts, publish_staged_files, stage_temp_file,
        validate_wasm_export_signatures,
    },
};

/// Named deployment/runtime recipes supported by `baml build`, `baml bridge`,
/// and `baml run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Recipe {
    /// Cloudflare Workers bundle (`<stem>.wasm`, `index.mjs`, `index.d.mts`,
    /// starter `worker.mjs` with `export default { async fetch(...) }`, and
    /// starter `wrangler.jsonc`).
    #[value(name = "cloudflare-workers")]
    CloudflareWorkers,
}

impl Recipe {
    pub const ALL: &'static [Recipe] = &[Recipe::CloudflareWorkers];

    pub const fn as_str(self) -> &'static str {
        match self {
            Recipe::CloudflareWorkers => "cloudflare-workers",
        }
    }

    pub const fn default_bridge_name(self) -> &'static str {
        match self {
            Recipe::CloudflareWorkers => "cloudflare_workers",
        }
    }

    pub const fn default_destination(self) -> &'static str {
        match self {
            Recipe::CloudflareWorkers => "./cloudflare-worker",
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
pub(crate) enum RecipeBuildOutcome {
    Built {
        dest_dir: PathBuf,
        entrypoint: PathBuf,
        wasm_path: PathBuf,
        written_files: Vec<PathBuf>,
        size_bytes: u64,
    },
    Scaffolded,
}

/// Collects the functions exported by a recipe when no explicit `-f` / target
/// list was supplied: all callable root-package user functions.
pub(crate) fn collect_recipe_roots(
    linked: &LinkedMirProgram,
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

    let (_, resolved) = crate::pack_command::resolve_native_targets(linked, target, functions)?;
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

    let config = native_flags.build_config(WASM_TARGET_TRIPLE, profile, reporter);
    match crate::native_build::build_wasm_linked_module(
        db,
        package,
        linked,
        roots,
        None,
        &staged_wasm_path,
        &config,
        run_wasm_opt,
    )? {
        NativeBuildOutcome::Scaffolded { .. } => return Ok(RecipeBuildOutcome::Scaffolded),
        NativeBuildOutcome::Built { .. } => {}
    }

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

    let index_mjs_src =
        render_workers_index_mjs(&wasm_filename, &exported_names, resolved_default.as_deref());
    let index_dts_src = render_workers_index_dts(linked, roots);

    let staged_index = stage_temp_file(dest_dir, index_mjs_src.as_bytes(), false)?;
    let staged_dts = stage_temp_file(dest_dir, index_dts_src.as_bytes(), false)?;

    let wasm_len = fs::metadata(&staged_wasm_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let index_len = fs::metadata(&staged_index).map(|m| m.len()).unwrap_or(0);

    let mut to_publish = vec![
        (wasm_path.clone(), staged_wasm_path),
        (index_mjs_path.clone(), staged_index),
        (index_dts_path.clone(), staged_dts),
    ];
    let mut written_files = vec![wasm_path.clone(), index_mjs_path, index_dts_path];

    if !worker_mjs_path.exists() {
        let worker_src = render_starter_worker_mjs(&exported_names, resolved_default.as_deref());
        let staged_worker = stage_temp_file(dest_dir, worker_src.as_bytes(), false)?;
        to_publish.push((worker_mjs_path.clone(), staged_worker));
        written_files.push(worker_mjs_path.clone());
    }

    if !wrangler_path.exists() {
        let wrangler_src = render_starter_wrangler_jsonc(&stem);
        let staged_wrangler = stage_temp_file(dest_dir, wrangler_src.as_bytes(), false)?;
        to_publish.push((wrangler_path.clone(), staged_wrangler));
        written_files.push(wrangler_path);
    }

    publish_staged_files(dest_dir, to_publish)?;

    Ok(RecipeBuildOutcome::Built {
        dest_dir: dest_dir.to_path_buf(),
        entrypoint: worker_mjs_path,
        wasm_path,
        written_files,
        size_bytes: wasm_len + index_len,
    })
}

/// Renders the pure Cloudflare Workers ESM module (`index.mjs`) with zero
/// `node:*` imports and static `import wasmModule from "./<stem>.wasm"`.
fn render_workers_index_mjs(
    wasm_filename: &str,
    exported_names: &[String],
    default_fn: Option<&str>,
) -> String {
    let wasm_spec = format!("./{wasm_filename}");
    let wasm_spec_json = serde_json::to_string(&wasm_spec).expect("json");
    let functions_json = serde_json::to_string(exported_names).expect("json");
    let default_fn_json = match default_fn {
        Some(name) => serde_json::to_string(name).expect("json"),
        None => "null".to_string(),
    };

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
    out.push_str(
        r#";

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

/**
 * Instantiate the compiled BAML WebAssembly runtime inside a Cloudflare Worker.
 *
 * String bindings from `env` (secrets and vars) are forwarded to `baml.env.*`;
 * non-string bindings (KV, D1, R2, Durable Objects) are ignored automatically.
 */
export async function instantiate(env = {}, options = {}) {
  const mergedEnv = { ...extractStringEnv(env), ...(options.env ?? {}) };
  return BamlRuntime.instantiate(options.module ?? wasmModule, {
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

function parseQueryArgs(url) {
  const args = {};
  for (const [key, value] of url.searchParams.entries()) {
    args[key] = value;
  }
  return args;
}

async function parseRequestArgs(request, url) {
  const method = request.method.toUpperCase();
  if (method === "GET" || method === "HEAD") {
    return parseQueryArgs(url);
  }
  const text = await request.text();
  if (text.trim() === "") {
    return parseQueryArgs(url);
  }
  try {
    return JSON.parse(text);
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
      args = await parseRequestArgs(request, url);
    } catch (err) {
      return Response.json(
        { error: err?.message ?? String(err), kind: err?.kind ?? "arguments" },
        { status: 400 },
      );
    }

    const rt = await instantiate(env, handlerOptions);
    try {
      const result = await rt.call(fnName, args);
      return Response.json(result);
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

/// Build and execute a BAML target inside a strict Cloudflare Workers-like
/// isolate (`WebAssembly.Module` precompilation, dynamic Wasm codegen blocked,
/// global-scope I/O guard, Web `fetch`/`Request`/`Response`/`env`, no `node:fs`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_cloudflare_workers_recipe(
    db: &ProjectDatabase,
    package: SourceRoot,
    linked: &LinkedMirProgram,
    roots: &CompileRoots,
    target_display_name: &str,
    target_func_id: baml_bcu::FuncId,
    child_args: &[String],
    output_format_json: bool,
    native_flags: &NativeBuildFlags,
    reporter: &Reporter,
) -> Result<crate::ExitCode> {
    let temp_dir = tempfile::Builder::new()
        .prefix("baml-run-cf-worker-")
        .tempdir()
        .context("failed to create temporary directory for cloudflare-workers run")?;

    let built = match build_cloudflare_workers_recipe(
        db,
        package,
        linked,
        roots,
        temp_dir.path(),
        "baml-worker",
        Some(target_display_name),
        NativeBuildProfile::Dev,
        false,
        native_flags,
        reporter,
    )? {
        RecipeBuildOutcome::Built { wasm_path, .. } => wasm_path,
        RecipeBuildOutcome::Scaffolded => return Ok(crate::ExitCode::Usage),
    };

    let request_body = parse_worker_cli_args(linked, target_func_id, child_args)?;
    let body_json = serde_json::to_string(&request_body).expect("json");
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
const requestBody = {body_json};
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
  body: JSON.stringify(requestBody),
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
  try {{
    const parsed = JSON.parse(text);
    if (parsed && typeof parsed.error === "string") msg = parsed.error;
  }} catch {{}}
  process.stderr.write(`error: ${{msg}}\n`);
  process.exitCode = response.status === 400 ? 2 : 1;
}} else if (outputFormat === "json") {{
  process.stdout.write(text + "\n");
}} else {{
  try {{
    const value = JSON.parse(text);
    if (value === null || value === undefined) {{
      // void / null produces no extra stdout, matching `baml run`.
    }} else if (typeof value === "string") {{
      process.stdout.write(value + "\n");
    }} else {{
      process.stdout.write(JSON.stringify(value) + "\n");
    }}
  }} catch {{
    process.stdout.write(text + "\n");
  }}
}}
"#
        ),
    )?;

    let status = Command::new("node")
        .args(["--experimental-vm-modules", "--no-warnings"])
        .arg(&runner_mjs)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| {
            format!(
                "failed to execute `node --experimental-vm-modules {}` (ensure Node.js 22+ is installed on PATH)",
                runner_mjs.display()
            )
        })?;

    drop(temp_dir);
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

/// Validates that an optional `-p <PACKAGE>` flag matches the current project's
/// `[package].name` (until multi-package workspaces are implemented).
pub(crate) fn validate_package_selector(
    requested: Option<&str>,
    project_root: &Path,
) -> Result<()> {
    let Some(requested) = requested else {
        return Ok(());
    };
    let toml_path = project_root.join("baml.toml");
    let content = fs::read_to_string(&toml_path)
        .with_context(|| format!("failed to read {}", toml_path.display()))?;
    let manifest = baml_db::manifest::parse(&content)
        .with_context(|| format!("failed to parse {}", toml_path.display()))?;
    let actual = baml_db::manifest::package_name(&manifest, &toml_path)?;
    if actual != requested {
        crate::usage_bail!(
            "package `{requested}` not found in this project (current package is `{actual}`; \
             multi-package workspaces are not implemented yet)"
        );
    }
    Ok(())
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
        assert!("unknown".parse::<Recipe>().is_err());
        assert_eq!(sanitize_worker_stem("My App!"), "my-app");
        assert_eq!(sanitize_worker_stem("hello_worker"), "hello_worker");
        assert_eq!(sanitize_worker_stem("///"), "baml-worker");
    }
}
