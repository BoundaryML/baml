//! End-to-end tests for the WebAssembly backend (`baml pack/run/test --wasm`):
//! - Sidecar `.wasm` + `.mjs` + `.d.mts` packaging and direct ESM `instantiate()`
//! - `--wasm-embed` single-file gzipped `.mjs` (`DecompressionStream("gzip")`)
//! - Real `node:fs` host delegation vs browser `HostUnavailable("filesystem")` vs JS `createMemoryFs`
//! - Deep recursion with wide frames (local allocator compaction stress)
//! - 300-part template string concatenation (single-alloc `StringConcatMany` & V8 body size)
//! - `BAML_GC_STRESS=1` moving-GC verification across closures, maps, arrays, exceptions, spawn/await
//! - Cloudflare Workers (`workerd`) strict isolate simulation (and live `workerd serve` when installed)

#![allow(clippy::print_stderr)]

mod common;

#[allow(dead_code)] // Shared helpers; this test only needs the archives.
#[path = "common/native.rs"]
mod native;

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

#[path = "common/json_args_cases.rs"]
mod json_args_cases;

fn baml_cli_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_baml-cli"))
}

fn baml_cli_cmd() -> Command {
    let mut cmd = Command::new(baml_cli_bin());
    cmd.env("CI", "true").env("BAML_CLI_ALLOW_DIRECT", "1");
    cmd
}

fn wasm_archives_present() -> bool {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../target"));
    target_dir
        .join("wasm32-unknown-unknown/wasm-runtime/libbex2_wasm_runtime.a")
        .is_file()
}

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn wasm_e2e_ready() -> bool {
    let archives = wasm_archives_present();
    let node = node_available();
    if archives && node {
        return true;
    }
    assert!(
        std::env::var("BAML_WASM_E2E_REQUIRED").ok().as_deref() != Some("1"),
        "BAML_WASM_E2E_REQUIRED=1 but prerequisites are missing (wasm_archives_present={archives}, node_available={node})"
    );
    eprintln!("skipping: prebuilt wasm archives or node not available");
    false
}

#[test]
fn build_wasm_sidecar_embed_dts_memory_fs_and_host_unavailable() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("app.baml");
    std::fs::write(
        &src,
        r#"
function greet(name: string) -> string {
  return `hello ${name}!`;
}

function read_note(path: string) -> string {
  return baml.fs.read(path);
}

function write_and_read(path: string, content: string) -> string {
  baml.fs.write(path, content);
  return baml.fs.read(path);
}
"#,
    )
    .expect("write app.baml");

    // 1. Pack sidecar `.wasm` + `.mjs` + `.d.mts` (multi-subcommand CLI)
    let out_base = tmp.path().join("my app"); // intentionally includes a space to test URL encoding!
    let status = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "-f",
            "greet",
            "-f",
            "read_note",
            "-f",
            "write_and_read",
            "-o",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("run baml pack --wasm");
    assert!(
        status.status.success(),
        "baml pack --wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&status.stdout),
        String::from_utf8_lossy(&status.stderr)
    );

    let mjs_path = tmp.path().join("my app.mjs");
    let wasm_path = tmp.path().join("my app.wasm");
    let dts_path = tmp.path().join("my app.d.mts");
    assert!(mjs_path.is_file(), "missing .mjs");
    assert!(wasm_path.is_file(), "missing .wasm");
    assert!(dts_path.is_file(), "missing .d.mts");

    let dts = std::fs::read_to_string(&dts_path).expect("read .d.mts");
    assert!(
        dts.contains("call(name: \"greet\""),
        "missing greet in .d.mts:\n{dts}"
    );
    assert!(
        dts.contains("createMemoryFs"),
        "missing createMemoryFs in .d.mts"
    );

    // 2. Test CLI subcommand execution on Node (including real `node:fs`!)
    let real_file = tmp.path().join("note.txt");
    let cli_out = Command::new("node")
        .arg(&mjs_path)
        .args([
            "write_and_read",
            "--path",
            real_file.to_str().unwrap(),
            "--content",
            "via-node-fs",
        ])
        .output()
        .expect("node sidecar cli");
    assert!(
        cli_out.status.success(),
        "node sidecar CLI failed:\nstderr: {}",
        String::from_utf8_lossy(&cli_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&cli_out.stdout).trim(),
        "via-node-fs"
    );
    assert_eq!(std::fs::read_to_string(&real_file).unwrap(), "via-node-fs");

    // 3. Test direct ESM `instantiate()`:
    //    - `programInfo()`
    //    - Default browser mode without `fs` -> raises `HostUnavailable`
    //    - With JS `createMemoryFs` -> reads & writes in-memory without touching OS fs
    let harness = tmp.path().join("esm_test.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const mod = await import(pathToFileURL({mjs_json}).href);

// A. Default instantiate (no fs provider -> browser sandbox behavior)
const rtNoFs = await mod.instantiate();
try {{
  const info = rtNoFs.programInfo();
  assert.equal(info.mode, "subcommands");
  assert.ok(info.functions.some((f) => f.name === "greet"));
  assert.equal(await rtNoFs.call("greet", {{ name: "wasm" }}), "hello wasm!");
  await assert.rejects(
    () => rtNoFs.call("read_note", {{ path: "/nope.txt" }}),
    (err) => err instanceof mod.BamlError && /filesystem|not available/i.test(err.message),
  );
}} finally {{
  rtNoFs.close();
}}

// B. With optional JS `createMemoryFs`
const memFs = mod.createMemoryFs({{ "/hello.txt": "from-memory-fs" }});
const rtMem = await mod.instantiate({{ fs: memFs }});
try {{
  assert.equal(await rtMem.call("read_note", {{ path: "/hello.txt" }}), "from-memory-fs");
  assert.equal(
    await rtMem.call("write_and_read", {{ path: "/sub/out.txt", content: "written-in-mem" }}),
    "written-in-mem",
  );
}} finally {{
  rtMem.close();
}}
console.log("ESM_OK");
"#,
            mjs_json = serde_json::to_string(mjs_path.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write harness");

    let esm_out = Command::new("node")
        .arg(&harness)
        .output()
        .expect("run esm_test.mjs");
    assert!(
        esm_out.status.success(),
        "esm_test.mjs failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&esm_out.stdout),
        String::from_utf8_lossy(&esm_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&esm_out.stdout).trim(), "ESM_OK");

    // 4. Test `--wasm-embed` single-file gzipped `.mjs`
    let embed_base = tmp.path().join("embedded_app");
    let embed_status = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--wasm-embed",
            "--file",
            src.to_str().unwrap(),
            "greet",
            "-o",
            embed_base.to_str().unwrap(),
        ])
        .output()
        .expect("baml pack --wasm --wasm-embed");
    assert!(
        embed_status.status.success(),
        "pack --wasm-embed failed:\nstderr: {}",
        String::from_utf8_lossy(&embed_status.stderr)
    );
    assert!(!tmp.path().join("embedded_app.wasm").exists());
    let embed_mjs = tmp.path().join("embedded_app.mjs");
    let embed_run = Command::new("node")
        .arg(&embed_mjs)
        .args(["--name", "embedded"])
        .output()
        .expect("run embedded_app.mjs");
    assert!(embed_run.status.success());
    assert_eq!(
        String::from_utf8_lossy(&embed_run.stdout).trim(),
        "hello embedded!"
    );
}

/// Builds `functions` of `source` with `baml build --wasm` and returns the
/// `.mjs` launcher.
fn build_json_args_wasm(dir: &Path, source: &str, functions: &[&str]) -> PathBuf {
    let src = dir.join("app.baml");
    std::fs::write(&src, source).unwrap();
    let out = baml_cli_cmd()
        .args(["build", "--wasm", "--file"])
        .arg(&src)
        .args(functions.iter().flat_map(|f| ["-f", *f]))
        .arg("-o")
        .arg(dir.join("app"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    dir.join("app.mjs")
}

/// The same table as `pack_native_e2e::pack_native_json_args_cases`.
#[test]
fn json_args_match_native() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mjs = build_json_args_wasm(
        tmp.path(),
        json_args_cases::SOURCE,
        json_args_cases::FUNCTIONS,
    );
    let run = |function: &str, json: &str| {
        Command::new("node")
            .arg(&mjs)
            .args([function, "--json-args", json])
            .output()
            .expect("run app.mjs")
    };
    // Only the full decoder raises a `DecodeError`: without this check the
    // table could silently stop covering the lean one.
    let refused = run("big_lit", r#"{"v":6}"#);
    let stderr = String::from_utf8_lossy(&refused.stderr);
    assert!(
        !stderr.contains("DecodeError"),
        "the program linked the full JSON decoder: {stderr}"
    );
    json_args_cases::check_all(run);
}

/// The same table as `pack_native_e2e::pack_native_json_args_hooks`.
#[test]
fn json_args_hooks_match_native() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mjs = build_json_args_wasm(
        tmp.path(),
        json_args_cases::HOOKS_SOURCE,
        json_args_cases::HOOKS_FUNCTIONS,
    );
    json_args_cases::check_hooks(|function, json| {
        Command::new("node")
            .arg(&mjs)
            .args([function, "--json-args", json])
            .output()
            .expect("run app.mjs")
    });
}

/// A bigint argument with more digits than any bigint can have is refused at
/// once. Converting it first would take days, so the call runs in a worker
/// that is stopped after a deadline.
#[test]
fn json_args_bigint_over_size_limit_is_refused() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let mjs = build_json_args_wasm(
        tmp.path(),
        "function positive(v: bigint) -> bool { v > 0n }",
        &["positive"],
    );
    let harness = tmp.path().join("limit.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import {{ pathToFileURL }} from "node:url";
import {{ Worker, isMainThread, parentPort }} from "node:worker_threads";

if (isMainThread) {{
  const worker = new Worker(new URL(import.meta.url));
  const timer = setTimeout(() => {{
    console.log("still converting after 60s");
    worker.terminate();
  }}, 60_000);
  worker.on("message", (text) => {{
    clearTimeout(timer);
    console.log(text);
  }});
}} else {{
  const mod = await import(pathToFileURL({mjs}).href);
  const rt = await mod.instantiate();
  try {{
    const result = await rt.call("positive", {{ v: "9".repeat({digits}) }});
    parentPort.postMessage(`returned ${{result}}`);
  }} catch (err) {{
    parentPort.postMessage(err.message);
  }} finally {{
    rt.close();
  }}
}}
"#,
            mjs = serde_json::to_string(mjs.to_str().unwrap()).unwrap(),
            digits = 89_478_488, // `baml_type::MAX_BIGINT_DECIMAL_DIGITS` + 1
        ),
    )
    .unwrap();
    let out = Command::new("node").arg(&harness).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "invalid value for parameter `v`: integer exceeds bigint limit",
        "{out:?}"
    );
}

#[test]
fn stress_wide_frame_recursion_300_strings_and_gc_stress() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");

    // Build a function with 300 template string parts (tests `StringConcatMany` +
    // spill-slot sharing staying well under V8's 7.65 MB body limit) AND deep
    // recursion with wide live locals (tests local allocator compaction!).
    let mut parts = String::new();
    for i in 0..300 {
        if i > 0 {
            parts.push(',');
        }
        let _ = write!(parts, "${{k + {i}}}");
    }
    let baml_src = format!(
        r#"
function wide_recurse(depth: int, acc: int) -> int {{
  let s0 = "a"; let s1 = "b"; let s2 = "c"; let s3 = "d";
  let s4 = "e"; let s5 = "f"; let s6 = "g"; let s7 = "h";
  let t0 = depth + 1; let t1 = depth + 2; let t2 = depth + 3; let t3 = depth + 4;
  if (depth <= 0) {{
    return acc + s0.length() + s1.length() + s2.length() + s3.length()
      + s4.length() + s5.length() + s6.length() + s7.length();
  }}
  let next = wide_recurse(depth - 1, acc + 1);
  return next + (t0 - t0) + (t1 - t1) + (t2 - t2) + (t3 - t3);
}}

function concat_300(k: int) -> int {{
  let big = `{parts}`;
  return big.length();
}}

function main() -> string {{
  let r = wide_recurse(250, 0);
  let c = concat_300(10);
  // Concurrent spawn/await + array + map under GC stress
  let f1 = spawn {{
    let xs = [1, 2, 3, 4, 5];
    xs[2] = 99;
    return xs[2];
  }};
  let f2 = spawn {{
    let m = {{ "a": 10, "b": 20 }};
    return m["a"] + m["b"];
  }};
  let v1 = await f1;
  let v2 = await f2;
  return `r=${{r}},c=${{c}},v1=${{v1}},v2=${{v2}}`;
}}
"#
    );
    let src = tmp.path().join("stress.baml");
    std::fs::write(&src, baml_src).expect("write stress.baml");

    let out = baml_cli_cmd()
        .env("BAML_GC_STRESS", "1")
        .args(["run", "--wasm", "--file", src.to_str().unwrap(), "main"])
        .output()
        .expect("run stress.baml");
    assert!(
        out.status.success(),
        "stress test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert!(
        stdout.starts_with("r=258,c=") && stdout.ends_with(",v1=99,v2=30"),
        "unexpected stress output: {stdout}"
    );
}

#[test]
fn cloudflare_workers_workerd_isolate_and_optional_real_workerd() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");

    // Multi-capability BAML app exercising Worker env bindings, concurrent
    // spawn/await + timers, outbound fetch streaming, JSON, and host-fs error.
    let src = tmp.path().join("worker_app.baml");
    std::fs::write(
        &src,
        r#"
function handle_request(name: string, fetch_url: string) -> string {
  let secret = baml.env.get("WORKER_SECRET") ?? "missing";
  let f1 = spawn {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
    return baml.json.stringify({ "user": name, "secret": secret });
  };
  let f2 = spawn {
    let resp = baml.http.fetch(fetch_url);
    return resp.text();
  };
  let j = await f1;
  let body = await f2;
  return `${j}|${body}`;
}

function try_fs() -> bool {
  return baml.fs.exists("/etc/hosts");
}
"#,
    )
    .expect("write worker_app.baml");

    let out_base = tmp.path().join("worker_app");
    let pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "-f",
            "handle_request",
            "-f",
            "try_fs",
            "--output",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("baml-cli pack --wasm for Cloudflare Workers");
    assert!(
        pack.status.success(),
        "pack --wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack.stdout),
        String::from_utf8_lossy(&pack.stderr)
    );

    let mjs_path = tmp.path().join("worker_app.mjs");
    let wasm_path = tmp.path().join("worker_app.wasm");
    let dts_path = tmp.path().join("worker_app.d.mts");
    assert!(mjs_path.exists() && wasm_path.exists() && dts_path.exists());

    // 1. Static bundler / workerd safety assertions on generated `.mjs` & `.d.mts`.
    let mjs_src = std::fs::read_to_string(&mjs_path).expect("read worker_app.mjs");
    let dts_src = std::fs::read_to_string(&dts_path).expect("read worker_app.d.mts");
    assert!(
        dts_src.contains("module?: WebAssembly.Module"),
        "expected WebAssembly.Module option in .d.mts:\n{dts_src}"
    );
    // Ensure zero statically analyzable `node:*` import specifiers so Wrangler /
    // esbuild bundle cleanly without `nodejs_compat`.
    for banned in [
        "\"node:fs\"",
        "\"node:fs/promises\"",
        "\"node:url\"",
        "\"node:os\"",
        "\"node:path\"",
        "\"node:crypto\"",
        "'node:fs'",
        "'node:url'",
    ] {
        assert!(
            !mjs_src.contains(banned),
            "generated worker_app.mjs contains static Node import {banned} (breaks Wrangler/esbuild without nodejs_compat)"
        );
    }

    // 2. Strict Cloudflare Workers (`workerd`) isolate simulator using Node 22's
    //    isolated `node:vm` `SourceTextModule` realm. Enforces:
    //    - Zero Node globals (`process`, `Buffer`, `setImmediate`, `require` undefined)
    //    - `navigator.userAgent === "Cloudflare-Workers"`
    //    - Global-scope I/O ban during module evaluation (`setTimeout`, `MessageChannel`,
    //      `fetch`, `crypto.getRandomValues`, `WebSocket`, `WebAssembly.compile*` throw)
    //    - Permanent Wasm codegen ban (`WebAssembly.compile*` & `instantiate(bytes)` throw;
    //      ONLY statically pre-compiled `WebAssembly.Module` instantiation is allowed)
    //    - Real `export default { async fetch(request, env, ctx) }` multi-request lifecycle
    let harness = tmp.path().join("workerd_sim.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

const mjsSrc = fs.readFileSync({mjs_json}, "utf8");
const wasmBytes = fs.readFileSync({wasm_json});

let inGlobalScope = true;
let wasmCodegenBlocked = false;
let fetchCalls = 0;

function forbidGlobalScope(op) {{
  if (inGlobalScope) {{
    throw new Error(`Disallowed operation called within global scope: ${{op}}`);
  }}
}}

// Build a clean Workers-like V8 realm (no `process`, `Buffer`, `setImmediate`, `require`).
const sandbox = {{
  navigator: {{ userAgent: "Cloudflare-Workers" }},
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
  }},
  setTimeout(fn, ms, ...args) {{
    forbidGlobalScope("setTimeout");
    return globalThis.setTimeout(fn, ms, ...args);
  }},
  clearTimeout(id) {{
    return globalThis.clearTimeout(id);
  }},
  MessageChannel: class ForbiddenInWorkersMessageChannel {{
    constructor() {{
      forbidGlobalScope("MessageChannel");
      throw new Error("MessageChannel should not be used in Cloudflare Workers");
    }}
  }},
  WebSocket: class WorkerdWebSocket {{
    constructor() {{
      forbidGlobalScope("WebSocket");
      throw new Error("unexpected WebSocket construction in test");
    }}
  }},
  fetch: async (url, init) => {{
    forbidGlobalScope("fetch");
    fetchCalls++;
    const u = String(url);
    assert.equal(u, "https://api.example.test/ping");
    assert.equal(init?.method, "GET");
    // Stream the response in two chunks to exercise pull-based HTTP streaming.
    const enc = new TextEncoder();
    const stream = new ReadableStream({{
      start(controller) {{
        controller.enqueue(enc.encode("pong-"));
        controller.enqueue(enc.encode("from-edge"));
        controller.close();
      }},
    }});
    return new Response(stream, {{
      status: 200,
      headers: {{ "content-type": "text/plain", "x-edge": "workerd-sim" }},
    }});
  }},
}};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;

const ctx = vm.createContext(sandbox);

// Pre-compile `worker_app.wasm` inside the realm BEFORE locking down Wasm codegen,
// matching `workerd`'s static `import wasmModule from "./worker_app.wasm"` binding.
const wasmModule = vm.runInContext(
  "(bytes) => new WebAssembly.Module(bytes)",
  ctx,
)(new Uint8Array(wasmBytes));

// Lock down Wasm codegen exactly like Cloudflare Workers (`workerd`).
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
      throw new _CompileError("WebAssembly.compile(): Wasm code generation disallowed by embedder");
    }},
    compileStreaming() {{
      throw new _CompileError("WebAssembly.compileStreaming(): Wasm code generation disallowed by embedder");
    }},
    instantiateStreaming() {{
      throw new _CompileError("WebAssembly.instantiateStreaming(): Wasm code generation disallowed by embedder");
    }},
    instantiate(source, imports) {{
      if (!(source instanceof _Module)) {{
        return Promise.reject(
          new _CompileError("WebAssembly.instantiate(): Wasm code generation disallowed by embedder"),
        );
      }}
      return _OrigInstantiate(source, imports);
    }},
  }};
`, ctx);
wasmCodegenBlocked = true;
assert.equal(wasmCodegenBlocked, true);

// Evaluate the packed `worker_app.mjs` under global-scope restrictions!
const appMod = new vm.SourceTextModule(mjsSrc, {{
  context: ctx,
  identifier: "worker_app.mjs",
  initializeImportMeta(meta) {{
    meta.url = "file:///worker_app.mjs";
  }},
}});

await appMod.link(async (specifier) => {{
  throw new Error(`unexpected static import in worker_app.mjs: ${{specifier}}`);
}});
// Must evaluate with ZERO global-scope I/O and ZERO top-level `await` blocking.
await appMod.evaluate();

// Create a Cloudflare Worker entrypoint module that imports `worker_app.mjs` and
// the statically bound `WebAssembly.Module`.
const workerSrc = `
  import {{ instantiate }} from "./worker_app.mjs";
  import wasmModule from "./worker_app.wasm";

  export default {{
    async fetch(request, env, _ctx) {{
      const url = new URL(request.url);
      const rt = await instantiate({{ module: wasmModule, env, fetch }});
      try {{
        if (url.pathname === "/fs") {{
          await rt.call("try_fs", {{}});
          return new Response("unexpected", {{ status: 500 }});
        }}
        const out = await rt.call("handle_request", {{
          name: url.searchParams.get("name") ?? "world",
          fetch_url: "https://api.example.test/ping",
        }});
        return new Response(out, {{ status: 200, headers: {{ "content-type": "text/plain" }} }});
      }} catch (e) {{
        return new Response("err:" + (e?.message ?? String(e)), {{ status: 400 }});
      }} finally {{
        rt.close();
      }}
    }},
  }};
`;

const wasmSynthMod = new vm.SyntheticModule(
  ["default"],
  function () {{
    this.setExport("default", wasmModule);
  }},
  {{ context: ctx, identifier: "worker_app.wasm" }},
);
const workerMod = new vm.SourceTextModule(workerSrc, {{
  context: ctx,
  identifier: "worker.mjs",
}});
await workerMod.link(async (specifier) => {{
  if (specifier === "./worker_app.mjs") return appMod;
  if (specifier === "./worker_app.wasm") return wasmSynthMod;
  throw new Error(`unexpected import ${{specifier}}`);
}});
await workerMod.evaluate();

// Startup complete — enter request handling phase (I/O allowed, Wasm codegen STILL blocked).
inGlobalScope = false;

const worker = workerMod.namespace.default;
assert.equal(typeof worker.fetch, "function");

// Request 1: env binding + timer + concurrent spawn/await + streaming fetch + JSON
const r1 = await worker.fetch(
  new Request("https://worker.example/?name=alice"),
  {{ WORKER_SECRET: "cf-secret-1" }},
  {{}},
);
assert.equal(r1.status, 200);
const t1 = await r1.text();
assert.ok(t1.includes('"user":"alice"') && t1.includes('"secret":"cf-secret-1"'), `unexpected r1: ${{t1}}`);
assert.ok(t1.endsWith("|pong-from-edge"), `unexpected r1 fetch body: ${{t1}}`);

// Request 2: filesystem cleanly reports HostUnavailable in Workers
const r2 = await worker.fetch(
  new Request("https://worker.example/fs"),
  {{ WORKER_SECRET: "cf-secret-1" }},
  {{}},
);
assert.equal(r2.status, 400);
const t2 = await r2.text();
assert.ok(/filesystem|unavailable/i.test(t2), `expected HostUnavailable for fs in Workers, got: ${{t2}}`);

// Request 3: second independent request with different env binding (no cross-request leakage)
const r3 = await worker.fetch(
  new Request("https://worker.example/?name=bob"),
  {{ WORKER_SECRET: "cf-secret-2" }},
  {{}},
);
assert.equal(r3.status, 200);
const t3 = await r3.text();
assert.ok(t3.includes('"user":"bob"') && t3.includes('"secret":"cf-secret-2"'), `unexpected r3: ${{t3}}`);
assert.ok(t3.endsWith("|pong-from-edge"), `unexpected r3 fetch body: ${{t3}}`);
assert.equal(fetchCalls, 2);

console.log("WORKERD_SIM_OK");
"#,
            mjs_json = serde_json::to_string(mjs_path.to_str().unwrap()).unwrap(),
            wasm_json = serde_json::to_string(wasm_path.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write workerd_sim.mjs");

    let sim_run = Command::new("node")
        .args(["--experimental-vm-modules", harness.to_str().unwrap()])
        .output()
        .expect("run workerd_sim.mjs");
    assert!(
        sim_run.status.success(),
        "Cloudflare Workers isolate simulation failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&sim_run.stdout),
        String::from_utf8_lossy(&sim_run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&sim_run.stdout).trim(),
        "WORKERD_SIM_OK"
    );

    // 3. If the real `workerd` binary is installed (`BAML_WORKERD_BIN` or on PATH),
    //    also boot a real `workerd serve` instance with NO `nodejs_compat` and hit
    //    it over HTTP!
    let workerd_bin = std::env::var("BAML_WORKERD_BIN").unwrap_or_else(|_| "workerd".to_string());
    let has_workerd = Command::new(&workerd_bin)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success());
    if !has_workerd {
        eprintln!(
            "real `workerd` binary not found (set BAML_WORKERD_BIN or install workerd to also run live workerd serve check); strict workerd isolate simulation passed"
        );
        return;
    }

    // Start a tiny local HTTP echo server so `baml.http.fetch` works offline inside real `workerd`.
    let upstream = std::net::TcpListener::bind("127.0.0.1:0").expect("bind upstream");
    upstream
        .set_nonblocking(true)
        .expect("set upstream nonblocking");
    let upstream_port = upstream.local_addr().unwrap().port();
    let upstream_stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let upstream_stop_bg = std::sync::Arc::clone(&upstream_stop);
    let upstream_handle = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !upstream_stop_bg.load(std::sync::atomic::Ordering::Acquire)
            && std::time::Instant::now() < deadline
        {
            match upstream.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_nonblocking(false);
                    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut buf = [0u8; 1024];
                    let _ = stream.read(&mut buf);
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 14\r\nConnection: close\r\n\r\npong-from-edge",
                    );
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
    });

    // Reserve an ephemeral port for workerd.
    let probe = std::net::TcpListener::bind("127.0.0.1:0").expect("bind probe");
    let worker_port = probe.local_addr().unwrap().port();
    drop(probe);

    let worker_entry = tmp.path().join("worker.mjs");
    std::fs::write(
        &worker_entry,
        format!(
            r#"
import {{ instantiate }} from "./worker_app.mjs";
import wasmModule from "./worker_app.wasm";

export default {{
  async fetch(request, env) {{
    const url = new URL(request.url);
    const rt = await instantiate({{ module: wasmModule, env }});
    try {{
      if (url.pathname === "/fs") {{
        await rt.call("try_fs", {{}});
        return new Response("unexpected", {{ status: 500 }});
      }}
      const out = await rt.call("handle_request", {{
        name: url.searchParams.get("name") ?? "world",
        fetch_url: "http://127.0.0.1:{upstream_port}/ping",
      }});
      return new Response(out, {{ status: 200 }});
    }} catch (e) {{
      return new Response("err:" + (e?.message ?? String(e)), {{ status: 400 }});
    }} finally {{
      rt.close();
    }}
  }},
}};
"#
        ),
    )
    .expect("write worker.mjs");

    let capnp = tmp.path().join("config.capnp");
    std::fs::write(
        &capnp,
        format!(
            r#"
using Workerd = import "/workerd/workerd.capnp";

const config :Workerd.Config = (
  services = [ (name = "main", worker = .mainWorker) ],
  sockets = [ (name = "http", address = "127.0.0.1:{worker_port}", http = (), service = "main") ]
);

const mainWorker :Workerd.Worker = (
  modules = [
    (name = "worker.mjs", esModule = embed "worker.mjs"),
    (name = "worker_app.mjs", esModule = embed "worker_app.mjs"),
    (name = "worker_app.wasm", wasm = embed "worker_app.wasm"),
  ],
  bindings = [
    (name = "WORKER_SECRET", text = "real-workerd-secret"),
  ],
  compatibilityDate = "2025-01-01",
);
"#
        ),
    )
    .expect("write config.capnp");

    let mut child = Command::new(&workerd_bin)
        .args(["serve", capnp.to_str().unwrap()])
        .current_dir(tmp.path())
        .spawn()
        .expect("spawn workerd serve");

    let client_script = format!(
        r#"
const base = "http://127.0.0.1:{worker_port}";
async function fetchWithDeadline(url, ms) {{
  const ctrl = new AbortController();
  const t = setTimeout(() => ctrl.abort(new Error("attempt timed out")), ms);
  try {{
    const res = await fetch(url, {{ signal: ctrl.signal }});
    const text = await res.text();
    return {{ status: res.status, text }};
  }} finally {{
    clearTimeout(t);
  }}
}}
let ready = false;
for (let i = 0; i < 40; i++) {{
  try {{
    const r = await fetchWithDeadline(base + "/?name=workerd", 2500);
    if (r.status === 200) {{
      if (!r.text.includes("real-workerd-secret") || !r.text.endsWith("|pong-from-edge")) {{
        throw new Error("unexpected workerd response: " + r.text);
      }}
      const rfs = await fetchWithDeadline(base + "/fs", 2500);
      if (rfs.status !== 400) throw new Error("expected 400 for /fs, got " + rfs.status);
      if (!/filesystem|unavailable/i.test(rfs.text)) throw new Error("unexpected /fs body: " + rfs.text);
      ready = true;
      break;
    }}
  }} catch {{}}
  await new Promise((r) => setTimeout(r, 100));
}}
if (!ready) throw new Error("workerd did not become ready in time");
console.log("REAL_WORKERD_OK");
"#
    );
    let client_res = Command::new("node")
        .args(["--input-type=module", "-e", &client_script])
        .output();
    upstream_stop.store(true, std::sync::atomic::Ordering::Release);
    let _ = child.kill();
    let _ = child.wait();
    let _ = upstream_handle.join();
    let client_out = client_res.expect("run workerd HTTP client");
    assert!(
        client_out.status.success(),
        "real workerd HTTP test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&client_out.stdout),
        String::from_utf8_lossy(&client_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&client_out.stdout).trim(),
        "REAL_WORKERD_OK"
    );
}

/// A call can need several custom hooks, one after another, to decode its
/// arguments or to render its result or error. Each of them has to run without
/// another host event: Node, browsers, and Workers share the loader that calls
/// the deadlock detector.
#[test]
fn build_wasm_runs_several_hooks_in_one_call() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("hooks.baml");
    std::fs::write(
        &src,
        r#"
class Out {
  a: int,
  implements baml.ToJson {
    function to_json(self) -> baml.json.json { { "custom": self.a } }
  }
}

class In {
  a: int,
  implements baml.FromJson {
    function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
      In { a: baml.json.to<int>(j) }
    }
  }
}

class Leaf {
  a: int,
  implements baml.ToString {
    function to_string(self) -> string { `leaf ${self.a}` }
  }
}

class Pair { l: Leaf, r: Leaf }

function results() -> Out[] { [Out { a: 1 }, Out { a: 2 }, Out { a: 3 }] }
function arguments(x: In, y: In) -> int { x.a * 10 + y.a }
function in_one_argument(xs: In[]) -> int { xs[0].a * 10 + xs[1].a }
function error() -> int { throw Pair { l: Leaf { a: 1 }, r: Leaf { a: 2 } } }
"#,
    )
    .expect("write hooks.baml");

    let out_base = tmp.path().join("hooks");
    let pack = baml_cli_cmd()
        .args(["build", "--wasm", "--file", src.to_str().unwrap()])
        .args(["-f", "results", "-f", "arguments"])
        .args(["-f", "in_one_argument", "-f", "error"])
        .args(["--output", out_base.to_str().unwrap()])
        .output()
        .expect("run baml build --wasm");
    assert!(
        pack.status.success(),
        "baml build --wasm failed:\nstderr: {}",
        String::from_utf8_lossy(&pack.stderr)
    );

    let driver = format!(
        r#"
import {{ pathToFileURL }} from "node:url";
import assert from "node:assert/strict";
const {{ instantiate }} = await import(pathToFileURL({mjs:?}).href);
const rt = await instantiate();
assert.deepEqual(await rt.call("results"), [{{ custom: 1 }}, {{ custom: 2 }}, {{ custom: 3 }}]);
assert.equal(await rt.call("arguments", {{ x: 4, y: 2 }}), 42);
assert.equal(await rt.call("in_one_argument", {{ xs: [4, 2] }}), 42);
const failed = await rt.callRaw("error");
assert.equal(failed.kind, "uncaught");
assert.match(failed.message, /leaf 1.*leaf 2/);
rt.close();
console.log("HOOKS_OK");
"#,
        mjs = tmp.path().join("hooks.mjs").to_str().unwrap()
    );
    let run = Command::new("node")
        .args(["--input-type=module", "-e", &driver])
        .output()
        .expect("run node");
    assert!(
        run.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "HOOKS_OK");
}

#[test]
fn build_wasm_detects_task_deadlock() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("deadlock.baml");
    std::fs::write(
        &src,
        r#"
function self_deadlock() -> int {
  let sem = baml.sync.Semaphore.new(1);
  let p1 = sem.acquire();
  let p2 = sem.acquire();
  p2.release();
  p1.release();
  return 1;
}

function healthy_sem() -> int {
  let sem = baml.sync.Semaphore.new(1);
  let p1 = sem.acquire();
  let t = spawn {
    let p2 = sem.acquire();
    p2.release();
    return 42;
  };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
  p1.release();
  return await t;
}
"#,
    )
    .expect("write deadlock.baml");

    let out_base = tmp.path().join("deadlock");
    let pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "-f",
            "self_deadlock",
            "-f",
            "healthy_sem",
            "--output",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("run baml pack --wasm");
    assert!(
        pack.status.success(),
        "baml pack --wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack.stdout),
        String::from_utf8_lossy(&pack.stderr)
    );

    let mjs_path = tmp.path().join("deadlock.mjs");
    let dts = std::fs::read_to_string(tmp.path().join("deadlock.d.mts")).expect("read .d.mts");
    assert!(dts.contains("detectDeadlocks?: boolean;"));
    assert!(dts.contains(r#""deadlock""#));

    let driver = format!(
        r#"
import {{ pathToFileURL }} from "node:url";
const {{ instantiate, BamlError }} = await import(pathToFileURL({mjs:?}).href);

// 1. Healthy semaphore + timer handoff must NOT falsely trigger deadlock.
const rtOk = await instantiate();
const val = await rtOk.call("healthy_sem", {{}});
if (val !== 42) throw new Error("expected 42, got " + val);
rtOk.close();

// 2. Real task deadlock rejects promptly with BamlError(kind: "deadlock").
const rtDead = await instantiate();
let caught = null;
try {{
  await rtDead.call("self_deadlock", {{}});
}} catch (e) {{
  caught = e;
}} finally {{
  rtDead.close();
}}
if (!(caught instanceof BamlError)) {{
  throw new Error("expected BamlError, got " + caught);
}}
if (caught.kind !== "deadlock" || caught.exitCode !== 1) {{
  throw new Error(`unexpected deadlock error: kind=${{caught.kind}} exitCode=${{caught.exitCode}} msg=${{caught.message}}`);
}}

// 3. Opting out with detectDeadlocks: false leaves the call pending (no false rejection).
const rtOptOut = await instantiate({{ detectDeadlocks: false }});
const race = await Promise.race([
  rtOptOut.call("self_deadlock", {{}}).then(() => "resolved", (e) => "rejected:" + e.kind),
  new Promise((r) => setTimeout(() => r("still_pending"), 35)),
]);
rtOptOut.close();
if (race !== "still_pending") {{
  throw new Error("expected still_pending with detectDeadlocks: false, got " + race);
}}

console.log("DEADLOCK_DETECT_OK");
"#,
        mjs = mjs_path.to_str().unwrap()
    );

    let run = Command::new("node")
        .args(["--input-type=module", "-e", &driver])
        .output()
        .expect("run node deadlock test");
    assert!(
        run.status.success(),
        "node deadlock test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "DEADLOCK_DETECT_OK"
    );
}

#[test]
fn cloudflare_worker_adversarial_soak_leaks_oom_streams_and_preemption() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("adversarial_worker.baml");
    std::fs::write(
        &src,
        r#"
class UpstreamItem {
  id: int,
  title: string,
  score: float,
  tags: string[],
  meta: map<string, string>,
  note: string?,
}

class WorkerResponse {
  ok: bool,
  count: int,
  total_score: float,
  items: UpstreamItem[],
  request_id: string,
}

function proxy_transform(url: string, req_id: string, multiplier: float) -> WorkerResponse {
  let resp = baml.http.fetch(url);
  let raw = resp.text();
  let parsed = baml.json.to<UpstreamItem[]>(baml.json.parse(raw));
  let total = 0.0;
  let i = 0;
  while (i < parsed.length()) {
    total = total + parsed[i].score * multiplier;
    i += 1;
  }
  return WorkerResponse {
    ok: resp.ok(),
    count: parsed.length(),
    total_score: total,
    items: parsed,
    request_id: req_id,
  };
}

function fanout(urls: string[]) -> string[] {
  let futs = [];
  let i = 0;
  while (i < urls.length()) {
    let u = urls[i];
    futs.push(spawn {
      let body = baml.http.fetch(u).text() catch (e) {
        _ => `ERR:${u}`
      };
      return body;
    });
    i += 1;
  }
  let out: string[] = [];
  let j = 0;
  while (j < futs.length()) {
    out.push(await futs[j]);
    j += 1;
  }
  return out;
}

function fetch_status_only(url: string) -> int {
  let resp = baml.http.fetch(url);
  return resp.status_code;
}

function fetch_status_only_loop(url: string, count: int) -> int {
  let ok = 0;
  let i = 0;
  while (i < count) {
    let resp = baml.http.fetch(`${url}?i=${i}`);
    if (resp.status_code == 200) {
      ok += 1;
    }
    i += 1;
  }
  return ok;
}

function alloc_churn(n: int) -> int {
  let xs: string[] = [];
  let i = 0;
  while (i < n) {
    xs.push(`payload-item-${i}-0123456789abcdefghijklmnopqrstuvwxyz0123456789`);
    i += 1;
  }
  let m: map<string, int> = {};
  let j = 0;
  while (j < 50) {
    m[`key_${j}`] = j * n;
    j += 1;
  }
  return xs.length() + m.length();
}

function oom_bomb() -> int {
  let s = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
  let i = 0;
  while (i < 40) {
    s = s + s;
    i += 1;
  }
  return s.length();
}

function recurse_forever(n: int) -> int {
  let pad = `frame-${n}`;
  return recurse_forever(n + 1) + pad.length();
}

function cpu_spin(iters: int) -> int {
  let acc = 0;
  let i = 0;
  while (i < iters) {
    acc = (acc * 31 + i) % 1000000007;
    i += 1;
  }
  return acc;
}

function always_throw(msg: string) -> int {
  throw baml.errors.InvalidArgument { message: msg };
}

function ping(x: int) -> int {
  return x + 1;
}
"#,
    )
    .expect("write adversarial_worker.baml");

    let out_base = tmp.path().join("adv_worker");
    let pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "-f",
            "proxy_transform",
            "-f",
            "fanout",
            "-f",
            "fetch_status_only",
            "-f",
            "fetch_status_only_loop",
            "-f",
            "alloc_churn",
            "-f",
            "oom_bomb",
            "-f",
            "recurse_forever",
            "-f",
            "cpu_spin",
            "-f",
            "always_throw",
            "-f",
            "ping",
            "-o",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("pack adversarial_worker");
    assert!(
        pack.status.success(),
        "pack failed:\n{}",
        String::from_utf8_lossy(&pack.stderr)
    );

    let mjs_path = tmp.path().join("adv_worker.mjs");
    let harness = tmp.path().join("adv_harness.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";

const mod = await import(pathToFileURL({mjs_json}).href);

const samplePayload = JSON.stringify([
  {{ id: 1, title: "alpha", score: 1.5, tags: ["a", "b"], meta: {{ env: "prod" }}, note: "hi" }},
  {{ id: 2, title: "beta", score: 2.5, tags: [], meta: {{}}, note: null }},
]);

let cancelledBodies = 0;
let activeStreams = 0;
let maxActiveStreams = 0;
const mockFetch = async (url) => {{
  if (url.includes("/fail")) throw new Error("simulated network reset");
  if (url.includes("/slow-stream")) {{
    activeStreams++;
    if (activeStreams > maxActiveStreams) maxActiveStreams = activeStreams;
    let chunks = 0;
    const stream = new ReadableStream({{
      pull(controller) {{
        if (chunks++ === 0) controller.enqueue(new TextEncoder().encode("chunk-1"));
      }},
      cancel() {{
        cancelledBodies++;
        activeStreams--;
      }},
    }});
    return new Response(stream, {{ status: 200, headers: {{ "x-test": "stream" }} }});
  }}
  const body = url.includes("/json") ? samplePayload : `ok:${{url}}`;
  return new Response(body, {{ status: 200, headers: {{ "content-type": "application/json" }} }});
}};

// 1. Long-lived Worker soak: 300 HTTP+JSON calls + 400 LOS/string churn calls must plateau flat.
{{
  const rt = await mod.instantiate({{ fetch: mockFetch, maxHeapBytes: 16 * 1024 * 1024 }});
  try {{
    for (let i = 0; i < 50; i++) {{
      const r = await rt.call("proxy_transform", {{
        url: `https://api.example.com/json?i=${{i}}`,
        req_id: `r${{i}}`,
        multiplier: 2.0,
      }});
      assert.equal(r.count, 2);
      assert.equal(r.total_score, 8.0);
    }}
    const mHttp50 = rt.exports.memory.buffer.byteLength;
    for (let i = 50; i < 300; i++) {{
      const r = await rt.call("proxy_transform", {{
        url: `https://api.example.com/json?i=${{i}}`,
        req_id: `r${{i}}`,
        multiplier: 2.0,
      }});
      assert.equal(r.count, 2);
    }}
    const mHttp300 = rt.exports.memory.buffer.byteLength;
    assert.equal(mHttp300 - mHttp50, 0, `HTTP+JSON soak leaked ${{mHttp300 - mHttp50}} bytes`);

    for (let i = 0; i < 200; i++) assert.equal(await rt.call("alloc_churn", {{ n: 500 }}), 550);
    const mChurn200 = rt.exports.memory.buffer.byteLength;
    for (let i = 200; i < 400; i++) assert.equal(await rt.call("alloc_churn", {{ n: 500 }}), 550);
    const mChurn400 = rt.exports.memory.buffer.byteLength;
    assert.equal(mChurn400 - mChurn200, 0, `alloc_churn leaked ${{mChurn400 - mChurn200}} bytes after plateau`);
  }} finally {{
    rt.close();
  }}
}}

// 2. Unconsumed HTTP response bodies must abort and cancel streams promptly
//    both across calls and inside a single loop (CF 6-conn limit).
{{
  cancelledBodies = 0;
  activeStreams = 0;
  maxActiveStreams = 0;
  const rt = await mod.instantiate({{ fetch: mockFetch }});
  try {{
    for (let i = 0; i < 12; i++) {{
      assert.equal(await rt.call("fetch_status_only", {{ url: `https://api.example.com/slow-stream?i=${{i}}` }}), 200);
    }}
    assert.equal(activeStreams, 0, `leaked ${{activeStreams}} active HTTP streams`);
    assert.equal(cancelledBodies, 12);
    assert.equal(rt.stats.http_abort, 12);

    cancelledBodies = 0;
    activeStreams = 0;
    maxActiveStreams = 0;
    assert.equal(
      await rt.call("fetch_status_only_loop", {{ url: "https://api.example.com/slow-stream", count: 10 }}),
      10,
    );
    assert.ok(
      maxActiveStreams <= 5,
      `in-loop dropped responses peaked at ${{maxActiveStreams}} concurrent streams (CF limit is 6)`,
    );
    assert.equal(activeStreams, 0, `leaked ${{activeStreams}} active HTTP streams after loop`);
    assert.equal(cancelledBodies, 10);
    assert.equal(rt.stats.http_abort, 22);
  }} finally {{
    rt.close();
  }}
}}

// 3. Concurrent overlapping fanout calls with partial network failures.
{{
  const rt = await mod.instantiate({{ fetch: mockFetch }});
  try {{
    const all = await Promise.all(
      Array.from({{ length: 12 }}, (_, i) =>
        rt.call("fanout", {{
          urls: [
            `https://api.example.com/ok/${{i}}/a`,
            `https://api.example.com/fail/${{i}}`,
            `https://api.example.com/ok/${{i}}/b`,
          ],
        }}),
      ),
    );
    for (let i = 0; i < 12; i++) {{
      assert.deepEqual(all[i], [
        `ok:https://api.example.com/ok/${{i}}/a`,
        `ERR:https://api.example.com/fail/${{i}}`,
        `ok:https://api.example.com/ok/${{i}}/b`,
      ]);
    }}
  }} finally {{
    rt.close();
  }}
}}

// 4. Stack overflow + deep JSON nesting + exception churn recover cleanly on same isolate.
{{
  const rt = await mod.instantiate({{ fetch: mockFetch }});
  try {{
    await assert.rejects(() => rt.call("recurse_forever", {{ n: 0 }}), mod.BamlError);
    assert.equal(await rt.call("ping", {{ x: 99 }}), 100);
    const deep = "[".repeat(400) + "]".repeat(400);
    const deepRes = await rt.callRaw("ping", deep);
    assert.equal(deepRes.status, "failed");
    for (let i = 0; i < 100; i++) {{
      await assert.rejects(() => rt.call("always_throw", {{ msg: `e${{i}}` }}), mod.BamlError);
    }}
    assert.equal(await rt.call("ping", {{ x: 41 }}), 42);
  }} finally {{
    rt.close();
  }}
}}

// 5. Strict 4 MiB OOM bomb raises BamlOutOfMemory cleanly (not generic capacity overflow).
{{
  const rt = await mod.instantiate({{ fetch: mockFetch, maxHeapBytes: 4 * 1024 * 1024 }});
  try {{
    await assert.rejects(
      () => rt.call("oom_bomb", {{}}),
      (e) => e instanceof mod.BamlOutOfMemory && e.code === "BAML_OUT_OF_MEMORY",
    );
  }} finally {{
    rt.close();
  }}
}}

// 6. Long CPU spin yields to host macrotask timers under tickBudgetMs + timeSliceMs.
{{
  const rt = await mod.instantiate({{ fetch: mockFetch, tickBudgetMs: 2, timeSliceMs: 2, fuel: 5000 }});
  try {{
    let fired = false;
    const t = setTimeout(() => {{ fired = true; }}, 1);
    await rt.call("cpu_spin", {{ iters: 50000000 }});
    clearTimeout(t);
    assert.ok(rt.stats.ticks > 2, `expected preemption across multiple ticks, got ${{rt.stats.ticks}}`);
    assert.ok(fired, "expected host event-loop timer to fire during CPU spin");
  }} finally {{
    rt.close();
  }}
}}

console.log("ADVERSARIAL_CF_WORKER_OK");
"#,
            mjs_json = serde_json::to_string(mjs_path.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write adv_harness.mjs");

    let run = Command::new("node")
        .arg(&harness)
        .output()
        .expect("run adv_harness.mjs");
    assert!(
        run.status.success(),
        "adversarial CF worker test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "ADVERSARIAL_CF_WORKER_OK"
    );
}

/// Comprehensive Wasm E2E regression tests catching the reviewed issues on PR #6033:
/// - `BamlRuntime.close()` rejects pending calls cleanly
/// - Deadlock retires the runtime so abandoned calls cannot leak
/// - HTTP timeout wakes paused body reader & delivers one Timeout
/// - HTTP `user:pass@` URL converts to `Authorization: Basic` & explicit header wins
/// - HTTP slow response headers (> `connect_timeout`, < `timeout`) succeed
/// - `createMemoryFs` lock mutual exclusion + `timeout_ms <= 0` immediate rejection
/// - Node FS: `remove_dir_all` rejects regular files, concurrent `File` reads serialize,
///   and `baml.fs.lock` cleanly reports `HostUnavailable`
/// - `sleep(0ns)` tight loop yields across multiple ticks under `fuel` + `tickBudgetMs`
/// - Shared DAG `[x, x]` display formatting stays bounded
/// - Large JSON fallback & duplicate named args stay linear (`O(n)`)
/// - Staged publishing rollback when `.d.mts` is a directory preserves prior outputs
#[test]
fn build_wasm_review_regressions_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("regressions.baml");
    std::fs::write(
        &src,
        r#"
function wait_long() -> int {
  baml.sys.sleep(baml.time.Duration.from_seconds(60));
  return 1;
}

function self_deadlock() -> int {
  let sem = baml.sync.Semaphore.new(1);
  let p1 = sem.acquire();
  let p2 = sem.acquire();
  p2.release();
  p1.release();
  return 1;
}

function http_get_text(url: string, auth_header: string, connect_ms: int, total_ms: int) -> string {
  let headers: map<string, string> = {};
  if (auth_header != "") {
    headers["Authorization"] = auth_header;
  }
  let req = baml.http.Request {
    method: "GET",
    url: url,
    headers: headers,
    body: "",
    timeout: baml.time.Duration.from_milliseconds(total_ms),
    connect_timeout: baml.time.Duration.from_milliseconds(connect_ms),
  };
  let resp = baml.http.send(req);
  return resp.text();
}

function http_paused_body_timeout(url: string, total_ms: int) -> string {
  let req = baml.http.Request {
    method: "GET",
    url: url,
    headers: {},
    body: "",
    timeout: baml.time.Duration.from_milliseconds(total_ms),
    connect_timeout: null,
  };
  let resp = baml.http.send(req);
  // Hold headers without pulling the body until after total_ms expires.
  baml.sys.sleep(baml.time.Duration.from_milliseconds(total_ms + 60));
  return resp.text() catch (e) {
    _ => "caught_timeout"
  };
}

function try_lock_zero(path: string) -> string {
  let lz = baml.fs.lock(path, 0);
  lz.close();
  return "acquired";
}

function mem_lock_exclusion() -> string {
  let l1 = baml.fs.lock("/lck", 500);
  // Try-once with timeout <= 0 must fail while lock is held.
  let try_zero = try_lock_zero("/lck") catch (e) {
    _ => "rejected"
  };
  let f = spawn {
    let l2 = baml.fs.lock("/lck", 2000);
    let tag = "second_acquired";
    l2.close();
    tag
  };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(30));
  let log = "first_releasing|" + try_zero;
  l1.close();
  let s2 = await f;
  return log + "|" + s2;
}

function remove_dir_all_wrapper(path: string) -> string {
  baml.fs.remove_dir_all(path);
  return "deleted";
}

function try_remove_dir_all(path: string) -> string {
  return remove_dir_all_wrapper(path) catch (e) {
    _ => "rejected"
  };
}

function concurrent_file_reads(path: string) -> int[] {
  let f = baml.fs.open(path, "r");
  let f1 = spawn { f.read(1) };
  let f2 = spawn { f.read(1) };
  let a = await f1;
  let b = await f2;
  f.close();
  let ba = -1;
  if (a != null) {
    ba = a[0];
  }
  let bb = -1;
  if (b != null) {
    bb = b[0];
  }
  return [ba, bb];
}

function try_node_lock(path: string) -> string {
  let lk = baml.fs.lock(path, 50);
  lk.close();
  return "acquired";
}

function files_in_new_folders() -> string {
  baml.fs.write("/new/a/one.txt", "1");
  baml.fs.write("here.txt", "0");
  let f = baml.fs.open("/new/b/two.txt", "w");
  f.write("2");
  f.close();
  baml.fs.remove_dir_all("/missing");
  baml.fs.write_atomic("/new/c/three.txt", b"3");
  let zip = baml.http.fetch("https://files.example.test/a.zip").bytes();
  baml.archive.extract(zip, "zip", "/out");
  let names = baml.glob.new("**/*.txt").scan("/");
  return names.join(",") + "|" + baml.fs.read("/out/dir/x.txt");
}

function read_archived(data: string) -> string {
    `${baml.archive.read_file(uint8array.from_base64(data), "tar.gz", "a").length()}`
        catch (e) { baml.errors.Io => e.message }
}

function extract_only() -> string {
  let zip = baml.http.fetch("https://files.example.test/a.zip").bytes();
  baml.archive.extract(zip, "zip", "/out");
  return "extracted";
}

function sleep_zero_loop(n: int) -> int {
  let i = 0;
  let z = baml.time.Duration.from_nanoseconds(0n);
  while (i < n) {
    baml.sys.sleep(z);
    i += 1;
  }
  return i;
}

function throw_dag_explosion() -> int {
  let x: unknown = [1];
  let i = 0;
  while (i < 35) {
    x = [x, x];
    i += 1;
  }
  throw x;
}

function dag_explosion() -> unknown {
  let x: unknown = [1];
  let i = 0;
  while (i < 35) {
    x = [x, x];
    i += 1;
  }
  return x;
}

function json_fallback_check(raw: string) -> string {
  let _ = baml.json.to<int>(baml.json.parse(raw)) catch (e) {
    _ => 0
  };
  return "ok";
}

function echo_val(v: int) -> int {
  return v;
}
"#,
    )
    .expect("write regressions.baml");

    let out_base = tmp.path().join("regressions");
    let pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "--function",
            "wait_long",
            "--function",
            "self_deadlock",
            "--function",
            "http_get_text",
            "--function",
            "http_paused_body_timeout",
            "--function",
            "mem_lock_exclusion",
            "--function",
            "try_remove_dir_all",
            "--function",
            "concurrent_file_reads",
            "--function",
            "try_node_lock",
            "--function",
            "files_in_new_folders",
            "--function",
            "extract_only",
            "--function",
            "read_archived",
            "--function",
            "sleep_zero_loop",
            "--function",
            "throw_dag_explosion",
            "--function",
            "dag_explosion",
            "--function",
            "json_fallback_check",
            "--function",
            "echo_val",
            "-o",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("pack regressions");
    assert!(
        pack.status.success(),
        "pack --wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack.stdout),
        String::from_utf8_lossy(&pack.stderr)
    );

    let mjs_path = tmp.path().join("regressions.mjs");
    let wasm_path = tmp.path().join("regressions.wasm");
    let dts_path = tmp.path().join("regressions.d.mts");
    assert!(mjs_path.is_file() && wasm_path.is_file() && dts_path.is_file());

    // 1. Staged publish rollback test: replace `<stem>.d.mts` with a directory
    // and verify a failing repack leaves prior `.mjs` and `.wasm` intact.
    let rollback_base = tmp.path().join("rb_pkg");
    let rb_mjs = tmp.path().join("rb_pkg.mjs");
    let rb_wasm = tmp.path().join("rb_pkg.wasm");
    let rb_dts = tmp.path().join("rb_pkg.d.mts");
    std::fs::write(&rb_mjs, "PREVIOUS_MJS").unwrap();
    std::fs::write(&rb_wasm, "PREVIOUS_WASM").unwrap();
    std::fs::create_dir(&rb_dts).unwrap();
    let rb_pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "--function",
            "echo_val",
            "-o",
            rollback_base.to_str().unwrap(),
        ])
        .output()
        .expect("pack rollback test");
    assert!(
        !rb_pack.status.success(),
        "expected repack to fail when .d.mts is a directory"
    );
    assert_eq!(std::fs::read_to_string(&rb_mjs).unwrap(), "PREVIOUS_MJS");
    assert_eq!(std::fs::read_to_string(&rb_wasm).unwrap(), "PREVIOUS_WASM");

    let regular_file = tmp.path().join("keep_me.txt");
    std::fs::write(&regular_file, "abc").unwrap();
    let lock_file = tmp.path().join("lock_target.lck");

    let harness = tmp.path().join("regressions_harness.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import * as fs from "node:fs/promises";
import {{ pathToFileURL }} from "node:url";
import {{ gzipSync }} from "node:zlib";
const mod = await import(pathToFileURL({mjs_json}).href);
const {{ createNodeFs }} = await import(pathToFileURL({run_node_json}).href);

// 1. BamlRuntime.close() rejects pending calls cleanly (never hangs).
{{
  const rt = await mod.instantiate();
  const pending = rt.call("wait_long", {{}});
  setTimeout(() => rt.close(), 15);
  await assert.rejects(() => pending, /the runtime is closed/);
}}

// 2. Deadlock settles pending call and retires the runtime.
{{
  const rt = await mod.instantiate();
  const res = await rt.callRaw("self_deadlock", {{}});
  assert.equal(res.status, "failed");
  assert.equal(res.kind, "deadlock");
  await assert.rejects(() => rt.call("echo_val", {{ v: 1 }}), /the runtime is closed/);
}}

// 3. HTTP userinfo -> Authorization: Basic + explicit header precedence + slow headers.
{{
  const seen = [];
  const mockFetch = async (url, init) => {{
    const headers = Object.fromEntries(
      (init.headers ?? []).map(([k, v]) => [k.toLowerCase(), v]),
    );
    seen.push({{ url, headers }});
    if (url.includes("/slow-headers")) {{
      await new Promise((r) => setTimeout(r, 80));
      return new Response("slow-ok", {{ status: 200 }});
    }}
    if (url.includes("/paused-body")) {{
      const stream = new ReadableStream({{
        start() {{}},
        cancel() {{}},
      }});
      return new Response(stream, {{ status: 200 }});
    }}
    return new Response("auth:" + (headers.authorization ?? "none"), {{ status: 200 }});
  }};
  const rt = await mod.instantiate({{ fetch: mockFetch }});
  try {{
    const r1 = await rt.call("http_get_text", {{
      url: "https://alice:p%40ss@api.example.test/auth",
      auth_header: "",
      connect_ms: 1000,
      total_ms: 5000,
    }});
    assert.equal(r1, "auth:Basic " + Buffer.from("alice:p@ss").toString("base64"));
    assert.equal(seen[0].url, "https://api.example.test/auth");

    // Explicit Authorization header takes precedence over URL userinfo.
    const r2 = await rt.call("http_get_text", {{
      url: "https://alice:p%40ss@api.example.test/auth2",
      auth_header: "Bearer explicit-token",
      connect_ms: 1000,
      total_ms: 5000,
    }});
    assert.equal(r2, "auth:Bearer explicit-token");
    assert.equal(seen[1].url, "https://api.example.test/auth2");

    // Slow headers (80ms) must NOT be aborted by a 20ms connect_timeout when total_ms is 1000ms.
    const r3 = await rt.call("http_get_text", {{
      url: "https://api.example.test/slow-headers",
      auth_header: "",
      connect_ms: 20,
      total_ms: 1000,
    }});
    assert.equal(r3, "slow-ok");

    // HTTP timeout while body reader is paused waiting on credits must wake & finish cleanly.
    const r4 = await rt.call("http_paused_body_timeout", {{
      url: "https://api.example.test/paused-body",
      total_ms: 40,
    }});
    assert.equal(r4, "caught_timeout");
  }} finally {{
    rt.close();
  }}
}}

// 4. createMemoryFs lock exclusion + timeout<=0 rejection.
{{
  const rt = await mod.instantiate({{ fs: mod.createMemoryFs() }});
  try {{
    const res = await rt.call("mem_lock_exclusion", {{}});
    assert.equal(res, "first_releasing|rejected|second_acquired");
  }} finally {{
    rt.close();
  }}
}}

// 5. Node FS: remove_dir_all rejects regular file, concurrent File reads serialize,
//    and baml.fs.lock reports HostUnavailable cleanly.
{{
  const rt = await mod.instantiate({{ fs: createNodeFs() }});
  try {{
    const rmRes = await rt.call("try_remove_dir_all", {{ path: {regular_file_json} }});
    assert.equal(rmRes, "rejected");
    assert.equal(await fs.readFile({regular_file_json}, "utf8"), "abc");

    const readPair = await rt.call("concurrent_file_reads", {{ path: {regular_file_json} }});
    assert.ok(
      (readPair[0] === 97 && readPair[1] === 98) || (readPair[0] === 98 && readPair[1] === 97),
      `expected serialized distinct bytes [97,98] or [98,97], got ${{JSON.stringify(readPair)}}`,
    );

    await assert.rejects(
      () => rt.call("try_node_lock", {{ path: {lock_file_json} }}),
      (e) => e instanceof mod.BamlError && /HostUnavailable|advisory|not available/i.test(e.message),
    );
  }} finally {{
    rt.close();
  }}
}}

// An archived file that is too big for the heap throws, and the program goes on.
{{
  const tarOf = (size) => {{
    const tar = Buffer.alloc(512 + size + 1024);
    tar.write("a");
    tar.write("0000644\0", 100);
    tar.write(size.toString(8).padStart(11, "0"), 124);
    tar.write("        0", 148);
    tar.write("ustar\x0000", 257);
    const sum = tar.subarray(0, 512).reduce((a, b) => a + b, 0);
    tar.write(sum.toString(8).padStart(6, "0") + "\0 ", 148);
    return gzipSync(tar).toString("base64");
  }};
  const rt = await mod.instantiate({{ maxHeapBytes: 16 * 1024 * 1024 }});
  try {{
    assert.equal(
      await rt.call("read_archived", {{ data: tarOf(64 * 1024 * 1024) }}),
      "The archived file of 67108864 bytes does not fit in the heap; raise the `maxHeapBytes` option",
    );
    assert.equal(await rt.call("read_archived", {{ data: tarOf(1000) }}), "1000");
  }} finally {{
    rt.close();
  }}
}}

// The rules for files are not the host's, so they hold on any filesystem. A host
// that lacks a call that they need is reported, not worked around.
{{
  const zip = Buffer.from(
    // One file, `dir/x.txt`, with mode 0644.
    "UEsDBBQAAAAAAAAAIQCGphA2BQAAAAUAAAAJAAAAZGlyL3gudHh0aGVsbG9QSwECFAMUAAAAAAAAACEAhqYQNgUAAAAFAAAACQAAAAAAAAAAAAAApAEAAAAAZGlyL3gudHh0UEsFBgAAAAABAAEANwAAACwAAAAAAA==",
    "base64",
  );
  const fetch = async () => new Response(zip, {{ status: 200 }});
  const rt = await mod.instantiate({{
    fs: mod.createMemoryFs({{}}, {{ cwd: "/work" }}),
    fetch,
  }});
  try {{
    assert.equal(
      await rt.call("files_in_new_folders", {{}}),
      "new/a/one.txt,new/b/two.txt,new/c/three.txt,out/dir/x.txt,work/here.txt|hello",
    );
  }} finally {{
    rt.close();
  }}

  const memory = mod.createMemoryFs();
  const older = {{
    ...memory,
    exec: (kind, ...rest) =>
      memory.exec(kind === mod.FsOp.FILE_SET_ATTRIBUTES ? 99 : kind, ...rest),
  }};
  const rt2 = await mod.instantiate({{ fs: older, fetch }});
  try {{
    await assert.rejects(
      () => rt2.call("extract_only", {{}}),
      (e) => e instanceof mod.BamlError && /HostUnavailable.*does not support/s.test(e.message),
    );
  }} finally {{
    rt2.close();
  }}
}}

// 6. sleep(0ns) tight loop yields across ticks when fuel is small.
{{
  const rt = await mod.instantiate({{ fuel: 10, tickBudgetMs: 0, timeSliceMs: 10000 }});
  try {{
    const count = await rt.call("sleep_zero_loop", {{ n: 80 }});
    assert.equal(count, 80);
    assert.ok(
      rt.stats.ticks > 3,
      `expected sleep(0ns) loop to yield across multiple ticks, got ${{rt.stats.ticks}}`,
    );
  }} finally {{
    rt.close();
  }}
}}

// 7. Shared DAG display & JSON formatting stay bounded (no 2^35 blowup or OOM trap).
{{
  const rt = await mod.instantiate();
  try {{
    // Throwing a 35-level shared DAG (2^35 nodes) renders the error via display formatter:
    // must truncate cleanly with `<...>` in milliseconds instead of blowing up.
    const t0 = performance.now();
    const resThrow = await rt.callRaw("throw_dag_explosion", {{}});
    const elapsedThrow = performance.now() - t0;
    assert.equal(resThrow.status, "failed");
    assert.equal(resThrow.kind, "uncaught");
    assert.ok(typeof resThrow.message === "string" && resThrow.message.length <= 270000,
      `error display too large: ${{resThrow.message?.length}}`);
    assert.ok(resThrow.message.includes("<...>"),
      `expected bounded truncation marker in DAG error display, got: ${{resThrow.message.slice(0, 120)}}`);
    assert.ok(elapsedThrow < 2000, `35-level DAG error display took too long: ${{elapsedThrow}}ms`);

    // Returning a 35-level DAG hits the JSON output budget cleanly without trapping the isolate.
    const t1 = performance.now();
    const resJson = await rt.callRaw("dag_explosion", {{}});
    const elapsedJson = performance.now() - t1;
    assert.equal(resJson.status, "failed");
    assert.equal(resJson.kind, "render");
    assert.ok(elapsedJson < 2000, `35-level DAG JSON took too long: ${{elapsedJson}}ms`);
    assert.equal(await rt.call("echo_val", {{ v: 7 }}), 7);
  }} finally {{
    rt.close();
  }}
}}

// 8. Large JSON object fallback & duplicate named args stay linear O(n).
{{
  const rt = await mod.instantiate();
  try {{
    const parts = [];
    for (let i = 0; i < 5000; i++) parts.push(`"k${{i}}":${{i}}`);
    const bigObj = "{{" + parts.join(",") + "}}";
    const t0 = performance.now();
    assert.equal(await rt.call("json_fallback_check", {{ raw: bigObj }}), "ok");
    const t1 = performance.now();
    assert.ok(t1 - t0 < 2000, `5k-key JSON fallback took ${{t1 - t0}}ms`);

    const dupParts = [];
    for (let i = 0; i < 2000; i++) dupParts.push(`"v":${{i}}`);
    const dupArgs = "{{" + dupParts.join(",") + "}}";
    const dupRes = await rt.callRaw("echo_val", dupArgs);
    assert.equal(dupRes.status, "returned");
    assert.equal(JSON.parse(dupRes.json), 1999);
  }} finally {{
    rt.close();
  }}
}}

console.log("REVIEW_REGRESSIONS_OK");
"#,
            mjs_json = serde_json::to_string(mjs_path.to_str().unwrap()).unwrap(),
            run_node_json = serde_json::to_string(
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../bex2_wasm/js/run-node.mjs")
                    .to_str()
                    .unwrap(),
            )
            .unwrap(),
            regular_file_json = serde_json::to_string(regular_file.to_str().unwrap()).unwrap(),
            lock_file_json = serde_json::to_string(lock_file.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write regressions_harness.mjs");

    let run = Command::new("node")
        .arg(&harness)
        .output()
        .expect("run regressions_harness.mjs");
    assert!(
        run.status.success(),
        "review regressions E2E failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "REVIEW_REGRESSIONS_OK"
    );
}

#[test]
fn run_wasm_output_format_json_and_argv_entry_token() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("cli_check.baml");
    std::fs::write(
        &src,
        r#"
function say_hello() -> string {
  return "hello";
}

function entry_token() -> string {
  let a = baml.sys.argv();
  return a[1];
}
"#,
    )
    .expect("write cli_check.baml");

    // 1. `--output-format json` emits valid JSON (`"hello"`), not bare `hello`.
    let json_out = baml_cli_cmd()
        .args([
            "run",
            "--wasm",
            "--output-format",
            "json",
            "--file",
            src.to_str().unwrap(),
            "say_hello",
        ])
        .output()
        .expect("run --wasm --output-format json");
    assert!(
        json_out.status.success(),
        "run --wasm --output-format json failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&json_out.stdout),
        String::from_utf8_lossy(&json_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&json_out.stdout).trim(),
        "\"hello\""
    );

    // 2. Target mode preserves entry token in `baml.sys.argv()[1]`.
    let argv_out = baml_cli_cmd()
        .args([
            "run",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "entry_token",
        ])
        .output()
        .expect("run --wasm entry_token");
    assert!(
        argv_out.status.success(),
        "run --wasm entry_token failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&argv_out.stdout),
        String::from_utf8_lossy(&argv_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&argv_out.stdout).trim(),
        "entry_token"
    );

    // 3. Expression mode preserves expression body in `baml.sys.argv()[1]`.
    let expr_out = baml_cli_cmd()
        .args(["run", "--wasm", "-e", "baml.sys.argv()[1]"])
        .output()
        .expect("run --wasm -e");
    assert!(
        expr_out.status.success(),
        "run --wasm -e failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&expr_out.stdout),
        String::from_utf8_lossy(&expr_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&expr_out.stdout).trim(),
        "baml.sys.argv()[1]"
    );
}

/// An uncaught error prints one-element tuples as `(x,)`: at any depth, when
/// the output is cut short, and at the depth limit.
#[test]
fn run_wasm_uncaught_error_prints_one_element_tuple_comma() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let error_line = |name: &str, source: &str| {
        let src = tmp.path().join(format!("{name}.baml"));
        std::fs::write(&src, source).expect("write baml source");
        let out = baml_cli_cmd()
            .args(["run", "--wasm", "--file", src.to_str().unwrap(), "main"])
            .output()
            .expect("run baml-cli run --wasm");
        let stderr = String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n");
        assert_eq!(out.status.code(), Some(1), "{name}: stderr:\n{stderr}");
        // The error is the line before its traceback, which prints it again.
        let (before, _) = stderr
            .split_once("\nTraceback (most recent call last):\n")
            .unwrap_or_else(|| panic!("{name}: no traceback in stderr:\n{stderr}"));
        let line = before.lines().last().unwrap_or_default();
        line.strip_prefix("error (uncaught exception): ")
            .unwrap_or_else(|| panic!("{name}: no error prefix in stderr:\n{stderr}"))
            .to_owned()
    };

    assert_eq!(
        error_line("plain", "function main() -> null { throw (1,); }"),
        "(1,)"
    );
    assert_eq!(
        error_line(
            "nested",
            r#"
class Shapes {
  one: (int,),
  two: (int, string),
  nested: ((int,),),
  list: (int,)[],
  dict: map<string, (int,)>,
}

function main() -> null {
  throw Shapes { one: (1,), two: (1, "a"), nested: ((1,),), list: [(1,)], dict: {"k": (1,)} };
}
"#
        ),
        r#"Shapes { one: (1,), two: (1, "a"), nested: ((1,),), list: [(1,)], dict: {"k": (1,)} }"#
    );

    let truncated = error_line(
        "truncated",
        r#"function main() -> null { throw (["x".repeat(65532), "b"],); }"#,
    );
    assert!(
        truncated.ends_with(r#"xxx", <...>],)"#),
        "truncated: {}",
        &truncated[truncated.len().saturating_sub(40)..]
    );

    let deep = error_line(
        "deep",
        r#"
function main() -> null {
  let value: unknown = 1;
  for (let i = 0; i < 200; i += 1) { value = (value,); }
  throw value;
}
"#,
    );
    let (open, close) = deep.split_once("<...>").expect("depth limit marker");
    assert!(!open.is_empty() && open.chars().all(|c| c == '('), "{deep}");
    assert_eq!(close, ",)".repeat(open.len()), "{deep}");
}

#[test]
fn build_cloudflare_workers_recipe_bundle_and_preserve_edits_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir_all(tmp.path().join("baml_src")).expect("mkdir baml_src");
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"edge_app\"\n",
    )
    .expect("write baml.toml");
    std::fs::write(
        tmp.path().join("baml_src/main.baml"),
        r#"
function main() -> string {
  let secret = baml.env.get("WORKER_SECRET") ?? "none";
  return `edge:${secret}`;
}

function greet(name: string, count: int) -> string {
  return `hello ${name} x${count}`;
}

function proto_names(constructor: string, toString: string) -> string {
  return `${constructor}:${toString}`;
}

function proto_int(__proto__: int) -> int {
  return __proto__ + 1;
}

function nested_lists(xs: (int[] | null)[]) -> int {
  let sum = 0;
  let i = 0;
  while (i < xs.length()) {
    let row = xs[i];
    if (row != null) {
      let j = 0;
      while (j < row.length()) {
        sum += row[j];
        j += 1;
      }
    }
    i += 1;
  }
  return sum;
}

function nullable_elems(xs: (int | null)[]) -> int {
  let sum = 0;
  let i = 0;
  while (i < xs.length()) {
    let v = xs[i];
    if (v != null) {
      sum += v;
    }
    i += 1;
  }
  return sum;
}

function nullable_list(xs: int[]?) -> int {
  if (xs == null) {
    return -1;
  }
  return xs.length();
}

function fetch_edge(url: string) -> string {
  let resp = baml.http.fetch(url);
  return resp.text();
}

function try_fs() -> string {
  return baml.fs.read("/etc/hosts");
}
"#,
    )
    .expect("write main.baml");

    // 1. Build the Cloudflare Workers recipe bundle via `baml build --recipe cloudflare-workers`.
    let build = baml_cli_cmd()
        .args([
            "build",
            "-p",
            "edge_app",
            "--recipe",
            "cloudflare-workers",
            "-o",
            "./worker",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("baml build --recipe cloudflare-workers");
    assert!(
        build.status.success(),
        "baml build --recipe cloudflare-workers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );

    let worker_dir = tmp.path().join("worker");
    let wasm_path = worker_dir.join("edge_app.wasm");
    let index_mjs = worker_dir.join("index.mjs");
    let index_dts = worker_dir.join("index.d.mts");
    let worker_mjs = worker_dir.join("worker.mjs");
    let wrangler_jsonc = worker_dir.join("wrangler.jsonc");
    for p in [
        &wasm_path,
        &index_mjs,
        &index_dts,
        &worker_mjs,
        &wrangler_jsonc,
    ] {
        assert!(p.is_file(), "expected generated file {}", p.display());
    }

    let index_src = std::fs::read_to_string(&index_mjs).expect("read index.mjs");
    assert!(
        index_src.contains("import wasmModule from \"./edge_app.wasm\";"),
        "index.mjs missing static wasm import"
    );
    assert!(
        !index_src.contains("from \"node:")
            && !index_src.contains("from 'node:")
            && !index_src.contains("import(\"node:")
            && !index_src.contains("import('node:"),
        "Workers index.mjs must not import any `node:*` modules"
    );
    let worker_src = std::fs::read_to_string(&worker_mjs).expect("read worker.mjs");
    assert!(
        worker_src.contains("export default") && worker_src.contains("async fetch("),
        "worker.mjs missing Workers fetch entrypoint:\n{worker_src}"
    );

    // 4. Execute the emitted `worker.mjs` + `index.mjs` + `edge_app.wasm` inside
    //    a strict Cloudflare Workers isolate (blocking dynamic Wasm compilation
    //    and global-scope I/O).
    let harness = tmp.path().join("verify_worker_bundle.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import * as fs from "node:fs";
import * as vm from "node:vm";

const indexSrc = fs.readFileSync({index_json}, "utf8");
const workerSrc = fs.readFileSync({worker_json}, "utf8");
const wasmBytes = fs.readFileSync({wasm_json});

let inGlobalScope = true;
function forbidGlobalScope(api) {{
  if (inGlobalScope) throw new Error(`global-scope I/O forbidden: ${{api}}`);
}}

let fetchCalls = 0;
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
  performance: {{ now: () => performance.now() }},
  crypto: {{
    getRandomValues(arr) {{
      forbidGlobalScope("crypto.getRandomValues");
      return globalThis.crypto.getRandomValues(arr);
    }},
  }},
  setTimeout(fn, ms, ...args) {{
    forbidGlobalScope("setTimeout");
    return globalThis.setTimeout(fn, ms, ...args);
  }},
  clearTimeout: (id) => globalThis.clearTimeout(id),
  fetch: async (url) => {{
    forbidGlobalScope("fetch");
    fetchCalls++;
    assert.equal(String(url), "https://edge.example/data");
    return new Response("edge-payload", {{ status: 200 }});
  }},
}};
sandbox.globalThis = sandbox;
sandbox.self = sandbox;

const ctx = vm.createContext(sandbox);
const wasmModule = vm.runInContext("(b) => new WebAssembly.Module(b)", ctx)(new Uint8Array(wasmBytes));
vm.runInContext(`
  const _Orig = WebAssembly;
  const _Inst = _Orig.instantiate.bind(_Orig);
  globalThis.WebAssembly = {{
    Module: _Orig.Module,
    Instance: _Orig.Instance,
    Memory: _Orig.Memory,
    Table: _Orig.Table,
    Global: _Orig.Global,
    CompileError: _Orig.CompileError,
    LinkError: _Orig.LinkError,
    RuntimeError: _Orig.RuntimeError,
    compile() {{ throw new _Orig.CompileError("blocked"); }},
    compileStreaming() {{ throw new _Orig.CompileError("blocked"); }},
    instantiateStreaming() {{ throw new _Orig.CompileError("blocked"); }},
    instantiate(src, imp) {{
      if (!(src instanceof _Orig.Module)) return Promise.reject(new _Orig.CompileError("blocked"));
      return _Inst(src, imp);
    }},
  }};
`, ctx);

const wasmSynth = new vm.SyntheticModule(
  ["default"],
  function () {{ this.setExport("default", wasmModule); }},
  {{ context: ctx, identifier: "./edge_app.wasm" }},
);
const indexMod = new vm.SourceTextModule(indexSrc, {{
  context: ctx,
  identifier: "./index.mjs",
  initializeImportMeta(m) {{ m.url = "https://worker.local/index.mjs"; }},
}});
await indexMod.link(async (spec) => {{
  if (spec === "./edge_app.wasm") return wasmSynth;
  throw new Error(`unexpected import from index.mjs: ${{spec}}`);
}});
await indexMod.evaluate();

const workerMod = new vm.SourceTextModule(workerSrc, {{
  context: ctx,
  identifier: "./worker.mjs",
  initializeImportMeta(m) {{ m.url = "https://worker.local/worker.mjs"; }},
}});
await workerMod.link(async (spec) => {{
  if (spec === "./index.mjs") return indexMod;
  throw new Error(`unexpected import from worker.mjs: ${{spec}}`);
}});
await workerMod.evaluate();

inGlobalScope = false;
const worker = workerMod.namespace.default;
const fakeKv = {{ async get() {{ return "kv"; }} }};

// GET / -> default `main` with string env binding (non-string KV binding ignored)
const rMain = await worker.fetch(
  new Request("https://worker.example/"),
  {{ WORKER_SECRET: "top-secret", MY_KV: fakeKv }},
  {{}},
);
assert.equal(rMain.status, 200);
assert.equal(await rMain.json(), "edge:top-secret");

// POST /greet -> JSON body dispatch
const rGreet = await worker.fetch(
  new Request("https://worker.example/greet", {{
    method: "POST",
    headers: {{ "content-type": "application/json" }},
    body: JSON.stringify({{ name: "Ada", count: 3 }}),
  }}),
  {{}},
  {{}},
);
assert.equal(rGreet.status, 200);
assert.equal(await rGreet.json(), "hello Ada x3");

// POST /fetch_edge -> exercises Web `fetch` inside the Workers isolate
const rFetch = await worker.fetch(
  new Request("https://worker.example/fetch_edge", {{
    method: "POST",
    headers: {{ "content-type": "application/json" }},
    body: JSON.stringify({{ url: "https://edge.example/data" }}),
  }}),
  {{}},
  {{}},
);
assert.equal(rFetch.status, 200);
assert.equal(await rFetch.json(), "edge-payload");
assert.equal(fetchCalls, 1);

// POST /try_fs -> cleanly fails with HostUnavailable
const rFs = await worker.fetch(
  new Request("https://worker.example/try_fs", {{ method: "POST" }}),
  {{}},
  {{}},
);
assert.equal(rFs.status, 500);
const fsErr = await rFs.json();
assert.match(fsErr.error, /filesystem|not available/i);

// GET /greet?name=02138&count=4 -> type-directed query coercion (int coerced, string preserved)
const rGreetQuery = await worker.fetch(
  new Request("https://worker.example/greet?name=02138&count=4"),
  {{}},
  {{}},
);
assert.equal(rGreetQuery.status, 200);
assert.equal(await rGreetQuery.json(), "hello 02138 x4");

// GET /greet?name=Ada&count=nope -> invalid int query param returns 400
const rGreetBadQuery = await worker.fetch(
  new Request("https://worker.example/greet?name=Ada&count=nope"),
  {{}},
  {{}},
);
assert.equal(rGreetBadQuery.status, 400);

// Inherited Object.prototype names (`constructor`, `toString`, `__proto__`) must work as own keys
const rProto = await worker.fetch(
  new Request("https://worker.example/proto_names?constructor=abc&toString=123"),
  {{}},
  {{}},
);
assert.equal(rProto.status, 200);
assert.equal(await rProto.json(), "abc:123");

const rProtoInt = await worker.fetch(
  new Request("https://worker.example/proto_int?__proto__=41"),
  {{}},
  {{}},
);
assert.equal(rProtoInt.status, 200);
assert.equal(await rProtoInt.json(), 42);

// Nested list elements (including nullable inner lists) decode from repeated JSON array params
const rNestedLists = await worker.fetch(
  new Request("https://worker.example/nested_lists?xs=[1,2]&xs=null&xs=[3,4]"),
  {{}},
  {{}},
);
assert.equal(rNestedLists.status, 200);
assert.equal(await rNestedLists.json(), 10);

// List element nullability (`(int | null)[]`) stays separate from list nullability (`int[]?`)
const rNullElems = await worker.fetch(
  new Request("https://worker.example/nullable_elems?xs=null&xs=1&xs=4"),
  {{}},
  {{}},
);
assert.equal(rNullElems.status, 200);
assert.equal(await rNullElems.json(), 5);

const rNullList = await worker.fetch(
  new Request("https://worker.example/nullable_list?xs=null"),
  {{}},
  {{}},
);
assert.equal(rNullList.status, 200);
assert.equal(await rNullList.json(), -1);

const rNonNullList = await worker.fetch(
  new Request("https://worker.example/nullable_list?xs=10&xs=20"),
  {{}},
  {{}},
);
assert.equal(rNonNullList.status, 200);
assert.equal(await rNonNullList.json(), 2);

// Default heap sizing fits comfortably inside Cloudflare Workers' 128 MiB isolate limit
assert.equal(indexMod.namespace.DEFAULT_MAX_HEAP_BYTES, 64 * 1024 * 1024);
assert.equal(indexMod.namespace.DEFAULT_INITIAL_HEAP_BYTES, 512 * 1024);
// `options.env` may be a lookup function; the Worker's own strings stay visible.
const lookupRt = await indexMod.namespace.instantiate({{ WORKER_SECRET: "from-worker" }}, {{ env: () => undefined }});
assert.equal(await lookupRt.call("main", {{}}), "edge:from-worker");
lookupRt.close();
const overrideRt = await indexMod.namespace.instantiate({{ WORKER_SECRET: "from-worker" }}, {{ env: () => "from-lookup" }});
assert.equal(await overrideRt.call("main", {{}}), "edge:from-lookup");
overrideRt.close();
const sizedRt = await indexMod.namespace.instantiate();
try {{
  assert.ok(
    sizedRt.exports.memory.buffer.byteLength <= 8 * 1024 * 1024,
    `default startup memory too large for 128 MiB isolate: ${{sizedRt.exports.memory.buffer.byteLength}}`,
  );
}} finally {{
  sizedRt.close();
}}

// Unknown route -> 404
const r404 = await worker.fetch(new Request("https://worker.example/nope"), {{}}, {{}});
assert.equal(r404.status, 404);

console.log("CF_RECIPE_BUNDLE_OK");
"#,
            index_json = serde_json::to_string(index_mjs.to_str().unwrap()).unwrap(),
            worker_json = serde_json::to_string(worker_mjs.to_str().unwrap()).unwrap(),
            wasm_json = serde_json::to_string(wasm_path.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write verify_worker_bundle.mjs");

    let sim = Command::new("node")
        .args(["--experimental-vm-modules", "--no-warnings"])
        .arg(&harness)
        .output()
        .expect("run verify_worker_bundle.mjs");
    assert!(
        sim.status.success(),
        "Cloudflare Workers recipe bundle verification failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&sim.stdout),
        String::from_utf8_lossy(&sim.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&sim.stdout).trim(),
        "CF_RECIPE_BUNDLE_OK"
    );

    // 5. Rebuilding preserves user edits to `worker.mjs` and `wrangler.jsonc`.
    let custom_marker = "// USER_CUSTOM_WORKER_MARKER\n";
    std::fs::write(&worker_mjs, format!("{custom_marker}{worker_src}")).expect("customize worker");
    let rebuild = baml_cli_cmd()
        .args(["build", "--recipe", "cloudflare-workers", "-o", "./worker"])
        .current_dir(tmp.path())
        .output()
        .expect("rebuild cloudflare-workers bundle");
    assert!(rebuild.status.success());
    assert!(
        std::fs::read_to_string(&worker_mjs)
            .expect("read worker.mjs after rebuild")
            .starts_with(custom_marker),
        "rebuild must not clobber user edits to worker.mjs"
    );
}

#[test]
fn build_and_run_cloudflare_workers_recipe_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("cf_app.baml");
    std::fs::write(
        &src,
        r#"
function greet(name: string, count: int) -> string {
  let tag = baml.env.get("CF_TAG") ?? "default";
  return `${tag}:${name}:${count}`;
}

function try_fs() -> string {
  return baml.fs.read("/etc/hosts");
}
"#,
    )
    .expect("write cf_app.baml");

    // 1. `baml build --recipe cloudflare-workers` emits a full Workers bundle.
    let out_dir = tmp.path().join("dist_worker");
    let build = baml_cli_cmd()
        .args([
            "build",
            "--recipe",
            "cloudflare-workers",
            "--file",
            src.to_str().unwrap(),
            "-o",
            out_dir.to_str().unwrap(),
        ])
        .output()
        .expect("baml build --recipe cloudflare-workers");
    assert!(
        build.status.success(),
        "baml build --recipe cloudflare-workers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(out_dir.join("cf_app.wasm").is_file());
    assert!(out_dir.join("index.mjs").is_file());
    assert!(out_dir.join("index.d.mts").is_file());
    assert!(out_dir.join("worker.mjs").is_file());
    assert!(out_dir.join("wrangler.jsonc").is_file());

    // 2. `baml run --recipe cloudflare-workers` runs in the Workers isolate.
    let run_ok = baml_cli_cmd()
        .env("CF_TAG", "edge")
        .args([
            "run",
            "--recipe",
            "cloudflare-workers",
            "--file",
            src.to_str().unwrap(),
            "greet",
            "--",
            "--name",
            "Ada",
            "--count",
            "2",
        ])
        .output()
        .expect("baml run --recipe cloudflare-workers");
    assert!(
        run_ok.status.success(),
        "baml run --recipe cloudflare-workers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_ok.stdout),
        String::from_utf8_lossy(&run_ok.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_ok.stdout).trim(), "edge:Ada:2");

    // 3. `--output-format json` emits JSON.
    let run_json = baml_cli_cmd()
        .env("CF_TAG", "edge")
        .args([
            "run",
            "--recipe",
            "cloudflare-workers",
            "--output-format",
            "json",
            "--file",
            src.to_str().unwrap(),
            "greet",
            "--",
            "--name",
            "Ada",
            "--count",
            "2",
        ])
        .output()
        .expect("baml run --recipe cloudflare-workers --output-format json");
    assert!(run_json.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run_json.stdout).trim(),
        "\"edge:Ada:2\""
    );

    // 4. Filesystem is blocked inside `baml run --recipe cloudflare-workers`.
    let run_fs = baml_cli_cmd()
        .args([
            "run",
            "--recipe",
            "cloudflare-workers",
            "--file",
            src.to_str().unwrap(),
            "try_fs",
        ])
        .output()
        .expect("baml run --recipe cloudflare-workers try_fs");
    assert!(
        !run_fs.status.success(),
        "expected try_fs to fail inside Cloudflare Workers isolate"
    );
    let fs_stderr = String::from_utf8_lossy(&run_fs.stderr);
    assert!(
        fs_stderr.contains("filesystem") || fs_stderr.contains("not available"),
        "expected filesystem unavailable error, got:\n{fs_stderr}"
    );

    // 5. Default `baml run` (without `--recipe` or `--wasm`) still runs normally.
    // Skipped on Windows until `bex2_scheduler::switch` implements async await on x86_64-pc-windows-msvc.
    if !cfg!(windows) {
        let run_default = baml_cli_cmd()
            .env("CF_TAG", "local")
            .args([
                "run",
                "--file",
                src.to_str().unwrap(),
                "greet",
                "--",
                "--name",
                "Ada",
                "--count",
                "2",
            ])
            .output()
            .expect("default baml run");
        assert!(
            run_default.status.success(),
            "default baml run failed:\nstderr: {}",
            String::from_utf8_lossy(&run_default.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&run_default.stdout).trim(),
            "local:Ada:2"
        );
    }
}

#[test]
fn bridge_add_and_build_package_selector_e2e() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let pkg_dir = tmp.path().join("app");
    std::fs::create_dir_all(pkg_dir.join("baml_src")).expect("mkdir baml_src");
    std::fs::write(
        pkg_dir.join("baml.toml"),
        "[package]\nname = \"demo_pkg\"\n",
    )
    .expect("write baml.toml");
    std::fs::write(
        pkg_dir.join("baml_src/main.baml"),
        "function main() -> int { return 42; }\n",
    )
    .expect("write main.baml");

    // 1. Add a Python bridge with implicit current package.
    let add = baml_cli_cmd()
        .args([
            "bridge",
            "add",
            "--language",
            "python",
            "--destination",
            "../py_cfg",
        ])
        .current_dir(&pkg_dir)
        .output()
        .expect("baml bridge add --language python");
    assert!(
        add.status.success(),
        "bridge add failed:\nstderr: {}",
        String::from_utf8_lossy(&add.stderr)
    );

    // 2. `baml bridge build` builds configured bridges.
    let build_cfg = baml_cli_cmd()
        .args(["bridge", "build"])
        .current_dir(&pkg_dir)
        .output()
        .expect("baml bridge build");
    assert!(
        build_cfg.status.success(),
        "bridge build failed:\nstderr: {}",
        String::from_utf8_lossy(&build_cfg.stderr)
    );
    assert!(tmp.path().join("py_cfg/baml_sdk/__init__.py").is_file());

    // 3. Ad-hoc `baml bridge build -p demo_pkg --language python --destination ../py_adhoc`.
    let build_adhoc = baml_cli_cmd()
        .args([
            "bridge",
            "build",
            "-p",
            "demo_pkg",
            "--language",
            "python",
            "--destination",
            "../py_adhoc",
        ])
        .current_dir(&pkg_dir)
        .output()
        .expect("baml bridge build ad-hoc");
    assert!(
        build_adhoc.status.success(),
        "bridge build ad-hoc failed:\nstderr: {}",
        String::from_utf8_lossy(&build_adhoc.stderr)
    );
    assert!(tmp.path().join("py_adhoc/baml_sdk/__init__.py").is_file());

    // 4. Mismatched `-p` fails with usage error (exit code 2).
    let wrong_pkg = baml_cli_cmd()
        .args([
            "bridge",
            "build",
            "-p",
            "other_pkg",
            "--language",
            "python",
            "--destination",
            "../py_wrong",
        ])
        .current_dir(&pkg_dir)
        .output()
        .expect("baml bridge build -p other_pkg");
    assert_eq!(wrong_pkg.status.code(), Some(2));
}

/// A JSON argument whose class has a field typed by an associated type
/// (`(T as Source).Item`) decodes as the type that `T` picks: the class
/// instance is built, and a value of another type is rejected. Covers the
/// projection as the whole field and nested in a list, a map, and a union.
#[test]
fn build_wasm_decodes_associated_type_fields_e2e() {
    if !wasm_e2e_ready() {
        return;
    }
    let user = r#"{"name":"Ada"}"#;
    // (field type, body of `show`, how the JSON wraps a value)
    let cases: [(&str, &str, &str, &str); 4] = [
        ("(T as Source).Item", "page.first.name", "", ""),
        ("((T as Source).Item)[]", "page.first[0].name", "[", "]"),
        (
            "map<string, (T as Source).Item>",
            r#"page.first["k"].name"#,
            r#"{"k":"#,
            "}",
        ),
        (
            "(T as Source).Item | null",
            r#"page.first?.name ?? "none""#,
            "",
            "",
        ),
    ];
    let tmp = tempfile::tempdir().expect("tempdir");
    for (i, (field_ty, show_body, open, close)) in cases.into_iter().enumerate() {
        let src = tmp.path().join(format!("app{i}.baml"));
        let program = r#"
interface Source {
    type Item;
    function tag(self) -> string throws never;
}

class User {
    name: string,
}

class Users {
    implements Source {
        type Item = User;
        function tag(self) -> string { "users" }
    }
}

class Page<T extends Source> {
    first: FIELD_TY,
}

function show(page: Page<Users>) -> string {
    SHOW
}
"#
        .replace("FIELD_TY", field_ty)
        .replace("SHOW", show_body);
        std::fs::write(&src, program).expect("write app.baml");
        let out_base = tmp.path().join(format!("app{i}"));
        let built = baml_cli_cmd()
            .args(["build", "--wasm", "--file"])
            .arg(&src)
            .args(["-f", "show", "-o"])
            .arg(&out_base)
            .output()
            .expect("run baml build --wasm");
        assert!(
            built.status.success(),
            "`{field_ty}`: build failed:\n{}",
            String::from_utf8_lossy(&built.stderr)
        );
        let show = |item: &str| {
            Command::new("node")
                .arg(out_base.with_extension("mjs"))
                .args(["show", "--page"])
                .arg(format!(r#"{{"first":{open}{item}{close}}}"#))
                .output()
                .expect("run node")
        };

        let good = show(user);
        assert_eq!(
            String::from_utf8_lossy(&good.stdout).trim(),
            "Ada",
            "`{field_ty}`: stderr: {}",
            String::from_utf8_lossy(&good.stderr)
        );

        let bad = show("42");
        let bad_stderr = String::from_utf8_lossy(&bad.stderr);
        assert!(
            !bad.status.success() && bad_stderr.contains(": .first"),
            "`{field_ty}`: 42 is not a User, but got stdout {:?}, stderr {bad_stderr:?}",
            String::from_utf8_lossy(&bad.stdout)
        );
    }
}

fn wasm_archives_dir() -> PathBuf {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../target"));
    target_dir.join("wasm32-unknown-unknown/wasm-runtime")
}

fn build_wasm_target_libs_tar_gz(archives_dir: &Path) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    {
        let mut builder = tar::Builder::new(&mut gz);
        let mut entries: Vec<PathBuf> = std::fs::read_dir(archives_dir)
            .expect("read wasm archives dir")
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                        (p.extension().is_some_and(|ext| ext == "a")
                            && (name == "libbex2_wasm_runtime.a" || name.starts_with("libstd_")))
                            || name == "baml_wasm_compiler.wasm"
                    })
            })
            .collect();
        entries.sort();
        assert!(
            entries
                .iter()
                .any(|p| p.file_name().is_some_and(|n| n == "libbex2_wasm_runtime.a")),
            "expected libbex2_wasm_runtime.a in {}",
            archives_dir.display()
        );
        for path in entries {
            let fname = path.file_name().unwrap().to_str().unwrap();
            let bytes = std::fs::read(&path).expect("read archive");
            let mut header = tar::Header::new_gnu();
            header.set_size(bytes.len() as u64);
            header.set_mode(0o644);
            header.set_cksum();
            builder
                .append_data(
                    &mut header,
                    format!("lib/wasm32-unknown-unknown/{fname}"),
                    &bytes[..],
                )
                .expect("append tar entry");
        }
        builder.finish().expect("finish tar");
    }
    gz.finish().expect("finish gzip")
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    format!("{:x}", sha2::Sha256::digest(bytes))
}

fn build_manifest_json(base_url: &str, version: &str, wasm_url: &str, wasm_sha256: &str) -> String {
    let mut artifacts = serde_json::Map::new();
    let dummy_sha = "0".repeat(64);
    for target in baml_release::SUPPORTED_RELEASE_TARGETS {
        artifacts.insert(
            (*target).to_string(),
            serde_json::json!({
                "url": format!("{base_url}/baml-language-{version}-{target}.tar.gz"),
                "sha256": dummy_sha,
            }),
        );
    }
    serde_json::json!({
        "schema": baml_release::MANIFEST_SCHEMA,
        "version": version,
        "channel": "canary",
        "released_at": "2026-01-01T00:00:00Z",
        "artifacts": artifacts,
        "target_libs": {
            "wasm32-unknown-unknown": {
                "url": wasm_url,
                "sha256": wasm_sha256,
            }
        }
    })
    .to_string()
}

fn create_fake_installed_toolchain(root: &Path) -> (PathBuf, PathBuf) {
    let version = baml_version::CANONICAL_VERSION;
    let tc_root = root.join("toolchains").join(version);
    let bin_dir = tc_root.join("bin");
    std::fs::create_dir_all(&bin_dir).expect("mkdir toolchain bin");
    let exe_name = format!("baml-cli{}", std::env::consts::EXE_SUFFIX);
    let cli_copy = bin_dir.join(exe_name);
    std::fs::copy(baml_cli_bin(), &cli_copy).expect("copy baml-cli into fake toolchain");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut perms = std::fs::metadata(&cli_copy).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&cli_copy, perms).unwrap();
    }
    std::fs::write(tc_root.join("VERSION"), format!("{version}\n")).expect("write VERSION");
    (tc_root, cli_copy)
}

fn scrubbed_cli_command(cli: &Path, manifest_base_url: &str) -> Command {
    let mut cmd = Command::new(cli);
    for var in [
        "BAML_WASM_RUNTIME_LIB",
        "BAML_WASM_STD_LIB_DIR",
        "BAML_WASM_COMPILER",
        "BAML_TOOLCHAIN_DIR",
        "BAML_RUNTIME_LIB",
        "BAML_NATIVE_STD_LIB_DIR",
        "BAML_RUST_SDK_DIR",
        "BAML_SYSROOT",
        "CARGO_TARGET_DIR",
        "BAML_HOME",
        // Strip Cargo-injected dynamic loader paths so rustup's `rust-lld`
        // must work the same as when invoked directly by end users.
        "DYLD_FALLBACK_LIBRARY_PATH",
        "DYLD_LIBRARY_PATH",
    ] {
        cmd.env_remove(var);
    }
    cmd.env("BAML_MANIFEST_BASE_URL", manifest_base_url)
        .env("BAML_TELEMETRY", "off")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_CLI_ALLOW_DIRECT", "1");
    cmd
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lazy_wasm_target_libs_download_and_raw_target_e2e() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path},
    };

    if !wasm_e2e_ready() {
        return;
    }

    let version = baml_version::CANONICAL_VERSION;
    let archive_name = format!("baml-language-{version}-wasm32-unknown-unknown.tar.gz");
    let archive_bytes = build_wasm_target_libs_tar_gz(&wasm_archives_dir());
    let archive_sha = sha256_hex(&archive_bytes);

    let server = MockServer::start().await;
    let archive_path = format!("/{archive_name}");
    let archive_url = format!("{}{archive_path}", server.uri());
    let manifest_body = build_manifest_json(&server.uri(), version, &archive_url, &archive_sha);

    Mock::given(method("GET"))
        .and(path(format!("/version/{version}.json")))
        .respond_with(ResponseTemplate::new(200).set_body_string(manifest_body))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(archive_path.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(archive_bytes.clone()))
        .mount(&server)
        .await;

    let work = tempfile::tempdir().expect("tempdir");
    let (tc_root, fake_cli) = create_fake_installed_toolchain(work.path());
    let wasm_lib_dir = tc_root.join("lib/wasm32-unknown-unknown");
    assert!(
        !wasm_lib_dir.exists(),
        "fake toolchain must start without wasm32 target libs"
    );

    let project = work.path().join("scratch_pkg");
    std::fs::create_dir_all(project.join("baml_src")).expect("mkdir baml_src");
    std::fs::write(
        project.join("baml.toml"),
        "[package]\nname = \"lazy_wasm_app\"\n",
    )
    .expect("write baml.toml");
    std::fs::write(
        project.join("baml_src/main.baml"),
        "function main(name: string = \"world\") -> string {\n  return `lazy:${name}`;\n}\n",
    )
    .expect("write main.baml");

    // 1. First run: `baml build --target wasm32-unknown-unknown -o raw_out/app.wasm`
    //    downloads `lib/wasm32-unknown-unknown/` once and emits ONLY the `.wasm` file.
    let raw_out_dir = project.join("raw_out");
    let raw_wasm = raw_out_dir.join("app.wasm");
    let run1 = scrubbed_cli_command(&fake_cli, &server.uri())
        .args([
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "-o",
            raw_wasm.to_str().unwrap(),
        ])
        .current_dir(&project)
        .output()
        .expect("1st run: baml build --target wasm32-unknown-unknown");
    assert!(
        run1.status.success(),
        "1st run failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run1.stdout),
        String::from_utf8_lossy(&run1.stderr)
    );
    assert!(raw_wasm.is_file(), "raw .wasm missing");
    let raw_bytes = std::fs::read(&raw_wasm).expect("read raw.wasm");
    assert_eq!(
        &raw_bytes[..4],
        b"\0asm",
        "raw output must be a valid WebAssembly binary"
    );
    // Verify NO extra files (.mjs, .d.mts, worker.mjs, etc.) were emitted beside raw.wasm.
    let emitted_names: Vec<String> = std::fs::read_dir(&raw_out_dir)
        .expect("read raw_out")
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.'))
        .collect();
    assert_eq!(
        emitted_names,
        vec!["app.wasm".to_string()],
        "`--target wasm32-unknown-unknown` must emit only the .wasm binary"
    );
    assert!(
        wasm_lib_dir.join("libbex2_wasm_runtime.a").is_file(),
        "lazy download should populate <toolchain>/lib/wasm32-unknown-unknown/"
    );

    let archive_hits =
        |reqs: &[wiremock::Request]| reqs.iter().filter(|r| r.url.path() == archive_path).count();
    let reqs_after_1 = server.received_requests().await.expect("requests");
    assert_eq!(
        archive_hits(&reqs_after_1),
        1,
        "1st run must download wasm32 archive exactly once"
    );

    // Verify Node compiles raw.wasm as a valid WebAssembly.Module.
    let node_check = Command::new("node")
        .args([
            "-e",
            "const fs=require('node:fs'); new WebAssembly.Module(fs.readFileSync(process.argv[1])); console.log('RAW_WASM_VALID');",
            raw_wasm.to_str().unwrap(),
        ])
        .output()
        .expect("node validate raw.wasm");
    assert!(
        node_check.status.success(),
        "node rejected raw.wasm:\n{}",
        String::from_utf8_lossy(&node_check.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&node_check.stdout).trim(),
        "RAW_WASM_VALID"
    );

    // 2. Second run (`baml build --wasm` and `baml build --recipe cloudflare-workers`):
    //    cache hit -> 0 additional archive downloads!
    let wasm_bundle = project.join("bundle/app");
    let run2 = scrubbed_cli_command(&fake_cli, &server.uri())
        .args(["build", "--wasm", "-o", wasm_bundle.to_str().unwrap()])
        .current_dir(&project)
        .output()
        .expect("2nd run: baml build --wasm");
    assert!(
        run2.status.success(),
        "2nd run (--wasm) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run2.stdout),
        String::from_utf8_lossy(&run2.stderr)
    );

    let cf_out = project.join("cf_worker");
    let run3 = scrubbed_cli_command(&fake_cli, &server.uri())
        .args([
            "build",
            "--recipe",
            "cloudflare-workers",
            "-o",
            cf_out.to_str().unwrap(),
        ])
        .current_dir(&project)
        .output()
        .expect("3rd run: baml build --recipe cloudflare-workers");
    assert!(
        run3.status.success(),
        "3rd run (--recipe cloudflare-workers) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run3.stdout),
        String::from_utf8_lossy(&run3.stderr)
    );
    assert!(cf_out.join("lazy_wasm_app.wasm").is_file());
    assert!(cf_out.join("worker.mjs").is_file());

    let reqs_after_3 = server.received_requests().await.expect("requests");
    assert_eq!(
        archive_hits(&reqs_after_3),
        1,
        "cached wasm32 libs must not re-download on subsequent builds"
    );

    // Execute the built `--wasm` CLI in Node and verify output.
    // Also verify plain builds without `reflect.Package.compile` do NOT emit a
    // `.compiler.wasm` sidecar (filtered out cleanly by reachability & linker).
    assert!(
        !project.join("bundle/app.compiler.wasm").exists(),
        "plain Wasm bundle must not emit `.compiler.wasm` when `reflect.Package.compile` is unused"
    );
    let exec_out = Command::new("node")
        .arg(project.join("bundle/app.mjs"))
        .args(["--name", "Ada"])
        .output()
        .expect("node run app.mjs");
    assert!(
        exec_out.status.success(),
        "node app.mjs failed:\n{}",
        String::from_utf8_lossy(&exec_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&exec_out.stdout).trim(), "lazy:Ada");

    // 2b. If `baml_wasm_compiler.wasm` was bundled in the release archive, verify
    //     that a `reflect.Package.compile` project works end-to-end through the
    //     same lazily downloaded toolchain with ZERO dev overrides or env vars:
    //     both `baml run --recipe node-wasm` and `baml build --wasm` -> `node`.
    if wasm_lib_dir.join("baml_wasm_compiler.wasm").is_file() {
        let reflect_project = work.path().join("reflect_pkg");
        std::fs::create_dir_all(reflect_project.join("baml_src")).expect("mkdir reflect baml_src");
        std::fs::write(
            reflect_project.join("baml.toml"),
            "[package]\nname = \"lazy_reflect_app\"\n",
        )
        .expect("write reflect baml.toml");
        std::fs::write(
            reflect_project.join("baml_src/main.baml"),
            r#"function main() -> string throws unknown {
  let pkg = reflect.Package.compile({
    "dyn.baml": `
      macro function next(f: ast.Function) -> ast.Item[] {
        let body = f.body;
        [f.with_body(quote { $body + 1 })]
      }
      #[next]
      function answer() -> int { 41 }
    `,
  });
  let f = pkg.get_function<() -> int>("root.answer");
  return `reflect:${f()}`;
}
"#,
        )
        .expect("write reflect main.baml");

        let reflect_run = scrubbed_cli_command(&fake_cli, &server.uri())
            .args(["run", "--recipe", "node-wasm", "main"])
            .current_dir(&reflect_project)
            .output()
            .expect("baml run --recipe node-wasm (reflect.Package.compile)");
        assert!(
            reflect_run.status.success(),
            "lazy-downloaded reflect.Package.compile run failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&reflect_run.stdout),
            String::from_utf8_lossy(&reflect_run.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&reflect_run.stdout).trim(),
            "reflect:42"
        );

        let reflect_bundle = reflect_project.join("dist/app");
        let reflect_build = scrubbed_cli_command(&fake_cli, &server.uri())
            .args(["build", "--wasm", "-o", reflect_bundle.to_str().unwrap()])
            .current_dir(&reflect_project)
            .output()
            .expect("baml build --wasm (reflect.Package.compile)");
        assert!(
            reflect_build.status.success(),
            "lazy-downloaded reflect.Package.compile build failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&reflect_build.stdout),
            String::from_utf8_lossy(&reflect_build.stderr)
        );
        assert!(
            reflect_project.join("dist/app.compiler.wasm").is_file(),
            "expected `app.compiler.wasm` sibling sidecar for `reflect.Package.compile` bundle"
        );
        let reflect_node = Command::new("node")
            .env_remove("BAML_WASM_COMPILER")
            .arg(reflect_project.join("dist/app.mjs"))
            .output()
            .expect("node dist/app.mjs (reflect.Package.compile)");
        assert!(
            reflect_node.status.success(),
            "node dist/app.mjs failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&reflect_node.stdout),
            String::from_utf8_lossy(&reflect_node.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&reflect_node.stdout).trim(),
            "reflect:42"
        );

        let reqs_after_reflect = server.received_requests().await.expect("requests");
        assert_eq!(
            archive_hits(&reqs_after_reflect),
            1,
            "reflect.Package.compile must reuse the single cached wasm32 download"
        );
    } else {
        let required = std::env::var("BAML_WASM_E2E_REQUIRED").ok().as_deref() == Some("1");
        assert!(
            !required,
            "BAML_WASM_E2E_REQUIRED=1 is set, but baml_wasm_compiler.wasm was missing from {}",
            wasm_lib_dir.display()
        );
    }

    // 3. Negative cases: bad SHA-256, 404, and truncated archive fail cleanly
    //    and leave NO half-extracted `lib/wasm32-unknown-unknown/` behind.
    let truncated = &archive_bytes[..archive_bytes.len().min(64)];
    let truncated_sha = sha256_hex(truncated);
    for (case_name, status_code, body, manifest_sha) in [
        ("bad_sha256", 200u16, archive_bytes.clone(), "f".repeat(64)),
        ("http_404", 404u16, Vec::new(), archive_sha.clone()),
        (
            "truncated_archive",
            200u16,
            truncated.to_vec(),
            truncated_sha,
        ),
    ] {
        let neg_server = MockServer::start().await;
        let neg_archive_url = format!("{}{archive_path}", neg_server.uri());
        let neg_manifest =
            build_manifest_json(&neg_server.uri(), version, &neg_archive_url, &manifest_sha);
        Mock::given(method("GET"))
            .and(path(format!("/version/{version}.json")))
            .respond_with(ResponseTemplate::new(200).set_body_string(neg_manifest))
            .mount(&neg_server)
            .await;
        Mock::given(method("GET"))
            .and(path(archive_path.as_str()))
            .respond_with(ResponseTemplate::new(status_code).set_body_bytes(body))
            .mount(&neg_server)
            .await;

        let neg_dir = work.path().join(format!("neg_{case_name}"));
        let (neg_tc_root, neg_cli) = create_fake_installed_toolchain(&neg_dir);
        let neg_out = neg_dir.join("out.wasm");
        let neg_run = scrubbed_cli_command(&neg_cli, &neg_server.uri())
            .args([
                "build",
                "--target",
                "wasm32-unknown-unknown",
                "-o",
                neg_out.to_str().unwrap(),
            ])
            .current_dir(&project)
            .output()
            .expect("run negative lazy download case");
        assert!(
            !neg_run.status.success(),
            "negative case `{case_name}` unexpectedly succeeded"
        );
        assert!(
            !neg_tc_root.join("lib/wasm32-unknown-unknown").exists(),
            "negative case `{case_name}` left partial lib/wasm32-unknown-unknown/ behind"
        );
        assert!(
            !neg_out.exists(),
            "negative case `{case_name}` unexpectedly wrote output"
        );
    }
}

/// End-to-end verification of `baml test --recipe node-wasm`,
/// `baml test --recipe cloudflare-workers`, `baml build --recipe node-wasm`,
/// `baml run --recipe node-wasm`, and removal of `baml test --wasm`.
#[test]
fn test_recipe_node_wasm_and_cloudflare_workers_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("recipe_test_app");
    std::fs::create_dir_all(project.join("baml_src")).expect("mkdir baml_src");
    std::fs::write(
        project.join("baml.toml"),
        "[package]\nname = \"recipe_test_app\"\n",
    )
    .expect("write baml.toml");
    let probe_file = project.join("probe.txt");
    std::fs::write(&probe_file, "node-fs-ok").expect("write probe.txt");
    let probe_lit = serde_json::to_string(probe_file.to_str().unwrap()).expect("json");
    std::fs::write(
        project.join("baml_src/main.baml"),
        format!(
            r#"
function greet(name: string) -> string {{
  let tag = baml.env.get("RECIPE_TAG") ?? "none";
  return `${{tag}}:${{name}}`;
}}

test "pure and env" {{
  assert.equal(greet("Ada"), "ok:Ada");
}}

test "reads host filesystem" {{
  let contents = baml.fs.read({probe_lit});
  assert.equal(contents, "node-fs-ok");
}}
"#
        ),
    )
    .expect("write main.baml");

    // 1. `baml test --wasm` is removed and rejected with usage exit code 2.
    let removed = baml_cli_cmd()
        .args(["test", "--wasm"])
        .current_dir(&project)
        .output()
        .expect("baml test --wasm");
    assert_eq!(
        removed.status.code(),
        Some(2),
        "expected `baml test --wasm` to be rejected with exit 2:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&removed.stdout),
        String::from_utf8_lossy(&removed.stderr)
    );

    // 2. `baml test --recipe node-wasm` runs inside Node+Wasm where both
    //    pure/env AND `baml.fs.read` tests pass.
    let test_node = baml_cli_cmd()
        .env("RECIPE_TAG", "ok")
        .args(["test", "--recipe", "node-wasm"])
        .current_dir(&project)
        .output()
        .expect("baml test --recipe node-wasm");
    assert!(
        test_node.status.success(),
        "baml test --recipe node-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_node.stdout),
        String::from_utf8_lossy(&test_node.stderr)
    );

    // 3. `baml test --recipe cloudflare-workers` passes pure/env tests inside the
    //    strict Workers isolate...
    let test_cf_ok = baml_cli_cmd()
        .env("RECIPE_TAG", "ok")
        .args([
            "test",
            "--recipe",
            "cloudflare-workers",
            "-i",
            "pure and env",
        ])
        .current_dir(&project)
        .output()
        .expect("baml test --recipe cloudflare-workers (pure)");
    assert!(
        test_cf_ok.status.success(),
        "baml test --recipe cloudflare-workers (pure) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_cf_ok.stdout),
        String::from_utf8_lossy(&test_cf_ok.stderr)
    );

    // 4. ...and FAILS the filesystem test inside the Cloudflare Workers isolate
    //    because `baml.fs` is unavailable there!
    let test_cf_fs = baml_cli_cmd()
        .env("RECIPE_TAG", "ok")
        .args([
            "--output-format",
            "json",
            "test",
            "--recipe",
            "cloudflare-workers",
            "-i",
            "reads host filesystem",
        ])
        .current_dir(&project)
        .output()
        .expect("baml test --recipe cloudflare-workers (fs)");
    let test_cf_fs_stdout = String::from_utf8_lossy(&test_cf_fs.stdout);
    let test_cf_fs_stderr = String::from_utf8_lossy(&test_cf_fs.stderr);
    assert!(
        !test_cf_fs.status.success(),
        "expected `reads host filesystem` test to fail under `--recipe cloudflare-workers`:\nstdout: {test_cf_fs_stdout}\nstderr: {test_cf_fs_stderr}"
    );
    let report: serde_json::Value = serde_json::from_str(&test_cf_fs_stdout).unwrap_or_else(|e| {
        panic!(
            "expected JSON test report from `baml test --recipe cloudflare-workers` (not a runner crash): {e}\nstdout: {test_cf_fs_stdout}\nstderr: {test_cf_fs_stderr}"
        )
    });
    assert_eq!(
        report["summary"]["failed"], 1,
        "expected exactly 1 failed test in report: {report}"
    );
    let failed_fs_test = report["tests"].as_array().is_some_and(|tests| {
        tests
            .iter()
            .any(|t| t["id"] == "root::reads host filesystem" && t["status"] == "fail")
    });
    assert!(
        failed_fs_test,
        "expected `root::reads host filesystem` to be reported as failed in report: {report}"
    );
    let has_fs_diagnostic = report["summary"]["messages"]
        .as_array()
        .is_some_and(|msgs| {
            msgs.iter().any(|m| {
                m.as_str()
                    .is_some_and(|s| s.contains("HostUnavailable") && s.contains("filesystem"))
            })
        });
    assert!(
        has_fs_diagnostic && !test_cf_fs_stderr.contains("without emitting a test report"),
        "expected diagnostic identifying filesystem unavailability in report:\nreport: {report}\nstderr: {test_cf_fs_stderr}"
    );

    // 5. `baml run --recipe node-wasm` and `baml build --recipe node-wasm` work end-to-end.
    let run_node = baml_cli_cmd()
        .env("RECIPE_TAG", "ok")
        .args([
            "run",
            "--recipe",
            "node-wasm",
            "greet",
            "--",
            "--name",
            "Grace",
        ])
        .current_dir(&project)
        .output()
        .expect("baml run --recipe node-wasm");
    assert!(
        run_node.status.success(),
        "baml run --recipe node-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_node.stdout),
        String::from_utf8_lossy(&run_node.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_node.stdout).trim(), "ok:Grace");

    let node_dist = project.join("dist_node_wasm");
    let build_node = baml_cli_cmd()
        .args([
            "build",
            "--recipe",
            "node-wasm",
            "greet",
            "-o",
            node_dist.to_str().unwrap(),
        ])
        .current_dir(&project)
        .output()
        .expect("baml build --recipe node-wasm");
    assert!(
        build_node.status.success(),
        "baml build --recipe node-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_node.stdout),
        String::from_utf8_lossy(&build_node.stderr)
    );
    assert!(node_dist.join("recipe_test_app.wasm").is_file());
    assert!(node_dist.join("recipe_test_app.mjs").is_file());
    assert!(node_dist.join("recipe_test_app.d.mts").is_file());
}

#[test]
fn build_and_test_wasm_with_external_rust_functions_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let project = tmp.path().join("rust_wasm_app");
    std::fs::create_dir_all(project.join("baml_src")).expect("create baml_src");
    std::fs::write(
        project.join("baml.toml"),
        "[package]\nname = \"rust_wasm_app\"\n",
    )
    .expect("write baml.toml");
    std::fs::write(
        project.join("baml_src/main.baml"),
        r#"
class Order {
    customer: string,
    items: int[],
}

rust function summarize_order(order: Order) -> string

//rust:allow_object_writes
rust function append_tags(xs: string[], prefix: string, count: int) -> null

//rust:async
rust function apply_twice(seed: string, step: (string) -> string) -> string

function run_demo(name: string) -> string {
    let order = Order { customer: name, items: [10, 20, 12] };
    let summary = summarize_order(order);
    let tags: string[] = ["base"];
    append_tags(tags, "t", 2);
    let piped = apply_twice(summary, (s) -> { s + "!" });
    piped + "|" + tags.join(",")
}

test "external Rust functions read BAML objects in place, mutate GC arrays, and call back async" {
    let out = run_demo("Ada");
    assert.equal(out, "Ada:42!!|base,t-0,t-1");
}
"#,
    )
    .expect("write main.baml");
    std::fs::write(
        project.join("baml_src/lib.rs"),
        r#"
use baml_rust_wasm_app::{
    Array, AsyncBaml, Baml, BamlStr, Func, Handle, Ref, Str, Throws, impls,
    root::Order,
};

baml_rust_wasm_app::link!(pub struct Package);

impl impls::root::Namespace for Package {
    fn summarize_order(order: Ref<'_, Order>) -> BamlStr {
        let total: i64 = order.items().iter().sum();
        format!("{}:{total}", order.customer()).into()
    }

    fn append_tags<'s>(
        baml: &mut Baml<'s>,
        xs: Handle<'s, Array<Str>>,
        prefix: BamlStr,
        count: i64,
    ) {
        for i in 0..count {
            baml.get_mut(&xs).push(format!("{prefix}-{i}").into());
        }
    }

    async fn apply_twice<'s>(
        baml: &mut AsyncBaml<'s>,
        seed: BamlStr,
        step: Handle<'s, Func<(Str,), Str>>,
    ) -> Result<BamlStr, Throws> {
        let first = baml.call(&step, (seed,)).await?;
        let second = baml.call(&step, (first,)).await?;
        Ok(second)
    }
}
"#,
    )
    .expect("write lib.rs");

    // 1. `baml test --recipe node-wasm` compiles the Rust crate for wasm32-unknown-unknown,
    //    links it with the BAML object + wasm runtime, and executes the tests in Node.
    let test_node = baml_cli_cmd()
        .env("BAML_TELEMETRY", "off")
        .args(["test", "--recipe", "node-wasm"])
        .current_dir(&project)
        .output()
        .expect("baml test --recipe node-wasm");
    assert!(
        test_node.status.success(),
        "baml test --recipe node-wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_node.stdout),
        String::from_utf8_lossy(&test_node.stderr)
    );

    // 2. `baml test --recipe cloudflare-workers` runs the same Rust-backed BAML
    //    tests inside the strict Workers V8 isolate.
    let test_cf = baml_cli_cmd()
        .env("BAML_TELEMETRY", "off")
        .args(["test", "--recipe", "cloudflare-workers"])
        .current_dir(&project)
        .output()
        .expect("baml test --recipe cloudflare-workers");
    assert!(
        test_cf.status.success(),
        "baml test --recipe cloudflare-workers failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_cf.stdout),
        String::from_utf8_lossy(&test_cf.stderr)
    );

    // 3. `baml build --wasm` emits `.wasm` + `.mjs` + `.d.mts` and runs cleanly in Node.
    let out_base = tmp.path().join("rust_wasm_out");
    let build_wasm = baml_cli_cmd()
        .env("BAML_TELEMETRY", "off")
        .args([
            "build",
            "--wasm",
            "-f",
            "run_demo",
            "-o",
            out_base.to_str().unwrap(),
        ])
        .current_dir(&project)
        .output()
        .expect("baml build --wasm");
    assert!(
        build_wasm.status.success(),
        "baml build --wasm failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_wasm.stdout),
        String::from_utf8_lossy(&build_wasm.stderr)
    );
    let mjs_path = tmp.path().join("rust_wasm_out.mjs");
    let run_out = Command::new("node")
        .arg(&mjs_path)
        .args(["run_demo", "--name", "Grace"])
        .output()
        .expect("run built wasm .mjs in node");
    assert!(
        run_out.status.success(),
        "built wasm .mjs failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "Grace:42!!|base,t-0,t-1"
    );

    // 4. `baml build --target wasm32-unknown-unknown` emits only the raw `.wasm` binary.
    let raw_dir = tmp.path().join("raw_wasm_out");
    std::fs::create_dir_all(&raw_dir).expect("create raw_wasm_out");
    let raw_wasm = raw_dir.join("module.wasm");
    let build_raw = baml_cli_cmd()
        .env("BAML_TELEMETRY", "off")
        .args([
            "build",
            "--target",
            "wasm32-unknown-unknown",
            "-f",
            "run_demo",
            "-o",
            raw_wasm.to_str().unwrap(),
        ])
        .current_dir(&project)
        .output()
        .expect("baml build --target wasm32-unknown-unknown");
    assert!(
        build_raw.status.success(),
        "baml build --target wasm32-unknown-unknown failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build_raw.stdout),
        String::from_utf8_lossy(&build_raw.stderr)
    );
    let raw_bytes = std::fs::read(&raw_wasm).expect("read raw module.wasm");
    assert!(
        raw_bytes.starts_with(b"\0asm"),
        "raw target output must be a valid WebAssembly binary"
    );
    assert!(!raw_dir.join("module.mjs").exists());
    assert!(!raw_dir.join("module.d.mts").exists());
}

#[test]
fn json_streaming_edge_cases_wasm_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("json_edge_cases.baml");
    std::fs::write(
        &src,
        r#"
class Point {
  x: int
}

type Chain = Chain[] | null

class PlusOne {
  x: int,
  implements baml.FromJson {
    function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
      let base: PlusOne = baml._from_json_structural_default<PlusOne>(j);
      PlusOne { x: base.x + 1 }
    }
  }
}

function check_all() -> string {
  // 1. Ordinary object whose key matches serde_json's arbitrary_precision token
  //    must NOT be parsed as a JSON number (`1`), while huge bigints still decode.
  let sentinel_json = "{\"$serde_json::private::Number\":\"01\"}";
  let parsed_sentinel = baml.json.parse(sentinel_json) catch (_) { _ => null };
  let sentinel_ok = match (parsed_sentinel) {
    let m: map<string, baml.json.json> => match (m["$serde_json::private::Number"]) {
      let s: string => s == "01",
      _ => false,
    },
    _ => false,
  };
  let sentinel_as_int_failed = baml.json.decode<int>(sentinel_json) catch (e) {
    let err: baml.json.DecodeError => -999,
    let err: baml.json.ParseError => -888,
  };
  let big_ok = baml.json.decode<bigint>("123456789012345678901234567890") catch (_) {
    _ => 0n,
  };

  // 2. Duplicate keys resolve last-value-wins before number overflow errors,
  //    while an unreplaced overflowing number still throws ParseError.
  let dup_parse = baml.json.parse("{\"x\":1e400,\"x\":0}") catch (_) { _ => null };
  let dup_parse_ok = match (dup_parse) {
    let m: map<string, baml.json.json> => match (m["x"]) {
      let n: int => n == 0,
      _ => false,
    },
    _ => false,
  };
  let dup_decode_pt = baml.json.decode<Point>("{\"x\":1e400,\"x\":0}") catch (_) {
    _ => Point { x: -1 },
  };
  let unreplaced_parse_err = {
    let _ = baml.json.parse("{\"x\":1e400}");
    "ok"
  } catch (e) {
    let err: baml.json.ParseError => "parse_err",
  };
  let unreplaced_decode_err = baml.json.decode<Point>("{\"x\":1e400}") catch (e) {
    let err: baml.json.ParseError => Point { x: -777 },
    let err: baml.json.DecodeError => Point { x: -666 },
  };

  // 3. Duplicate raw JSON keys in non-string-keyed maps resolve in first-key order
  //    before key conversion (`"1"`->30 then `"01"`->20 => map[1] == 20), while
  //    unsupported key types like `float` still throw DecodeError.
  let float_map_rejected = {
    let _ = baml.json.decode<map<float, int>>("{}");
    false
  } catch (e) {
    let err: baml.json.DecodeError => true,
    _ => false,
  };
  let int_map_val = if (!float_map_rejected) {
    -2
  } else {
    {
      let int_map = baml.json.decode<map<int, int>>("{\"1\":10,\"01\":20,\"1\":30}");
      int_map[1]
    } catch (_) {
      _ => -1,
    }
  };

  // 4. Unknown class fields still validate numbers and lone surrogates, while
  //    valid extra fields are ignored.
  let valid_extra = baml.json.decode<Point>("{\"x\":7,\"extra\":{\"a\":[1,2]}}") catch (_) {
    _ => Point { x: -1 },
  };
  let bad_extra_num = baml.json.decode<Point>("{\"x\":1,\"extra\":1e400}") catch (e) {
    let err: baml.json.ParseError => Point { x: -777 },
    let err: baml.json.DecodeError => Point { x: -666 },
  };
  let bad_extra_surr = baml.json.decode<Point>("{\"x\":1,\"extra\":\"\\ud800\"}") catch (e) {
    let err: baml.json.ParseError => Point { x: -777 },
    let err: baml.json.DecodeError => Point { x: -666 },
  };

  // 5. Optional structural default (`PlusOne?`) runs `FromJson` hook on non-null
  //    and returns null on null.
  let opt_src = baml.json.parse("{\"x\":1}") catch (_) { _ => null };
  let opt_non_null = baml._from_json_structural_default<PlusOne?>(opt_src) catch (_) {
    _ => null,
  };
  let opt_non_null_x = match (opt_non_null) {
    let p: PlusOne => p.x,
    _ => -1,
  };
  let opt_null = baml._from_json_structural_default<PlusOne?>(null) catch (_) {
    _ => PlusOne { x: -1 },
  };
  let opt_null_ok = opt_null == null;

  // 6. Cycles inside unused JSON fields must still throw DecodeError in `baml.json.to<Point>`.
  let cyclic: map<string, baml.json.json> = { "x": 1 };
  cyclic["extra"] = cyclic;
  let cycle_res = baml.json.to<Point>(cyclic) catch (e) {
    let err: baml.json.DecodeError => Point { x: -555 },
  };

  // 7. Nested non-string value under `$serde_json::private::Number` must drain cleanly
  //    so duplicate-key fallback succeeds and unreplaced key throws DecodeError (not ParseError).
  let nested_marker_dup = baml.json.decode<Point>("{\"x\":{\"$serde_json::private::Number\":[0]},\"x\":2}") catch (e) {
    let err: baml.json.ParseError => Point { x: -777 },
    let err: baml.json.DecodeError => Point { x: -666 },
  };
  let nested_marker_single = baml.json.decode<Point>("{\"x\":{\"$serde_json::private::Number\":[0]}}") catch (e) {
    let err: baml.json.ParseError => Point { x: -777 },
    let err: baml.json.DecodeError => Point { x: -666 },
  };

  // 8. Recursive type alias depth parity (`type Chain = Chain[] | null`):
  //    container-only depth counting lets 128 nested containers around null succeed
  //    in `baml.json.to<Chain>` while 129 hit MAX_RECURSION_DEPTH -> DecodeError.
  let nested128: baml.json.json = null;
  let depth_i = 0;
  while (depth_i < 128) {
    let arr: baml.json.json[] = [nested128];
    nested128 = arr;
    depth_i += 1;
  }
  let nested129: baml.json.json[] = [nested128];
  let chain128_ok = {
    let _ = baml.json.to<Chain>(nested128);
    "ok"
  } catch (_) {
    _ => "err",
  };
  let chain129_res = {
    let _ = baml.json.to<Chain>(nested129);
    "ok"
  } catch (e) {
    let err: baml.json.DecodeError => "decode_err",
  };

  // 9. `baml.json.parse` tags runtime containers as `map<string, baml.json.json>` and
  //    `baml.json.json[]` (matching the VM) so `_entry_at` produces `(string, baml.json.json)`.
  let typed_json = baml.json.parse("{\"k\":[1,2]}") catch (_) { _ => null };
  let json_ty_info = match (typed_json) {
    let m: map<string, baml.json.json> => {
      let m_ty = reflect.Type.of_value(m).to_string();
      let e0_ok = match (m._entry_at(0)) {
        let p: (string, baml.json.json) => p.0 == "k",
        null => false,
      };
      let a_ty = match (m["k"]) {
        let a: baml.json.json[] => reflect.Type.of_value(a).to_string(),
        _ => "bad_arr",
      };
      `${m_ty}/${e0_ok}/${a_ty}`
    },
    _ => "bad_map",
  };

  return `${sentinel_ok}|${sentinel_as_int_failed}|${big_ok}|${dup_parse_ok}|${dup_decode_pt.x}|${unreplaced_parse_err}|${unreplaced_decode_err.x}|${int_map_val}|${valid_extra.x}|${bad_extra_num.x}|${bad_extra_surr.x}|${opt_non_null_x}|${opt_null_ok}|${cycle_res.x}|${nested_marker_dup.x}|${nested_marker_single.x}|${chain128_ok}|${chain129_res}|${json_ty_info}`;
}
"#,
    )
    .expect("write json_edge_cases.baml");

    let expected = "true|-999|123456789012345678901234567890|true|0|parse_err|-777|20|7|-777|-777|2|true|-555|2|-666|ok|decode_err|map<string, baml.json.json>/true/baml.json.json[]";

    let wasm_out = baml_cli_cmd()
        .args([
            "run",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "check_all",
        ])
        .output()
        .expect("run --wasm json_edge_cases");
    assert!(
        wasm_out.status.success(),
        "run --wasm json_edge_cases failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&wasm_out.stdout),
        String::from_utf8_lossy(&wasm_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&wasm_out.stdout).trim(),
        expected,
        "wasm JSON edge cases mismatch"
    );
}

#[test]
fn pack_wasm_reflect_compile_sidecar_e2e() {
    if !wasm_e2e_ready() {
        return;
    }

    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.parent().unwrap().parent().unwrap();
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| workspace_root.join("target"));
    let sidecar_wasm =
        target_dir.join("wasm32-unknown-unknown/wasm-runtime/baml_wasm_compiler.wasm");
    if !sidecar_wasm.is_file() {
        let required = std::env::var("BAML_WASM_E2E_REQUIRED").ok().as_deref() == Some("1");
        assert!(
            !required,
            "BAML_WASM_E2E_REQUIRED=1 is set, but sidecar compiler.wasm was not found at {}",
            sidecar_wasm.display()
        );
        eprintln!(
            "skipping pack_wasm_reflect_compile_sidecar_e2e: sidecar not built at {}",
            sidecar_wasm.display()
        );
        return;
    }

    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("host_compile.baml");
    std::fs::write(
        &src,
        r####"
class HostInput {
  x: int
}

function host_double(n: int) -> int {
  return n * 2;
}

function slow_double(n: int) -> int {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
  return n * 2;
}

function compile_once() -> int throws unknown {
  let pkg = reflect.Package.compile({
    "once.baml": "function f() -> int { return 7; }",
  });
  let f = pkg.get_function<() -> int>("root.f");
  return f();
}

function run_sidecar_suite() -> string throws unknown {
  // 1. Standalone dynamic package.
  let dep = reflect.Package.compile({
    "dep.baml": "function answer() -> int { return 42; }",
  });
  let dep_fn = dep.get_function<() -> int>("root.answer");
  let a = dep_fn();

  // 2. Mount both the dynamic `dep` package and the host package (`Package.current()`),
  //    and return a host stdlib nominal class (`baml.json.DecodeError`) to verify
  //    host TypeDefId preservation across reflection contract checks.
  let consumer = reflect.Package.compile(
    {
      "main.baml": `
function combined(inp: app.HostInput) -> int {
  return dep.answer() + app.host_double(inp.x);
}

function make_decode_err() -> baml.json.DecodeError {
  return baml.json.DecodeError { path: "root.x", message: "expected int" };
}

function parse_dynamic_json() -> int {
  let j = baml.json.parse("{\\"k\\":9}") catch (_) { _ => null };
  return match (j) {
    let m: map<string, baml.json.json> => match (m["k"]) {
      let n: int => n,
      _ => -1,
    },
    _ => -2,
  };
}
`,
    },
    packages = { "dep": dep, "app": reflect.Package.current() },
  );
  let combined_fn = consumer.get_function<(HostInput) -> int>("root.combined");
  let b = combined_fn(HostInput { x: 4 });
  let err_fn = consumer.get_function<() -> baml.json.DecodeError>("root.make_decode_err");
  let err_val = err_fn();
  let json_fn = consumer.get_function<() -> int>("root.parse_dynamic_json");
  let jv = json_fn();

  // 3. Compile-time type error surfaces normalized `phase == "type"`, non-null
  //    source `span` pointing to `bad.baml`, and expected/found types in `message`.
  let diag_info = {
    let _ = reflect.Package.compile({
      "bad.baml": "function bad() -> int { return \"not an int\"; }",
    });
    "unexpected_ok"
  } catch (e) {
    let ce: reflect.errors.CompilationError => {
      let d = ce.diagnostics[0];
      let phase = d.phase ?? "none";
      let span_file = match (d.span) {
        let s: reflect.Span => s.file ?? "none",
        null => "null",
      };
      let span_nonempty = match (d.span) {
        let s: reflect.Span => s.end > s.start,
        null => false,
      };
      let has_types = d.message.includes("int") && d.message.includes("not an int") && d.primary_label != null;
      `${phase}|${span_file}|${span_nonempty}|${has_types}`
    },
  };

  return `${a}|${b}|${err_val.path}|${jv}|${diag_info}`;
}
"####,
    )
    .expect("write host_compile.baml");

    let out_base = tmp.path().join("host_compile");
    let pack = baml_cli_cmd()
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "--function",
            "run_sidecar_suite",
            "--function",
            "slow_double",
            "--function",
            "compile_once",
            "-o",
            out_base.to_str().unwrap(),
        ])
        .output()
        .expect("pack --wasm host_compile");
    assert!(
        pack.status.success(),
        "pack --wasm host_compile failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack.stdout),
        String::from_utf8_lossy(&pack.stderr)
    );
    assert!(
        tmp.path().join("host_compile.compiler.wasm").is_file(),
        "expected sibling host_compile.compiler.wasm to be emitted"
    );

    let harness = tmp.path().join("sidecar_harness.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import * as fs from "node:fs/promises";
import * as mod from "./host_compile.mjs";

// 1. Default instantiation auto-loads the sibling `host_compile.compiler.wasm`
//    and must NEVER call synchronous `new WebAssembly.Instance(...)` for the
//    sidecar (Chromium/V8 rejects sync `WebAssembly.Instance` > 8 MiB on the
//    browser main thread).
const OrigInstance = WebAssembly.Instance;
WebAssembly.Instance = function blockedMainThreadSyncInstance(...args) {{
  throw new RangeError(
    "WebAssembly.Instance(): Disallowed on the main thread, if the module size is > 8 MB",
  );
}};
let rt = null;
try {{
  rt = await mod.instantiate();
  const res = await rt.call("run_sidecar_suite", {{}});
  assert.equal(res, "42|50|root.x|9|type|bad.baml|true|true");
}} finally {{
  WebAssembly.Instance = OrigInstance;
  rt?.close();
}}

// 2. OOM failure isolation: an allocation failure delivering one reflected
//    package's instantiation result must fail ONLY that `reflect.Package.compile`
//    call while keeping unrelated in-flight calls and the runtime instance alive.
const compilerBytes = await fs.readFile({sidecar_json});
const compiler = await WebAssembly.compile(compilerBytes);
const origInstantiate = WebAssembly.instantiate;
let failNextHostAlloc = false;
let injectedOnce = false;
WebAssembly.instantiate = async function patchedInstantiate(source, imports) {{
  const res = await origInstantiate.call(WebAssembly, source, imports);
  if (!(source instanceof WebAssembly.Module)) {{
    const realInst = res.instance;
    const wrappedExports = Object.create(realInst.exports, {{
      baml_wasm_alloc: {{
        enumerable: true,
        value(len) {{
          if (failNextHostAlloc) {{
            failNextHostAlloc = false;
            return 0;
          }}
          return realInst.exports.baml_wasm_alloc(len);
        }},
      }},
    }});
    return {{ module: res.module, instance: {{ exports: wrappedExports }} }};
  }}
  // Only fault-inject on the dynamic package instantiation (which imports
  // `env` / host memory & table), not the zero-import sidecar compiler.
  if (!injectedOnce && imports && Object.keys(imports).length > 0) {{
    injectedOnce = true;
    failNextHostAlloc = true;
  }}
  return res;
}};

let rt2 = null;
try {{
  rt2 = await mod.instantiate({{ compiler }});
  const inflight = rt2.call("slow_double", {{ n: 21 }});
  const failedCompile = rt2.call("compile_once", {{}});
  await assert.rejects(
    failedCompile,
    (err) => err instanceof mod.BamlError,
    "expected OOM during reflect.Package.compile completion to reject only that call with BamlError",
  );
  assert.equal(injectedOnce, true, "expected OOM fault injection to fire");
  assert.equal(failNextHostAlloc, false, "expected injected baml_wasm_alloc failure to be consumed");
  assert.equal(
    await inflight,
    42,
    "unrelated in-flight call must still succeed after reflected-package completion OOM",
  );
  assert.equal(
    await rt2.call("compile_once", {{}}),
    7,
    "runtime must remain open and retire the failed reservation so subsequent compiles succeed",
  );
  console.log("SIDECAR_E2E_OK");
}} finally {{
  WebAssembly.instantiate = origInstantiate;
  rt2?.close();
}}
"#,
            sidecar_json = serde_json::to_string(sidecar_wasm.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write sidecar_harness.mjs");

    let run = Command::new("node")
        .arg(&harness)
        .output()
        .expect("run sidecar_harness.mjs");
    assert!(
        run.status.success(),
        "sidecar E2E failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run.stdout),
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run.stdout).trim(),
        "SIDECAR_E2E_OK"
    );
}

/// An enum with its own `Equals` is all that makes this program link the check
/// for it. `parity_e2e` runs more such calls, in a build that always has it.
#[test]
fn enum_map_key_with_its_own_equals_is_refused_wasm_e2e() {
    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("app.baml");
    std::fs::write(
        &src,
        r#"
enum Shade { Light, Dark }
implements baml.ops.Equals for Shade {
    function eq(self, other: Self) -> bool { true }
    function hash(self, state: baml.hash.Hasher) -> void { baml.ops.Equals.hash("same", state) }
}
function dark(m: map<Shade, int>) -> int { m[Shade.Dark] }
"#,
    )
    .expect("write app.baml");
    let out = baml_cli_cmd()
        .args(["run", "--wasm", "--file"])
        .arg(&src)
        .args(["dark", "--", "--m", r#"{"Dark":2}"#])
        .output()
        .expect("run baml run --wasm");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !out.status.success() && stderr.contains("its own `baml.ops.Equals`"),
        "{stderr}"
    );
}

/// What a wasm program gets from its host: the environment, stdin, the clock's
/// zone and the facts in `baml.sys`. `parity_e2e` compares ordinary calls with
/// native; this covers what its table cannot express.
#[test]
fn host_environment_stdin_and_missing_providers_wasm_e2e() {
    use std::{
        io::{Read as _, Write as _},
        process::{Child, Stdio},
        time::{Duration, Instant},
    };

    if !wasm_e2e_ready() {
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let src = tmp.path().join("app.baml");
    std::fs::write(
        &src,
        r#"
function env(name: string) -> string { baml.env.get(name) ?? "unset" }
function zone() -> string { baml.time.system_timezone() }
function pid() -> int { baml.sys.pid() }
function home() -> string { baml.sys.home_dir() ?? "unset" }
function cwd() -> string { baml.sys.current_dir() }
function absolute(path: string) -> string { baml.path.absolute(path) }
function exe() -> string { baml.sys.current_exe() }
function info() -> string {
    let i = baml.sys.host_info();
    `${baml.sys.platform()} ${i.platform} ${i.architecture} ${i.cpu_count} ${i.stderr_is_terminal}`
}
function ask() -> string { baml.io.input(null) }
function ask_name() -> string { baml.io.input("name? ") }
function close_twice() -> string {
    let f = baml.fs.open("/closed", "w");
    let first = spawn { f.close() };
    let second = spawn { f.close(); baml.time.Instant.now() };
    let start = baml.time.Instant.now();
    let end = await second;
    await first;
    (end - start).to_milliseconds().to_string()
}
function write_share() -> string { baml.fs.write_atomic("//server/share/f", b"x"); "ok" }
function cancel_atomic() -> int {
    let write = spawn { baml.fs.write_atomic("/dir/f", b"x") };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
    write.cancel();
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
    baml.fs.read_dir("/dir").length()
}
function ask_after_cancel() -> string {
    let first = spawn { baml.io.input(null) };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
    first.cancel();
    baml.io.println("cancelled");
    baml.io.input(null)
}
function chatter() -> null {
    for (let i in [1, 2, 3, 4, 5, 6, 7, 8]) {
        baml.io.println("x".repeat(20000));
        baml.sys.sleep(baml.time.Duration.from_milliseconds(5));
    }
    baml.io.eprintln("finished");
}
"#,
    )
    .expect("write app.baml");
    let mut build = baml_cli_cmd();
    build.args(["build", "--wasm", "--file"]).arg(&src);
    for function in [
        "env",
        "zone",
        "pid",
        "home",
        "cwd",
        "absolute",
        "exe",
        "info",
        "ask",
        "ask_name",
        "close_twice",
        "cancel_atomic",
        "write_share",
        "ask_after_cancel",
        "chatter",
    ] {
        build.args(["-f", function]);
    }
    let built = build
        .arg("-o")
        .arg(tmp.path().join("app"))
        .output()
        .expect("run baml build --wasm");
    assert!(
        built.status.success(),
        "build failed:\n{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let mjs = tmp.path().join("app.mjs");
    let app = |args: &[&str]| {
        let mut command = Command::new("node");
        command
            .env_remove("BAML_CLI_OUTPUT_FORMAT")
            .arg(&mjs)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        command
    };
    // Unlike `wait_with_output`, leaves stdin open.
    let finish = |mut child: Child| {
        let started = Instant::now();
        while child.try_wait().expect("wait").is_none() {
            if started.elapsed() > Duration::from_secs(60) {
                child.kill().expect("kill");
                panic!("the program did not exit while its stdin stayed open");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut stdout = String::new();
        let mut pipe = child.stdout.take().expect("stdout");
        pipe.read_to_string(&mut stdout).expect("read stdout");
        stdout
    };

    // An unset `TZ` is unset, and the zone still comes from the system.
    let out = app(&["env", "--name", "TZ"])
        .env_remove("TZ")
        .output()
        .expect("run env");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim_end(), "unset");
    let out = app(&["zone"]).env_remove("TZ").output().expect("run zone");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // The process id is Node's own.
    let child = app(&["pid"]).spawn().expect("run pid");
    let id = child.id().to_string();
    assert_eq!(finish(child).trim_end(), id);

    // A program that has read what it wants exits although stdin is still open.
    let mut child = app(&["ask"]).spawn().expect("run ask");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(b"one\ntwo\n").expect("write stdin");
    assert_eq!(finish(child).trim_end(), "one");
    drop(stdin);

    // A cancelled read does not swallow the next line.
    let mut child = app(&["ask_after_cancel"]).spawn().expect("run ask");
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = child.stdout.take().expect("stdout");
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut line = [0; 10];
        let read = stdout.read_exact(&mut line).map(|()| line);
        drop(sender.send((read, stdout)));
    });
    let Ok((line, stdout)) = receiver.recv_timeout(Duration::from_secs(60)) else {
        child.kill().expect("kill");
        child.wait().expect("wait");
        panic!("the program did not say that it cancelled the read");
    };
    child.stdout = Some(stdout);
    assert_eq!(&line.expect("read stdout"), b"cancelled\n");
    stdin.write_all(b"one\n").expect("write stdin");
    assert_eq!(finish(child).trim_end(), "one");
    drop(stdin);

    #[cfg(unix)]
    {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};

        // A value that is not UTF-8 is an error, not a changed value; one that
        // really holds U+FFFD is itself.
        let out = app(&["env", "--name", "BAD"])
            .env("BAD", OsStr::from_bytes(b"a\xffb"))
            .output()
            .expect("run env");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{stderr}");
        assert!(stderr.contains("ParseError"), "{stderr}");
        if cfg!(target_os = "linux") {
            let out = app(&["env", "--name", "GOOD"])
                .env("GOOD", "a\u{fffd}b")
                .output()
                .expect("run env");
            assert_eq!(
                String::from_utf8_lossy(&out.stdout).trim_end(),
                "a\u{fffd}b"
            );
        }

        // A reader that goes away does not crash the program.
        let mut child = app(&["chatter"]).spawn().expect("run chatter");
        drop(child.stdout.take());
        let out = child.wait_with_output().expect("wait");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        assert_eq!(stderr, "finished\n");
    }

    // An embedder supplies the providers. What it leaves out fails loudly.
    let harness = tmp.path().join("embed.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import {{ pathToFileURL }} from "node:url";
const mod = await import(pathToFileURL({mjs}).href);
const bare = await mod.instantiate();
const unavailable = (name, args) => assert.rejects(() => bare.call(name, args), /HostUnavailable|not available/i, name);
await unavailable("ask", {{}});
await unavailable("cwd", {{}});
await unavailable("absolute", {{ path: "rel" }});
assert.equal(await bare.call("absolute", {{ path: "/a/./b" }}), "/a/b");
await assert.rejects(() => bare.call("exe", {{}}), /Io .*current_exe/);
assert.equal(await bare.call("env", {{ name: "PATH" }}), "unset");
assert.equal(await bare.call("env", {{ name: "TZ" }}), "unset");
assert.equal(await bare.call("home", {{}}), "unset");
assert.equal(await bare.call("info", {{}}), "wasm wasm wasm32 1 false");
bare.close();

const lines = ["from the page\r\n", "last", "Ada"].map((line) => new TextEncoder().encode(line));
let printed = "";
const promptsSeen = [];
const full = await mod.instantiate({{
  env: {{ HOME: "/home/x", LONE: "\ud800" }},
  timeZone: "Asia/Tokyo",
  stdout: (bytes) => {{ printed += new TextDecoder().decode(bytes); }},
  // The prompt is there before the page is asked.
  stdin: {{ readLine: () => {{ promptsSeen.push(printed); return lines.shift(); }} }},
  fs: mod.createMemoryFs({{}}),
}});
assert.equal(await full.call("home", {{}}), "/home/x");
assert.equal(await full.call("zone", {{}}), "Asia/Tokyo");
assert.equal(await full.call("ask", {{}}), "from the page");
assert.equal(await full.call("ask", {{}}), "last");
assert.equal(await full.call("ask_name", {{}}), "Ada");
assert.equal(promptsSeen[2], "name? ");
assert.equal(await full.call("ask", {{}}), "");
await assert.rejects(() => full.call("env", {{ name: "LONE" }}), /ParseError|UTF-8/i);
assert.match(await full.call("absolute", {{ path: "rel" }}), /^\/(.*\/)?rel$/);
full.close();

// A filesystem that takes 200 ms to write to an open file (15) and to close it (22).
const memory = mod.createMemoryFs({{}});
const slowFs = {{
  exec: async (kind, ...rest) => {{
    if (kind === 15 || kind === 22) await new Promise((done) => setTimeout(done, 200));
    return memory.exec(kind, ...rest);
  }},
  closeHandle: (handle) => memory.closeHandle(handle),
}};
const slow = await mod.instantiate({{ fs: slowFs }});
// The second `close` waits for the first.
assert.ok(Number(await slow.call("close_twice", {{}})) >= 150);
// A cancelled write leaves no temporary file.
assert.equal(await slow.call("cancel_atomic", {{}}), 0);
slow.close();

// On a Windows host, `//` starts a network path. Elsewhere it is `/`.
for (const [cwd, target] of [["C:\\w", "//server/share/f"], ["/w", "/server/share/f"]]) {{
  const renamed = [];
  const host = await mod.instantiate({{ fs: {{
    exec: async (kind, request, signal) => {{
      if (kind === 11) return new TextEncoder().encode(cwd);
      if (kind === 7) renamed.push(new TextDecoder().decode(request));
      return memory.exec(kind, request, signal);
    }},
    closeHandle: (handle) => memory.closeHandle(handle),
  }} }});
  assert.equal(await host.call("write_share", {{}}), "ok");
  host.close();
  assert.equal(renamed.length, 1);
  // The second path of the request, after its length.
  assert.equal(renamed[0].slice(-target.length - 1), "\0" + target);
}}

// A provider that fails, or gives the wrong type, fails that call alone.
const failing = await mod.instantiate({{
  env: (key) => {{ if (key === "THROWS") throw new Error("boom"); return key === "PORT" ? 8080 : undefined; }},
  timeZone: () => {{ throw new Error("boom"); }},
  stdin: {{ readLine: async () => {{ throw new Error("boom"); }} }},
}});
await assert.rejects(() => failing.call("env", {{ name: "THROWS" }}), /THROWS.*boom/);
await assert.rejects(() => failing.call("env", {{ name: "PORT" }}), /PORT.*got number/);
await assert.rejects(() => failing.call("zone", {{}}), /timezone/);
await assert.rejects(() => failing.call("ask", {{}}), /boom/);
assert.equal(await failing.call("env", {{ name: "OTHER" }}), "unset");
failing.close();
console.log("EMBED_OK");
"#,
            mjs = serde_json::to_string(mjs.to_str().unwrap()).unwrap(),
        ),
    )
    .expect("write embed.mjs");
    let out = Command::new("node")
        .arg(&harness)
        .output()
        .expect("run embed.mjs");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "EMBED_OK",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    // `baml run --wasm` starts Node another way.
    let out = baml_cli_cmd()
        .args(["run", "--wasm", "--file"])
        .arg(&src)
        .arg("zone")
        .env("TZ", ":America/New_York")
        .output()
        .expect("run baml run --wasm");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "America/New_York",
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The program that the argument table below runs. `@ID_*@` mark the additions
/// that make wasm link the full JSON codec instead of the lean one.
const CLI_ARGS_PROGRAM: &str = r#"
enum Color {
  Red
  Green
}

class Point {
  x: int
  y: int?
}
@ID_CLASS@
class Out {
  s: string
  i: int
  f: string
  b: bool
  ob: bool?
  os: string?
  oi: int?
  ls: "a" | "b"
  l1: 1
  li: 1 | 2
  lb: true
  si: string | int
  ist: int | string
  e: Color
  oe: Color?
  v: Color.Red | Color.Green
  p: Point?
  xs: int[]
  m: map<string, int>
  j: json
  n: null
@ID_FIELD@
}

/// Shows every argument.
function show(
  s: string,
  i: int = 1,
  f: float = 1.5,
  b: bool = false,
  ob: bool? = null,
  os: string? = null,
  oi: int? = null,
  ls: "a" | "b" = "a",
  l1: 1 = 1,
  li: 1 | 2 = 1,
  lb: true = true,
  si: string | int = "d",
  ist: int | string = 0,
  e: Color = Color.Red,
  oe: Color? = null,
  v: Color.Red | Color.Green = Color.Red,
  p: Point? = null,
  xs: int[] = [],
  m: map<string, int> = {},
  j: json = null,
  n: null = null,
@ID_PARAM@
) -> Out {
  return Out {
    s: s, i: i, f: `${f}`, b: b, ob: ob, os: os, oi: oi, ls: ls, l1: l1, li: li, lb: lb,
    si: si, ist: ist, e: e, oe: oe, v: v, p: p, xs: xs, m: m, j: j, n: n, @ID_VALUE@
  };
}
"#;

/// Argument lists for `show` and the exit code of each.
const CLI_ARGS_SHOW: &[(&[&str], i32)] = &[
    // Help, and usage errors before and after it.
    (&["--help"], 0),
    (&["-h"], 0),
    (&["--s", "x", "-h"], 0),
    (&["--help", "--bogus", "1"], 0),
    (&["--b", "--help"], 0),
    (&["--json-args", "{", "--help"], 0),
    (&["--bogus", "--help"], 2),
    (&["--bogus", "1", "--help"], 2),
    (&["--bogus=1", "--help"], 2),
    (&["pos", "--help"], 2),
    (&["--s", "--help"], 2),
    (&["--s", "x", "--s", "y", "--help"], 2),
    (&["--json-args", "--help"], 2),
    (&["--json-args", "{}", "--json-args", "{}", "--help"], 2),
    (&["--s", "-h"], 0),
    (&["--help=1"], 2),
    // The scanner.
    (&[], 2),
    (&["--s", "x"], 0),
    (&["--s=x"], 0),
    (&["--s="], 0),
    (&["--s", ""], 0),
    (&["--s", "-5"], 0),
    (&["--s=--y"], 0),
    (&["--s=a=b"], 0),
    (&["--s", "--y"], 2),
    (&["--s"], 2),
    (&["--s=x", "--s=y"], 2),
    (&["--bogus"], 2),
    (&["--bogus=1"], 2),
    (&["pos"], 2),
    (&["-x"], 2),
    (&["--"], 2),
    (&["--s", "x", "--"], 2),
    (&["--=x"], 2),
    (&["--S", "x"], 2),
    // Scalars.
    (&["--s", "x", "--b"], 0),
    (&["--s", "x", "--b", "--i", "3"], 0),
    (&["--s", "x", "--b", "1"], 0),
    (&["--s", "x", "--b="], 2),
    (&["--s", "x", "--b", "yes"], 2),
    (&["--s", "x", "--b", "--b"], 2),
    (&["--s", "x", "--i", "-5"], 0),
    (&["--s", "x", "--i=-5"], 0),
    (&["--s", "x", "--i", "+5"], 0),
    (&["--s", "x", "--i", "1.5"], 2),
    (&["--s", "x", "--i", ""], 2),
    (&["--s", "x", "--i", "9223372036854775808"], 2),
    (&["--s", "x", "--f", "-1.5"], 0),
    (&["--s", "x", "--f", "2"], 0),
    (&["--s", "x", "--f", "inf"], 0),
    (&["--s", "x", "--f", "nan"], 0),
    (&["--s", "x", "--f", "1e400"], 0),
    (&["--s", "x", "--f", "x"], 2),
    (&["--s", "x", "--n", "null"], 0),
    (&["--s", "x", "--n", "x"], 2),
    // Optionals.
    (&["--s", "x", "--ob"], 0),
    (&["--s", "x", "--ob", "null"], 0),
    (&["--s", "x", "--ob", "1"], 0),
    (&["--s", "x", "--ob", "0"], 0),
    (&["--s", "x", "--ob", "x"], 2),
    (&["--s", "x", "--os", "123"], 0),
    (&["--s", "x", "--os", "-5"], 0),
    (&["--s", "x", "--os", "1.5"], 0),
    (&["--s", "x", "--os", "true"], 0),
    (&["--s", "x", "--os", "null"], 0),
    (&["--s", "x", "--os", "hi"], 0),
    (&["--s", "x", "--os", "\"q\""], 0),
    (&["--s", "x", "--os", "[1]"], 0),
    (&["--s", "x", "--os", ""], 0),
    (&["--s", "x", "--oi", "5"], 0),
    (&["--s", "x", "--oi", "+5"], 0),
    (&["--s", "x", "--oi", "007"], 0),
    (&["--s", "x", "--oi", "x"], 2),
    // Literals, unions, and enums.
    (&["--s", "x", "--ls", "b"], 0),
    (&["--s", "x", "--ls", "\"b\""], 0),
    (&["--s", "x", "--ls", "c"], 2),
    (&["--s", "x", "--l1", "1"], 0),
    (&["--s", "x", "--l1", "2"], 2),
    (&["--s", "x", "--l1", "x"], 2),
    (&["--s", "x", "--li", "2"], 0),
    (&["--s", "x", "--li", "3"], 2),
    (&["--s", "x", "--lb", "true"], 0),
    (&["--s", "x", "--lb", "false"], 2),
    (&["--s", "x", "--lb"], 2),
    (&["--s", "x", "--si", "5"], 0),
    (&["--s", "x", "--si", "1.5"], 0),
    (&["--s", "x", "--si", "true"], 0),
    (&["--s", "x", "--ist", "x"], 0),
    (&["--s", "x", "--ist", "+5"], 0),
    (&["--s", "x", "--ist", "\"5\""], 0),
    (&["--s", "x", "--e", "Green"], 0),
    (&["--s", "x", "--e", "\"Green\""], 0),
    (&["--s", "x", "--e", "Blue"], 2),
    (&["--s", "x", "--oe", "Green"], 0),
    (&["--s", "x", "--oe", "Blue"], 2),
    // JSON.
    (&["--s", "x", "--p", r#"{"x":1}"#], 0),
    (&["--s", "x", "--p", r#"{"x":1,"y":2}"#], 0),
    (&["--s", "x", "--p", r#"{"y":2}"#], 2),
    (&["--s", "x", "--p", "{"], 2),
    (&["--s", "x", "--xs", "[1,2]"], 0),
    (&["--s", "x", "--xs", "1"], 2),
    (&["--s", "x", "--xs", "x"], 2),
    (&["--s", "x", "--m", r#"{"a":1}"#], 0),
    (&["--s", "x", "--m", r#"{"a":"b"}"#], 2),
    (&["--s", "x", "--j", r#"{"a":[1]}"#], 0),
    (&["--s", "x", "--j", "x"], 2),
    // `--json-args`.
    (&["--json-args", r#"{"s":"x"}"#], 0),
    (&["--json-args", r#"{"s":"x","i":7}"#, "--i", "9"], 0),
    (&["--json-args", r#"{"s":"x","os":"5"}"#], 0),
    (&["--json-args", r#"{"s":"x","s":"y"}"#], 0),
    (&["--json-args", r#"{"s":"x","os":5}"#], 2),
    (&["--json-args", r#"{"s":5}"#], 2),
    (&["--json-args", r#"{"i":1}"#], 2),
    (&["--json-args", r#"{"zz":1,"aa":2}"#], 2),
    (&["--json-args", "[1]"], 2),
    (&["--json-args", "{"], 2),
    (&["--json-args="], 2),
    (&["--json-args"], 2),
    (&["--json-args=5", "--bogus"], 2),
];

/// Rows for a class with its own `FromJson`.
const CLI_ARGS_CUSTOM_JSON: &[(&[&str], i32)] = &[
    (&["--s", "x", "--id", "\"abc\""], 0),
    (&["--s", "x", "--id", "5"], 0),
    (&["--s", "x", "--id", "abc"], 2),
    (&["--s", "x", "--oid", "\"abc\""], 0),
    (&["--s", "x", "--oid", "null"], 0),
    (&["--s", "x", "--oid", "abc"], 2),
];

const CLI_ARGS_SUBCOMMANDS: &str = r#"
/// Adds.
function add(a: int, b: int = 2) -> int { return a + b; }

function pair(xs: int[], n: int) -> int { return xs.length() + n; }

function raw() -> string {
  return baml.sys.argv().slice(1, baml.sys.argv().length()).join("|");
}
"#;

const CLI_ARGS_SUBCOMMAND_ROWS: &[(&[&str], i32)] = &[
    (&[], 0),
    (&["--help"], 0),
    (&["-h"], 0),
    (&["nope"], 2),
    (&["nope", "--help"], 2),
    (&["--a", "1"], 2),
    (&["--", "add"], 2),
    (&["add"], 2),
    (&["add", "--help"], 0),
    (&["add", "--a", "1", "-h"], 0),
    (&["add", "--zz", "--help"], 2),
    (&["add", "--a", "-1", "--b=-2"], 0),
    (&["add", "--a", "x"], 2),
    (&["add", "1"], 2),
    (&["pair", "--xs", "x"], 2),
    (&["pair", "--xs", "[1]", "--n", "1"], 0),
    (&["raw"], 0),
    (&["raw", "--help"], 0),
    (&["raw", "--json-args", "{}", "x"], 0),
];

/// Builds `program` as a native executable and as a wasm module. The native
/// program calls itself `stem` when `stem` is its only function, or `user` when
/// it has subcommands; wasm uses the source file's name.
fn build_native_and_wasm(
    dir: &Path,
    stem: &str,
    program: &str,
    functions: &[&str],
) -> (PathBuf, PathBuf) {
    std::fs::create_dir_all(dir).expect("create program dir");
    let src = dir.join(format!("{stem}.baml"));
    std::fs::write(&src, program).expect("write program");
    let native = dir.join(format!("native{}", std::env::consts::EXE_SUFFIX));
    let wasm = dir.join("wasm");
    let build = |wasm_flag: &[&str], out: &Path| {
        let output = baml_cli_cmd()
            .arg("build")
            .args(wasm_flag)
            .arg("--file")
            .arg(&src)
            .args(functions)
            .arg("-o")
            .arg(out)
            .output()
            .expect("run baml build");
        assert!(output.status.success(), "build failed: {output:?}");
    };
    std::thread::scope(|scope| {
        scope.spawn(|| build(&["--wasm"], &wasm));
        build(&[], &native);
    });
    (native, dir.join("wasm.mjs"))
}

fn run_packed(mut command: Command, args: &[&str]) -> (Option<i32>, String, String) {
    let out = command
        .args(args)
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run packed program");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).replace("\r\n", "\n");
    (out.status.code(), text(&out.stdout), text(&out.stderr))
}

fn node(script: &Path) -> Command {
    let mut command = Command::new("node");
    command.arg(script);
    command
}

/// Describes how the wasm program's result for `args` is wrong, if it is.
fn cli_args_mismatch(native: &Path, wasm: &Path, args: &[&str], exit: i32) -> Option<String> {
    let expected = run_packed(Command::new(native), args);
    let got = run_packed(node(wasm), args);
    // The JSON parsers of the two runtimes word their errors differently.
    let detail = ["ParseError {", "DecodeError {", "`--json-args` JSON: "]
        .iter()
        .find_map(|marker| expected.2.find(marker).map(|at| (marker, at)));
    let same_stderr = match detail {
        Some((marker, at)) if marker.ends_with('{') => got.2.starts_with(&expected.2[..at]),
        Some((marker, at)) => got.2.starts_with(&expected.2[..at + marker.len()]),
        None => got.2 == expected.2,
    };
    let same = expected.0 == Some(exit) && got.0 == expected.0 && got.1 == expected.1;
    (!(same && same_stderr))
        .then(|| format!("{args:?} (exit {exit})\n  native: {expected:?}\n  wasm:   {got:?}"))
}

#[test]
fn packed_wasm_reads_arguments_like_a_native_executable() {
    if !wasm_e2e_ready() {
        return;
    }
    native::ensure_native_built();
    let program = |class: &str, field: &str, param: &str, value: &str| {
        CLI_ARGS_PROGRAM
            .replace("@ID_CLASS@", class)
            .replace("@ID_FIELD@", field)
            .replace("@ID_PARAM@", param)
            .replace("@ID_VALUE@", value)
    };
    let lean = program("", "", "", "");
    let full = program(
        r#"
class Id {
  v: string
  implements baml.FromJson {
    function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
      Id { v: match (j) { let s: string => s, _ => "other" } }
    }
  }
}
"#,
        "  id: Id\n  oid: Id?",
        "  id: Id = Id { v: \"d\" },\n  oid: Id? = null,",
        "id: id, oid: oid",
    );
    let tmp = tempfile::tempdir().expect("tempdir");
    let builds = std::thread::scope(|scope| {
        [
            ("lean", "show", lean.as_str(), &["show"][..]),
            ("full", "show", full.as_str(), &["show"]),
            (
                "subcommands",
                "user",
                CLI_ARGS_SUBCOMMANDS,
                &["-f", "add", "-f", "pair", "-f", "raw"],
            ),
        ]
        .map(|(dir, stem, text, functions)| {
            let dir = tmp.path().join(dir);
            scope.spawn(move || build_native_and_wasm(&dir, stem, text, functions))
        })
        .map(|build| build.join().expect("build program"))
    });
    let [lean, full, subcommands] = &builds;

    let rows: Vec<_> = [
        (lean, CLI_ARGS_SHOW),
        (full, CLI_ARGS_SHOW),
        (full, CLI_ARGS_CUSTOM_JSON),
        (subcommands, CLI_ARGS_SUBCOMMAND_ROWS),
    ]
    .iter()
    .flat_map(|(build, rows)| rows.iter().map(move |row| (*build, *row)))
    .collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while let Some(((native, wasm), (args, exit))) =
                    rows.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                {
                    if let Some(failure) = cli_args_mismatch(native, wasm, args, *exit) {
                        failures.lock().unwrap().push(failure);
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(
        failures.is_empty(),
        "{} of {} argument lists differ:\n{}",
        failures.len(),
        rows.len(),
        failures.join("\n")
    );

    // A native executable refuses the bare name of a single-variant type.
    for (_, wasm) in [lean, full] {
        let (code, stdout, stderr) = run_packed(node(wasm), &["--s", "x", "--v", "Green"]);
        assert_eq!(code, Some(0), "{stderr}");
        assert!(stdout.contains(r#""v":"Green""#), "{stdout}");
    }
}
