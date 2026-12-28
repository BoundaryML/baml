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

use baml_bcu::{FuncId, FuncKey, mir::OptLevel};
use baml_cli::native_link;
use baml_compiler_diagnostics::Severity;
use baml_cranelift::CompileRoots;
use baml_db::{CheckedWorld, ProjectDatabase, ProjectDiagnostics, SerializedProgram};
use baml_mir_linker::LinkedMirProgram;
use baml_tests::engine::TestDbExt;

#[path = "common/corpus_suites.rs"]
mod corpus_suites;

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

fn serialize_world_and_drop_db(
    db: ProjectDatabase,
    app: baml_base::SourceRoot,
) -> SerializedProgram {
    let serialized = {
        let diagnostics = ProjectDiagnostics::collect(&db);
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        assert!(
            errors.is_empty(),
            "BAML fixture should have zero diagnostics:\n{errors:#?}"
        );
        CheckedWorld::check(&diagnostics, app)
            .expect("world checks clean")
            .serialize()
            .expect("serialize the world")
    };
    drop(db);
    serialized
}

fn find_root_func(program: &LinkedMirProgram, name: &str) -> FuncId {
    let pkg = program.package(program.root_package);
    for raw in pkg.func_range.clone() {
        let fid = FuncId::new(raw);
        let (_, lf) = program.func(fid);
        if let FuncKey::Free(wire) = &lf.key
            && wire.namespace().is_empty()
            && wire.name().as_str() == name
        {
            return fid;
        }
    }
    panic!("root function `{name}` not found");
}

fn compile_link_and_run_wasm(
    suite_name: &str,
    program: &LinkedMirProgram,
    entry_fn: &str,
    envs: &[(&str, &str)],
) -> String {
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
        opt_level: OptLevel::Two,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: true,
        preemption_polls: true,
        export_functions: false,
    };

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
    let baml_src_root = Path::new(env!("CARGO_MANIFEST_DIR")).join(root_dir);
    let excludes_literal: String = excludes
        .iter()
        .map(|pat| format!("{pat:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let driver = format!(
        r#"
function __wasm_run_tests() -> string {{
    let excludes: string[] = [{excludes_literal}];
    let report = testing.registry().run_filtered([], [], [], excludes, 1, 30000, [], [], "off", 1.0);
    let summary = "passed=" + report.passed.to_string()
        + " failed=" + report.failed.to_string()
        + " total=" + report.total.to_string();
    if (report.total == 0) {{
        throw ("NO TESTS DISCOVERED: " + summary);
    }}
    if (report.failed > 0) {{
        let details = "";
        for (let name in report.failed_names) {{
            details = details + "\nFAILED: " + name;
        }}
        for (let msg in report.messages) {{
            details = details + "\n" + msg;
        }}
        throw (summary + details);
    }}
    summary
}}
"#
    );

    let serialized = {
        let mut db = ProjectDatabase::new();
        let app = db.workspace(Path::new("/wasm-baml-suite"));
        for &rel in rel_files {
            let full = baml_src_root.join(rel);
            let content = std::fs::read_to_string(&full)
                .unwrap_or_else(|e| panic!("failed to read {}: {e}", full.display()));
            db.file(rel, &content);
        }
        db.file("__wasm_test_driver.baml", &driver);
        serialize_world_and_drop_db(db, app)
    };

    let program = serialized
        .decode_and_link(OptLevel::Two, false)
        .expect("MIR link succeeds");
    Some(compile_link_and_run_wasm(
        suite_name,
        &program,
        "__wasm_run_tests",
        envs,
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
    let program = serialized
        .decode_and_link(OptLevel::Two, false)
        .expect("MIR link succeeds");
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

#[test]
fn wasm_object_activates_full_embed_codec_for_interface_rule_json_hooks() {
    fn compiles_with_full_codec(name: &str, src: &str, entry: &str) -> bool {
        let serialized = {
            let mut db = ProjectDatabase::new();
            let app = db.workspace(Path::new(&format!("/wasm-codec-check-{name}")));
            db.file("main.baml", src);
            serialize_world_and_drop_db(db, app)
        };
        let program = serialized
            .decode_and_link(OptLevel::Two, false)
            .expect("MIR link succeeds");
        let roots = CompileRoots::root_package(&program);
        let entry_fid = find_root_func(&program, entry);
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
            display_name: entry.to_string(),
        };
        let wasm_opts = baml_wasm::CompileOptions {
            opt_level: OptLevel::Two,
            profile: baml_wasm::RuntimeProfile::Release,
            emit_names: true,
            preemption_polls: true,
            export_functions: false,
        };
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
    let program = serialized
        .decode_and_link(OptLevel::Zero, false)
        .expect("MIR link succeeds");
    let roots = CompileRoots::root_package(&program);
    let entry_fid = find_root_func(&program, "run_unreachable");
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
        display_name: "run_unreachable".to_string(),
    };
    let wasm_opts = baml_wasm::CompileOptions {
        opt_level: OptLevel::Zero,
        profile: baml_wasm::RuntimeProfile::Release,
        emit_names: true,
        preemption_polls: true,
        export_functions: false,
    };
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
    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();

    let add_pkg = |db: &mut ProjectDatabase,
                   name: &str,
                   kind: baml_base::SourceRootKind,
                   deps: Vec<(&str, baml_base::SourceRoot)>,
                   src: &str|
     -> baml_base::SourceRoot {
        let dir = std::path::PathBuf::from(format!("/bep104-wasm-e2e/{name}"));
        let root = db
            .add_source_root(
                baml_db::SourceRootSpec::new(&dir, kind)
                    .named(baml_base::Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| baml_base::Dependency {
                                name: baml_base::Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join("main.baml"), src)
            .expect("add_or_update_file_in");
        root
    };

    let validate = add_pkg(
        &mut db,
        "validate",
        baml_base::SourceRootKind::Dependency,
        vec![],
        r#"
class ValidationError { message: string }
interface Check {
    function check(self) -> ValidationError[] throws never;
}
default implements<T> Check for T {
    function check(self) -> ValidationError[] throws never {
        [ValidationError { message: "validate-default" }]
    }
}
function check_all<T>(v: T) -> ValidationError[] throws never {
    v.upcast<Check>().check()
}
"#,
    );

    let lint = add_pkg(
        &mut db,
        "lint",
        baml_base::SourceRootKind::Dependency,
        vec![],
        r#"
class Warning { text: string }
interface Check {
    function check(self) -> Warning[] throws never;
}
default implements<T> Check for T {
    function check(self) -> Warning[] throws never {
        [Warning { text: "lint-default" }]
    }
}
"#,
    );

    let audit = add_pkg(
        &mut db,
        "audit",
        baml_base::SourceRootKind::Dependency,
        vec![],
        r#"
interface MyCheck {
    function check(self) -> bool throws never;
}
"#,
    );

    let orders = add_pkg(
        &mut db,
        "orders",
        baml_base::SourceRootKind::Dependency,
        vec![("audit", audit)],
        r#"
class Order { id: string }
class CustomOrder {
    id: string,
    function check(self) -> bool throws never { self.id == "ok" }
}
class Invoice {
    id: string,
    implements audit.MyCheck {
        function check(self) -> bool throws never { self.id == "inv" }
    }
}
"#,
    );

    let billing = add_pkg(
        &mut db,
        "billing",
        baml_base::SourceRootKind::Dependency,
        vec![("validate", validate)],
        r#"
class Money {
    cents: int,
    implements validate.Check {
        function check(self) -> validate.ValidationError[] throws never {
            [validate.ValidationError { message: `money-explicit:${self.cents}` }]
        }
    }
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        baml_base::SourceRootKind::Workspace,
        vec![
            ("orders", orders),
            ("billing", billing),
            ("validate", validate),
            ("lint", lint),
            ("audit", audit),
        ],
        r#"
function erased_validate(u: unknown) -> string throws never {
    u.upcast<validate.Check>().check()[0].message
}
function erased_lint(u: unknown) -> string throws never {
    u.upcast<lint.Check>().check()[0].text
}
function main_test() -> string throws never {
    let order = orders.Order { id: "o1" };
    let money = billing.Money { cents: 42 };
    let custom = orders.CustomOrder { id: "ok" };
    let inv = orders.Invoice { id: "inv" };

    let r1 = order.upcast<validate.Check>().check()[0].message;
    let r2 = order.upcast<lint.Check>().check()[0].text;
    let r3 = money.upcast<validate.Check>().check()[0].message;
    let r4 = validate.check_all(order)[0].message;
    let r5 = validate.check_all(money)[0].message;
    let r6 = orders.CustomOrder.check(custom);
    let r7 = custom.upcast<validate.Check>().check()[0].message;
    let r8 = inv.upcast<audit.MyCheck>().check();
    let r9 = inv.upcast<validate.Check>().check()[0].message;
    let r10 = erased_validate(order);
    let r11 = erased_validate(money);
    let r12 = erased_lint(money);
    `${r1}|${r2}|${r3}|${r4}|${r5}|${r6}|${r7}|${r8}|${r9}|${r10}|${r11}|${r12}`
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let program = serialized
        .decode_and_link(OptLevel::Two, false)
        .expect("MIR link succeeds");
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
    use std::path::Path;

    let mut db = baml_db::ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let add_pkg = |db: &mut baml_db::ProjectDatabase,
                   name: &str,
                   kind: baml_base::SourceRootKind,
                   deps: Vec<(&str, baml_base::SourceRoot)>,
                   src: &str|
     -> baml_base::SourceRoot {
        let dir = Path::new("/bep105-wasm-pkgs").join(name);
        let root = db
            .add_source_root(
                baml_db::SourceRootSpec::new(&dir, kind)
                    .named(baml_base::Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| baml_base::Dependency {
                                name: baml_base::Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join(format!("{name}.baml")), src)
            .expect("add_or_update_file_in");
        root
    };

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        baml_base::SourceRootKind::Dependency,
        vec![],
        r#"
function regular_origin() -> (string, string, reflect.Package) throws never {
    (`${__FILE__}:${__LINE__}:${__FUNCTION__}`, __PACKAGE_NAME__, reflect.Package.current())
}

function lib_a_pkg() -> reflect.Package throws never {
    reflect.Package.current()
}

function _format_site(tag: string, file: string, line: int, func: string, pkg_name: string, pkg: reflect.Package) -> (string, string, reflect.Package) throws never {
    (`${tag}|${file}:${line}|${func}`, pkg_name, pkg)
}

inline function leaf_site(tag: string) -> (string, string, reflect.Package) throws never {
    _format_site(tag, __FILE__, __LINE__, __FUNCTION__, __PACKAGE_NAME__, reflect.Package.current())
}
"#,
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        baml_base::SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        r#"
inline function mid_site(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_site(tag)
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        baml_base::SourceRootKind::Workspace,
        vec![("lib_a", lib_a), ("lib_b", lib_b)],
        r#"
function main_test() -> string throws never {
    let reg = lib_a.regular_origin();
    let expected_inline_line = __LINE__ + 1;
    let inl = lib_b.mid_site("HOP");
    let expected_inl = `HOP|app.baml:${expected_inline_line}|main_test`;
    assert.equal(inl.0, expected_inl);
    assert.equal(inl.1, "app");
    assert.equal(inl.1, __PACKAGE_NAME__);
    assert.equal(inl.2, reflect.Package.current());
    assert.equal(reg.0, "lib_a.baml:3:regular_origin");
    assert.equal(reg.1, "lib_a");
    assert.equal(reg.2, lib_a.lib_a_pkg());
    assert.is_true(reg.2 != reflect.Package.current());
    `${reg.0}@${reg.1}::${inl.0}@${inl.1}`
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let mut outputs = Vec::new();
    for (opt, suffix) in [(OptLevel::Zero, "o0"), (OptLevel::Two, "o2")] {
        let program = serialized
            .decode_and_link(opt, false)
            .expect("MIR link succeeds");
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
    use std::path::Path;

    let mut db = baml_db::ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let add_pkg = |db: &mut baml_db::ProjectDatabase,
                   name: &str,
                   kind: baml_base::SourceRootKind,
                   deps: Vec<(&str, baml_base::SourceRoot)>,
                   src: &str|
     -> baml_base::SourceRoot {
        let dir = Path::new("/bep105-wasm-3hop").join(name);
        let root = db
            .add_source_root(
                baml_db::SourceRootSpec::new(&dir, kind)
                    .named(baml_base::Name::new(name))
                    .depending_on(
                        deps.into_iter()
                            .map(|(n, r)| baml_base::Dependency {
                                name: baml_base::Name::new(n),
                                root: r,
                            })
                            .collect(),
                    ),
            )
            .expect("add_source_root");
        db.add_or_update_file_in(root, &dir.join(format!("{name}.baml")), src)
            .expect("add_or_update_file_in");
        root
    };

    let lib_a = add_pkg(
        &mut db,
        "lib_a",
        baml_base::SourceRootKind::Dependency,
        vec![],
        r#"
function _priv_tag(tag: string, file: string, line: int, func: string) -> string throws never {
    `${tag}@${file}:${line}#${func}`
}

inline function leaf_tag(tag: string) -> (string, string, reflect.Package) throws never {
    (_priv_tag(tag, __FILE__, __LINE__, __FUNCTION__), __PACKAGE_NAME__, reflect.Package.current())
}
"#,
    );

    let lib_b = add_pkg(
        &mut db,
        "lib_b",
        baml_base::SourceRootKind::Dependency,
        vec![("lib_a", lib_a)],
        r#"
inline function mid_tag(tag: string) -> (string, string, reflect.Package) throws never {
    lib_a.leaf_tag(tag)
}
"#,
    );

    let app = add_pkg(
        &mut db,
        "app",
        baml_base::SourceRootKind::Workspace,
        vec![("lib_b", lib_b)],
        r#"
function main_test() -> string throws never {
    let expected_line = __LINE__ + 1;
    let res = lib_b.mid_tag("TRANSITIVE");
    assert.equal(res.0, `TRANSITIVE@app.baml:${expected_line}#main_test`);
    assert.equal(res.1, "app");
    assert.equal(res.2, reflect.Package.current());
    res.0
}
"#,
    );

    let serialized = serialize_world_and_drop_db(db, app);
    let mut outputs = Vec::new();
    for (opt, suffix) in [(OptLevel::Zero, "o0"), (OptLevel::Two, "o2")] {
        let program = serialized
            .decode_and_link(opt, false)
            .expect("MIR link succeeds");
        let name = format!("inline_wasm_3hop_{suffix}");
        let stdout = compile_link_and_run_wasm(&name, &program, "main_test", &[]);
        outputs.push(stdout.trim().to_owned());
    }
    assert_eq!(outputs[0], outputs[1]);
    assert_eq!(outputs[0], "TRANSITIVE@app.baml:4#main_test");
}
