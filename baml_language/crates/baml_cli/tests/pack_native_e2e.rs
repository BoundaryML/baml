//! End-to-end tests for `baml pack --native` (Cranelift AOT compilation +
//! static linking against `libbex2_runtime.a` / `bex2_runtime.lib`).

mod common;

#[path = "common/native.rs"]
mod native;

use std::{
    fs,
    io::ErrorKind,
    path::Path,
    process::{Command, Output},
    thread,
    time::Duration,
};

use native::{baml_cli_cmd, ensure_native_built, runtime_lib_filename};

fn run_native_binary(bin: &Path, args: &[&str]) -> Output {
    Command::new(bin)
        .args(args)
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("spawn native packed binary")
}

// ============================================================================
// 1. Single-entry project: --flag, defaults, --json-args (sibling discovery)
// ============================================================================

#[test]
fn pack_native_single_entry_project_flags_defaults_and_json_args() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(name: string, times: int = 2, excited: bool = false) -> string throws never {
    let suffix = if (excited) { "!" } else { "." };
    `${name}x${times}${suffix}`
}
"#,
    );

    let out_bin = project.path().join("greeter");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native");

    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );
    assert!(out_bin.is_file(), "native binary was not created");

    // 1a. Defaults (`times = 2`, `excited = false`).
    let out = run_native_binary(&out_bin, &["--name", "Ada"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Adax2.");

    // 1b. Explicit flags (`--times`, boolean `--excited`).
    let out = run_native_binary(&out_bin, &["--name", "Grace", "--times", "4", "--excited"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Gracex4!");

    // 1c. `--json-args`.
    let out = run_native_binary(
        &out_bin,
        &["--json-args", r#"{"name":"Lin","times":3,"excited":true}"#],
    );
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Linx3!");
}

#[test]
fn pack_native_parameterless_main_owns_argv() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"function main() -> string {
    let args = baml.sys.argv();
    args.slice(1, args.length()).join("|")
}"#,
    );
    let bin = project.path().join("args");
    let pack = baml_cli_cmd(&built.baml_cli, &["build", "main", "--native"])
        .current_dir(project.path())
        .arg("-o")
        .arg(&bin)
        .output()
        .unwrap();
    assert!(pack.status.success(), "{pack:?}");

    for args in [
        &["--regexp", "two words", "file.txt"][..],
        &["--help"],
        &["-h"],
        &["--json-args", "not JSON"],
    ] {
        let out = run_native_binary(&bin, args);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(
            String::from_utf8(out.stdout).unwrap().trim_end(),
            args.join("|")
        );
    }
}

// ============================================================================
// 2. Standalone `--file` mode + explicit `--runtime-lib`
// ============================================================================

#[test]
fn pack_native_standalone_file_with_explicit_runtime_lib() {
    let built = ensure_native_built();
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("script.baml");
    fs::write(
        &script,
        r#"
function greet(who: string = "world") -> string throws never {
    `hello, ${who}`
}
"#,
    )
    .unwrap();

    // Copy the static runtime into a separate temp path to verify explicit
    // `--runtime-lib` works independently of sibling auto-discovery.
    let copied_lib = tmp.path().join(runtime_lib_filename());
    fs::copy(&built.runtime_lib, &copied_lib).unwrap();

    let out_bin = tmp.path().join("greet_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "--file",
            script.to_str().unwrap(),
            "--native",
            "--runtime-lib",
            copied_lib.to_str().unwrap(),
            "greet",
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --file --native");

    assert!(
        pack_out.status.success(),
        "baml pack --file --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let out_default = run_native_binary(&out_bin, &[]);
    assert!(
        out_default.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_default.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_default.stdout).trim(),
        "hello, world"
    );

    let out_custom = run_native_binary(&out_bin, &["--who", "cranelift"]);
    assert!(
        out_custom.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out_custom.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out_custom.stdout).trim(),
        "hello, cranelift"
    );
}

// ============================================================================
// 3. Multi-subcommand mode (`-f add -f mul` + `--help`)
// ============================================================================

#[test]
fn pack_native_multi_subcommand_mode() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function add(a: int, b: int) -> int throws never {
    a + b
}

function mul(a: int, b: int) -> int throws never {
    a * b
}

function echo() -> string {
    let args = baml.sys.argv();
    args.slice(1, args.length()).join("|")
}
"#,
    );

    let out_bin = project.path().join("calc");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-f",
            "add",
            "-f",
            "mul",
            "-f",
            "echo",
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native -f add -f mul");

    assert!(
        pack_out.status.success(),
        "pack failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let add_out = run_native_binary(&out_bin, &["add", "--a", "3", "--b", "4"]);
    assert!(
        add_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&add_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&add_out.stdout).trim(), "7");

    let mul_out = run_native_binary(&out_bin, &["mul", "--a", "6", "--b", "7"]);
    assert!(
        mul_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&mul_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&mul_out.stdout).trim(), "42");

    let echo = run_native_binary(&out_bin, &["echo", "--help"]);
    assert!(echo.status.success(), "{echo:?}");
    assert_eq!(String::from_utf8_lossy(&echo.stdout).trim(), "echo|--help");

    let help_out = run_native_binary(&out_bin, &["--help"]);
    assert!(
        help_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&help_out.stderr)
    );
    let help_text = String::from_utf8_lossy(&help_out.stdout);
    assert!(
        help_text.contains("add"),
        "help missing `add`:\n{help_text}"
    );
    assert!(
        help_text.contains("mul"),
        "help missing `mul`:\n{help_text}"
    );
}

// ============================================================================
// 4. Complex class with `implements baml.FromJson` + JSON output
// ============================================================================

#[test]
fn pack_native_class_with_custom_from_json_and_json_output() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
class Temp {
    celsius: float,

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            let raw = baml.json.field(j, "c");
            let c = baml.json.to<float>(raw);
            Temp { celsius: c + 100.0 }
        }
    }
}

class Report {
    label: string,
    adjusted_celsius: float,
}

function summarize(t: Temp, label: string = "sensor") -> Report throws never {
    Report {
        label: label,
        adjusted_celsius: t.celsius,
    }
}
"#,
    );

    let out_bin = project.path().join("report");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "summarize",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native for FromJson class");

    assert!(
        pack_out.status.success(),
        "pack failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let out = run_native_binary(&out_bin, &["--t", r#"{"c":25.5}"#, "--label", "boiler"]);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("stdout should be valid JSON");
    assert_eq!(
        parsed,
        serde_json::json!({
            "label": "boiler",
            "adjusted_celsius": 125.5,
        })
    );
}

// ============================================================================
// 5. Zero-Tokio gate: pure compute + spawn/await/sleep links ZERO Tokio symbols
// ============================================================================

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn pack_native_pure_compute_and_sleep_have_zero_tokio_symbols() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main() -> int throws never {
    let f1 = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
        20
    };
    let f2 = spawn {
        baml.sys.sleep(baml.time.Duration.from_milliseconds(10));
        22
    };
    (await f1) + (await f2)
}
"#,
    );

    let out_bin = project.path().join("no_tokio_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let run_out = Command::new(&out_bin)
        .env("BAML_WORKERS", "2")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run pure compute + sleep binary");
    assert!(
        run_out.status.success(),
        "binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "42");

    let nm_out = Command::new("nm")
        .arg(&out_bin)
        .output()
        .expect("run nm on packed binary");
    assert!(nm_out.status.success(), "nm failed");
    let symbols = String::from_utf8_lossy(&nm_out.stdout);
    for forbidden in [
        "tokio",
        "reqwest",
        "rustls",
        "hyper",
        "bex2_io",
        "bex2_io_core",
    ] {
        let matches: Vec<&str> = symbols
            .lines()
            .filter(|line| line.to_ascii_lowercase().contains(forbidden))
            .take(5)
            .collect();
        assert!(
            matches.is_empty(),
            "pure compute/spawn/sleep binary must NOT link `{forbidden}` symbols, found:\n{}",
            matches.join("\n")
        );
    }

    let size_bytes = fs::metadata(&out_bin).unwrap().len();
    assert!(
        size_bytes < 10 * 1024 * 1024,
        "pure compute/sleep binary unexpectedly bloated: {size_bytes} bytes"
    );
}

// ============================================================================
// 6. Async I/O E2E: concurrent fs + loopback HTTP + TCP + cancellation + GC stress
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn pack_native_async_io_fs_http_tcp_cancellation_and_gc_stress() {
    use std::{
        io::{Read, Write as _},
        net::TcpListener,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
    };

    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    let io_dir = project.path().join("io_scratch");
    fs::create_dir_all(&io_dir).unwrap();

    // 1. In-process localhost HTTP server supporting `/item/<id>` (5 KiB payload) and `/slow`.
    let http_listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost HTTP");
    let http_port = http_listener.local_addr().unwrap().port();
    let stop_servers = Arc::new(AtomicBool::new(false));
    let stop_http = Arc::clone(&stop_servers);
    http_listener.set_nonblocking(true).unwrap();

    let http_thread = thread::spawn(move || {
        while !stop_http.load(Ordering::Acquire) {
            match http_listener.accept() {
                Ok((mut stream, _)) => {
                    let stop_conn = Arc::clone(&stop_http);
                    thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut req_buf = [0u8; 4096];
                        let n = stream.read(&mut req_buf).unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req_buf[..n]);
                        let path = req_str
                            .lines()
                            .next()
                            .and_then(|l| l.split_whitespace().nth(1))
                            .unwrap_or("/");
                        if path == "/slow" {
                            // Hold connection open so BAML cancellation interrupts the in-flight fetch!
                            for _ in 0..100 {
                                if stop_conn.load(Ordering::Acquire) {
                                    break;
                                }
                                thread::sleep(Duration::from_millis(50));
                            }
                            return;
                        }
                        let body = format!("http-ok:{path}:{}", "x".repeat(5000));
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.flush();
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    // 2. In-process localhost TCP echo server.
    let tcp_listener = TcpListener::bind("127.0.0.1:0").expect("bind localhost TCP");
    let tcp_port = tcp_listener.local_addr().unwrap().port();
    let stop_tcp = Arc::clone(&stop_servers);
    tcp_listener.set_nonblocking(true).unwrap();

    let tcp_thread = thread::spawn(move || {
        while !stop_tcp.load(Ordering::Acquire) {
            match tcp_listener.accept() {
                Ok((mut stream, _)) => {
                    thread::spawn(move || {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf = [0u8; 1024];
                        if let Ok(n) = stream.read(&mut buf)
                            && n > 0
                        {
                            let mut reply = b"echo:".to_vec();
                            reply.extend_from_slice(&buf[..n]);
                            let _ = stream.write_all(&reply);
                            let _ = stream.flush();
                        }
                    });
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    common::write_project(
        project.path(),
        r#"
function fetch_one(url: string) -> int throws baml.errors.Io | baml.errors.Timeout {
    let resp = baml.http.fetch(url);
    let ok = resp.ok();
    let status = resp.status_code;
    let body = resp.text();
    if (ok && status == 200) {
        body.length()
    } else {
        -1
    }
}

function tcp_roundtrip(addr: string) -> string throws baml.errors.Io | baml.errors.Timeout | baml.errors.InvalidArgument {
    let conn = baml.net.TcpStream.connect(addr);
    let written = conn.upcast<baml.io.Write>().write("ping-bex2");
    let chunk = conn.upcast<baml.io.Read>().read(1024);
    conn.close();
    let text = match (chunk) {
        let b: uint8array => string.from_utf8(b),
        null => "",
    };
    `${written}:${text}`
}

function fs_roundtrip(dir: string) -> string throws baml.errors.Io | baml.errors.ParseError | baml.errors.InvalidArgument {
    let path = `${dir}/data.txt`;
    let big = "";
    let i = 0;
    while (i < 600) {
        big = big + "0123456789";
        i += 1;
    }
    let n = baml.fs.write(path, big);
    let exists1 = baml.fs.exists(path);
    let read_back = baml.fs.read(path);
    let fh = baml.fs.open(path, "r");
    let via_handle = fh.text();
    fh.close();
    baml.fs.remove(path);
    let exists2 = baml.fs.exists(path);
    `${n}|${exists1}|${read_back == big}|${via_handle == big}|${exists2}`
}

function cancel_slow_http(slow_url: string) -> bool throws never {
    let f = spawn {
        baml.http.fetch(slow_url).text()
    };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(40));
    let cancelled = f.cancel();
    let saw_cancel = (await f) catch_all (e) {
        baml.panics.Cancelled => "cancelled",
        _ => "other",
    };
    cancelled && saw_cancel == "cancelled"
}

function main(dir: string, http_port: int, tcp_port: int) -> string throws baml.errors.Io | baml.errors.Timeout | baml.errors.ParseError | baml.errors.InvalidArgument {
    let base = `http://127.0.0.1:${http_port}`;
    let f_fs = spawn { fs_roundtrip(dir) };
    let f_h1 = spawn { fetch_one(`${base}/item/1`) };
    let f_h2 = spawn { fetch_one(`${base}/item/2`) };
    let f_h3 = spawn { fetch_one(`${base}/item/3`) };
    let f_tcp = spawn { tcp_roundtrip(`127.0.0.1:${tcp_port}`) };
    let f_cancel = spawn { cancel_slow_http(`${base}/slow`) };

    let fs_res = await f_fs;
    let h1 = await f_h1;
    let h2 = await f_h2;
    let h3 = await f_h3;
    let tcp_res = await f_tcp;
    let cancel_ok = await f_cancel;

    `${fs_res}::${h1 == h2 && h2 == h3 && h1 > 5000}::${tcp_res}::${cancel_ok}`
}
"#,
    );

    let out_bin = project.path().join("async_io_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native for async I/O");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let http_port_s = http_port.to_string();
    let tcp_port_s = tcp_port.to_string();
    let dir_s = io_dir.to_str().unwrap();

    // 1. Normal multi-worker run.
    let run_normal = Command::new(&out_bin)
        .args([
            "--dir",
            dir_s,
            "--http_port",
            &http_port_s,
            "--tcp_port",
            &tcp_port_s,
        ])
        .env("BAML_WORKERS", "4")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run async I/O packed binary");
    assert!(
        run_normal.status.success(),
        "async I/O binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_normal.stdout),
        String::from_utf8_lossy(&run_normal.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&run_normal.stdout).trim(),
        "6000|true|true|true|false::true::9:echo:ping-bex2::true"
    );

    // 2. Same packed binary under `BAML_GC_STRESS=1`!
    let run_gc = Command::new(&out_bin)
        .args([
            "--dir",
            dir_s,
            "--http_port",
            &http_port_s,
            "--tcp_port",
            &tcp_port_s,
        ])
        .env("BAML_WORKERS", "4")
        .env("BAML_GC_STRESS", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run async I/O packed binary with GC stress");
    assert!(
        run_gc.status.success(),
        "async I/O binary failed under BAML_GC_STRESS=1:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_gc.stdout),
        String::from_utf8_lossy(&run_gc.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&run_gc.stdout).trim(),
        "6000|true|true|true|false::true::9:echo:ping-bex2::true"
    );

    stop_servers.store(true, Ordering::Release);
    let _ = http_thread.join();
    let _ = tcp_thread.join();
}

// ============================================================================
// 7. Per-capability symbol isolation: `baml.fs`-only binary excludes HTTP/WS/TLS
// ============================================================================

#[cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
#[test]
fn pack_native_fs_only_links_std_fs_without_http_or_ws() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    let probe_file = project.path().join("exists_probe.txt");
    fs::write(&probe_file, b"ok").unwrap();

    common::write_project(
        project.path(),
        r#"
function main(path: string) -> bool throws baml.errors.Io {
    baml.fs.exists(path)
}
"#,
    );

    let out_bin = project.path().join("fs_only_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native for fs-only binary");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let run_exists = run_native_binary(&out_bin, &["--path", probe_file.to_str().unwrap()]);
    assert!(
        run_exists.status.success(),
        "fs-only binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_exists.stdout),
        String::from_utf8_lossy(&run_exists.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&run_exists.stdout).trim(), "true");

    let missing_file = project.path().join("does_not_exist.txt");
    let run_missing = run_native_binary(&out_bin, &["--path", missing_file.to_str().unwrap()]);
    assert!(run_missing.status.success());
    assert_eq!(String::from_utf8_lossy(&run_missing.stdout).trim(), "false");

    let nm_out = Command::new("nm")
        .arg(&out_bin)
        .output()
        .expect("run nm on fs-only binary");
    assert!(nm_out.status.success(), "nm failed");
    let symbols = String::from_utf8_lossy(&nm_out.stdout);
    let symbols_lower = symbols.to_ascii_lowercase();

    // `std_fs` + `bex2_io_core` must be linked.
    assert!(
        symbols_lower.contains("std_fs") || symbols_lower.contains("bex2_io_core"),
        "expected `std_fs` or `bex2_io_core` symbols in fs-only binary"
    );

    // HTTP / TLS / WebSocket crates must NOT be linked into a `baml.fs`-only binary.
    for forbidden in [
        "reqwest",
        "rustls",
        "tokio_tungstenite",
        "hyper",
        "std_http",
        "std_ws",
    ] {
        let matches: Vec<&str> = symbols
            .lines()
            .filter(|line| line.to_ascii_lowercase().contains(forbidden))
            .take(5)
            .collect();
        assert!(
            matches.is_empty(),
            "fs-only binary must NOT link `{forbidden}` symbols, found:\n{}",
            matches.join("\n")
        );
    }
}

// ============================================================================
// 8. BigInt JSON serialization & `class Timing { millis: bigint }` return
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn pack_native_bigint_json_and_timing_class() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
class Timing {
    millis: bigint,
    zero: bigint,
    neg: bigint,
    huge_pos: bigint,
    huge_neg: bigint,
    stringified_huge_pos: string,
    stringified_huge_neg: string,
    stringified_zero: string,
    decoded_ok: bool,
}

function measure() -> Timing throws baml.json.SerializationError | baml.json.ParseError | baml.json.DecodeError {
    let start = baml.time.Instant.now();
    let elapsed_ms = start.elapsed().to_milliseconds();

    let zero = 0n;
    let neg = -42n;
    let huge_pos = 123456789012345678901234567890n;
    let huge_neg = -99999999999999999999999999999n;

    let s_pos = baml.json.stringify(huge_pos);
    let s_neg = baml.json.stringify(huge_neg);
    let s_zero = baml.json.stringify(zero);

    let d_pos = baml.json.decode<bigint>(s_pos);
    let d_neg = baml.json.decode<bigint>(s_neg);
    let d_zero = baml.json.decode<bigint>(s_zero);

    Timing {
        millis: elapsed_ms,
        zero: zero,
        neg: neg,
        huge_pos: huge_pos,
        huge_neg: huge_neg,
        stringified_huge_pos: s_pos,
        stringified_huge_neg: s_neg,
        stringified_zero: s_zero,
        decoded_ok: d_pos == huge_pos && d_neg == huge_neg && d_zero == zero,
    }
}

function echo_bigint(n: bigint) -> bigint throws never {
    n
}
"#,
    );

    let out_bin = project.path().join("bigint_json_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-f",
            "measure",
            "-f",
            "echo_bigint",
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native for bigint JSON test");

    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    // 9a. `measure` returns `Timing` containing `elapsed().to_milliseconds()` and huge bigints.
    let out = run_native_binary(&out_bin, &["measure"]);
    assert!(
        out.status.success(),
        "measure failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    let raw_json = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Verify exact unquoted arbitrary-precision JSON integers appear verbatim in stdout!
    assert!(
        raw_json.contains(r#""zero":0,"#),
        "expected unquoted `\"zero\":0` in stdout: {raw_json}"
    );
    assert!(
        raw_json.contains(r#""neg":-42,"#),
        "expected unquoted `\"neg\":-42` in stdout: {raw_json}"
    );
    assert!(
        raw_json.contains(r#""huge_pos":123456789012345678901234567890,"#),
        "expected exact unquoted huge_pos in stdout: {raw_json}"
    );
    assert!(
        raw_json.contains(r#""huge_neg":-99999999999999999999999999999,"#),
        "expected exact unquoted huge_neg in stdout: {raw_json}"
    );
    let parsed: serde_json::Value =
        serde_json::from_str(&raw_json).expect("measure stdout should be valid JSON");
    assert!(
        parsed["millis"].is_number(),
        "expected `millis` to be a JSON number: {raw_json}"
    );
    assert_eq!(
        parsed["stringified_huge_pos"],
        "123456789012345678901234567890"
    );
    assert_eq!(
        parsed["stringified_huge_neg"],
        "-99999999999999999999999999999"
    );
    assert_eq!(parsed["stringified_zero"], "0");
    assert_eq!(parsed["decoded_ok"], true);

    // 9b. `echo_bigint` accepts a huge bigint CLI arg and outputs the exact unquoted integer.
    let echo_out = run_native_binary(
        &out_bin,
        &["echo_bigint", "--n", "123456789012345678901234567890"],
    );
    assert!(
        echo_out.status.success(),
        "echo_bigint failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&echo_out.stdout),
        String::from_utf8_lossy(&echo_out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&echo_out.stdout).trim(),
        "123456789012345678901234567890"
    );
}

#[test]
fn pack_native_excludes_tests_and_reports_no_span_when_disabled() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(check_span: bool = false) -> int {
    if (check_span) {
        assert.is_true(trace.current_span_id() == null);
    }
    42
}

test "a packed executable never runs tests" {
    assert.is_true(false);
}
"#,
    );

    let out_bin = project.path().join("exclude_tests_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("build a native entry point in a package containing tests");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    let ok_out = run_native_binary(&out_bin, &[]);
    assert!(
        ok_out.status.success(),
        "binary failed on default path:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&ok_out.stdout).trim(), "42");

    let span_out = run_native_binary(&out_bin, &["--check_span"]);
    assert!(span_out.status.success(), "{span_out:?}");
    assert_eq!(String::from_utf8_lossy(&span_out.stdout).trim(), "42");
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_baml_url_suite_and_tree_shaking() {
    let built = ensure_native_built();

    // 1. Smoke-test `baml test --native` with `baml.url` end-to-end (full API matrix lives in `cranelift_e2e.rs`).
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
test "url_smoke" {
    let api = baml.url.parse("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html")
        .join("../v2/items")
        .append_query_pair("tag", "a&b");
    assert.equal(api.as_str(), "https://example.com/docs/v2/items?tag=a%26b");
    assert.equal(baml.json.decode<baml.url.Url>(baml.json.stringify(api)), api);
    assert.equal(baml.http.Request.from_url(api).url, api.as_str());
}
"#,
    );

    let test_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            project.path().to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml test --native for baml.url");
    assert!(
        test_out.status.success(),
        "baml test --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&test_out.stdout),
        String::from_utf8_lossy(&test_out.stderr),
    );
    let stdout = String::from_utf8_lossy(&test_out.stdout);
    assert!(stdout.contains("PASS root::url_smoke"), "{stdout}");

    // 2. Verify a plain-string `baml.http.Request.from_url` packed binary does NOT link `std_url`.
    let plain_proj = tempfile::tempdir().unwrap();
    common::write_project(
        plain_proj.path(),
        r#"
function main() -> string throws never {
    let req = baml.http.Request.from_url("https://example.com/plain");
    req.url
}
"#,
    );
    let out_bin = plain_proj.path().join("plain_http_req");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            plain_proj.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("pack plain-string http caller");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );
    let run_out = run_native_binary(&out_bin, &[]);
    assert!(run_out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "https://example.com/plain"
    );
    let nm_out = Command::new("nm")
        .arg(&out_bin)
        .output()
        .expect("run nm on plain-http binary");
    assert!(nm_out.status.success());
    let symbols = String::from_utf8_lossy(&nm_out.stdout);
    let std_url_syms: Vec<&str> = symbols
        .lines()
        .filter(|line| line.to_ascii_lowercase().contains("std_url"))
        .take(5)
        .collect();
    assert!(
        std_url_syms.is_empty(),
        "plain-string baml.http caller must NOT link std_url, found:\n{}",
        std_url_syms.join("\n")
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn pack_native_reflect_package_compile_e2e() {
    let built = ensure_native_built();

    // 1. Dynamic binary calling `reflect.Package.compile` with mounted static root package.
    let dyn_proj = tempfile::tempdir().unwrap();
    common::write_project(
        dyn_proj.path(),
        r#"
class HostPoint {
    x int
    y int
}

function main() -> int {
    let host_pkg = reflect.Package.root();
    let dyn_pkg = reflect.Package.compile(
        {
            "main.baml": "const OFFSET = 3;\nfunction sum_point(p: host.HostPoint) -> int { p.x + p.y + OFFSET }",
        },
        packages = { "host": host_pkg },
    );
    let f = dyn_pkg.get_function<(HostPoint) -> int>("root.sum_point");
    f(HostPoint { x: 19, y: 20 })
}
"#,
    );
    let dyn_bin = dyn_proj.path().join("dyn_compile");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "main",
            "--native",
            "--project-dir",
            dyn_proj.path().to_str().unwrap(),
            "-o",
            dyn_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("pack native binary calling reflect.Package.compile");
    assert!(
        pack_out.status.success(),
        "baml build --native failed for dynamic compile:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );
    let run_out = run_native_binary(&dyn_bin, &[]);
    assert!(
        run_out.status.success(),
        "dynamic binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "42");

    // 2. Plain binary does NOT link `baml_native_compiler`.
    #[cfg(unix)]
    {
        let plain_proj = tempfile::tempdir().unwrap();
        common::write_project(
            plain_proj.path(),
            r#"
function main() -> int throws never { 123 }
"#,
        );
        let plain_bin = plain_proj.path().join("plain_no_compiler");
        let pack_plain = baml_cli_cmd(
            &built.baml_cli,
            &[
                "build",
                "main",
                "--native",
                "--project-dir",
                plain_proj.path().to_str().unwrap(),
                "-o",
                plain_bin.to_str().unwrap(),
            ],
        )
        .output()
        .expect("pack plain native binary");
        assert!(
            pack_plain.status.success(),
            "baml build --native failed for plain binary:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&pack_plain.stdout),
            String::from_utf8_lossy(&pack_plain.stderr),
        );
        let nm_out = Command::new("nm")
            .arg(&plain_bin)
            .output()
            .expect("run nm on plain binary");
        assert!(nm_out.status.success());
        let symbols = String::from_utf8_lossy(&nm_out.stdout);
        assert!(
            !symbols.contains("baml_native_compiler_init"),
            "plain binary must NOT link baml_native_compiler"
        );
    }
}

/// SEED-02: `baml test --native` with an active `--test-timeout` must not hang
/// when a test lazily initializes `BexNetPoller::global()` via `baml.sys.run`.
/// SEED-03: spawned native test fibers on 64-bit Unix have enough virtual stack
/// headroom for deep recursion (`depth = 1500`) without hitting `StackOverflow`.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_subprocess_under_timeout_and_deep_spawn_recursion() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    #[cfg(windows)]
    let cmd_snippet = r#"baml.sys.run("cmd", args = ["/C", "echo hello"], stdout = "pipe")"#;
    #[cfg(not(windows))]
    let cmd_snippet = r#"baml.sys.run("echo", args = ["hello"], stdout = "pipe")"#;
    #[cfg(all(unix, target_pointer_width = "64"))]
    let recurse_depth = 1500;
    #[cfg(not(all(unix, target_pointer_width = "64")))]
    let recurse_depth = 200;
    common::write_project(
        project.path(),
        &format!(
            r#"
function deep_recurse(n: int) -> int {{
    if (n <= 0) {{ return 0; }}
    let a = n + 1;
    let b = a + 2;
    let c = b + 3;
    1 + deep_recurse(n - 1) + (c - c)
}}

test "subprocess under active timeout" {{
    let out = {cmd_snippet};
    assert.is_true(out.ok());
    assert.is_true(out.stdout.to_string().includes("hello"))
}}

test "spawn deep recursion" {{
    let h = spawn {{ deep_recurse({recurse_depth}) }};
    let res = await h;
    assert.equal(res, {recurse_depth})
}}
"#
        ),
    );

    let output = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            project.path().to_str().unwrap(),
            "--test-timeout",
            "15s",
        ],
    )
    .output()
    .expect("run baml test --native");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected native subprocess + deep recursion tests to pass under active timeout\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

/// SEED-06: Specialized or conditionally-bounded `baml.ToString` impls on a
/// generic class (e.g. `implements baml.ToString for Boxed<PkgA>` and
/// `implements<H extends HeadDisplay> baml.ToString for Outer<H>`) must NOT
/// be attached as unconditional `ClassObject` `$hook.to_string` entries —
/// otherwise formatting a non-matching instantiation (`Outer<Boxed<PkgB>>`)
/// calls the specialized method with the wrong field layout and segfaults.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_specialized_generic_to_string_does_not_crash_non_matching_instantiation() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
interface HeadDisplay {
    function display_head(self) -> string throws never
}

class PkgA {
    label: string,
}

class PkgB {
    id: int,
}

class Boxed<P> {
    pkg: P,
    name: string,
}

implements baml.ToString for Boxed<PkgA> {
    function to_string(self) -> string {
        `${self.pkg.label}.${self.name}`
    }
}

implements HeadDisplay for Boxed<PkgA> {
    function display_head(self) -> string {
        `${self.pkg.label}.${self.name}`
    }
}

class Outer<H> {
    head: H,
}

implements<H extends HeadDisplay> baml.ToString for Outer<H> {
    function to_string(self) -> string {
        `Outer(${self.head.display_head()})`
    }
}

class Wrap<T> {
    value: T,
}

implements baml.ToJson for Wrap<int> {
    function to_json(self) -> baml.json.json throws baml.json.SerializationError {
        baml.json.from(self.value)
    }
}

implements baml.FromJson for Wrap<int> {
    function from_json(j: baml.json.json) -> Wrap<int> throws baml.json.DecodeError {
        let n = baml.json.to<int>(j);
        Wrap<int> { value: n * 10 }
    }
}

implements baml.ops.Equals for Wrap<int> {
    function eq(self, other: Wrap<int>) -> bool throws never {
        (self.value % 10) == (other.value % 10)
    }
    function hash(self, hasher: baml.hash.Hasher) -> void throws never {
        (self.value % 10).hash(hasher)
    }
}

class GenericBox<T> {
    inner: T,
}

implements<T> baml.FromJson for GenericBox<T> {
    function from_json(j: baml.json.json) -> GenericBox<T> throws baml.json.DecodeError {
        GenericBox<T> { inner: baml.json.to<T>(j) }
    }
}

test "specialized generic structural hooks fire when nested and stay safe for non-matching instantiations" {
    let a = Boxed<PkgA> { pkg: PkgA { label: "std" }, name: "Foo" };
    let oa = Outer<Boxed<PkgA>> { head: a };
    assert.equal(a.to_string(), "std.Foo");
    assert.equal(oa.to_string(), "Outer(std.Foo)");
    // Nested matching instances inside arrays must invoke specialized & conditional ToString overrides.
    assert.equal([a].to_string(), "[std.Foo]");
    assert.equal([oa].to_string(), "[Outer(std.Foo)]");

    // Non-matching instantiation (`PkgB` has `id: int`, NOT `label: string`)
    // must use structural formatting instead of dispatching to `Boxed<PkgA>::to_string`.
    let b = Boxed<PkgB> { pkg: PkgB { id: 0 }, name: "Bar" };
    let ob = Outer<Boxed<PkgB>> { head: b };
    let s = ob.to_string();
    assert.is_true(s.includes("Bar"));
    assert.is_true(s.includes("Outer"));
    let sb = [b].to_string();
    assert.is_true(sb.includes("Bar"));
    assert.is_true(sb.includes("Boxed"));

    // Nested ToJson: matching `Wrap<int>` uses custom hook, non-matching `Wrap<string>` uses structural fields.
    assert.equal(baml.json.stringify([Wrap<int> { value: 7 }]), "[7]");
    assert.equal(baml.json.stringify([Wrap<string> { value: "hi" }]), "[{\"value\":\"hi\"}]");

    // Nested FromJson: matching `Wrap<int>` uses custom hook (* 10), non-matching `Wrap<string>` decodes structurally.
    let decoded_ints = baml.json.to<Wrap<int>[]>(baml.json.parse("[7]"));
    assert.equal(decoded_ints[0].value, 70);
    let decoded_strs = baml.json.to<Wrap<string>[]>(baml.json.parse("[{\"value\":\"hi\"}]"));
    assert.equal(decoded_strs[0].value, "hi");

    // Unconditional generic FromJson must receive realized `T` (`int`), not `Unknown`.
    let gb_ok = baml.json.to<GenericBox<int>>(baml.json.parse("42"));
    assert.equal(gb_ok.inner, 42);
    let gb_err = baml.json.to<GenericBox<int>>(baml.json.parse("\"not_an_int\"")) catch (e) {
        baml.json.DecodeError => GenericBox<int> { inner: -1 }
    };
    assert.equal(gb_err.inner, -1);

    // Nested Equals (eq + hash): matching `Wrap<int>` compares mod 10, non-matching `Wrap<string>` uses structural eq/hash.
    assert.is_true([Wrap<int> { value: 1 }] == [Wrap<int> { value: 11 }]);
    let m: map<Wrap<int>, string> = {};
    m.set(Wrap<int> { value: 3 }, "ok");
    assert.equal(m.get(Wrap<int> { value: 13 }), "ok");
    assert.is_true([Wrap<string> { value: "a" }] == [Wrap<string> { value: "a" }]);
    assert.is_true([Wrap<string> { value: "a" }] != [Wrap<string> { value: "b" }]);
    let ms: map<Wrap<string>, int> = {};
    ms.set(Wrap<string> { value: "k" }, 42);
    assert.equal(ms.get(Wrap<string> { value: "k" }), 42);
}
"#,
    );

    let output = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            project.path().to_str().unwrap(),
            "--test-timeout",
            "15s",
        ],
    )
    .output()
    .expect("run baml test --native");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected specialized generic ToString test to pass\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_switches_virtual_dispatch_cap_and_nested_closures_under_gc_stress() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function dense_switch(x: int) -> int {
    match (x) {
        10 => 100,
        11 => 110,
        12 => 120,
        13 => 130,
        14 => 140,
        15 => 150,
        16 => 160,
        17 => 170,
        _ => -1,
    }
}

function sparse_switch(x: int) -> int {
    match (x) {
        1 => 10,
        100 => 20,
        1000 => 30,
        5000 => 40,
        10000 => 50,
        25000 => 60,
        50000 => 70,
        100000 => 80,
        _ => -1,
    }
}

interface Score {
    function score(self) -> int throws never
}

class S0 { v: int }
class S1 { v: int }
class S2 { v: int }
class S3 { v: int }
class S4 { v: int }
class S5 { v: int }
class S6 { v: int }
class S7 { v: int }
class S8 { v: int }
class S9 { v: int }

implements Score for S0 { function score(self) -> int { self.v + 0 } }
implements Score for S1 { function score(self) -> int { self.v + 1 } }
implements Score for S2 { function score(self) -> int { self.v + 2 } }
implements Score for S3 { function score(self) -> int { self.v + 3 } }
implements Score for S4 { function score(self) -> int { self.v + 4 } }
implements Score for S5 { function score(self) -> int { self.v + 5 } }
implements Score for S6 { function score(self) -> int { self.v + 6 } }
implements Score for S7 { function score(self) -> int { self.v + 7 } }
implements Score for S8 { function score(self) -> int { self.v + 8 } }
implements Score for S9 { function score(self) -> int { self.v + 9 } }

function total_score(items: Score[]) -> int {
    let acc = 0;
    for (let it in items) {
        acc += it.score();
    }
    acc
}

function nested_closures_stress(rounds: int) -> int {
    let total = 0;
    let r = 0;
    while (r < rounds) {
        let seen: map<int, bool> = {};
        let out: int[] = [];
        let c1 = (x: int) -> int {
            seen.set(x, true);
            out.push(x);
            x + 1
        };
        let c2 = (x: int) -> int { c1(x) + c1(x + 1) };
        let c3 = (x: int) -> int { c2(x) + out.length() };
        let c4 = (x: int) -> int {
            let s = `round_${r}_${x}`;
            c3(x) + s.length()
        };
        let c5 = (x: int) -> int { c4(x) + (if (seen.has(x)) { 1 } else { 0 }) };
        let c6 = (x: int) -> int { c5(x) + c1(x + 10) };
        let c7 = (x: int) -> int { c6(x) + out.length() };
        let c8 = (x: int) -> int { c7(x) + seen.length() };
        total += c8(r);
        r += 1;
    }
    total
}

test "dense br_table, sparse bsearch, capped virtual dispatch, and nested closures under GC stress" {
    assert.equal(dense_switch(9), -1);
    assert.equal(dense_switch(10), 100);
    assert.equal(dense_switch(14), 140);
    assert.equal(dense_switch(17), 170);
    assert.equal(dense_switch(18), -1);

    assert.equal(sparse_switch(0), -1);
    assert.equal(sparse_switch(1), 10);
    assert.equal(sparse_switch(5000), 40);
    assert.equal(sparse_switch(100000), 80);
    assert.equal(sparse_switch(99999), -1);

    // 10 implementors (> MAX_INLINE_NOMINAL_CASES = 8) exercises runtime fallback cleanly.
    let items: Score[] = [
        S0 { v: 10 },
        S1 { v: 10 },
        S2 { v: 10 },
        S3 { v: 10 },
        S4 { v: 10 },
        S5 { v: 10 },
        S6 { v: 10 },
        S7 { v: 10 },
        S8 { v: 10 },
        S9 { v: 10 },
    ];
    assert.equal(total_score(items), 145);

    // 8 nested mutable-capturing closures inside a loop with allocations under GC stress.
    assert.is_true(nested_closures_stress(60) > 0)
}
"#,
    );

    let output = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            project.path().to_str().unwrap(),
            "--test-timeout",
            "30s",
        ],
    )
    .env("BAML_GC_STRESS", "1")
    .output()
    .expect("run baml test --native under BAML_GC_STRESS=1");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "expected switch + capped virtual dispatch + nested closures GC stress test to pass\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_test_opt_levels_and_bep91_pure_cache() {
    let built = ensure_native_built();
    let cache_dir = tempfile::tempdir().unwrap();

    // 1. Pure project: populates cache at default O0, hits cache on repeat,
    //    separates keys by `--opt`, and invalidates immediately on source edit.
    let pure_project = tempfile::tempdir().unwrap();
    common::write_project(
        pure_project.path(),
        r#"
function square(x: int) -> int { x * x }

test "pure math" {
    assert.equal(square(7), 49);
}
"#,
    );

    let count_cache_entries = || -> usize {
        std::fs::read_dir(cache_dir.path())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };

    // Cold run at default --native (O0).
    let out1 = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .output()
    .expect("run cold native test");
    assert!(
        out1.status.success(),
        "cold pure native test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(
        count_cache_entries(),
        1,
        "expected 1 cache entry after cold O0 run"
    );

    // Warm repeat run hits the existing entry.
    let out2 = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .output()
    .expect("run warm native test");
    assert!(out2.status.success(), "warm cached pure test failed");
    assert_eq!(
        count_cache_entries(),
        1,
        "warm hit should reuse existing cache entry"
    );

    // Explicit --opt 2 uses a distinct cache key and passes.
    let out_o2 = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--opt",
            "2",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .output()
    .expect("run --opt 2 native test");
    assert!(out_o2.status.success(), "--opt 2 pure test failed");
    assert_eq!(
        count_cache_entries(),
        2,
        "expected distinct cache entry for --opt 2"
    );

    // --no-cache and BAML_NO_CACHE=1 bypass the cache cleanly.
    let out_no_cache = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--no-cache",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .output()
    .expect("run --no-cache native test");
    assert!(out_no_cache.status.success(), "--no-cache run failed");

    let out_env_no_cache = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .env("BAML_NO_CACHE", "1")
    .output()
    .expect("run BAML_NO_CACHE=1 native test");
    assert!(
        out_env_no_cache.status.success(),
        "BAML_NO_CACHE=1 run failed"
    );

    // Changing or deleting a static archive in a fallback stdlib search dir
    // (when no `--std-lib-dir` / `BAML_NATIVE_STD_LIB_DIR` override is set)
    // must invalidate the warm cache key.
    let fallback_cache = tempfile::tempdir().unwrap();
    let fallback_toolchain = tempfile::tempdir().unwrap();
    let host_triple = baml_cli::native_link::host_target_triple();
    let fallback_lib_dir = fallback_toolchain.path().join("lib").join(&host_triple);
    std::fs::create_dir_all(&fallback_lib_dir).unwrap();
    let dummy_archive = fallback_lib_dir.join("libbaml_std_dummy_cache_probe.a");
    std::fs::write(&dummy_archive, b"v1").unwrap();
    let count_fallback_entries = || {
        std::fs::read_dir(fallback_cache.path())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };
    let run_with_fallback = || {
        baml_cli_cmd(
            &built.baml_cli,
            &[
                "test",
                "--native",
                "--all",
                "--project-dir",
                pure_project.path().to_str().unwrap(),
            ],
        )
        .env("BAML_TEST_CACHE_DIR", fallback_cache.path())
        .env("BAML_TOOLCHAIN_DIR", fallback_toolchain.path())
        .env_remove("BAML_NATIVE_STD_LIB_DIR")
        .output()
        .expect("run pure test with fallback toolchain dir")
    };
    assert!(run_with_fallback().status.success());
    assert_eq!(count_fallback_entries(), 1);
    // Warm hit with unchanged fallback dir does not write a new entry.
    assert!(run_with_fallback().status.success());
    assert_eq!(count_fallback_entries(), 1);
    // Deleting the archive in the fallback dir invalidates the cache key.
    std::fs::remove_file(&dummy_archive).unwrap();
    assert!(run_with_fallback().status.success());
    assert_eq!(
        count_fallback_entries(),
        2,
        "deleting an archive in a fallback stdlib dir must invalidate the warm cache"
    );

    // Editing source to break the test invalidates the cache immediately.
    common::write_project(
        pure_project.path(),
        r#"
function square(x: int) -> int { x * x }

test "pure math" {
    assert.equal(square(7), 50);
}
"#,
    );
    let out_broken = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            pure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .output()
    .expect("run broken pure test");
    assert!(
        !out_broken.status.success(),
        "edited failing pure test must invalidate cache and fail"
    );
    assert_eq!(
        count_cache_entries(),
        2,
        "failing test run must not write a new cache entry"
    );

    // 2. Impure project (reads env var): NEVER cached; observes env changes across runs.
    let impure_cache = tempfile::tempdir().unwrap();
    let impure_project = tempfile::tempdir().unwrap();
    common::write_project(
        impure_project.path(),
        r#"
test "reads env" {
    let val = baml.env.get("BAML_CACHE_E2E_VAL");
    assert.equal(val, "ok");
}
"#,
    );

    let impure_ok = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            impure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", impure_cache.path())
    .env("BAML_CACHE_E2E_VAL", "ok")
    .output()
    .expect("run impure test with ok env");
    assert!(
        impure_ok.status.success(),
        "impure test with env=ok failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&impure_ok.stdout),
        String::from_utf8_lossy(&impure_ok.stderr)
    );
    let impure_entries = std::fs::read_dir(impure_cache.path())
        .map(Iterator::count)
        .unwrap_or(0);
    assert_eq!(
        impure_entries, 0,
        "impure test must never populate pure-test cache"
    );

    let impure_bad = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--project-dir",
            impure_project.path().to_str().unwrap(),
        ],
    )
    .env("BAML_TEST_CACHE_DIR", impure_cache.path())
    .env("BAML_CACHE_E2E_VAL", "bad")
    .output()
    .expect("run impure test with bad env");
    assert!(
        !impure_bad.status.success(),
        "impure test must re-execute and fail when env changes to bad"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_workspace_unified_single_binary_and_cache() {
    let built = ensure_native_built();
    let ws = tempfile::tempdir().unwrap();
    common::install_matching_skill(ws.path());
    let cache_dir = tempfile::tempdir().unwrap();
    let write = |rel: &str, text: &str| {
        let p = ws.path().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    };

    write(
        "baml.workspace.toml",
        "[dependencies]\nidentity = { path = \"packages/auth\" }\n",
    );
    write(
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n\n[dependencies]\nidentity = { workspace = true }\n",
    );
    write(
        "apps/desk/baml_src/main.baml",
        "function main() -> string {\n    identity.oauth.greet(\"ada\")\n}\n\n\
         test \"desk greets\" {\n    assert.equal(main(), \"hi ada\")\n}\n",
    );
    write("packages/auth/baml.toml", "[package]\nname = \"auth\"\n");
    write(
        "packages/auth/baml_src/oauth/greet.baml",
        "function greet(name: string) -> string {\n    \"hi \" + name\n}\n\n\
         test \"auth works\" {\n    assert.equal(greet(\"bob\"), \"hi bob\")\n}\n",
    );
    write(
        "packages/search/baml.toml",
        "[package]\nname = \"search\"\n",
    );
    write(
        "packages/search/baml_src/index.baml",
        "function find() -> int {\n    42\n}\n\n\
         test \"search finds\" {\n    assert.equal(find(), 42)\n}\n",
    );

    let run_ws = |extra_args: &[&str]| {
        let mut args = vec!["test", "--native", "--all", "--workspace"];
        args.extend_from_slice(extra_args);
        baml_cli_cmd(&built.baml_cli, &args)
            .current_dir(ws.path())
            .env("BAML_TEST_CACHE_DIR", cache_dir.path())
            .env_remove("BAML_NO_CACHE")
            .env_remove("BAML_GC_STRESS")
            .env_remove("BAML_MIGRATE_STRESS")
            .output()
            .expect("run baml test --native --workspace")
    };
    let count_cache = || {
        fs::read_dir(cache_dir.path())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };

    // 1. Cold unified single-binary run across all 3 workspace packages.
    let out1 = run_ws(&["--output-format", "json"]);
    assert!(
        out1.status.success(),
        "cold unified workspace native test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    let report1: serde_json::Value =
        serde_json::from_slice(&out1.stdout).expect("parse workspace JSON report");
    assert_eq!(report1["summary"]["passed"], 3, "{report1}");
    assert_eq!(report1["summary"]["failed"], 0, "{report1}");
    let mut pkgs: Vec<&str> = report1["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["package"].as_str().unwrap())
        .collect();
    pkgs.sort_unstable();
    assert_eq!(pkgs, ["auth", "desk", "search"]);
    assert_eq!(
        count_cache(),
        3,
        "all 3 pure workspace packages should populate per-package cache entries"
    );

    // 2. Warm re-run hits all 3 per-package cache entries (0 new entries), and
    //    standalone `-p desk` reuses the exact same cache key as `--workspace`.
    let out2 = run_ws(&["--output-format", "json"]);
    assert!(out2.status.success());
    let report2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(report2["summary"]["passed"], 3, "{report2}");
    assert_eq!(count_cache(), 3);

    let out_desk_alone = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "-p",
            "desk",
            "--output-format",
            "json",
        ],
    )
    .current_dir(ws.path())
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .env_remove("BAML_NO_CACHE")
    .env_remove("BAML_GC_STRESS")
    .env_remove("BAML_MIGRATE_STRESS")
    .output()
    .expect("run standalone -p desk");
    assert!(out_desk_alone.status.success());
    assert_eq!(
        count_cache(),
        3,
        "standalone `-p desk` must reuse the exact cache key populated by `--workspace`"
    );

    // 2b. Reverse order on a fresh cache: standalone `-p desk` populates 1 entry,
    //     then `--workspace` reuses `desk`'s cached result (total 3 entries, and
    //     `desk` reports cached empty timing while `auth` and `search` execute).
    let cache_dir_rev = tempfile::tempdir().expect("fresh reverse cache dir");
    let count_cache_rev = || {
        fs::read_dir(cache_dir_rev.path())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };
    let out_rev_desk = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "-p",
            "desk",
            "--output-format",
            "json",
        ],
    )
    .current_dir(ws.path())
    .env("BAML_TEST_CACHE_DIR", cache_dir_rev.path())
    .env_remove("BAML_NO_CACHE")
    .env_remove("BAML_GC_STRESS")
    .env_remove("BAML_MIGRATE_STRESS")
    .output()
    .expect("run fresh -p desk");
    assert!(
        out_rev_desk.status.success(),
        "fresh `-p desk` failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out_rev_desk.stdout),
        String::from_utf8_lossy(&out_rev_desk.stderr)
    );
    assert_eq!(count_cache_rev(), 1);
    let desk_cache_entry = fs::read_dir(cache_dir_rev.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|ext| ext == "json"))
        .expect("desk Tier-1 json cache entry");
    let desk_mtime_before = fs::metadata(&desk_cache_entry).unwrap().modified().unwrap();

    let out_rev_ws = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--workspace",
            "--output-format",
            "json",
        ],
    )
    .current_dir(ws.path())
    .env("BAML_TEST_CACHE_DIR", cache_dir_rev.path())
    .env_remove("BAML_NO_CACHE")
    .env_remove("BAML_GC_STRESS")
    .env_remove("BAML_MIGRATE_STRESS")
    .output()
    .expect("run --workspace after -p desk");
    assert!(
        out_rev_ws.status.success(),
        "reverse `--workspace` failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out_rev_ws.stdout),
        String::from_utf8_lossy(&out_rev_ws.stderr)
    );
    let report_rev_ws: serde_json::Value =
        serde_json::from_slice(&out_rev_ws.stdout).expect("parse reverse workspace JSON report");
    assert_eq!(report_rev_ws["summary"]["passed"], 3, "{report_rev_ws}");
    assert_eq!(
        count_cache_rev(),
        3,
        "`--workspace` must reuse the exact cache key populated by `-p desk`"
    );
    assert_eq!(
        fs::metadata(&desk_cache_entry).unwrap().modified().unwrap(),
        desk_mtime_before,
        "`desk` cache file should be read (not rewritten) by `--workspace`"
    );

    // 3. `--list` works through the unified native harness without touching cache.
    let out_list = run_ws(&["--list"]);
    assert!(
        out_list.status.success(),
        "unified --list failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out_list.stdout),
        String::from_utf8_lossy(&out_list.stderr)
    );
    let list_stdout = String::from_utf8_lossy(&out_list.stdout);
    assert!(list_stdout.contains("auth"), "{list_stdout}");
    assert!(list_stdout.contains("desk"), "{list_stdout}");
    assert!(list_stdout.contains("search"), "{list_stdout}");

    // 4. Editing one package (`search`) to fail invalidates only `search`;
    //    `auth` and `desk` remain cached and pass while the overall run fails.
    write(
        "packages/search/baml_src/index.baml",
        "function find() -> int {\n    99\n}\n\n\
         test \"search finds\" {\n    assert.equal(find(), 42)\n}\n",
    );
    let out_fail = run_ws(&["--output-format", "json"]);
    assert!(
        !out_fail.status.success(),
        "failing search package must fail workspace run"
    );
    let report_fail: serde_json::Value =
        serde_json::from_slice(&out_fail.stdout).unwrap_or_else(|e| {
            panic!(
                "failed to parse step 4 JSON ({e}):\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out_fail.stdout),
                String::from_utf8_lossy(&out_fail.stderr)
            )
        });
    assert_eq!(report_fail["summary"]["passed"], 2, "{report_fail}");
    assert_eq!(report_fail["summary"]["failed"], 1, "{report_fail}");

    // 5. `--fail-fast=immediate` on a failing first package skips later packages
    //    and reports `skipped_unknown = true`.
    let out_ff = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--no-cache",
            "--fail-fast=immediate",
            "-p",
            "search",
            "-p",
            "desk",
            "--output-format",
            "json",
        ],
    )
    .current_dir(ws.path())
    .env("BAML_TEST_CACHE_DIR", cache_dir.path())
    .env_remove("BAML_NO_CACHE")
    .env_remove("BAML_GC_STRESS")
    .env_remove("BAML_MIGRATE_STRESS")
    .output()
    .expect("run fail-fast immediate");
    assert!(!out_ff.status.success());
    let report_ff: serde_json::Value = serde_json::from_slice(&out_ff.stdout).unwrap_or_else(|e| {
        panic!(
            "failed to parse fail-fast JSON ({e}):\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&out_ff.stdout),
            String::from_utf8_lossy(&out_ff.stderr)
        )
    });
    assert_eq!(report_ff["summary"]["failed"], 1, "{report_ff}");
    assert_eq!(report_ff["summary"]["total"], 1, "{report_ff}");
    assert_eq!(report_ff["summary"]["skipped_unknown"], true, "{report_ff}");

    // 6. Compile error in one package (`search`) still tests the other packages
    //    and names `search` in the failure summary.
    write(
        "packages/search/baml_src/index.baml",
        "function find() -> int {\n    \"not an int\"\n}\n",
    );
    let out_err = run_ws(&["--no-cache", "--output-format", "json"]);
    assert!(!out_err.status.success());
    let report_err: serde_json::Value =
        serde_json::from_slice(&out_err.stdout).unwrap_or_else(|e| {
            panic!(
                "failed to parse step 6 JSON ({e}):\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out_err.stdout),
                String::from_utf8_lossy(&out_err.stderr)
            )
        });
    assert_eq!(report_err["summary"]["passed"], 2, "{report_err}");
    assert!(
        report_err["summary"]["messages"]
            .to_string()
            .contains("`search`"),
        "{report_err}"
    );

    // 7. Isolated package with a throwing top-level initializer runs isolated
    //    without breaking the two healthy batched packages (`auth` and `desk`).
    write(
        "packages/search/baml_src/index.baml",
        "function boom() -> int {\n    throw \"init boom\"\n}\n\n\
         let bad: int = boom();\n\n\
         test \"search init boom\" {\n    assert.equal(bad, 1)\n}\n",
    );
    let cache_dir_iso = tempfile::tempdir().expect("fresh isolated-mix cache dir");
    let out_iso = baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--all",
            "--workspace",
            "--output-format",
            "json",
        ],
    )
    .current_dir(ws.path())
    .env("BAML_TEST_CACHE_DIR", cache_dir_iso.path())
    .env_remove("BAML_NO_CACHE")
    .env_remove("BAML_GC_STRESS")
    .env_remove("BAML_MIGRATE_STRESS")
    .output()
    .expect("run workspace with two healthy + one isolated throwing-init package");
    assert!(
        !out_iso.status.success(),
        "throwing-init package must fail the workspace run"
    );
    let report_iso: serde_json::Value =
        serde_json::from_slice(&out_iso.stdout).unwrap_or_else(|e| {
            panic!(
                "failed to parse step 7 JSON ({e}):\nstdout:\n{}\nstderr:\n{}",
                String::from_utf8_lossy(&out_iso.stdout),
                String::from_utf8_lossy(&out_iso.stderr)
            )
        });
    assert_eq!(report_iso["summary"]["passed"], 2, "{report_iso}");
    let iso_cache_count = fs::read_dir(cache_dir_iso.path())
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        iso_cache_count, 2,
        "the two healthy batched packages should pass and populate cache entries despite the isolated package failing"
    );
}

#[test]
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
fn test_native_tier2_per_test_scc_cache_and_mixed_purity() {
    let built = ensure_native_built();
    let ws = tempfile::tempdir().expect("create temp workspace");
    common::install_matching_skill(ws.path());
    let cache_dir = tempfile::tempdir().expect("create temp cache dir");

    let write = |rel: &str, body: &str| {
        let p = ws.path().join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&p, body).unwrap();
    };
    let count_tier1 = || {
        fs::read_dir(cache_dir.path())
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };
    let count_tier2 = || {
        fs::read_dir(cache_dir.path().join("by_test"))
            .map(|rd| {
                rd.filter_map(Result::ok)
                    .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                    .count()
            })
            .unwrap_or(0)
    };
    let run_test = |project: &Path, env_val: Option<&str>| {
        let mut cmd = baml_cli_cmd(
            &built.baml_cli,
            &[
                "test",
                "--native",
                "--all",
                "--project-dir",
                project.to_str().unwrap(),
                "--output-format",
                "json",
            ],
        );
        cmd.env("BAML_TEST_CACHE_DIR", cache_dir.path())
            .env_remove("BAML_NO_CACHE")
            .env_remove("BAML_GC_STRESS")
            .env_remove("BAML_MIGRATE_STRESS");
        if let Some(v) = env_val {
            cmd.env("BAML_TIER2_E2E_ENV", v);
        }
        cmd.output().expect("run baml test --native")
    };

    // Part A: Pure package with two tests in the same file.
    let pure_dir = ws.path().join("pure_pkg");
    write("pure_pkg/baml.toml", "[package]\nname = \"pure_pkg\"\n");
    write(
        "pure_pkg/baml_src/main.baml",
        "function helper_a() -> int { 10 }\n\
         function helper_b() -> int { 20 }\n\
         function unused() -> int { 1 }\n\n\
         test \"test_a\" {\n    assert.equal(helper_a(), 10)\n}\n\n\
         test \"test_b\" {\n    assert.equal(helper_b(), 20)\n}\n",
    );

    let out1 = run_test(&pure_dir, None);
    assert!(
        out1.status.success(),
        "cold pure run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out1.stdout),
        String::from_utf8_lossy(&out1.stderr)
    );
    assert_eq!(count_tier1(), 1);
    assert_eq!(count_tier2(), 2, "both pure tests populate Tier-2 entries");

    // Comment + unused helper edit misses Tier-1, hits 100% Tier-2 (no new by_test entries,
    // and cached leaves report `duration_ms: null`).
    write(
        "pure_pkg/baml_src/main.baml",
        "// edited comment\n\
         function helper_a() -> int { 10 }\n\
         function helper_b() -> int { 20 }\n\
         function unused() -> int { 999 }\n\n\
         test \"test_a\" {\n    assert.equal(helper_a(), 10)\n}\n\n\
         test \"test_b\" {\n    assert.equal(helper_b(), 20)\n}\n",
    );
    let out2 = run_test(&pure_dir, None);
    assert!(
        out2.status.success(),
        "comment-edited pure run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out2.stdout),
        String::from_utf8_lossy(&out2.stderr)
    );
    let r2: serde_json::Value = serde_json::from_slice(&out2.stdout).unwrap();
    assert_eq!(r2["summary"]["passed"], 2, "{r2}");
    assert_eq!(
        count_tier2(),
        2,
        "comment/unused-helper edit must reuse both existing Tier-2 entries"
    );
    for t in r2["tests"].as_array().unwrap() {
        assert!(
            t["duration_ms"].is_null(),
            "100% Tier-2 cache hit should omit execution timing: {t}"
        );
    }

    // Editing `helper_a` invalidates ONLY `test_a`; `test_b` stays cached (`duration_ms: null`)
    // while `test_a` re-executes and picks up the failure.
    write(
        "pure_pkg/baml_src/main.baml",
        "function helper_a() -> int { 11 }\n\
         function helper_b() -> int { 20 }\n\
         function unused() -> int { 999 }\n\n\
         test \"test_a\" {\n    assert.equal(helper_a(), 10)\n}\n\n\
         test \"test_b\" {\n    assert.equal(helper_b(), 20)\n}\n",
    );
    let out3 = run_test(&pure_dir, None);
    assert!(!out3.status.success(), "edited helper_a must fail test_a");
    let r3: serde_json::Value = serde_json::from_slice(&out3.stdout).unwrap();
    assert_eq!(r3["summary"]["passed"], 1, "{r3}");
    assert_eq!(r3["summary"]["failed"], 1, "{r3}");
    let test_b = r3["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "root::test_b")
        .expect("root::test_b in report");
    assert_eq!(test_b["status"], "pass");
    assert!(
        test_b["duration_ms"].is_null(),
        "unchanged test_b in the same file must come from Tier-2 cache: {test_b}"
    );
    assert_eq!(
        count_tier2(),
        2,
        "failing test_a must not overwrite or create a Tier-2 cache entry"
    );

    // Part B: Mixed package with an unused I/O helper + one pure test + one impure env test.
    let mixed_cache = tempfile::tempdir().expect("mixed cache dir");
    let mixed_dir = ws.path().join("mixed_pkg");
    write("mixed_pkg/baml.toml", "[package]\nname = \"mixed_pkg\"\n");
    write(
        "mixed_pkg/baml_src/main.baml",
        "function unused_io() -> string? {\n    baml.env.get(\"UNUSED\")\n}\n\n\
         function add(a: int, b: int) -> int { a + b }\n\n\
         test \"pure_math\" {\n    assert.equal(add(3, 4), 7)\n}\n\n\
         test \"impure_env\" {\n    assert.equal(baml.env.get(\"BAML_TIER2_E2E_ENV\"), \"ok\")\n}\n",
    );
    let run_mixed = |env_val: &str| {
        baml_cli_cmd(
            &built.baml_cli,
            &[
                "test",
                "--native",
                "--all",
                "--project-dir",
                mixed_dir.to_str().unwrap(),
                "--output-format",
                "json",
            ],
        )
        .env("BAML_TEST_CACHE_DIR", mixed_cache.path())
        .env("BAML_TIER2_E2E_ENV", env_val)
        .env_remove("BAML_NO_CACHE")
        .env_remove("BAML_GC_STRESS")
        .env_remove("BAML_MIGRATE_STRESS")
        .output()
        .expect("run mixed native test")
    };

    let m1 = run_mixed("ok");
    assert!(
        m1.status.success(),
        "cold mixed run failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&m1.stdout),
        String::from_utf8_lossy(&m1.stderr)
    );
    let mixed_tier1 = fs::read_dir(mixed_cache.path())
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                .count()
        })
        .unwrap_or(0);
    let mixed_tier2 = fs::read_dir(mixed_cache.path().join("by_test"))
        .map(|rd| {
            rd.filter_map(Result::ok)
                .filter(|e| e.path().extension().is_some_and(|ext| ext == "json"))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        mixed_tier1, 0,
        "impure package must never write Tier-1 entry"
    );
    assert_eq!(
        mixed_tier2, 1,
        "only the pure test inside the mixed package should populate Tier-2"
    );

    // Re-running with a changed env var MUST still execute `impure_env` (and fail it),
    // while `pure_math` is replayed from Tier-2 cache (`duration_ms: null`).
    let m2 = run_mixed("changed");
    assert!(
        !m2.status.success(),
        "impure_env must observe updated env var"
    );
    let mr2: serde_json::Value = serde_json::from_slice(&m2.stdout).unwrap();
    assert_eq!(mr2["summary"]["passed"], 1, "{mr2}");
    assert_eq!(mr2["summary"]["failed"], 1, "{mr2}");
    let pure_math = mr2["tests"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["id"] == "root::pure_math")
        .expect("root::pure_math in report");
    assert_eq!(pure_math["status"], "pass");
    assert!(
        pure_math["duration_ms"].is_null(),
        "pure_math in mixed package should replay from Tier-2 cache: {pure_math}"
    );
}

#[test]
fn native_recording_projects_calls_and_can_be_disabled_at_launch() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function count(n: int) -> int {
    if (n == 0) { 0 } else { 1 + count(n - 1) }
}

function tail(n: int) -> int {
    if (n == 0) { 3 } else { tail(n - 1) }
}
function observed<T>(value: T) -> T {
    log.info("native recording fixture");
    assert.equal(reflect.Type.of<T>().to_string(), "int");
    value
}
function main() -> int {
    let count_result = count(3);
    let tail_result = tail(2048);
    let span = trace.start_span("native-owned", metadata = { "fixture": "native" });
    let result = span.run(() -> {
        assert.equal(trace.current_context().metadata["fixture"], "native");
        observed<int>(count_result + tail_result, $trace = trace.span(inputs = true, output = true))
    });
    span.finish(result);
    assert.equal(trace.current_context().metadata.get("fixture"), null);
    result
}
"#,
    );
    let output = project.path().join(if cfg!(windows) {
        "observe.exe"
    } else {
        "observe"
    });
    let path = project.path().to_str().unwrap();
    let compiled = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "--native",
            "--project-dir",
            path,
            "main",
            "-o",
            output.to_str().unwrap(),
        ],
    )
    .env("BOUNDARY_API_KEY", "local")
    .output()
    .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );

    let run = |level| {
        Command::new(&output)
            .current_dir(project.path())
            .env("BAML_NATIVE_TELEMETRY_ROOT", path)
            .env("BOUNDARY_API_KEY", "local")
            .env("BAML_TELEMETRY", level)
            .output()
            .unwrap()
    };
    let recordings = project.path().join(".baml/btel/recordings");
    let disabled = run("off");
    assert!(disabled.status.success());
    assert!(!recordings.exists());

    let enabled = run("medium");
    assert!(
        enabled.status.success(),
        "{}",
        String::from_utf8_lossy(&enabled.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&enabled.stdout).trim(), "6");
    let query = |sql| {
        let output = baml_cli_cmd(
            &built.baml_cli,
            &[
                "--project-dir",
                path,
                "local",
                "recordings",
                "query",
                sql,
                "--output-format",
                "json",
            ],
        )
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        result["rows"].clone()
    };
    assert_eq!(
        query(
            "SELECT invocation_count FROM profiler WHERE function_name LIKE '%.count' AND node_type = 'function'"
        ),
        serde_json::json!([[4]])
    );
    assert_eq!(
        query(
            "SELECT invocation_count FROM profiler WHERE function_name LIKE '%.tail' AND node_type = 'function'"
        ),
        serde_json::json!([[2049]])
    );
    assert_eq!(
        query(
            "SELECT context_metadata['fixture'], CASE WHEN baml_value_state(input_args) != 'no_value' THEN 1 ELSE 0 END, output_value FROM spans WHERE span_name LIKE '%.observed'"
        ),
        serde_json::json!([["native", 1, 6]])
    );
    assert_eq!(
        query("SELECT baml_code(type_args['T']) FROM spans WHERE span_name LIKE '%.observed'"),
        serde_json::json!([["{\n    reflect.Type.of<int>()\n}"]])
    );
}

// The stackful scheduler has no x86-64 Windows stack switch.
#[cfg(not(all(windows, target_arch = "x86_64")))]
#[test]
fn native_trace_controls_match_the_baml_trace_suite() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        include_str!("../../baml_tests/baml_src/trace/trace.baml"),
    );
    fs::write(
        project.path().join("baml_src").join("manual.baml"),
        include_str!("../../baml_tests/baml_src/trace/manual.baml"),
    )
    .unwrap();
    let result = baml_cli_cmd(&built.baml_cli, &["test", "--native", "--all"])
        .current_dir(project.path())
        .env("BOUNDARY_API_KEY", "local")
        .env("BAML_TELEMETRY", "medium")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

// The stackful scheduler has no x86-64 Windows stack switch.
#[cfg(not(all(windows, target_arch = "x86_64")))]
#[test]
fn native_recording_captures_late_hook_inputs_and_links_failed_futures() {
    use btel_recorder::proto::{OriginState, OriginVia, RaiseKind, RecordingFile};
    use prost::Message as _;

    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function capture(value: int, settings: trace.Settings) -> trace.Options throws never {
    trace.span(inputs = true).context(metadata = { "hook": "active" })
}

/// baml:$trace=capture
function hooked(value: int = 40) -> int {
    let read = () -> { value };
    read()
}

enum Label { Leaf }
class Node {
    label: Label,
    next: Node?,
}

function make_node() -> Node {
    Node { label: Label.Leaf, next: null }
}

function fail() -> int throws string { throw "child failed"; }
function cross_futures() -> int {
    let source = spawn { fail() };
    let relay = spawn { await source };
    (await relay) catch (err) { _ => 2 }
}

function main() -> int {
    make_node($trace = trace.span(output = true));
    assert.equal(hooked(), 40);
    hooked(value = 40) + cross_futures()
}
"#,
    );
    let path = project.path().to_str().unwrap();
    let output = baml_cli_cmd(
        &built.baml_cli,
        &["run", "--native", "main", "--project-dir", path],
    )
    .env("BOUNDARY_API_KEY", "local")
    .env("BAML_TELEMETRY", "low")
    .output()
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");

    let query = |sql| {
        let output = baml_cli_cmd(
            &built.baml_cli,
            &[
                "--project-dir",
                path,
                "local",
                "recordings",
                "query",
                sql,
                "--output-format",
                "json",
            ],
        )
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        json["rows"].clone()
    };
    assert_eq!(
        query(
            "SELECT input_args, context_metadata['hook'] FROM spans WHERE span_name = 'user.hooked' ORDER BY start_time"
        ),
        serde_json::json!([[{"value": {"$omitted": true}}, "active"], [{"value": 40}, "active"]])
    );
    let rows = query("SELECT output_value FROM spans WHERE span_name = 'user.make_node'");
    let node = &rows[0][0];
    assert_eq!(node["$class"], "user.Node");
    let fields = node["$definition"]["fields"].as_array().unwrap();
    assert_eq!(
        fields[0]["schema"]["definition"]["variants"][0]["name"],
        "Leaf"
    );
    assert_eq!(fields[1]["schema"]["inner"]["def_id"], node["$def_id"]);

    let files = fs::read_dir(project.path().join(".baml/btel/recordings")).unwrap();
    let raises: Vec<_> = files
        .flat_map(|recording| fs::read_dir(recording.unwrap().path()).unwrap())
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "btel"))
        .filter_map(|path| {
            RecordingFile::decode(fs::read(path).unwrap().as_slice())
                .unwrap()
                .errors
        })
        .flat_map(|errors| errors.raises)
        .collect();
    let thrown = raises
        .iter()
        .find(|raise| raise.kind == RaiseKind::Throw as i32)
        .unwrap();
    let awaits: Vec<_> = raises
        .iter()
        .filter(|raise| raise.kind == RaiseKind::Await as i32)
        .collect();
    assert_eq!(awaits.len(), 2, "{raises:?}");
    for awaited in &awaits {
        assert_eq!(
            awaited.origin_state,
            OriginState::Proven as i32,
            "{awaited:?}"
        );
        assert_eq!(awaited.origin_via, OriginVia::Await as i32);
        assert_eq!(awaited.origin_raise_id, Some(thrown.raise_id));
    }
    assert!(
        awaits
            .iter()
            .any(|awaited| awaited.previous_raise_id == Some(thrown.raise_id))
    );
    assert!(awaits.iter().any(|awaited| {
        awaits
            .iter()
            .any(|other| awaited.previous_raise_id == Some(other.raise_id))
    }));
}

#[cfg(unix)]
#[test]
fn shared_library_calls_seal_native_recordings() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(project.path(), "function answer() -> int { 42 }\n");
    let dir = project.path();
    let path = dir.to_str().unwrap();
    let library = dir.join(format!("libanswer.{}", std::env::consts::DLL_EXTENSION));
    let output = baml_cli_cmd(
        &built.baml_cli,
        &[
            "build",
            "--native",
            "--shared",
            "--project-dir",
            path,
            "-o",
            library.to_str().unwrap(),
        ],
    )
    .env("BOUNDARY_API_KEY", "local")
    .output()
    .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let host = dir.join("call-library");
    let source = dir.join("host.c");
    fs::write(
        &source,
        r#"
#include <dlfcn.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    void *library = dlopen(argv[1], RTLD_NOW | RTLD_LOCAL);
    if (library == NULL) {
        fprintf(stderr, "%s\n", dlerror());
        return 3;
    }
    int (*run)(int, const char *const *) = dlsym(library, "baml_library_run");
    if (run == NULL) {
        fprintf(stderr, "%s\n", dlerror());
        return 4;
    }
    const char *args[] = { "host", "answer" };
    return run(2, args) || run(2, args);
}
"#,
    )
    .unwrap();
    let compiler = Command::new("cc")
        .arg(&source)
        .arg("-o")
        .arg(&host)
        .arg("-ldl")
        .output()
        .unwrap();
    assert!(
        compiler.status.success(),
        "{}",
        String::from_utf8_lossy(&compiler.stderr)
    );
    let call = Command::new(&host)
        .arg(&library)
        .env("BOUNDARY_API_KEY", "local")
        .env("BAML_TELEMETRY", "high")
        .env("BAML_NATIVE_TELEMETRY_ROOT", path)
        .output()
        .unwrap();
    assert!(
        call.status.success(),
        "{}",
        String::from_utf8_lossy(&call.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&call.stdout).trim(), "42\n42");
    let query = baml_cli_cmd(
        &built.baml_cli,
        &[
            "--project-dir",
            path,
            "local",
            "recordings",
            "query",
            "SELECT span_name, status FROM spans WHERE span_type = 'function'",
            "--output-format",
            "json",
        ],
    )
    .output()
    .unwrap();
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    let recording: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
    assert_eq!(
        recording["rows"],
        serde_json::json!([["user.answer", "return"], ["user.answer", "return"]]),
    );
    let recordings = recording["outcome"]["recordings"].as_array().unwrap();
    assert_eq!(recordings.len(), 2);
    assert!(
        recordings
            .iter()
            .all(|recording| recording["seal_state"] == "sealed")
    );
}
