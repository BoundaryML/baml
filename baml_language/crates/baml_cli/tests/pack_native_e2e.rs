//! End-to-end tests for `baml pack --native` (Cranelift AOT compilation +
//! static linking against `libbex2_runtime.a` / `bex2_runtime.lib`).

mod common;

use std::{
    collections::hash_map::DefaultHasher,
    fs::{self, OpenOptions},
    hash::{Hash, Hasher},
    io::{ErrorKind, Write},
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    sync::OnceLock,
    thread,
    time::{Duration, Instant, SystemTime},
};

const STD_CRATES: &[&str] = &[
    "std_core",
    "std_env",
    "std_io",
    "std_sys",
    "std_process",
    "std_fs",
    "std_net",
    "std_http",
    "std_ws",
    "std_json",
    "std_time",
    "std_random",
    "std_regex",
    "std_crypto",
    "std_csv",
    "std_toml",
    "std_url",
    "std_yaml",
    "std_glob",
    "std_archive",
    "std_sap",
];

struct NativeBuiltPaths {
    baml_cli: PathBuf,
    runtime_lib: PathBuf,
    #[allow(dead_code)]
    std_lib_dir: PathBuf,
}

static NATIVE_BUILT: OnceLock<NativeBuiltPaths> = OnceLock::new();

fn runtime_lib_filename() -> &'static str {
    if cfg!(windows) {
        "bex2_runtime.lib"
    } else {
        "libbex2_runtime.a"
    }
}

fn std_lib_filename(crate_name: &str) -> String {
    if cfg!(windows) {
        format!("{crate_name}.lib")
    } else {
        format!("lib{crate_name}.a")
    }
}

/// Cross-process lockfile guard so parallel nextest processes running the
/// fallback `cargo build` never race while writing `libbex2_runtime.a`.
struct BuildLock {
    path: PathBuf,
}

impl BuildLock {
    fn acquire(lock_path: PathBuf) -> Self {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent).expect("create lock directory");
        }
        let deadline = Instant::now() + Duration::from_secs(300);
        let stale_after = Duration::from_secs(600);
        loop {
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&lock_path)
            {
                Ok(mut file) => {
                    let _ = writeln!(file, "pid={}", std::process::id());
                    return Self { path: lock_path };
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    if let Ok(meta) = fs::metadata(&lock_path)
                        && let Ok(modified) = meta.modified()
                        && SystemTime::now()
                            .duration_since(modified)
                            .is_ok_and(|age| age > stale_after)
                    {
                        let _ = fs::remove_file(&lock_path);
                        continue;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "timed out waiting for bex2_runtime build lock at {}",
                        lock_path.display()
                    );
                    thread::sleep(Duration::from_millis(100));
                }
                Err(err) => {
                    panic!(
                        "failed to acquire build lock at {}: {err}",
                        lock_path.display()
                    );
                }
            }
        }
    }
}

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

/// Infer `(optional_target_triple, profile_name)` from `bin_dir` relative to
/// Cargo's target directory (`target/<profile>` vs `target/<triple>/<profile>`).
fn detect_target_and_profile(bin_dir: &Path, target_root: &Path) -> (Option<String>, String) {
    let norm_bin = fs::canonicalize(bin_dir).unwrap_or_else(|_| bin_dir.to_path_buf());
    let norm_root = fs::canonicalize(target_root).unwrap_or_else(|_| target_root.to_path_buf());

    if let Ok(rel) = norm_bin.strip_prefix(&norm_root) {
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str().map(str::to_string),
                _ => None,
            })
            .collect();
        match parts.as_slice() {
            [profile] => return (None, profile.clone()),
            [triple, profile] => return (Some(triple.clone()), profile.clone()),
            _ => {}
        }
    }

    let profile = bin_dir
        .file_name()
        .and_then(|n| n.to_str())
        .expect("target profile dir name")
        .to_string();
    (None, profile)
}

/// Ensure `bex2_runtime` staticlib (with `entry,checks`) and all 20 `std_*`
/// static archives are built in one unified Cargo invocation into the exact
/// same directory as `baml-cli` so sibling auto-discovery works without extra
/// configuration.
fn ensure_native_built() -> &'static NativeBuiltPaths {
    NATIVE_BUILT.get_or_init(|| {
        let baml_cli = common::baml_cli();
        let bin_dir = baml_cli
            .parent()
            .expect("CARGO_BIN_EXE_baml-cli should have a parent directory")
            .to_path_buf();
        let runtime_lib = bin_dir.join(runtime_lib_filename());
        let all_std_present = || {
            STD_CRATES
                .iter()
                .all(|c| bin_dir.join(std_lib_filename(c)).is_file())
        };

        let setup_prebuilt =
            std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1");
        if !(setup_prebuilt && runtime_lib.is_file() && all_std_present()) {
            let tmpdir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
            let target_root = tmpdir
                .parent()
                .expect("CARGO_TARGET_TMPDIR should sit directly under target/");
            let (target_triple, profile_name) = detect_target_and_profile(&bin_dir, target_root);

            let mut hasher = DefaultHasher::new();
            bin_dir.hash(&mut hasher);
            let lock_path = tmpdir.join(format!("baml-runtime-lib-{:016x}.lock", hasher.finish()));
            let _lock = BuildLock::acquire(lock_path);

            let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
            let mut build = Command::new(&cargo);
            build.args(["build", "-p", "bex2_runtime"]);
            for crate_name in STD_CRATES {
                build.args(["-p", crate_name]);
            }
            build.args(["--features", "bex2_runtime/entry,bex2_runtime/checks"]);
            if let Some(triple) = &target_triple {
                build.args(["--target", triple]);
            }
            match profile_name.as_str() {
                "debug" => {}
                "release" => {
                    build.arg("--release");
                }
                other => {
                    build.args(["--profile", other]);
                }
            }
            let status = build
                .status()
                .expect("spawn unified cargo build for bex2_runtime + std_*");
            assert!(
                status.success(),
                "unified cargo build for bex2_runtime + std_* failed for target={target_triple:?}, profile=`{profile_name}`"
            );
        }

        assert!(
            runtime_lib.is_file(),
            "expected static runtime at {}",
            runtime_lib.display()
        );
        for crate_name in STD_CRATES {
            let path = bin_dir.join(std_lib_filename(crate_name));
            assert!(
                path.is_file(),
                "expected static stdlib archive `{crate_name}` at {}",
                path.display()
            );
        }

        NativeBuiltPaths {
            baml_cli,
            runtime_lib,
            std_lib_dir: bin_dir,
        }
    })
}

fn baml_cli_cmd(baml_cli: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new(baml_cli);
    cmd.args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env_remove("BAML_RUNTIME_LIB")
        .env_remove("BAML_NATIVE_STD_LIB_DIR");
    cmd
}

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
            "pack",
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
    let pack = baml_cli_cmd(&built.baml_cli, &["pack", "main", "--native"])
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
            "pack",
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
            "pack",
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
            "pack",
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
// 5. CLI flag error tests
// ============================================================================

#[test]
fn pack_native_flag_validation_errors() {
    let baml_cli = common::baml_cli();

    // `--native` + `--host-binary` rejected with usage exit code (2).
    let out1 = baml_cli_cmd(
        &baml_cli,
        &[
            "pack",
            "main",
            "--native",
            "--host-binary",
            "/tmp/fake-host",
        ],
    )
    .output()
    .expect("spawn baml-cli");
    assert_eq!(
        out1.status.code(),
        Some(2),
        "expected usage exit code 2, got {:?}\nstderr: {}",
        out1.status.code(),
        String::from_utf8_lossy(&out1.stderr)
    );
    let stderr1 = String::from_utf8_lossy(&out1.stderr);
    assert!(stderr1.contains("--native"), "stderr: {stderr1}");
    assert!(stderr1.contains("--host-binary"), "stderr: {stderr1}");

    // `--runtime-lib` without `--native` rejected with usage exit code (2).
    let out2 = baml_cli_cmd(
        &baml_cli,
        &["pack", "main", "--runtime-lib", "/tmp/libbex2_runtime.a"],
    )
    .output()
    .expect("spawn baml-cli");
    assert_eq!(
        out2.status.code(),
        Some(2),
        "expected usage exit code 2, got {:?}\nstderr: {}",
        out2.status.code(),
        String::from_utf8_lossy(&out2.stderr)
    );
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(stderr2.contains("--runtime-lib"), "stderr: {stderr2}");
    assert!(stderr2.contains("--native"), "stderr: {stderr2}");

    // `--native` + `--embed-telemetry` rejected with usage exit code (2).
    let out3 = baml_cli_cmd(
        &baml_cli,
        &["pack", "main", "--native", "--embed-telemetry"],
    )
    .output()
    .expect("spawn baml-cli");
    assert_eq!(
        out3.status.code(),
        Some(2),
        "expected usage exit code 2, got {:?}\nstderr: {}",
        out3.status.code(),
        String::from_utf8_lossy(&out3.stderr)
    );
    let stderr3 = String::from_utf8_lossy(&out3.stderr);
    assert!(stderr3.contains("--embed-telemetry"), "stderr: {stderr3}");
    assert!(stderr3.contains("--native"), "stderr: {stderr3}");

    // `--std-lib-dir` without `--native` rejected with usage exit code (2).
    let out4 = baml_cli_cmd(&baml_cli, &["pack", "main", "--std-lib-dir", "/tmp"])
        .output()
        .expect("spawn baml-cli");
    assert_eq!(
        out4.status.code(),
        Some(2),
        "expected usage exit code 2, got {:?}\nstderr: {}",
        out4.status.code(),
        String::from_utf8_lossy(&out4.stderr)
    );
    let stderr4 = String::from_utf8_lossy(&out4.stderr);
    assert!(stderr4.contains("--std-lib-dir"), "stderr: {stderr4}");
    assert!(stderr4.contains("--native"), "stderr: {stderr4}");
}

// ============================================================================
// 5. Packed native binary running multi-worker `spawn` / `await`
// ============================================================================

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn pack_native_multi_worker_spawn_await() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function par_sum(lo: int, hi: int) -> int throws never {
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

function main(n: int = 1000) -> int throws never {
    par_sum(1, n + 1)
}
"#,
    );

    let out_bin = project.path().join("par_sum_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "pack",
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

    let run_out = Command::new(&out_bin)
        .args(["--n", "2000"])
        .env("BAML_WORKERS", "4")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run packed multi-worker binary");
    assert!(
        run_out.status.success(),
        "packed binary failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr),
    );
    // sum(1..=2000) = 2000 * 2001 / 2 = 2001000
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "2001000");
}

// ============================================================================
// 6. Zero-Tokio gate: pure compute + spawn/await/sleep links ZERO Tokio symbols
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
            "pack",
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
// 7. Async I/O E2E: concurrent fs + loopback HTTP + TCP + cancellation + GC stress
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
            "pack",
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
// 8. Per-capability symbol isolation: `baml.fs`-only binary excludes HTTP/WS/TLS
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
            "pack",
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
// 9. BigInt JSON serialization & `class Timing { millis: bigint }` return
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
            "pack",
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
fn pack_native_excludes_tests_and_panics_on_unimplemented_builtin() {
    let built = ensure_native_built();
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
function main(call_unimplemented: bool = false) -> int {
    if (call_unimplemented) {
        let _ = trace.current_span_id();
    }
    42
}

test "unreachable test using unimplemented builtin" {
    let s = trace.current_span_id();
    assert.is_true(s == null);
}
"#,
    );

    let out_bin = project.path().join("exclude_tests_bin");
    let pack_out = baml_cli_cmd(
        &built.baml_cli,
        &[
            "pack",
            "main",
            "--native",
            "--project-dir",
            project.path().to_str().unwrap(),
            "-o",
            out_bin.to_str().unwrap(),
        ],
    )
    .output()
    .expect("run baml pack --native with test block and guarded unimplemented builtin call");
    assert!(
        pack_out.status.success(),
        "baml pack --native failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&pack_out.stdout),
        String::from_utf8_lossy(&pack_out.stderr),
    );

    // 1. Default invocation succeeds (test block excluded; guarded unimplemented branch not taken).
    let ok_out = run_native_binary(&out_bin, &[]);
    assert!(
        ok_out.status.success(),
        "binary failed on default path:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&ok_out.stdout),
        String::from_utf8_lossy(&ok_out.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&ok_out.stdout).trim(), "42");

    // 2. Taking the unimplemented builtin branch panics loudly at runtime.
    let panic_out = run_native_binary(&out_bin, &["--call_unimplemented"]);
    assert!(
        !panic_out.status.success(),
        "expected runtime panic when invoking unimplemented native builtin"
    );
    let stderr = String::from_utf8_lossy(&panic_out.stderr);
    assert!(
        stderr.contains("UNIMPLEMENTED_NATIVE_STDLIB"),
        "expected UNIMPLEMENTED_NATIVE_STDLIB panic message, got stderr:\n{stderr}"
    );
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[test]
fn test_native_baml_url_suite_and_tree_shaking() {
    let built = ensure_native_built();

    // 1. Run a real `baml test --native` suite exercising `baml.url` end-to-end.
    let project = tempfile::tempdir().unwrap();
    common::write_project(
        project.path(),
        r#"
test "url_parse_and_join" {
    let base = baml.url.parse("HTTPS://EXAMPLE.COM:443/docs/v1/guide.html");
    assert.equal(base.to_string(), "https://example.com/docs/v1/guide.html");
    let api = base.join("../v2/items")
        .append_query_pair("tag", "a&b")
        .append_query_pair("limit", "25");
    assert.equal(api.as_str(), "https://example.com/docs/v2/items?tag=a%26b&limit=25");
    assert.equal(base.origin() == api.origin(), true);
}

test "url_idna_ipv4_ipv6_and_origins" {
    let idn = baml.url.parse("https://MÜNCHEN.de");
    assert.equal(idn.domain(), "xn--mnchen-3ya.de");
    let v4 = baml.url.parse("http://127.1/");
    assert.equal(v4.host_str(), "127.0.0.1");
    let v6 = baml.url.parse("http://[2001:0db8:0000:0000::1]/");
    assert.equal(v6.host_str(), "[2001:db8::1]");
    let f1 = baml.url.parse("file:///tmp/a").origin();
    let f2 = baml.url.parse("file:///tmp/a").origin();
    assert.equal(f1.is_opaque(), true);
    assert.equal(f1.to_string(), "null");
    assert.equal(f1 == f1, true);
    assert.equal(f1 == f2, false);
}

test "url_setters_map_sort_json_and_codecs" {
    let u = baml.url.parse("https://b.example.com/old?k=1#frag");
    let u2 = u.with_host("a.example.com").with_path("/new").with_query_pairs([]).with_fragment(null);
    assert.equal(u.as_str(), "https://b.example.com/old?k=1#frag");
    assert.equal(u2.as_str(), "https://a.example.com/new");
    assert.equal(u2.query(), null);

    let m: map<baml.url.Url, string> = {};
    m[u2] = "hit";
    assert.equal(m.get(baml.url.parse("HTTPS://A.EXAMPLE.COM:443/new")), "hit");

    let list: baml.url.Url[] = [u, u2];
    list.sort();
    assert.equal(list[0], u2);
    assert.equal(list[1], u);

    let encoded = baml.json.stringify(u2);
    assert.equal(encoded, "\"https://a.example.com/new\"");
    let decoded = baml.json.decode<baml.url.Url>(encoded);
    assert.equal(decoded, u2);

    let req = baml.http.Request.from_url(u2);
    assert.equal(req.url, "https://a.example.com/new");

    assert.equal(baml.url.form_urlencode([("a", "1 2")]), "a=1+2");
    assert.equal(baml.url.form_urldecode("a=1+2"), [("a", "1 2")]);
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
    assert!(stdout.contains("PASS root::url_parse_and_join"), "{stdout}");
    assert!(
        stdout.contains("PASS root::url_idna_ipv4_ipv6_and_origins"),
        "{stdout}"
    );
    assert!(
        stdout.contains("PASS root::url_setters_map_sort_json_and_codecs"),
        "{stdout}"
    );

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
            "pack",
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
