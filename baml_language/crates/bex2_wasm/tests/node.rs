//! Runs the runtime module in Node through `js/loader.mjs` (scripts in
//! `tests/js/`). The module comes from `build-runtime.sh` (the nextest setup
//! script `bex2_wasm_runtime` builds it); Node 22 or later must be on `PATH`
//! or named by `NODE`.

// The runtime modules are built by a bash script (the nextest setup script
// `bex2_wasm_runtime`), which runs on unix hosts only.
#![cfg(unix)]

mod common;

use std::process::Command;

use common::{crate_dir, node, runtime_module};

/// Runs `tests/js/<script>` with the full runtime module and returns the JSON
/// line it prints.
fn run_script(script: &str) -> serde_json::Value {
    let (path, _) = runtime_module("full");
    let out = Command::new(node())
        .arg(crate_dir().join("tests/js").join(script))
        .arg(&path)
        .output()
        .expect("start node");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "{script} failed ({:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status
    );
    let line = stdout.lines().last().unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(line)
        .unwrap_or_else(|e| panic!("{script} printed no JSON result ({e}):\n{stdout}"));
    assert_eq!(v["ok"], true, "{v}");
    v
}

/// Instantiation, initialization, an idle tick, every VFS helper, the env
/// and clock imports, late and unknown completions, and memory growth.
#[test]
fn runtime_module_alone() {
    let v = run_script("runtime_alone.mjs");
    assert!(v["stats"]["now_ns"].as_u64().unwrap_or(0) > 0, "{v}");
}

/// The loader's HTTP import against a local server: whole, chunked, and SSE
/// bodies, abort, request and connect timeouts, and errors, observed through
/// the completion protocol.
#[test]
fn loader_http_import() {
    let v = run_script("http.mjs");
    assert!(v["chunked_completions"].as_u64().unwrap_or(0) >= 3, "{v}");
}

/// The loader's WebSocket imports against a local server
/// (`tests/js/ws_server.mjs`): messages in order, events queued before a
/// receive, headers, close handshakes and the close-code mapping, an abrupt
/// disconnect, timeouts, refused and invalid connections, cancel, release,
/// an injected constructor, and a host without `WebSocket`.
#[test]
fn loader_websocket_imports() {
    let v = run_script("ws.mjs");
    assert!(v["ws_open"].as_u64().unwrap_or(0) >= 10, "{v}");
}
