//! End-to-end tests for `baml pack --wasm` (the `baml_wasm` emitter, linked
//! into the wasm runtime module, run with Node through the generated `.mjs`).
//!
//! The nextest setup scripts build the runtime modules
//! (`crates/bex2_wasm/build-runtime-all.sh`, every flavour, into
//! `target/wasm-runtime/`) and the native runtime archives
//! (`build-runtime-lib.sh`). Where the native archives are present, each
//! program is also packed with `--native` and the `.mjs` must print the same
//! stdout and stderr and exit with the same code as the native executable.

// The runtime modules are built by a bash script (the nextest setup script
// `bex2_wasm_runtime`), which runs on unix hosts only.
#![cfg(unix)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
};

/// The cargo target directory. `CARGO_TARGET_TMPDIR` is `<target>/tmp`, or
/// `<target>/<triple>/tmp` when the tests are built with `--target`; the
/// runtime modules are always under `<target>/wasm-runtime`.
fn target_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("CARGO_TARGET_TMPDIR sits under the target directory");
    match dir.parent() {
        Some(up) if !dir.join("wasm-runtime").is_dir() && up.join("wasm-runtime").is_dir() => {
            up.to_path_buf()
        }
        _ => dir.to_path_buf(),
    }
}

/// `<target>/wasm-runtime`, with both flavours built. Fails with build
/// instructions when a module is missing.
fn runtime_dir() -> PathBuf {
    let dir = target_dir().join("wasm-runtime");
    for flavor in ["full", "lite"] {
        for file in ["runtime.wasm", "runtime.relocs.wasm"] {
            let p = dir.join(flavor).join(file);
            assert!(
                p.is_file(),
                "the wasm runtime module {} is missing. Build it with \
                 `crates/bex2_wasm/build-runtime-all.sh` (nextest runs it as the setup script \
                 `bex2_wasm_runtime` for this test binary).",
                p.display()
            );
        }
    }
    dir
}

/// The `node` executable (Node 22 or later), or a clear failure.
fn node() -> &'static Path {
    static NODE: OnceLock<PathBuf> = OnceLock::new();
    NODE.get_or_init(|| {
        let node = std::env::var_os("NODE").map_or_else(|| PathBuf::from("node"), PathBuf::from);
        let out = Command::new(&node)
            .arg("--version")
            .output()
            .unwrap_or_else(|e| {
                panic!(
                    "these tests run packed programs with Node 22 or later, but `{}` could not \
                     be started: {e}. Install Node or set NODE to its path.",
                    node.display()
                )
            });
        let version = String::from_utf8_lossy(&out.stdout);
        let major: u32 = version
            .trim()
            .trim_start_matches('v')
            .split('.')
            .next()
            .and_then(|m| m.parse().ok())
            .unwrap_or(0);
        assert!(
            major >= 22,
            "these tests need Node 22 or later, found `{}`",
            version.trim()
        );
        node
    })
}

/// Whether the native runtime archives are next to `baml-cli`, so programs
/// can also be packed with `--native` for comparison. When the nextest setup
/// script ran (`BAML_RUNTIME_LIB_PREBUILT=1`), they must be.
fn native_available() -> bool {
    let bin_dir = common::baml_cli().parent().unwrap().to_path_buf();
    let lib = if cfg!(windows) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    };
    let present = bin_dir.join(lib).is_file();
    if std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1") {
        assert!(
            present,
            "BAML_RUNTIME_LIB_PREBUILT=1 but {} is missing",
            bin_dir.join(lib).display()
        );
    }
    // Without the archives, each test checks the expected output only (build
    // them with crates/baml_cli/tests/build-runtime-lib.sh).
    present
}

fn baml_cli_cmd(args: &[&str]) -> Command {
    let mut cmd = Command::new(common::baml_cli());
    cmd.args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_WASM_RUNTIME", runtime_dir())
        .env_remove("BAML_RUNTIME_LIB")
        .env_remove("BAML_NATIVE_STD_LIB_DIR");
    cmd
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[track_caller]
fn assert_success(out: &Output, what: &str) {
    assert!(
        out.status.success(),
        "{what} failed ({}):\nstdout: {}\nstderr: {}",
        out.status,
        text(&out.stdout),
        text(&out.stderr)
    );
}

/// Runs `baml pack` with `args` and asserts success.
#[track_caller]
fn pack(args: &[&str]) -> Output {
    let out = baml_cli_cmd(args).output().expect("run baml pack");
    assert_success(&out, &format!("baml pack {}", args.join(" ")));
    out
}

/// Runs `baml pack` with `args`, asserts failure, and returns stderr.
#[track_caller]
fn pack_fails(args: &[&str]) -> (i32, String) {
    let out = baml_cli_cmd(args).output().expect("run baml pack");
    assert!(
        !out.status.success(),
        "baml pack {} should fail:\nstdout: {}\nstderr: {}",
        args.join(" "),
        text(&out.stdout),
        text(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text(&out.stderr))
}

/// What a run printed and returned.
#[derive(Debug, PartialEq, Eq)]
struct Run {
    stdout: String,
    stderr: String,
    code: i32,
}

fn to_run(out: &Output) -> Run {
    Run {
        stdout: text(&out.stdout),
        stderr: text(&out.stderr),
        code: out.status.code().unwrap_or(-1),
    }
}

fn run_mjs(mjs: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let mut cmd = Command::new(node());
    cmd.arg(mjs).args(args).env("BAML_TELEMETRY", "off");
    for (k, v) in env {
        cmd.env(k, v);
    }
    to_run(&cmd.output().expect("run node"))
}

fn run_native(bin: &Path, args: &[&str], env: &[(&str, &str)]) -> Run {
    let mut cmd = Command::new(bin);
    cmd.args(args).env("BAML_TELEMETRY", "off");
    for (k, v) in env {
        cmd.env(k, v);
    }
    to_run(&cmd.output().expect("run native packed binary"))
}

/// A program packed both ways (`native` is `None` when the native archives
/// are not available).
struct Packed {
    mjs: PathBuf,
    native: Option<PathBuf>,
}

/// Packs the project in `dir` with `target_args` (`main`, or `-f a -f b`)
/// to `<dir>/<name>.mjs` and, when available, natively to `<dir>/<name>`.
fn pack_both(dir: &Path, name: &str, target_args: &[&str]) -> Packed {
    let out = dir.join(name);
    let project = dir.to_str().unwrap();
    let out_str = out.to_str().unwrap();
    let mut args = vec!["pack", "--wasm", "--project-dir", project, "-o", out_str];
    args.extend_from_slice(target_args);
    let wasm_out = pack(&args);
    let stderr = text(&wasm_out.stderr);
    assert!(stderr.contains("Size"), "missing size summary:\n{stderr}");
    let native = native_available().then(|| {
        let native_out = dir.join(format!("{name}_native"));
        let mut args = vec![
            "pack",
            "--native",
            "--project-dir",
            project,
            "-o",
            native_out.to_str().unwrap(),
        ];
        args.extend_from_slice(target_args);
        pack(&args);
        native_out
    });
    Packed {
        mjs: dir.join(format!("{name}.mjs")),
        native,
    }
}

/// Runs the packed program with `args` under Node and natively, asserts the
/// two runs agree, and returns the Node run.
#[track_caller]
fn run_both(p: &Packed, args: &[&str], env: &[(&str, &str)]) -> Run {
    let wasm = run_mjs(&p.mjs, args, env);
    if let Some(bin) = &p.native {
        let native = run_native(bin, args, env);
        assert_eq!(
            wasm, native,
            "wasm and native runs differ for args {args:?} (left: node, right: native)"
        );
    }
    wasm
}

// ============================================================================
// Single entry point: arguments, defaults, --json-args, --help, usage errors
// ============================================================================

#[test]
fn pack_wasm_single_entry_matches_native() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
/// Greets someone a number of times.
function main(name: string, times: int = 2, excited: bool = false) -> string {
    baml.io.println(`greeting ${name}`);
    baml.io.eprintln("to stderr");
    let suffix = if (excited) { "!" } else { "." };
    `${name}x${times}${suffix}`
}
"#,
    );
    let p = pack_both(project.path(), "greeter", &["main"]);
    assert!(project.path().join("greeter.wasm").is_file());

    let r = run_both(&p, &["--name", "Ada"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "greeting Ada\nAdax2.\n");
    assert_eq!(r.stderr, "to stderr\n");

    let r = run_both(&p, &["--name", "Grace", "--times", "4", "--excited"], &[]);
    assert_eq!(r.stdout, "greeting Grace\nGracex4!\n");

    let r = run_both(
        &p,
        &["--json-args", r#"{"name":"Lin","times":3,"excited":true}"#],
        &[],
    );
    assert_eq!(r.stdout, "greeting Lin\nLinx3!\n");

    let r = run_both(&p, &["--help"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.stdout.contains("Usage: main [OPTIONS]"), "{r:?}");
    assert!(r.stdout.contains("Greets someone"), "{r:?}");
    assert!(r.stdout.contains("--name <string> (required)"), "{r:?}");
    assert!(r.stdout.contains("--excited <bool> [default]"), "{r:?}");
    run_both(&p, &["--name", "x", "-h"], &[]);
    run_both(&p, &["--excited", "--help"], &[]);

    let r = run_both(&p, &["--bogus", "--help"], &[]);
    assert_eq!(r.code, 2, "{r:?}");
    assert_eq!(r.stderr, "error: unknown argument `--bogus`\n");

    let r = run_both(&p, &[], &[]);
    assert_eq!(r.code, 2, "{r:?}");
    assert!(r.stderr.contains("--name"), "{r:?}");

    let r = run_both(&p, &["--name", "a", "--times", "many"], &[]);
    assert_eq!(r.code, 2, "{r:?}");
    run_both(&p, &["--name", "a", "stray"], &[]);
}

// ============================================================================
// Subcommands, exceptions, and exit codes
// ============================================================================

#[test]
fn pack_wasm_subcommands_exceptions_and_exit_codes() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
class Point {
    x: int,
    y: int,
}

/// Adds two numbers.
function add(a: int, b: int) -> int { a + b }

function shift(p: Point, by: int = 1) -> Point { Point { x: p.x + by, y: p.y + by } }

function fail(code: int) -> int {
    if (code == 0) {
        throw "something broke";
    }
    if (code < 0) {
        baml.sys.panic("negative code");
    }
    baml.io.println("exiting");
    baml.sys.exit(code)
}

function nothing() -> null { null }
"#,
    );
    let p = pack_both(
        project.path(),
        "tool",
        &["-f", "add", "-f", "shift", "-f", "fail", "-f", "nothing"],
    );

    let r = run_both(&p, &["add", "--a", "3", "--b", "4"], &[]);
    assert_eq!((r.stdout.as_str(), r.code), ("7\n", 0));

    let r = run_both(&p, &["shift", "--p", r#"{"x":1,"y":2}"#, "--by", "10"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.stdout.contains("11") && r.stdout.contains("12"), "{r:?}");

    let r = run_both(&p, &["nothing"], &[]);
    assert_eq!((r.stdout.as_str(), r.code), ("", 0));

    let r = run_both(&p, &["fail", "--code", "0"], &[]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(
        r.stderr
            .starts_with("error (uncaught exception): something broke"),
        "{r:?}"
    );

    let r = run_both(&p, &["fail", "--code", "-1"], &[]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.stderr.contains("negative code"), "{r:?}");

    let r = run_both(&p, &["fail", "--code", "7"], &[]);
    assert_eq!((r.stdout.as_str(), r.code), ("exiting\n", 7));

    // Usage: no subcommand, `--help`, a subcommand's `--help`, an unknown one.
    let r = run_both(&p, &[], &[]);
    assert!(r.stdout.contains("Subcommands:"), "{r:?}");
    let r = run_both(&p, &["--help"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(
        r.stdout.contains("add") && r.stdout.contains("Adds two numbers"),
        "{r:?}"
    );
    let r = run_both(&p, &["add", "--help"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert!(r.stdout.contains("add [OPTIONS]  (function: add)"), "{r:?}");
    let r = run_both(&p, &["frobnicate"], &[]);
    assert_eq!(r.code, 2, "{r:?}");
    assert!(
        r.stderr.contains("unknown subcommand `frobnicate`"),
        "{r:?}"
    );
}

// ============================================================================
// baml.fs against the VFS, with a host directory mounted
// ============================================================================

#[test]
fn pack_wasm_fs_with_mounted_directory() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(dir: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    let input = baml.fs.read(`${dir}/input.txt`);
    baml.fs.write(`${dir}/out/result.txt`, `${input.length()}:${input}`);
    let names = baml.fs.read_dir(dir);
    let present = baml.fs.exists(`${dir}/out/result.txt`);
    `${names.length()} entries, written=${present}`
}
"#,
    );
    let p = pack_both(project.path(), "files", &["main"]);

    for (label, bin_dir) in [("wasm", true), ("native", false)] {
        if !bin_dir && p.native.is_none() {
            continue;
        }
        let data = tempfile::tempdir().unwrap();
        let data_dir = data.path().canonicalize().unwrap();
        fs::write(data_dir.join("input.txt"), "hello vfs").unwrap();
        fs::create_dir(data_dir.join("out")).unwrap();
        let dir = data_dir.to_str().unwrap();
        let r = if bin_dir {
            run_mjs(&p.mjs, &["--dir", dir], &[("BAML_WASM_MOUNT", dir)])
        } else {
            run_native(p.native.as_ref().unwrap(), &["--dir", dir], &[])
        };
        assert_eq!(r.code, 0, "{label}: {r:?}");
        assert_eq!(r.stdout, "2 entries, written=true\n", "{label}: {r:?}");
        // The program's write reached the host through the mount.
        assert_eq!(
            fs::read_to_string(data_dir.join("out/result.txt")).unwrap(),
            "9:hello vfs",
            "{label}"
        );
    }

    // Without the mount the VFS is empty and the read fails like a missing
    // file on the host.
    let r = run_mjs(&p.mjs, &["--dir", "/nonexistent-dir"], &[]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(r.stderr.contains("error (uncaught exception)"), "{r:?}");
}

/// Changes under a mount are reconciled with the final VFS tree: a file
/// written and then renamed arrives with its contents, a renamed directory
/// arrives whole, a file moved in from outside the mount is created, and a
/// file moved out is removed without touching the host outside the mount.
#[test]
fn pack_wasm_mount_writeback_follows_renames() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(dir: string, outside: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.write(`${dir}/a.txt`, "fresh");
    baml.fs.rename(`${dir}/a.txt`, `${dir}/b.txt`);
    baml.fs.mkdir(`${dir}/d`, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(`${dir}/d/x.txt`, "inner");
    baml.fs.rename(`${dir}/d`, `${dir}/e`);
    baml.fs.mkdir(outside, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(`${outside}/in.txt`, "from outside");
    baml.fs.rename(`${outside}/in.txt`, `${dir}/moved_in.txt`);
    baml.fs.rename(`${dir}/input.txt`, `${outside}/out.txt`);
    "ok"
}
"#,
    );
    let p = pack_both(project.path(), "renames", &["main"]);

    let data = tempfile::tempdir().unwrap();
    let data_dir = data.path().canonicalize().unwrap();
    let mount = data_dir.join("mount");
    let outside = data_dir.join("outside");
    fs::create_dir(&mount).unwrap();
    fs::write(mount.join("input.txt"), "hello").unwrap();
    let dir = mount.to_str().unwrap();
    let r = run_mjs(
        &p.mjs,
        &["--dir", dir, "--outside", outside.to_str().unwrap()],
        &[("BAML_WASM_MOUNT", dir)],
    );
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "ok\n", "{r:?}");
    assert_eq!(fs::read_to_string(mount.join("b.txt")).unwrap(), "fresh");
    assert_eq!(fs::read_to_string(mount.join("e/x.txt")).unwrap(), "inner");
    assert_eq!(
        fs::read_to_string(mount.join("moved_in.txt")).unwrap(),
        "from outside"
    );
    for gone in ["a.txt", "d", "input.txt"] {
        assert!(!mount.join(gone).exists(), "{gone} should not exist");
    }
    // Nothing outside the mount is created on the host.
    assert!(!outside.exists(), "{r:?}");
}

/// A symbolic link inside a mount does not let a program write outside it:
/// the write is refused, the run fails, and other changes still arrive.
#[test]
fn pack_wasm_mount_writeback_refuses_symlink_escape() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(dir: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    baml.fs.mkdir(`${dir}/link`, baml.fs.MkdirOptions { recursive: true });
    baml.fs.write(`${dir}/link/escaped.txt`, "x");
    baml.fs.write(`${dir}/fine.txt`, "y");
    "ok"
}
"#,
    );
    let p = pack_both(project.path(), "escape", &["main"]);

    let data = tempfile::tempdir().unwrap();
    let data_dir = data.path().canonicalize().unwrap();
    let mount = data_dir.join("mount");
    let outside = data_dir.join("outside");
    fs::create_dir(&mount).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, mount.join("link")).unwrap();
    let dir = mount.to_str().unwrap();
    let r = run_mjs(&p.mjs, &["--dir", dir], &[("BAML_WASM_MOUNT", dir)]);
    assert_eq!(r.code, 1, "{r:?}");
    assert!(
        r.stderr
            .contains("could not write file changes back to the mounted directories"),
        "{r:?}"
    );
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0, "{r:?}");
    assert_eq!(fs::read_to_string(mount.join("fine.txt")).unwrap(), "y");
}

// ============================================================================
// sleep, spawn, and await
// ============================================================================

#[test]
fn pack_wasm_sleep_spawn_await() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function par_sum(lo: int, hi: int) -> int {
    let len = hi - lo;
    if (len <= 32) {
        let acc = 0;
        let i = lo;
        while (i < hi) {
            acc += i;
            i += 1;
        }
        return acc;
    }
    let mid = lo + len / 2;
    let left = spawn { par_sum(lo, mid) };
    let right = par_sum(mid, hi);
    (await left) + right
}

function slow(tag: string, ms: int) -> string {
    baml.sys.sleep(baml.time.Duration.from_milliseconds(ms));
    tag
}

function main(n: int = 1000) -> string {
    let a = spawn { slow("a", 30) };
    let b = spawn { slow("b", 10) };
    let total = par_sum(1, n + 1);
    `${await a}${await b}:${total}`
}
"#,
    );
    let p = pack_both(project.path(), "par", &["main"]);
    let r = run_both(&p, &["--n", "2000"], &[]);
    assert_eq!((r.stdout.as_str(), r.code), ("ab:2001000\n", 0), "{r:?}");
}

// ============================================================================
// `baml.ws` on the host's WebSocket
// ============================================================================

/// The WebSocket test server (`crates/bex2_wasm/tests/js/ws_server.mjs`)
/// running in a Node child process. It stops when dropped.
struct WsServer {
    child: std::process::Child,
    base: String,
}

impl WsServer {
    fn start() -> Self {
        use std::io::BufRead as _;
        let script = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../bex2_wasm/tests/js/ws_server.mjs")
            .canonicalize()
            .expect("ws_server.mjs");
        let mut child = Command::new(node())
            .arg(&script)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("start the WebSocket test server");
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        let port = line
            .trim()
            .strip_prefix("port ")
            .unwrap_or_else(|| panic!("unexpected server output {line:?}"));
        Self {
            child,
            base: format!("ws://127.0.0.1:{port}"),
        }
    }
}

impl Drop for WsServer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `baml.ws` against a local server, compared with the native client where
/// the native archives are available: headers, text and binary messages in
/// order, a 1 MiB message, close during a pending `next()`, `next()` after
/// close, send after close, close-argument validation, events that arrive
/// before `next()`, a peer close, an abrupt disconnect, a connect timeout,
/// and invalid and refused URLs.
#[test]
fn pack_wasm_websocket_client() {
    let server = WsServer::start();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function show(x: string | uint8array | baml.ws.CloseEvent) -> string {
    match (x) {
        let s: string => `text:${s}`,
        let b: uint8array => `bin:${b.to_hex()}`,
        let c: baml.ws.CloseEvent => `close:${c.code}:${c.reason}`,
    }
}

function recv(ws: baml.ws.WebSocket) -> string {
    show(ws.next()) catch (e) {
        let io: baml.errors.Io => `io:${io.message}`,
    }
}

function open(url: string) -> baml.ws.WebSocket {
    baml.ws.connect(url, map {}) catch (_) {
        _ => baml.sys.panic(`connect ${url} failed`),
    }
}

function try_connect(url: string, ms: int) -> string {
    {
        let _ws = baml.ws.connect(url, map {}, timeout = baml.time.Duration.from_milliseconds(ms));
        "connected"
    } catch (e) {
        let t: baml.errors.Timeout => `timeout:${t.message}`,
        let io: baml.errors.Io => "io",
    }
}

function try_close(ws: baml.ws.WebSocket, code: int, reason: string) -> string {
    {
        ws.close(code, reason);
        "closed"
    } catch (e) {
        let ia: baml.errors.InvalidArgument => `invalid:${ia.message}`,
    }
}

function try_send(ws: baml.ws.WebSocket, data: string) -> string {
    {
        ws.send(data);
        "sent"
    } catch (e) {
        let io: baml.errors.Io => `io:${io.message}`,
    }
}

function main(base: string) -> string {
    let out: string[] = [];

    let ws = baml.ws.connect(`${base}/headers`, map { "X-Test": "hi" }) catch (_) {
        _ => baml.sys.panic("connect failed"),
    };
    out.push(recv(ws));
    out.push(try_send(ws, "one"));
    ws.send("two".to_utf8()) catch (_) { _ => baml.sys.panic("send failed") };
    out.push(try_send(ws, ""));
    out.push(recv(ws));
    out.push(recv(ws));
    out.push(recv(ws));
    let big = "abcdefgh".repeat(131072).to_utf8();
    ws.send(big) catch (_) { _ => baml.sys.panic("send big failed") };
    let back = ws.next() catch (_) { _ => baml.sys.panic("next big failed") };
    out.push(match (back) {
        let b: uint8array => `big:${b.length()}:${b == big}`,
        _ => "big:wrong",
    });
    out.push(try_close(ws, 1005, ""));
    out.push(try_close(ws, 1000, "x".repeat(124)));
    let pending = spawn { recv(ws) };
    baml.sys.sleep(baml.time.Duration.from_milliseconds(50));
    out.push(try_close(ws, 1000, "bye"));
    out.push(await pending);
    out.push(recv(ws));
    out.push(try_send(ws, "late"));
    out.push(try_close(ws, 1000, "again"));

    let p = open(`${base}/push`);
    baml.sys.sleep(baml.time.Duration.from_milliseconds(100));
    out.push(recv(p));
    out.push(recv(p));
    out.push(recv(p));
    out.push(recv(p));
    out.push(recv(p));
    out.push(try_send(p, "late"));

    let d = open(`${base}/drop`);
    out.push(recv(d));
    out.push(recv(d));
    out.push(recv(d));

    out.push(try_connect(`${base}/never`, 200));
    out.push(try_connect("ws://127.0.0.1:1/", 0));
    out.push({
        let _ws = baml.ws.connect("http://example.test/", map {});
        "connected"
    } catch (e) {
        let io: baml.errors.Io => io.message,
        _ => "other",
    });
    out.push({
        let _ws = baml.ws.connect("ws://example.test/", map { "bad name": "v" });
        "connected"
    } catch (e) {
        let io: baml.errors.Io => io.message,
        _ => "other",
    });
    out.join("\n")
}
"#,
    );
    let p = pack_both(project.path(), "wsc", &["main"]);
    let r = run_both(&p, &["--base", &server.base], &[]);
    let expected = [
        "text:hi",
        "sent",
        "sent",
        "text:one",
        "bin:74776f",
        "text:",
        "big:1048576:true",
        "invalid:1005 is not a valid WebSocket close code",
        "invalid:WebSocket close reason is 124 bytes; a close frame carries at most 123",
        "closed",
        "close:1000:bye",
        "close:1000:bye",
        "io:WebSocket send failed: the connection is closed",
        "closed",
        "text:a",
        "text:b",
        "bin:010203",
        "close:4001:server bye",
        "close:4001:server bye",
        "io:WebSocket send failed: the connection is closed",
        "text:x",
        "io:WebSocket receive failed: WebSocket protocol error: Connection reset without closing handshake",
        "close:1006:",
        &format!(
            "timeout:Connecting WebSocket to '{}/never' timed out",
            server.base
        ),
        "io",
        "invalid WebSocket URL 'http://example.test/': unsupported scheme 'http'",
        "invalid WebSocket header name 'bad name': invalid HTTP header name",
    ];
    assert_eq!(
        (r.stdout.as_str(), r.code),
        (format!("{}\n", expected.join("\n")).as_str(), 0),
        "{r:?}"
    );
}

/// A socket the program drops without closing is closed by the host once
/// the collector frees it (wasm only: the native client drops the TCP
/// connection instead, which the server sees as `eof`).
#[test]
fn pack_wasm_websocket_dropped_socket_is_closed() {
    let server = WsServer::start();
    let project = tempfile::tempdir().unwrap();
    let mjs = pack_wasm_only(
        project.path(),
        r#"
function forget(url: string) -> string {
    let ws = baml.ws.connect(url, map {}) catch (_) {
        _ => baml.sys.panic("connect failed"),
    };
    ws.send("ping") catch (_) { _ => baml.sys.panic("send failed") };
    match (ws.next() catch (_) { _ => baml.sys.panic("next failed") }) {
        let s: string => s,
        _ => "not text",
    }
}

function status(base: string) -> string {
    let s = baml.ws.connect(`${base}/status`, map {}) catch (_) {
        _ => baml.sys.panic("status connect failed"),
    };
    let v = match (s.next() catch (_) { _ => baml.sys.panic("status next failed") }) {
        let t: string => t,
        _ => "?",
    };
    s.close(1000, "") catch (_) { _ => baml.sys.panic("status close failed") };
    v
}

function main(base: string) -> string {
    let first = forget(`${base}/record`);
    let tries = 0;
    let seen = status(base);
    while (seen == "open" && tries < 100) {
        let junk: string[] = [];
        let i = 0;
        while (i < 1000) {
            junk.push(i.to_string());
            i += 1;
        }
        baml.sys.sleep(baml.time.Duration.from_milliseconds(20));
        seen = status(base);
        tries += 1;
    }
    `${first}|${seen}`
}
"#,
        "wsdrop",
    );
    let r = run_mjs(&mjs, &["--base", &server.base], &[("BAML_GC_STRESS", "1")]);
    assert_eq!((r.stdout.as_str(), r.code), ("ping|1005\n", 0), "{r:?}");
}

// ============================================================================
// Self-contained `.mjs` (`--wasm-embed`) and `--wasm-names`
// ============================================================================

#[test]
fn pack_wasm_embedded_single_file() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("calc.baml");
    fs::write(&script, "function mul(a: int, b: int) -> int { a * b }\n").unwrap();
    let out = tmp.path().join("embedded.mjs");
    pack(&[
        "pack",
        "--wasm",
        "--wasm-embed",
        "--file",
        script.to_str().unwrap(),
        "mul",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(out.is_file());
    assert!(
        !tmp.path().join("embedded.wasm").exists(),
        "--wasm-embed must not write a .wasm file"
    );

    // The file works on its own, copied anywhere.
    let elsewhere = tempfile::tempdir().unwrap();
    let copy = elsewhere.path().join("copy.mjs");
    fs::copy(&out, &copy).unwrap();
    let r = run_mjs(&copy, &["--a", "6", "--b", "7"], &[]);
    assert_eq!((r.stdout.as_str(), r.code), ("42\n", 0), "{r:?}");

    // `--wasm-names` keeps the name section, so the module is larger.
    let plain = tmp.path().join("plain");
    let named = tmp.path().join("named");
    for (path, extra) in [(&plain, None), (&named, Some("--wasm-names"))] {
        let mut args = vec![
            "pack",
            "--wasm",
            "--file",
            script.to_str().unwrap(),
            "mul",
            "-o",
            path.to_str().unwrap(),
        ];
        args.extend(extra);
        pack(&args);
    }
    let size = |p: &Path| fs::metadata(p.with_extension("wasm")).unwrap().len();
    assert!(
        size(&named) > size(&plain),
        "names: {} bytes, stripped: {} bytes",
        size(&named),
        size(&plain)
    );
    let r = run_mjs(&named.with_extension("mjs"), &["--a", "2", "--b", "3"], &[]);
    assert_eq!(r.stdout, "6\n", "{r:?}");
}

// ============================================================================
// The JavaScript API
// ============================================================================

#[test]
fn pack_wasm_javascript_api() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
class Item {
    name: string,
    qty: int,
}

function total(items: Item[], discount: float = 0.0) -> float {
    let sum = 0.0;
    for (let item in items) {
        sum += item.qty * 1.5;
    }
    sum - discount
}

function shout(path: string) -> string throws baml.errors.Io | baml.errors.ParseError {
    let text = baml.fs.read(path);
    baml.io.println(`read ${text}`);
    baml.fs.write(`${path}.upper`, text.to_upper_case());
    text.to_upper_case()
}

function fail() -> int { throw "nope" }
"#,
    );
    let out = project.path().join("lib");
    pack(&[
        "pack",
        "--wasm",
        "--project-dir",
        project.path().to_str().unwrap(),
        "-f",
        "total",
        "-f",
        "shout",
        "-f",
        "fail",
        "-o",
        out.to_str().unwrap(),
    ]);

    let script = project.path().join("use.mjs");
    fs::write(
        &script,
        r#"
import { call, instantiate, run, programInfo, BamlError } from "./lib.mjs";

const lines = [];
const log = (...v) => lines.push(v.map((x) => typeof x === "string" ? x : JSON.stringify(x)).join(" "));

log(programInfo.mode, programInfo.wasm, programInfo.entryPoints.map((e) => e.name));
log(programInfo.entryPoints[0].params);
log(await call("total", { items: [{ name: "a", qty: 2 }, { name: "b", qty: 4 }], discount: 1 }));
log(await call("total", [[{ name: "a", qty: 1 }]]));
try {
  await call("fail");
  log("no error");
} catch (e) {
  log(e instanceof BamlError, e.kind, e.exitCode, e.message);
}

const out = [];
const rt = await instantiate({
  files: { "/data/in.txt": "quiet" },
  stdout: (b) => out.push(new TextDecoder().decode(b)),
});
log(await rt.call("shout", { path: "/data/in.txt" }));
log(rt.readText("/data/in.txt.upper"), out.join(""));
log(rt.readDir("/data").map((e) => e.name));
rt.close();

const runOut = [];
const code = await run(["total", "--items", '[{"name":"x","qty":2}]'], {
  stdout: (b) => runOut.push(new TextDecoder().decode(b)),
});
log(code, runOut.join(""));
process.stdout.write(lines.join("\n") + "\n");
"#,
    )
    .unwrap();
    let r = to_run(
        &Command::new(node())
            .arg(&script)
            .current_dir(project.path())
            .output()
            .expect("run node"),
    );
    assert_eq!(r.code, 0, "{r:?}");
    let expected = [
        r#"subcommands lib.wasm ["total","shout","fail"]"#,
        r#"[{"name":"items","required":true,"type":"json-array","flag":false},{"name":"discount","required":false,"type":"float","flag":false}]"#,
        "8",
        "1.5",
        "true uncaught 1 nope",
        "QUIET",
        "QUIET read quiet\n",
        r#"["in.txt","in.txt.upper"]"#,
        "0 3.0\n",
    ];
    assert_eq!(r.stdout, format!("{}\n", expected.join("\n")), "{r:?}");
}

// ============================================================================
// Runtime module discovery and flag validation
// ============================================================================

#[test]
fn pack_wasm_runtime_discovery_and_flag_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("hello.baml");
    fs::write(&script, "function main() -> string { \"hi\" }\n").unwrap();
    let file = script.to_str().unwrap();
    let out = tmp.path().join("hello");
    let out_str = out.to_str().unwrap();

    // Default discovery: `target/wasm-runtime/<flavor>/` above the `baml-cli`
    // executable (`target/<profile>/baml-cli`).
    let in_target_profile_dir =
        common::baml_cli().parent().and_then(Path::parent) == Some(target_dir().as_path());
    if in_target_profile_dir {
        let ok = baml_cli_cmd(&["pack", "--wasm", "--file", file, "-o", out_str])
            .env_remove("BAML_WASM_RUNTIME")
            .output()
            .unwrap();
        assert_success(&ok, "pack with default discovery");
        assert!(
            text(&ok.stderr).contains("`full` runtime"),
            "{}",
            text(&ok.stderr)
        );
        let r = run_mjs(&out.with_extension("mjs"), &[], &[]);
        assert_eq!(r.stdout, "hi\n", "{r:?}");
    }

    // A file named explicitly is used as is.
    let lite_file = runtime_dir().join("lite/runtime.wasm");
    let ok = pack(&[
        "pack",
        "--wasm",
        "--wasm-runtime",
        lite_file.to_str().unwrap(),
        "--file",
        file,
        "-o",
        out_str,
    ]);
    assert!(
        text(&ok.stderr).contains("all table slots kept"),
        "{}",
        text(&ok.stderr)
    );

    // The environment variable names a missing path.
    let err = baml_cli_cmd(&["pack", "--wasm", "--file", file, "-o", out_str])
        .env("BAML_WASM_RUNTIME", "/nonexistent/runtime.wasm")
        .output()
        .unwrap();
    assert!(!err.status.success());
    let msg = text(&err.stderr);
    assert!(msg.contains("from `BAML_WASM_RUNTIME`"), "{msg}");
    assert!(msg.contains("build-runtime.sh"), "{msg}");

    // A directory without a module lists what it looked for.
    let empty = tmp.path().join("empty");
    fs::create_dir(&empty).unwrap();
    let (_, msg) = pack_fails(&[
        "pack",
        "--wasm",
        "--wasm-runtime",
        empty.to_str().unwrap(),
        "--file",
        file,
        "-o",
        out_str,
    ]);
    assert!(msg.contains("from `--wasm-runtime`"), "{msg}");
    assert!(msg.contains("full/runtime.relocs.wasm"), "{msg}");

    // A file that is not a runtime module.
    let bogus = tmp.path().join("bogus.wasm");
    fs::write(&bogus, b"not wasm").unwrap();
    let (_, msg) = pack_fails(&[
        "pack",
        "--wasm",
        "--wasm-runtime",
        bogus.to_str().unwrap(),
        "--file",
        file,
        "-o",
        out_str,
    ]);
    assert!(msg.contains("not a usable wasm runtime module"), "{msg}");

    // Flag combinations.
    for (args, expect) in [
        (
            vec!["--wasm-flavor", "lite"],
            "`--wasm-flavor` can only be used with `--wasm`",
        ),
        (
            vec!["--wasm-embed"],
            "`--wasm-embed` can only be used with `--wasm`",
        ),
        (vec!["--wasm", "--native"], "mutually exclusive"),
        (
            vec!["--wasm", "--target", "x86_64-unknown-linux-gnu"],
            "`--target` cannot be used with `--wasm`",
        ),
        (vec!["--target", "wasm32-unknown-unknown"], "Use `--wasm`"),
        (
            vec!["--wasm", "--runtime-lib", "/x.a"],
            "`--runtime-lib` can only be used with `--native`",
        ),
        (vec!["--wasm", "--host-binary", "/x"], "mutually exclusive"),
    ] {
        let mut full = vec!["pack", "--file", file, "-o", out_str];
        full.extend(args.iter().copied());
        let (code, msg) = pack_fails(&full);
        assert_eq!(code, 2, "{args:?}: {msg}");
        assert!(msg.contains(expect), "{args:?}: {msg}");
    }
}

// ============================================================================
// Runtime flavours: a module the `lite` runtime lacks
// ============================================================================

#[test]
fn pack_wasm_lite_flavor_names_missing_module() {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("re.baml");
    fs::write(
        &script,
        "function main(s: string = \"a.b\") -> string { baml.regex.escape(s) }\n",
    )
    .unwrap();
    let file = script.to_str().unwrap();
    let out = tmp.path().join("re");
    let out_str = out.to_str().unwrap();

    let (code, msg) = pack_fails(&[
        "pack",
        "--wasm",
        "--wasm-flavor",
        "lite",
        "--file",
        file,
        "-o",
        out_str,
    ]);
    assert_eq!(code, 1, "{msg}");
    assert!(msg.contains("`baml.regex`"), "{msg}");
    assert!(msg.contains("`lite` wasm runtime module"), "{msg}");
    assert!(msg.contains("--wasm-flavor full"), "{msg}");
    assert!(!out.with_extension("mjs").exists(), "no output on failure");

    pack(&[
        "pack",
        "--wasm",
        "--wasm-flavor",
        "full",
        "--file",
        file,
        "-o",
        out_str,
    ]);
    let r = run_mjs(&out.with_extension("mjs"), &[], &[]);
    assert_eq!(r.stdout, "a\\.b\n", "{r:?}");

    // A program that needs no optional module packs against `lite`, and the
    // result is smaller.
    let plain = tmp.path().join("plain.baml");
    fs::write(&plain, "function main() -> int { 1 + 2 }\n").unwrap();
    let mut sizes = Vec::new();
    for flavor in ["full", "lite"] {
        let o = tmp.path().join(format!("plain_{flavor}"));
        pack(&[
            "pack",
            "--wasm",
            "--wasm-flavor",
            flavor,
            "--file",
            plain.to_str().unwrap(),
            "-o",
            o.to_str().unwrap(),
        ]);
        let r = run_mjs(&o.with_extension("mjs"), &[], &[]);
        assert_eq!(r.stdout, "3\n", "{flavor}: {r:?}");
        sizes.push(fs::metadata(o.with_extension("wasm")).unwrap().len());
    }
    assert!(
        sizes[1] <= sizes[0],
        "lite {} > full {}",
        sizes[1],
        sizes[0]
    );
}

// ============================================================================
// Runtime compilation (`reflect.Package.compile`)
// ============================================================================

/// Asserts the `compiler` runtime flavour is built (`build-runtime.sh
/// --flavor compiler`); `baml pack --wasm` picks it for a program that
/// reaches `reflect.Package.compile`.
fn require_compiler_runtime() {
    let p = runtime_dir().join("compiler").join("runtime.relocs.wasm");
    assert!(
        p.is_file(),
        "the wasm runtime module {} is missing. Build it with \
         `crates/bex2_wasm/build-runtime-all.sh` (nextest runs it as the setup script) or \
         `crates/bex2_wasm/build-runtime.sh --flavor compiler`.",
        p.display()
    );
}

/// Packs `source` for wasm only and returns the `.mjs` path.
fn pack_wasm_only(dir: &Path, source: &str, name: &str) -> PathBuf {
    common::write_project(dir, source);
    let out = dir.join(name);
    pack(&[
        "pack",
        "--wasm",
        "--project-dir",
        dir.to_str().unwrap(),
        "main",
        "-o",
        out.to_str().unwrap(),
    ]);
    out.with_extension("mjs")
}

/// A packed program compiles source at run time, loads the module, and
/// calls into it: functions, classes, top-level initialization, and
/// diagnostics for source that does not compile.
#[test]
fn pack_wasm_package_compile_runs_compiled_code() {
    require_compiler_runtime();
    let project = tempfile::tempdir().unwrap();
    let mjs = pack_wasm_only(
        project.path(),
        r####"
function main(n: int = 5) -> string throws unknown {
    let pkg = reflect.Package.compile({ "math.baml": `
const BASE = 100

class Pair {
  left int
  right int
}

function add(a: int, b: int) -> int { a + b + BASE }

function fib(n: int) -> int {
  if (n < 2) { n } else { fib(n - 1) + fib(n - 2) }
}

function describe(n: int) -> string {
  let p = Pair { left: n, right: fib(n) };
  "pair " + p.left.to_string() + "," + p.right.to_string()
}
` });
    let add = pkg.get_function<(int, int) -> int>("add");
    let fib = pkg.get_function<(int) -> int>("fib");
    let describe = pkg.get_function<(int) -> string>("describe");
    baml.io.println("classes " + pkg.classes().length().to_string());
    add(1, 2).to_string() + " " + fib(20).to_string() + " " + describe(n)
}
"####,
        "compiler",
    );
    let r = run_mjs(&mjs, &[], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "classes 1\n103 6765 pair 5,5\n", "{r:?}");

    let r = run_mjs(&mjs, &["--n", "10"], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "classes 1\n103 6765 pair 10,55\n", "{r:?}");

    // The same under collector stress: compiled code's frames and the new
    // module's site table must be walked correctly.
    let r = run_mjs(&mjs, &[], &[("BAML_GC_STRESS", "1")]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "classes 1\n103 6765 pair 5,5\n", "{r:?}");
}

/// A compiled package mounts the packed program (`Package.current()`), uses
/// its classes and functions, and implements its interface; a second
/// compiled package mounts the first.
#[test]
fn pack_wasm_package_compile_mounts_host_and_dynamic_packages() {
    require_compiler_runtime();
    let project = tempfile::tempdir().unwrap();
    let mjs = pack_wasm_only(
        project.path(),
        r####"
class AgentState {
  goal string
  history string[]
}

interface AgentAction {
  summary string
}

function Plan(state: AgentState) -> string {
  "packed plan: " + state.goal
}

function main() -> string throws unknown {
  let skill = reflect.Package.compile(
    { "skill.baml": `
class PlanThenAct {
  summary string
  steps string[]
  implements app.AgentAction {}
}

function Run(state: app.AgentState) -> PlanThenAct {
  PlanThenAct { summary: app.Plan(state), steps: [] }
}

function Twice(n: int) -> int { n * 2 }
` },
    packages = { "app": reflect.Package.current() },
  )
  let run = skill.get_function<(AgentState) -> AgentAction>("root.Run")
  let outer = reflect.Package.compile(
    { "outer.baml": `function Quad(n: int) -> int { skill.Twice(skill.Twice(n)) }` },
    packages = { "skill": skill },
  )
  let quad = outer.get_function<(int) -> int>("Quad")
  run(AgentState { goal: "wasm", history: [] }).summary + " / " + quad(3).to_string()
}
"####,
        "mounts",
    );
    let r = run_mjs(&mjs, &[], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "packed plan: wasm / 12\n", "{r:?}");
}

/// Source that does not compile throws `reflect.errors.CompilationError`,
/// which the program can catch, and the runtime keeps working afterwards.
#[test]
fn pack_wasm_package_compile_reports_diagnostics() {
    require_compiler_runtime();
    let project = tempfile::tempdir().unwrap();
    let mjs = pack_wasm_only(
        project.path(),
        r####"
function main() -> string throws unknown {
    let first = {
        reflect.Package.compile({ "bad.baml": "function broken() -> int { \"not an int\" }" });
        "compiled"
    } catch (e) {
        let err: reflect.errors.CompilationError => `error ${err.diagnostics.length() > 0}`,
    };
    let pkg = reflect.Package.compile({ "ok.baml": "function one() -> int { 1 }" });
    let one = pkg.get_function<() -> int>("one");
    first + " then " + one().to_string()
}
"####,
        "diagnostics",
    );
    let r = run_mjs(&mjs, &[], &[]);
    assert_eq!(r.code, 0, "{r:?}");
    assert_eq!(r.stdout, "error true then 1\n", "{r:?}");
}

/// A program that reaches `reflect.Package.compile` cannot be linked against
/// a runtime module without the compiler; the error says what to do.
#[test]
fn pack_wasm_package_compile_needs_the_compiler_flavor() {
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main() -> int throws unknown {
    let pkg = reflect.Package.compile({ "a.baml": "function one() -> int { 1 }" });
    pkg.get_function<() -> int>("one")()
}
"#,
    );
    let out = project.path().join("nocompiler");
    let (_, msg) = pack_fails(&[
        "pack",
        "--wasm",
        "--wasm-flavor",
        "full",
        "--project-dir",
        project.path().to_str().unwrap(),
        "main",
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(msg.contains("reflect.Package.compile"), "{msg}");
    assert!(msg.contains("--wasm-flavor compiler"), "{msg}");
}

// ============================================================================
// Heap exhaustion
// ============================================================================

/// A program that outgrows the heap limit fails with an out-of-memory error
/// that names the limit and how to raise it, not with a bare trap.
#[test]
fn pack_wasm_heap_exhaustion_is_reported_as_out_of_memory() {
    let project = tempfile::tempdir().unwrap();
    let mjs = pack_wasm_only(
        project.path(),
        r#"
function main() -> int {
    let keep: string[][] = [];
    let i = 0;
    while (true) {
        let chunk: string[] = [];
        let j = 0;
        while (j < 10000) {
            chunk.push("item " + (i * 10000 + j).to_string());
            j += 1;
        }
        keep.push(chunk);
        i += 1;
    }
    i
}
"#,
        "oom",
    );
    let r = run_mjs(&mjs, &[], &[("BAML_MAX_HEAP_BYTES", "67108864")]);
    assert_eq!(r.code, 1, "{r:?}");
    assert_eq!(r.stdout, "", "{r:?}");
    let last = r.stderr.lines().last().unwrap_or_default();
    assert!(last.starts_with("error: out of memory: the "), "{r:?}");
    assert!(last.contains("the heap limit is 67108864 bytes"), "{r:?}");
    assert!(
        last.ends_with("Set BAML_MAX_HEAP_BYTES to raise it."),
        "{r:?}"
    );
}
