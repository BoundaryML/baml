//! End-to-end tests for the WebAssembly backend (`baml pack/run/test --wasm`):
//! - Sidecar `.wasm` + `.mjs` + `.d.mts` packaging and direct ESM `instantiate()`
//! - `--wasm-embed` single-file gzipped `.mjs` (`DecompressionStream("gzip")`)
//! - Real `node:fs` host delegation vs browser `HostUnavailable("filesystem")` vs JS `createMemoryFs`
//! - Deep recursion with wide frames (local allocator compaction stress)
//! - 300-part template string concatenation (single-alloc `StringConcatMany` & V8 body size)
//! - `BAML_GC_STRESS=1` moving-GC verification across closures, maps, arrays, exceptions, spawn/await
//! - Cloudflare Workers (`workerd`) strict isolate simulation (and live `workerd serve` when installed)

#![allow(clippy::print_stderr)]

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    process::Command,
};

fn baml_cli_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_baml-cli"))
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
fn pack_wasm_sidecar_embed_dts_memory_fs_and_host_unavailable() {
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
    let status = Command::new(baml_cli_bin())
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
    let embed_status = Command::new(baml_cli_bin())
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

    let out = Command::new(baml_cli_bin())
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
    let pack = Command::new(baml_cli_bin())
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

#[test]
fn pack_wasm_detects_task_deadlock() {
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
    let pack = Command::new(baml_cli_bin())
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
import {{ instantiate, BamlError }} from {mjs:?};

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
    let pack = Command::new(baml_cli_bin())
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
const mockFetch = async (url) => {{
  if (url.includes("/fail")) throw new Error("simulated network reset");
  if (url.includes("/slow-stream")) {{
    activeStreams++;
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

// 2. Unconsumed HTTP response bodies must abort and cancel streams immediately (CF 6-conn limit).
{{
  cancelledBodies = 0;
  activeStreams = 0;
  const rt = await mod.instantiate({{ fetch: mockFetch }});
  try {{
    for (let i = 0; i < 12; i++) {{
      assert.equal(await rt.call("fetch_status_only", {{ url: `https://api.example.com/slow-stream?i=${{i}}` }}), 200);
    }}
    await new Promise((r) => setTimeout(r, 30));
    assert.equal(activeStreams, 0, `leaked ${{activeStreams}} active HTTP streams`);
    assert.equal(cancelledBodies, 12);
    assert.equal(rt.stats.http_abort, 12);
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
fn pack_wasm_review_regressions_e2e() {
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
    let pack = Command::new(baml_cli_bin())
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
    let rb_pack = Command::new(baml_cli_bin())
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
import * as mod from {mjs_json};
import {{ createNodeFs }} from {run_node_json};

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
    let json_out = Command::new(baml_cli_bin())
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
    let argv_out = Command::new(baml_cli_bin())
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
    let expr_out = Command::new(baml_cli_bin())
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

#[test]
fn bridge_add_and_build_cloudflare_workers_recipe_e2e() {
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

    // 1. Add a Cloudflare Workers recipe bridge via `baml bridge add`.
    let add_cf = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
            "bridge",
            "add",
            "--recipe",
            "cloudflare-workers",
            "--destination",
            "./worker",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("baml bridge add --recipe cloudflare-workers");
    assert!(
        add_cf.status.success(),
        "baml bridge add --recipe failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&add_cf.stdout),
        String::from_utf8_lossy(&add_cf.stderr)
    );

    // 2. Also add a Python bridge using `-p edge_app` to verify coexistence of
    //    recipe bridges and language bridges in the same `baml.toml`.
    let add_py = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
            "bridge",
            "add",
            "-p",
            "edge_app",
            "--language",
            "python",
            "--destination",
            "./py_out",
        ])
        .current_dir(tmp.path())
        .output()
        .expect("baml bridge add --language python");
    assert!(
        add_py.status.success(),
        "baml bridge add --language python failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&add_py.stdout),
        String::from_utf8_lossy(&add_py.stderr)
    );

    let toml_text = std::fs::read_to_string(tmp.path().join("baml.toml")).expect("read baml.toml");
    assert!(
        toml_text.contains("[bridge.cloudflare_workers]")
            && toml_text.contains("recipe = \"cloudflare-workers\"")
            && toml_text.contains("destination = \"./worker\""),
        "unexpected baml.toml after bridge add:\n{toml_text}"
    );
    assert!(
        toml_text.contains("[bridge.client1]")
            && toml_text.contains("language = \"python/pydantic\"")
            && toml_text.contains("destination = \"./py_out\""),
        "unexpected baml.toml after python bridge add:\n{toml_text}"
    );

    // 3. `baml bridge build` builds both the Cloudflare Workers recipe and the Python bridge.
    let build = Command::new(baml_cli_bin())
        .args(["--agent-skill-check", "off", "bridge", "build"])
        .current_dir(tmp.path())
        .output()
        .expect("baml bridge build");
    assert!(
        build.status.success(),
        "baml bridge build failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&build.stdout),
        String::from_utf8_lossy(&build.stderr)
    );
    assert!(
        tmp.path().join("py_out/baml_sdk/__init__.py").is_file(),
        "expected generated Python bridge in py_out/baml_sdk"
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
    let rebuild = Command::new(baml_cli_bin())
        .args(["--agent-skill-check", "off", "bridge", "build"])
        .current_dir(tmp.path())
        .output()
        .expect("rebuild bridge");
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
    let build = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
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
    let run_ok = Command::new(baml_cli_bin())
        .env("CF_TAG", "edge")
        .args([
            "--agent-skill-check",
            "off",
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
    let run_json = Command::new(baml_cli_bin())
        .env("CF_TAG", "edge")
        .args([
            "--agent-skill-check",
            "off",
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
    let run_fs = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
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
    let run_default = Command::new(baml_cli_bin())
        .env("CF_TAG", "local")
        .args([
            "--agent-skill-check",
            "off",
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
        "\"local:Ada:2\""
    );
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
    let add = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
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
    let build_cfg = Command::new(baml_cli_bin())
        .args(["--agent-skill-check", "off", "bridge", "build"])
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
    let build_adhoc = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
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
    let wrong_pkg = Command::new(baml_cli_bin())
        .args([
            "--agent-skill-check",
            "off",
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
  //    before key conversion (`"1"`->30 then `"01"`->20 => map[1] == 20).
  let int_map_val = {
    let int_map = baml.json.decode<map<int, int>>("{\"1\":10,\"01\":20,\"1\":30}");
    int_map[1]
  } catch (_) {
    _ => -1,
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
  //    42 nested arrays around null succeed; 43 hit MAX_RECURSION_DEPTH -> DecodeError.
  let chain42 = "[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[null]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]";
  let chain43 = "[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[null]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]]";
  let chain42_ok = {
    let _ = baml.json.decode<Chain>(chain42);
    "ok"
  } catch (_) {
    _ => "err",
  };
  let chain43_res = {
    let _ = baml.json.decode<Chain>(chain43);
    "ok"
  } catch (e) {
    let err: baml.json.ParseError => "parse_err",
    let err: baml.json.DecodeError => "decode_err",
  };

  return `${sentinel_ok}|${sentinel_as_int_failed}|${big_ok}|${dup_parse_ok}|${dup_decode_pt.x}|${unreplaced_parse_err}|${unreplaced_decode_err.x}|${int_map_val}|${valid_extra.x}|${bad_extra_num.x}|${bad_extra_surr.x}|${opt_non_null_x}|${opt_null_ok}|${cycle_res.x}|${nested_marker_dup.x}|${nested_marker_single.x}|${chain42_ok}|${chain43_res}`;
}
"#,
    )
    .expect("write json_edge_cases.baml");

    let expected = "true|-999|123456789012345678901234567890|true|0|parse_err|-777|20|7|-777|-777|2|true|-555|2|-666|ok|decode_err";

    let wasm_out = Command::new(baml_cli_bin())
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
  x int
}

function host_double(n: int) -> int {
  return n * 2;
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
    let pack = Command::new(baml_cli_bin())
        .args([
            "build",
            "--wasm",
            "--file",
            src.to_str().unwrap(),
            "--function",
            "run_sidecar_suite",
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

    let harness = tmp.path().join("sidecar_harness.mjs");
    std::fs::write(
        &harness,
        format!(
            r#"
import assert from "node:assert/strict";
import * as fs from "node:fs/promises";
import * as mod from "./host_compile.mjs";

const compilerBytes = await fs.readFile({sidecar_json});
const compiler = await WebAssembly.compile(compilerBytes);
const rt = await mod.instantiate({{ compiler }});
try {{
  const res = await rt.call("run_sidecar_suite", {{}});
  assert.equal(res, "42|50|root.x|9|type|bad.baml|true|true");
  console.log("SIDECAR_E2E_OK");
}} finally {{
  rt.close();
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
