//! End-to-end WebAssembly corpus tests: runs the shared `baml_src` and
//! `native_baml_src` test suites (see `common/corpus_suites.rs`) plus
//! `baml.http` client & SSE primitive suites on the WebAssembly backend.
//!
//! Pipeline (mirrors `cranelift_e2e.rs`):
//! BAML source -> `ProjectDatabase` -> `.bmeta` + `.bcu` bytes -> `drop(db)`
//! -> `baml_mir_linker::link` + `optimize(Two)` -> `baml_wasm::compile_object`
//! -> `baml-lld -flavor wasm --gc-sections` against prebuilt `libbex2_wasm_runtime.a`
//! and `libstd_*.a` -> execute in Node via `loader.mjs` + `run-node.mjs` under
//! `BAML_GC_STRESS=1`.

#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use baml_bcu::mir::OptLevel;
use baml_cli::native_link;
use baml_cranelift::CompileRoots;
use baml_db::ProjectDatabase;
use baml_mir_linker::LinkedMirProgram;
use baml_tests::engine::TestDbExt;

#[path = "common/corpus_suites.rs"]
mod corpus_suites;
#[path = "common/e2e.rs"]
mod e2e;
#[path = "common/net_peer.rs"]
mod net_peer;
use e2e::{corpus_suite, decode_and_link, find_root_func, serialize_world_and_drop_db};

const LOADER_MJS: &str = include_str!("../../bex2_wasm/js/loader.mjs");
const RUN_NODE_MJS: &str = include_str!("../../bex2_wasm/js/run-node.mjs");

fn node_available() -> bool {
    Command::new("node")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[allow(clippy::disallowed_methods)]
fn resolve_wasm_runtime_lib() -> Option<std::path::PathBuf> {
    if let Ok(path) = native_link::resolve_wasm_runtime_lib(None) {
        return Some(path);
    }
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| manifest_dir.join("../../target"));
    let cand = target_dir.join("wasm32-unknown-unknown/wasm-runtime/libbex2_wasm_runtime.a");
    cand.is_file().then_some(cand)
}

#[allow(clippy::disallowed_methods)]
fn wasm_e2e_ready(name: &str) -> bool {
    let archives = resolve_wasm_runtime_lib().is_some();
    let node = node_available();
    if archives && node {
        return true;
    }
    assert!(
        std::env::var("BAML_WASM_E2E_REQUIRED").ok().as_deref() != Some("1"),
        "BAML_WASM_E2E_REQUIRED=1 but prerequisites are missing for {name} \
         (wasm_archives_present={archives}, node_available={node})"
    );
    eprintln!("skipping {name}: prebuilt wasm archives or node not available");
    false
}

/// The roots, pack mode and options that compile `program`'s root package into
/// a module that runs `entry_fn`.
fn wasm_entry(
    program: &LinkedMirProgram,
    entry_fn: &str,
    opt_level: OptLevel,
) -> (CompileRoots, baml_wasm::PackMode, baml_wasm::CompileOptions) {
    let roots = CompileRoots::root_package(program);
    let entry_fid = find_root_func(program, entry_fn);
    let func_index = u32::try_from(
        roots
            .funcs
            .iter()
            .position(|&f| f == entry_fid)
            .expect("entry function present in root package roots"),
    )
    .expect("func index fits u32");

    let pack_mode = baml_wasm::PackMode::Single {
        func_index,
        display_name: entry_fn.to_string(),
    };
    let wasm_opts = baml_wasm::CompileOptions {
        opt_level,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: true,
        preemption_polls: true,
        export_functions: false,
    };
    (roots, pack_mode, wasm_opts)
}

fn compile_link_and_run_wasm(
    suite_name: &str,
    program: &LinkedMirProgram,
    entry_fn: &str,
    envs: &[(&str, &str)],
) -> String {
    let (roots, pack_mode, wasm_opts) = wasm_entry(program, entry_fn, OptLevel::Two);
    let can_compile = baml_wasm::reaches_runtime_compile(program, &roots);
    let wasm_obj = if can_compile {
        baml_wasm::compile_object_with_image(
            program,
            &roots,
            Some(&pack_mode),
            &wasm_opts,
            Vec::new(),
        )
    } else {
        baml_wasm::compile_object(program, &roots, Some(&pack_mode), &wasm_opts)
    }
    .unwrap_or_else(|e| panic!("baml_wasm::compile_object failed for `{suite_name}`: {e}"));

    let runtime_lib = resolve_wasm_runtime_lib().expect("prebuilt wasm runtime archive");
    let std_libs = native_link::resolve_wasm_std_libs(
        wasm_obj.needed_rust_crates.iter().map(String::as_str),
        None,
        &runtime_lib,
    )
    .unwrap_or_else(|e| panic!("resolve wasm std libs failed for `{suite_name}`: {e:#}"));
    let compiler_wasm = if can_compile {
        Some(
            native_link::resolve_wasm_compiler()
                .map_err(|e| format!("{e:#}"))
                .or_else(|err| {
                    let cand = runtime_lib
                        .parent()
                        .unwrap_or_else(|| Path::new("."))
                        .join(native_link::WASM_COMPILER_FILENAME);
                    if cand.is_file() {
                        Ok(cand)
                    } else {
                        Err(format!("{err}; also missing {}", cand.display()))
                    }
                })
                .unwrap_or_else(|e| {
                    panic!("resolve wasm compiler sidecar failed for `{suite_name}`: {e}")
                }),
        )
    } else {
        None
    };

    let dir = tempfile::Builder::new()
        .prefix(&format!("baml-wasm-e2e-{suite_name}-"))
        .tempdir()
        .expect("tempdir");
    let wasm_path = dir.path().join("program.wasm");
    native_link::link_wasm_artifact(
        &wasm_obj,
        &runtime_lib,
        &std_libs,
        &native_link::ExtraLinkInputs::default(),
        &wasm_path,
        false,
        false,
        can_compile,
        &wasm_obj.rust_fn_symbols,
    )
    .unwrap_or_else(|e| panic!("wasm link failed for `{suite_name}`: {e:#}"));

    std::fs::write(dir.path().join("loader.mjs"), LOADER_MJS).expect("write loader.mjs");
    std::fs::write(dir.path().join("run-node.mjs"), RUN_NODE_MJS).expect("write run-node.mjs");
    let prog_json = serde_json::to_string(suite_name).expect("json progName");
    let entry_src = format!(
        "import * as fs from 'node:fs/promises';\n\
         import {{ runNodeCli }} from './run-node.mjs';\n\
         const bytes = await fs.readFile(new URL('./program.wasm', import.meta.url));\n\
         process.exitCode = await runNodeCli(bytes, {{ progName: {prog_json}, argv: process.argv.slice(2), cliMode: 'packed', outputFormat: 'text', supportsRuntimeCompile: {can_compile} }});\n"
    );
    let entry_mjs = dir.path().join("entry.mjs");
    std::fs::write(&entry_mjs, entry_src).expect("write entry.mjs");

    let mut cmd = Command::new("node");
    cmd.arg(&entry_mjs).env("BAML_GC_STRESS", "1");
    if let Some(ref compiler_path) = compiler_wasm {
        cmd.env("BAML_WASM_COMPILER", compiler_path);
    }
    for &(k, v) in envs {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("execute node wasm runner");
    assert!(
        output.status.success(),
        "WASM BAML suite `{suite_name}` failed (exit {:?}):\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// Runs a corpus suite from `crates/baml_tests/<root_dir>` on the WebAssembly
/// backend under `BAML_GC_STRESS=1` plus `envs`.
fn run_wasm_baml_test_suite_from_root(
    root_dir: &str,
    suite_name: &str,
    rel_files: &[&str],
    excludes: &[&str],
    envs: &[(&str, &str)],
) -> Option<String> {
    if !wasm_e2e_ready(suite_name) {
        return None;
    }
    let entry_fn = "__wasm_run_tests";
    let serialized = corpus_suite(root_dir, rel_files, excludes, entry_fn);
    let program = decode_and_link(&serialized, OptLevel::Two);
    Some(compile_link_and_run_wasm(
        suite_name, &program, entry_fn, envs,
    ))
}

/// Emits one `#[test]` per entry from [`corpus_suites::for_each_corpus_suite`].
macro_rules! emit_wasm_corpus_suites {
    ($(
        $test:ident:
            root = $root:literal,
            suite = $suite:literal,
            files = [$($file:literal),* $(,)?],
            excludes = [$($exclude:literal),* $(,)?],
            cranelift_excludes = [$($cl_exclude:literal),* $(,)?],
            wasm_excludes = [$($wasm_exclude:literal),* $(,)?],
            cranelift_envs = [$($env:expr),* $(,)?];
    )*) => {
        $(
            #[test]
            fn $test() {
                if let Some(summary) = run_wasm_baml_test_suite_from_root(
                    $root,
                    $suite,
                    &[$($file),*],
                    &[$($exclude,)* $($wasm_exclude),*],
                    &[],
                ) {
                    eprintln!("wasm {}: {summary}", $suite);
                }
            }
        )*
    };
}

corpus_suites::for_each_corpus_suite!(emit_wasm_corpus_suites);

// ============================================================================
// HTTP client & SSE primitive suites via loopback Rust fixture server
// ============================================================================

struct HttpLoopbackFixture {
    base_url: String,
    closed_addr: String,
    silent_addr: String,
    _silent_listener: TcpListener,
    stop: Arc<AtomicBool>,
    server_addr: String,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl HttpLoopbackFixture {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback HTTP fixture");
        let server_addr = listener.local_addr().expect("local_addr").to_string();
        let base_url = format!("http://{server_addr}");

        // Closed port for connection-refused tests.
        let closed_listener = TcpListener::bind("127.0.0.1:0").expect("bind closed port");
        let closed_addr = closed_listener
            .local_addr()
            .expect("closed addr")
            .to_string();
        drop(closed_listener);

        // Silent peer that accepts TCP handshakes in the kernel backlog without
        // ever reading or replying, triggering client request timeouts.
        let silent_listener = TcpListener::bind("127.0.0.1:0").expect("bind silent port");
        let silent_addr = silent_listener
            .local_addr()
            .expect("silent addr")
            .to_string();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stop_bg.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(stream) = stream {
                    std::thread::spawn(move || handle_http_conn(stream));
                }
            }
        });

        Self {
            base_url,
            closed_addr,
            silent_addr,
            _silent_listener: silent_listener,
            stop,
            server_addr,
            thread: Some(thread),
        }
    }

    fn envs(&self) -> [(&str, &str); 3] {
        [
            ("BAML_TEST_HTTP_BASE_URL", self.base_url.as_str()),
            ("BAML_TEST_HTTP_CLOSED_ADDR", self.closed_addr.as_str()),
            ("BAML_TEST_HTTP_SILENT_ADDR", self.silent_addr.as_str()),
        ]
    }
}

impl Drop for HttpLoopbackFixture {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(&self.server_addr);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn handle_http_conn(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 1024];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break pos;
                }
                if buf.len() > 64 * 1024 {
                    return;
                }
            }
        }
    };

    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let path = parts.next().unwrap_or("");

    let mut headers: HashMap<String, String> = HashMap::new();
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let body_start = header_end + 4;
    while buf.len() < body_start + content_len {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    let body = String::from_utf8_lossy(&buf[body_start..buf.len().min(body_start + content_len)])
        .into_owned();

    let (status, reason, content_type, resp_body): (u16, &str, &str, String) = match path {
        // http_server/http_client.baml routes
        "/data" => (200, "OK", "text/plain", "Hello from HTTP!".to_string()),
        "/test" => (201, "Created", "text/plain", "ok".to_string()),
        "/ok" | "/endpoint" => (200, "OK", "text/plain", String::new()),
        "/not-found" => (404, "Not Found", "text/plain", String::new()),
        "/once" | "/body" => (200, "OK", "text/plain", "body".to_string()),
        // streaming_sse_primitives/streaming_sse_primitives.baml routes
        "/sse/events" => (
            200,
            "OK",
            "text/event-stream",
            "event: message\ndata: hello\n\nevent: message\ndata: world\n\n".to_string(),
        ),
        "/sse/only-one" => (
            200,
            "OK",
            "text/event-stream",
            "event: message\ndata: only-one\n\n".to_string(),
        ),
        "/sse/hello" => (
            200,
            "OK",
            "text/event-stream",
            "event: message\ndata: hello\n\n".to_string(),
        ),
        "/sse/status/500" => (
            500,
            "Internal Server Error",
            "text/plain",
            "Internal Server Error".to_string(),
        ),
        "/sse/post-body" => {
            if method == "POST" && body == "my-request-body" {
                (200, "OK", "text/event-stream", "data: ok\n\n".to_string())
            } else {
                (404, "Not Found", "text/plain", String::new())
            }
        }
        "/sse/auth" => {
            if headers.get("authorization").map(String::as_str) == Some("Bearer test-token-123") {
                (
                    200,
                    "OK",
                    "text/event-stream",
                    "data: authed\n\n".to_string(),
                )
            } else {
                (404, "Not Found", "text/plain", String::new())
            }
        }
        "/sse/empty" => (200, "OK", "text/event-stream", String::new()),
        "/sse/fields" => (
            200,
            "OK",
            "text/event-stream",
            "id: 42\nevent: custom\ndata: payload\n\n".to_string(),
        ),
        "/sse/no-id" => (
            200,
            "OK",
            "text/event-stream",
            "data: no-id\n\n".to_string(),
        ),
        "/sse/status/403" => (403, "Forbidden", "text/plain", "Forbidden".to_string()),
        "/sse/large" => (
            200,
            "OK",
            "text/event-stream",
            format!("data: {}\n\n", "x".repeat(50_000)),
        ),
        _ => (404, "Not Found", "text/plain", "unknown route".to_string()),
    };

    let resp = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{resp_body}",
        resp_body.len()
    );
    let _ = stream.write_all(resp.as_bytes());
}

#[test]
fn e2e_baml_suite_http_client() {
    if !wasm_e2e_ready("http_client") {
        return;
    }
    let fixture = HttpLoopbackFixture::start();
    let summary = run_wasm_baml_test_suite_from_root(
        "baml_src",
        "http_client",
        &["http_server/http_client.baml"],
        &[
            // Web `fetch()` cannot separately measure TCP/TLS handshake time vs
            // response-header latency (see `std_http/src/fetch.rs`).
            "*::connect_timeout::*",
            // Connection-reuse tests bind a `baml.net.TcpListener` directly
            // (`HostUnavailable` on WASM) and test native reqwest pool keying.
            "*::connection_reuse::*",
            // These tests bind a `baml.http.Server` to see what the client sends.
            "*::redirects_and_headers::*",
        ],
        &fixture.envs(),
    )
    .expect("wasm ready");
    eprintln!("wasm http_client: {summary}");
}

#[test]
fn e2e_baml_suite_streaming_sse_primitives() {
    if !wasm_e2e_ready("streaming_sse_primitives") {
        return;
    }
    let fixture = HttpLoopbackFixture::start();
    let summary = run_wasm_baml_test_suite_from_root(
        "baml_src",
        "streaming_sse_primitives",
        &["streaming_sse_primitives/streaming_sse_primitives.baml"],
        &[],
        &fixture.envs(),
    )
    .expect("wasm ready");
    eprintln!("wasm streaming_sse_primitives: {summary}");
}

#[test]
fn e2e_wasm_http_server_apis_throw_host_unavailable() {
    if !wasm_e2e_ready("http_server_host_unavailable") {
        return;
    }
    let src = r#"
function check_server_bind() -> string {
    baml.http.Server.bind("127.0.0.1:0") catch_all (e) {
        let u: baml.panics.HostUnavailable => { return `${u.resource}:${u.message}`; },
        _ => { return "unexpected"; },
    };
    "no-panic"
}

function check_tls_config() -> string {
    let empty = "".to_utf8();
    baml.http.TlsConfig.new(empty, empty) catch_all (e) {
        let u: baml.panics.HostUnavailable => { return `${u.resource}:${u.message}`; },
        _ => { return "unexpected"; },
    };
    "no-panic"
}

function check_streaming_response() -> string {
    baml.http.Response.new_streaming(200, { }) catch_all (e) {
        let u: baml.panics.HostUnavailable => { return `${u.resource}:${u.message}`; },
        _ => { return "unexpected"; },
    };
    "no-panic"
}

function main_test() -> string {
    `${check_server_bind()}|${check_tls_config()}|${check_streaming_response()}`
}
"#;
    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/wasm-http-host-unavailable"));
        db.file("main.baml", src);
        serialize_world_and_drop_db(db, app)
    };
    let program = decode_and_link(&serialized, OptLevel::Two);
    let out = compile_link_and_run_wasm("http_server_host_unavailable", &program, "main_test", &[]);
    let parts: Vec<&str> = out.split('|').collect();
    assert_eq!(parts.len(), 3, "unexpected output: {out}");
    assert!(
        parts[0].starts_with("http:") && parts[0].contains("baml.http.Server"),
        "unexpected Server.bind error: {}",
        parts[0]
    );
    assert!(
        parts[1].starts_with("http:") && parts[1].contains("baml.http.TlsConfig"),
        "unexpected TlsConfig.new error: {}",
        parts[1]
    );
    assert!(
        parts[2].starts_with("http:") && parts[2].contains("baml.http.Response.new_streaming"),
        "unexpected Response.new_streaming error: {}",
        parts[2]
    );
}

/// A peer that sends more than the heap holds is an error to catch, not the
/// end of the program.
#[test]
fn e2e_wasm_oversized_payloads_are_catchable() {
    if !wasm_e2e_ready("oversized_payloads") {
        return;
    }
    let src = r#"
function http_body(addr: string) -> string {
    let resp = baml.http.fetch(`http://${addr}/big/70000000`);
    let size = resp.bytes().length();
    `read ${size}`
}

function ws_message(addr: string) -> string {
    let socket = baml.ws.connect(`ws://${addr}/ws/big/70000000`, { });
    match (socket.next()) {
        let text: string => `read ${text.length()}`,
        _ => "not text",
    }
}

function main_test() -> string {
    let addr = baml.env.get("PEER_ADDR") ?? "";
    let body = http_body(addr) catch (e) { let io: baml.errors.Io => io.message, _ => "other" };
    let message = ws_message(addr) catch (e) { let io: baml.errors.Io => io.message, _ => "other" };
    `${body}|${message}|still running`
}
"#;
    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/wasm-oversized-payloads"));
        db.file("main.baml", src);
        serialize_world_and_drop_db(db, app)
    };
    let program = decode_and_link(&serialized, OptLevel::Two);
    let addr = net_peer::NetPeer::start().addr.to_string();
    let out = compile_link_and_run_wasm(
        "oversized_payloads",
        &program,
        "main_test",
        &[("PEER_ADDR", &addr)],
    );
    let parts: Vec<&str> = out.split('|').collect();
    assert_eq!(parts.len(), 3, "unexpected output: {out}");
    assert!(parts[0].contains("fit in the heap"), "{out}");
    assert!(parts[1].contains("Message too long"), "{out}");
    assert_eq!(parts[2], "still running");
}

/// What a program sees of redirects, header text, close codes and failures is
/// what the native client shows it, although a host's `fetch` and `WebSocket`
/// carry the bytes.
#[test]
fn e2e_wasm_network_policy_matches_native() {
    if !wasm_e2e_ready("network_policy") {
        return;
    }
    let src = r#"
function http(method: string, url: string, body: string) -> string {
    let req = baml.http.Request.from_url(url).set_method(method).set_body(body);
    baml.http.send(req).text() catch (e) { let io: baml.errors.Io => "Io " + io.message, _ => "other" }
}

function header(url: string) -> string {
    let resp = baml.http.fetch(url);
    resp.headers["x-text"] ?? "none"
}

function ws(url: string, close: int?) -> string {
    let socket = baml.ws.connect(url, { });
    if (close == null) { socket.send("BOMab"); }
    if (close != null) { socket.close(close, "bye"); }
    match (socket.next()) {
        let text: string => `text ${text}`,
        let event: baml.ws.CloseEvent => `closed ${event.code}`,
        _ => "binary",
    }
}

function ws_or_error(url: string, close: int?) -> string {
    ws(url, close) catch (e) {
        let io: baml.errors.Io => "Io " + io.message,
        let bad: baml.errors.InvalidArgument => "InvalidArgument " + bad.message,
        _ => "other",
    }
}

function main_test() -> string {
    let addr = baml.env.get("PEER_ADDR") ?? "";
    let peer = `http://${addr}`;
    let results = [
        http("get", peer + "/lowercase", ""),
        http("POST", peer + "/a b", "body"),
        http("GET", peer + "/loop/10", ""),
        http("GET", peer + "/loop/11", ""),
        http("GET", peer + "/echo", "ignored?"),
        http("GET", `http://${baml.env.get("CLOSED_ADDR") ?? ""}/`, ""),
        header(peer + "/header") catch (_) { _ => "failed" },
        ws_or_error(`ws://${addr}/ws/length`, null),
        ws_or_error(`ws://${addr}/ws/quiet`, 1000),
        ws_or_error(`ws://${addr}/ws/quiet`, 3001),
        ws_or_error(`ws://${addr}/ws/quiet`, 1011),
        ws_or_error(`ws://${addr}/ws/refuse`, null),
    ];
    results.join("\n")
}
"#
    .replace("BOM", "\u{feff}");
    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/wasm-network-policy"));
        db.file("main.baml", &src);
        serialize_world_and_drop_db(db, app)
    };
    let program = decode_and_link(&serialized, OptLevel::Two);
    let addr = net_peer::NetPeer::start().addr.to_string();
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a port to close");
        listener.local_addr().expect("its address").to_string()
    };
    let out = compile_link_and_run_wasm(
        "network_policy",
        &program,
        "main_test",
        &[("PEER_ADDR", &addr), ("CLOSED_ADDR", &closed)],
    );
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), 12, "unexpected output: {out}");
    assert_eq!(lines[0], "GET /lowercase ");
    assert_eq!(lines[1], "POST /a%20b body");
    assert_eq!(lines[2], "GET /echo ");
    // The host cannot send these two, and says so instead of sending less.
    assert!(
        lines[3].starts_with("Io ") && lines[3].contains("redirect"),
        "{out}"
    );
    assert!(
        lines[4].starts_with("Io ") && lines[4].contains("body"),
        "{out}"
    );
    assert!(lines[5].contains("ECONNREFUSED"), "{out}");
    assert_eq!(lines[6], "héllo ✓");
    // U+FEFF is three bytes, and none may go missing.
    assert_eq!(lines[7], "text 5");
    assert_eq!(lines[8], "closed 1000");
    assert_eq!(lines[9], "closed 3001");
    assert!(
        lines[10].starts_with("InvalidArgument ") && lines[10].contains("1011"),
        "{out}"
    );
    assert!(lines[11].starts_with("Io "), "{out}");
}

#[test]
fn wasm_object_activates_full_embed_codec_for_interface_rule_json_hooks() {
    fn compiles_with_full_codec(name: &str, src: &str, entry: &str) -> bool {
        let serialized = {
            let mut db = ProjectDatabase::new();
            let app = db.workspace(Path::new(&format!("/wasm-codec-check-{name}")));
            db.file("main.baml", src);
            serialize_world_and_drop_db(db, app)
        };
        let program = decode_and_link(&serialized, OptLevel::Two);
        let (roots, pack_mode, wasm_opts) = wasm_entry(&program, entry, OptLevel::Two);
        let obj = baml_wasm::compile_object(&program, &roots, Some(&pack_mode), &wasm_opts)
            .unwrap_or_else(|e| panic!("compile_object failed for `{name}`: {e}"));
        let needle = b"baml_wasm_enable_full_embed_codec";
        obj.bytes.windows(needle.len()).any(|w| w == needle)
    }

    // 1. Plain class with no custom JSON/Display hooks stays on the lean codec.
    let plain = r#"
class Plain {
    x: int
}
function run(p: Plain) -> Plain {
    p
}
"#;
    assert!(
        !compiles_with_full_codec("plain", plain, "run"),
        "plain class should not activate full embed codec"
    );

    // 2. Generic class with custom FromJson (retained only as an interface rule)
    //    must activate the full embed codec.
    let generic_from_json = r#"
class GenericBox<T> {
    value: T,
}
implements<T> baml.FromJson for GenericBox<T> {
    function from_json(j: baml.json.json) -> GenericBox<T> throws baml.json.DecodeError {
        GenericBox<T> { value: baml.json.to<T>(j) }
    }
}
function decode_box(b: GenericBox<int>) -> int {
    b.value
}
"#;
    assert!(
        compiles_with_full_codec("generic_from_json", generic_from_json, "decode_box"),
        "generic-class FromJson interface rule must activate full embed codec"
    );

    // 3. Specialized ToJson on a generic instantiation (retained only as an
    //    interface rule) must activate the full embed codec.
    let specialized_to_json = r#"
class Wrap<T> {
    value: T,
}
implements baml.ToJson for Wrap<int> {
    function to_json(self) -> baml.json.json {
        self.value + 100
    }
}
function make_wrap() -> Wrap<int> {
    Wrap { value: 7 }
}
"#;
    assert!(
        compiles_with_full_codec("specialized_to_json", specialized_to_json, "make_wrap"),
        "specialized ToJson interface rule must activate full embed codec"
    );
}

#[test]
fn wasm_terminator_unreachable_imports_baml_rt_trap() {
    let src = r#"
//baml:trust_me_bro
function unreachable_leaf() -> int throws never {
    `
    bb0: {
        unreachable;
    }
    `
}

function run_unreachable() -> string throws never {
    let log: string[] = [];
    let outcome = {
        defer {
            log.push("defer_ran");
        }
        let _ = unreachable_leaf();
        "ok"
    } catch_all_panics (e) {
        baml.panics.Unreachable => `caught:${e.message}`,
        _ => "caught_other",
    };
    `${outcome}|${log.join(",")}`
}
"#;

    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/wasm-unreachable-check"));
        db.file("main.baml", src);
        serialize_world_and_drop_db(db, app)
    };
    let program = decode_and_link(&serialized, OptLevel::Zero);
    let (roots, pack_mode, wasm_opts) = wasm_entry(&program, "run_unreachable", OptLevel::Zero);
    let obj = baml_wasm::compile_object(&program, &roots, Some(&pack_mode), &wasm_opts)
        .expect("compile_object failed for wasm_terminator_unreachable_imports_baml_rt_trap");
    assert!(
        obj.bytes
            .windows(b"baml_rt_trap".len())
            .any(|w| w == b"baml_rt_trap"),
        "expected Wasm lowering of Terminator::Unreachable to import `baml_rt_trap`"
    );
}

/// BEP-104 multi-package runtime E2E on WebAssembly: mirrors
/// `cranelift_e2e::e2e_default_impls_multipackage`.
#[test]
fn e2e_default_impls_multipackage() {
    if !wasm_e2e_ready("e2e_default_impls_multipackage") {
        return;
    }
    let serialized = e2e::default_impls_multipackage();
    let program = decode_and_link(&serialized, OptLevel::Two);
    let stdout =
        compile_link_and_run_wasm("default_impls_multipackage", &program, "main_test", &[]);
    assert_eq!(
        stdout.trim(),
        "validate-default|lint-default|money-explicit:42|validate-default|money-explicit:42|true|validate-default|true|validate-default|validate-default|money-explicit:42|lint-default"
    );
}

/// Multi-package WASM parity test for BEP-105: cross-package `inline -> inline`
/// chains, private helper calls from exported `inline` functions, and `-O0` vs
/// `-O2` equivalence (regular helper stays pinned to `lib_a`; `inline` expands
/// to `app` even at `-O0`).
#[test]
fn e2e_inline_functions_multipackage_o0_vs_o2() {
    if !wasm_e2e_ready("e2e_inline_functions_multipackage_o0_vs_o2") {
        return;
    }
    let serialized = e2e::inline_functions_multipackage(false);
    let mut outputs = Vec::new();
    for (opt, suffix) in [(OptLevel::Zero, "o0"), (OptLevel::Two, "o2")] {
        let program = decode_and_link(&serialized, opt);
        let name = format!("inline_multipackage_{suffix}");
        let stdout = compile_link_and_run_wasm(&name, &program, "main_test", &[]);
        outputs.push(stdout.trim().to_owned());
    }
    assert_eq!(
        outputs[0], outputs[1],
        "-O0 and -O2 must produce identical output on WASM"
    );
    assert_eq!(
        outputs[0],
        "lib_a.baml:3:regular_origin@lib_a::HOP|app.baml:5|main_test@app"
    );
}

/// True 3-hop transitive WASM parity test (`app -> lib_b -> lib_a`) where `app`
/// does NOT directly depend on `lib_a`.
#[test]
fn e2e_inline_functions_three_hop_transitive_no_direct_dep() {
    if !wasm_e2e_ready("e2e_inline_functions_three_hop_transitive_no_direct_dep") {
        return;
    }
    let serialized = e2e::inline_functions_three_hop();
    let mut outputs = Vec::new();
    for (opt, suffix) in [(OptLevel::Zero, "o0"), (OptLevel::Two, "o2")] {
        let program = decode_and_link(&serialized, opt);
        let name = format!("inline_wasm_3hop_{suffix}");
        let stdout = compile_link_and_run_wasm(&name, &program, "main_test", &[]);
        outputs.push(stdout.trim().to_owned());
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[0], "TRANSITIVE@app.baml:4#main_test");
}
