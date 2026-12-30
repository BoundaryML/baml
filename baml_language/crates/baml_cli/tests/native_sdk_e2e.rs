//! End to end for the native back end of the Python and TypeScript
//! generators: `baml bridge build` with `backend = "native"`, `baml build
//! --shared` of the same project, then the host tests in
//! `fixtures/native_sdk/{py,ts}` import the generated package and call the
//! library (sync and async calls, many at once, cancellation, timeouts, a
//! thrown class, panics, refused arguments, unknown values, unions, and a
//! script that exits by itself), and the stress project in
//! `fixtures/native_sdk_stress` (names that collide with the generated code,
//! every nesting of alias, optional and union), whose packages must also
//! type-check.
//!
//! The host toolchains are not part of the workspace, so each test runs only
//! when told where they are, and says so when it skips:
//! - `BAML_NATIVE_E2E_PYTHON`: a Python with pydantic, pytest and
//!   pytest-asyncio (cffi optional; `BAML_NATIVE_NO_CFFI=1` forces ctypes);
//!   `BAML_NATIVE_E2E_PYRIGHT_PYTHON` optionally names the one pyright
//!   runs with (it needs `baml_bridge` for today's package to resolve);
//! - `BAML_NATIVE_E2E_NODE_MODULES`: a `node_modules` with koffi, vitest and
//!   typescript.
//!
//! Time limits: each host run (a pytest or vitest suite, tsc, a script) is
//! killed with its process group after `BAML_NATIVE_E2E_RUN_TIMEOUT_SECS`
//! (default 900), and each host test ends the run with its name after
//! `BAML_NATIVE_E2E_TEST_TIMEOUT_SECS` (default 120): vitest through a
//! watchdog thread in a setup file, pytest through pytest-timeout's thread
//! method when the Python has pytest-timeout. A native call that never
//! returns then fails the test with a message instead of holding the job.
//!
//! Functions that wait need task switching, which the native runtime has on
//! aarch64 and x86-64.
#![cfg(all(unix, any(target_arch = "aarch64", target_arch = "x86_64")))]
// The tests report host test output and why they skip.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod common;

use std::{
    fmt::Write as _,
    fs,
    io::Read,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
    time::{Duration, Instant},
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native_sdk");

struct Project {
    dir: PathBuf,
    lib: PathBuf,
    /// Packed from the program with `Address.zip` a float, `with_default`'s
    /// parameters swapped and `echo_lit`'s members reordered: functions that
    /// reach what changed must refuse to run (the reorder alone is harmless).
    lib_v2: PathBuf,
}

static PROJECT: OnceLock<Project> = OnceLock::new();

fn cli(args: &[&str]) -> std::process::Output {
    Command::new(common::baml_cli())
        .args(args)
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .output()
        .expect("run baml-cli")
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

/// The archives `pack --shared` links: `libbex2_boundary.a` (built with
/// its `library` feature, in its own cargo invocation so it does not get
/// `bex2_runtime`'s `entry`, then copied aside: a later build without the
/// feature overwrites it) and the `libstd_*.a` archives of the standard
/// library. `BAML_BOUNDARY_LIB` and `BAML_NATIVE_STD_LIB_DIR` name prebuilt
/// ones (as `bex2_boundary/tests/run-skeleton.sh` sets them).
struct Libs {
    boundary: PathBuf,
    std_dir: PathBuf,
}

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
    "std_yaml",
    "std_glob",
    "std_archive",
    "std_sap",
];

fn ensure_libs() -> &'static Libs {
    static LIBS: OnceLock<Libs> = OnceLock::new();
    LIBS.get_or_init(|| {
        let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
        if let (Ok(b), Ok(s)) = (
            std::env::var("BAML_BOUNDARY_LIB"),
            std::env::var("BAML_NATIVE_STD_LIB_DIR"),
        ) {
            return Libs {
                boundary: PathBuf::from(b),
                std_dir: PathBuf::from(s),
            };
        }
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        // Derive the Cargo target triple and profile directory from `bin_dir`
        // (`<target_dir>/<profile>` or `<target_dir>/<triple>/<profile>`), so
        // profiles like `fasttest` (which enable debug assertions) build their
        // archives into the same directory `bin_dir` points at.
        let target_root = Path::new(env!("CARGO_TARGET_TMPDIR")).parent();
        let (target_triple, profile_dir): (Option<String>, Option<String>) = target_root
            .and_then(|root| bin_dir.strip_prefix(root).ok())
            .map(|rel| {
                let parts: Vec<&str> = rel.iter().filter_map(|p| p.to_str()).collect();
                match parts.as_slice() {
                    [profile] => (None, Some((*profile).to_string())),
                    [triple, profile] => {
                        (Some((*triple).to_string()), Some((*profile).to_string()))
                    }
                    _ => (
                        None,
                        bin_dir
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(str::to_string),
                    ),
                }
            })
            .unwrap_or_else(|| {
                (
                    None,
                    bin_dir
                        .file_name()
                        .and_then(|s| s.to_str())
                        .map(str::to_string),
                )
            });
        let build = |args: &[&str]| {
            let mut cmd = Command::new(&cargo);
            cmd.arg("build").args(args);
            match profile_dir.as_deref() {
                Some("debug") => {}
                Some("release") => {
                    cmd.arg("--release");
                }
                Some(profile) => {
                    cmd.args(["--profile", profile]);
                }
                None if !cfg!(debug_assertions) => {
                    cmd.arg("--release");
                }
                None => {}
            }
            if let Some(triple) = target_triple.as_deref() {
                cmd.args(["--target", triple]);
            }
            assert!(
                cmd.status().expect("spawn cargo").success(),
                "cargo build {args:?} failed"
            );
        };
        let prebuilt = std::env::var("BAML_RUNTIME_LIB_PREBUILT").is_ok_and(|v| v == "1");
        let all_std_present = STD_CRATES
            .iter()
            .all(|c| bin_dir.join(format!("lib{c}.a")).is_file());
        if !(prebuilt && all_std_present) {
            let mut std_args = Vec::new();
            for c in STD_CRATES {
                std_args.extend(["-p", c]);
            }
            build(&std_args);
        }
        let boundary = if let Some(explicit) = std::env::var_os("BAML_NATIVE_BOUNDARY_LIB")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_file())
        {
            explicit
        } else {
            let bin_boundary = bin_dir.join("libbex2_boundary.a");
            if !(prebuilt && bin_boundary.is_file()) {
                build(&["-p", "bex2_boundary", "--features", "library"]);
            }
            let aside = bin_dir.join("native-sdk-e2e");
            fs::create_dir_all(&aside).unwrap();
            let boundary = aside.join("libbex2_boundary.a");
            let tmp_boundary = aside.join(format!("libbex2_boundary.{}.a.tmp", std::process::id()));
            fs::copy(&bin_boundary, &tmp_boundary).unwrap();
            fs::rename(&tmp_boundary, &boundary).unwrap();
            boundary
        };
        Libs {
            boundary,
            std_dir: bin_dir,
        }
    })
}

/// Generates both SDKs and packs the library, once.
fn project() -> &'static Project {
    PROJECT.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_sdk_e2e")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        copy_dir(Path::new(FIXTURE), &dir);
        fs::write(
            dir.join("baml.toml"),
            "[package]\nname = \"native_sdk\"\n\n\
             [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\nbackend = \"native\"\n\n\
             [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\nbackend = \"native\"\n\n\
             [bridge.py_twin]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\npackage_name = \"twin_sdk\"\nbackend = \"native\"\n\n\
             [bridge.ts_twin]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\npackage_name = \"twin_sdk\"\nbackend = \"native\"\n",
        )
        .unwrap();
        let d = dir.to_str().unwrap();
        let out = cli(&["bridge", "build", "--sdk-only", "--project-dir", d]);
        assert!(
            out.status.success(),
            "generate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let lib = dir.join(if cfg!(target_os = "macos") {
            "libnative_sdk.dylib"
        } else {
            "libnative_sdk.so"
        });
        pack(&dir, &lib);
        let v2 = dir.join("v2");
        fs::create_dir_all(v2.join("baml_src")).unwrap();
        fs::write(v2.join("baml.toml"), "[package]\nname = \"native_sdk\"\n").unwrap();
        fs::copy(dir.join("baml_src/complex.baml"), v2.join("baml_src/complex.baml")).unwrap();
        let main = fs::read_to_string(dir.join("baml_src/main.baml")).unwrap();
        let changed = main
            .replace("  zip: int", "  zip: float")
            .replace("\"red\" | \"green\"", "\"green\" | \"red\"")
            .replace("  code: int\n  message: string", "  message: string\n  code: int")
            .replace("  Happy\n  Sad", "  Sad\n  Happy")
            .replace("  n: int\n  s: string", "  s: string\n  n: int")
            .replace("  old_name: string\n}", "  new_name: string\n}")
            .replace("old_name: \"x\"", "new_name: \"x\"")
            .replace("  a: int?\n  b: string", "  c: int?\n  b: string")
            .replace("OptRen { a: 1", "OptRen { c: 1")
            .replace(
                "function with_default(a: int, b: int = 10)",
                "function with_default(b: int, a: int = 10)",
            )
            // The first site of each shared function type is left out.
            .replace("function site_a_cb(", "function site_gone_cb(")
            .replace("function site_a_fn(", "function site_gone_fn(");
        assert_ne!(changed, main);
        fs::write(v2.join("baml_src/main.baml"), changed).unwrap();
        let lib_v2 = v2.join(lib.file_name().unwrap());
        pack(&v2, &lib_v2);
        Project { dir, lib, lib_v2 }
    })
}

fn pack(dir: &Path, out: &Path) {
    let libs = ensure_libs();
    let res = cli(&[
        "build",
        "--shared",
        "--project-dir",
        dir.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--boundary-lib",
        libs.boundary.to_str().unwrap(),
        "--std-lib-dir",
        libs.std_dir.to_str().unwrap(),
    ]);
    assert!(
        res.status.success(),
        "build --shared failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );
}

/// Seconds one host run (a whole pytest or vitest suite, tsc, a script)
/// may take: `BAML_NATIVE_E2E_RUN_TIMEOUT_SECS`, default 900.
fn run_limit() -> Duration {
    Duration::from_secs(
        std::env::var("BAML_NATIVE_E2E_RUN_TIMEOUT_SECS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(900),
    )
}

/// Seconds one host test may take before the run is ended with its name:
/// `BAML_NATIVE_E2E_TEST_TIMEOUT_SECS`, default 120. A native call that
/// never returns blocks the test runner's own timers, so this is enforced
/// from outside the blocked thread (vitest: [`VITEST_WATCHDOG`]; pytest:
/// pytest-timeout's thread method, when installed).
fn test_limit_secs() -> u64 {
    std::env::var("BAML_NATIVE_E2E_TEST_TIMEOUT_SECS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(120)
}

/// Runs a host command in its own process group, with [`run_limit`]: past
/// it the whole group is killed and the test fails with what the command
/// printed, instead of holding the job.
fn run(cmd: &mut Command, what: &str) {
    cmd.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);
    let mut child = cmd.spawn().unwrap_or_else(|e| panic!("{what}: {e}"));
    let drain = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    };
    let out = drain(Box::new(child.stdout.take().expect("stdout")));
    let err = drain(Box::new(child.stderr.take().expect("stderr")));
    let limit = run_limit();
    let start = Instant::now();
    let pgid = format!("-{}", child.id());
    let kill_group = || {
        let _ = Command::new("kill").args(["-KILL", &pgid]).status();
    };
    let mut status = loop {
        if let Some(st) = child.try_wait().unwrap_or_else(|e| panic!("{what}: {e}")) {
            if !st.success() {
                // Terminate any surviving forked child still holding stdout/stderr.
                kill_group();
            }
            break Some(st);
        }
        if start.elapsed() > limit {
            kill_group();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // Keep the deadline active while draining stdout/stderr in case a forked
    // descendant kept inherited descriptors open after the parent exited.
    while !(out.is_finished() && err.is_finished()) {
        if start.elapsed() > limit {
            kill_group();
            status = None;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let stdout = String::from_utf8_lossy(&out.join().unwrap_or_default()).into_owned();
    let stderr = String::from_utf8_lossy(&err.join().unwrap_or_default()).into_owned();
    match status {
        None => panic!(
            "{what} did not finish within {} s and was killed (a native call that never returns?):\n{stdout}\n{stderr}",
            limit.as_secs()
        ),
        Some(st) => assert!(st.success(), "{what} failed:\n{stdout}\n{stderr}"),
    }
    println!("{stdout}");
}

/// The vitest config of every host project: today's settings, plus the
/// per-test watchdog.
const VITEST_CONFIG: &str = "import { defineConfig } from \"vitest/config\";\nexport default defineConfig({ test: { environment: \"node\", include: [\"*.test.ts\"], testTimeout: 20000, setupFiles: [\"./native_watchdog.setup.ts\"] } });\n";

/// A vitest setup file: a worker thread watches each test, and when one
/// runs past the limit it prints the test's name and kills the process.
/// vitest's own `testTimeout` cannot fire while a native call blocks the
/// test's thread; the watchdog has its own thread and event loop.
const VITEST_WATCHDOG: &str = r#"import { afterEach, beforeEach } from "vitest";
import { Worker } from "node:worker_threads";

const limit = Number(process.env.BAML_NATIVE_E2E_TEST_TIMEOUT_SECS ?? "120") * 1000;
const dog = new Worker(
  `const { parentPort } = require("node:worker_threads");
const fs = require("node:fs");
let timer;
parentPort.on("message", (m) => {
  clearTimeout(timer);
  if (m.name === undefined) return;
  timer = setTimeout(() => {
    fs.writeSync(2, "\\n[native e2e] test did not finish within " + m.limit / 1000 + " s (a native call that never returns?): " + m.name + "\\n");
    process.kill(process.pid, "SIGKILL");
  }, m.limit);
});`,
  { eval: true },
);
dog.unref();

function fullName(task: { name: string; suite?: { name: string; suite?: unknown } | undefined; file?: { name: string } }): string {
  const parts: string[] = [task.name];
  let s = task.suite as { name: string; suite?: unknown } | undefined;
  while (s && s.name) {
    parts.unshift(s.name);
    s = s.suite as typeof s;
  }
  return (task.file ? task.file.name + " > " : "") + parts.join(" > ");
}

beforeEach((ctx) => {
  dog.postMessage({ name: fullName(ctx.task as never), limit });
});
afterEach(() => {
  dog.postMessage({});
});
"#;

fn write_vitest_config(dir: &Path) {
    fs::write(dir.join("vitest.config.ts"), VITEST_CONFIG).unwrap();
    fs::write(dir.join("native_watchdog.setup.ts"), VITEST_WATCHDOG).unwrap();
}

/// pytest's per-test limit: pytest-timeout's thread method (it dumps every
/// thread's stack and ends the run even when the main thread is blocked in
/// a native call), when the Python has it.
fn pytest_timeout_args(python: &str) -> Vec<String> {
    let has = Command::new(python)
        .args(["-c", "import pytest_timeout"])
        .output()
        .is_ok_and(|o| o.status.success());
    if has {
        vec![
            format!("--timeout={}", test_limit_secs()),
            "--timeout-method=thread".to_string(),
        ]
    } else {
        eprintln!("note: no pytest-timeout in {python}: only the whole run has a time limit");
        Vec::new()
    }
}

#[test]
fn native_python_sdk_calls_the_library() {
    let Ok(python) = std::env::var("BAML_NATIVE_E2E_PYTHON") else {
        eprintln!(
            "skipped: set BAML_NATIVE_E2E_PYTHON to a Python with pydantic, pytest and pytest-asyncio"
        );
        return;
    };
    let p = project();
    let tests = p.dir.join("py");
    fs::write(
        tests.join("pytest.ini"),
        "[pytest]\npythonpath = .\nasyncio_mode = auto\nasyncio_default_fixture_loop_scope = function\n",
    )
    .unwrap();
    run(
        Command::new(&python)
            .args(["-m", "pytest", "-q", "-p", "no:cacheprovider"])
            .args(pytest_timeout_args(&python))
            .current_dir(&tests)
            .env("BAML_NATIVE_LIBRARY", &p.lib)
            .env("BAML_NATIVE_LIBRARY_V2", &p.lib_v2)
            .env("PYTHONPATH", &tests),
        "pytest",
    );
}

#[test]
fn native_typescript_sdk_calls_the_library() {
    let Ok(modules) = std::env::var("BAML_NATIVE_E2E_NODE_MODULES") else {
        eprintln!(
            "skipped: set BAML_NATIVE_E2E_NODE_MODULES to a node_modules with koffi, vitest and typescript"
        );
        return;
    };
    let p = project();
    let ts = p.dir.join("ts");
    let link = ts.join("node_modules");
    if !link.exists() {
        std::os::unix::fs::symlink(&modules, &link).unwrap();
    }
    fs::write(
        ts.join("package.json"),
        "{\"type\":\"module\",\"private\":true}",
    )
    .unwrap();
    write_vitest_config(&ts);
    // Compiled JS for the tests that start a fresh Node process.
    fs::write(
        ts.join("tsconfig.json"),
        "{\"compilerOptions\":{\"target\":\"es2022\",\"module\":\"nodenext\",\"moduleResolution\":\"nodenext\",\"outDir\":\"ts_js\",\"rootDir\":\".\",\"skipLibCheck\":true,\"types\":[\"node\"]},\"include\":[\"baml_sdk/**/*.ts\",\"twin_sdk/**/*.ts\"]}",
    )
    .unwrap();
    run(
        Command::new("node")
            .args(["node_modules/typescript/bin/tsc", "-p", "tsconfig.json"])
            .current_dir(&ts),
        "tsc (the generated SDK type-checks)",
    );
    run(
        Command::new("node")
            .args(["node_modules/vitest/vitest.mjs", "run"])
            .current_dir(&ts)
            .env("BAML_NATIVE_LIBRARY", &p.lib)
            .env("BAML_NATIVE_LIBRARY_V2", &p.lib_v2),
        "vitest",
    );
    // A script that makes calls and returns must exit by itself: the wake
    // pipe watcher holds the event loop only while a call is in flight.
    run(
        Command::new("perl")
            .args(["-e", "alarm 30; exec @ARGV", "node", "exits.mjs"])
            .current_dir(&ts)
            .env("BAML_NATIVE_LIBRARY", &p.lib),
        "node exits.mjs (must exit by itself)",
    );
}

// ============================================================================
// The stress project: names that collide with the generated code and host
// built-ins, primitive-only functions, standard-library and private-field
// classes, every nesting of alias, optional and union. The generated
// packages must type-check (pyright with the SDK tests' settings, tsc
// strict) and pass their host tests.
// ============================================================================

const STRESS: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/native_sdk_stress"
);

struct Stress {
    dir: PathBuf,
    lib: PathBuf,
}

static STRESS_PROJECT: OnceLock<Stress> = OnceLock::new();

fn stress() -> &'static Stress {
    STRESS_PROJECT.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_sdk_stress")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        copy_dir(Path::new(STRESS), &dir);
        fs::write(
            dir.join("baml.toml"),
            "[package]\nname = \"native_sdk_stress\"\n\n\
             [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\nbackend = \"native\"\n\n\
             [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\nbackend = \"native\"\n\n\
             [bridge.py_bridge]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py_bridge\"\n",
        )
        .unwrap();
        let out = cli(&[
            "bridge",
            "build",
            "--sdk-only",
            "--project-dir",
            dir.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "generate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let lib = dir.join(if cfg!(target_os = "macos") {
            "libnative_sdk_stress.dylib"
        } else {
            "libnative_sdk_stress.so"
        });
        pack(&dir, &lib);
        Stress { dir, lib }
    })
}

#[test]
fn native_python_stress_project() {
    let Ok(python) = std::env::var("BAML_NATIVE_E2E_PYTHON") else {
        eprintln!(
            "skipped: set BAML_NATIVE_E2E_PYTHON to a Python with pydantic, pytest, pytest-asyncio and pyright"
        );
        return;
    };
    let p = stress();
    let tests = p.dir.join("py");
    fs::write(
        tests.join("pytest.ini"),
        "[pytest]\npythonpath = .\nasyncio_mode = auto\nasyncio_default_fixture_loop_scope = function\n",
    )
    .unwrap();
    // The SDK tests' pyright settings (`sdk_tests/codegen/src/templates/pyproject.toml`),
    // on the native package and on today's (bridge) package of the same
    // project: the native one may not have more errors. Imports resolve
    // against `BAML_NATIVE_E2E_PYRIGHT_PYTHON` when set (a Python with
    // `baml_bridge` installed, so today's package is checked as its users
    // see it), else the test Python.
    let pyright_python =
        std::env::var("BAML_NATIVE_E2E_PYRIGHT_PYTHON").unwrap_or_else(|_| python.clone());
    let pyright_errors = |dir: &Path| -> u64 {
        fs::write(
            dir.join("pyproject.toml"),
            "[tool.pyright]\ninclude = [\"baml_sdk\"]\nexclude = [\".venv\", \"test_*.py\"]\nreportUnnecessaryTypeIgnoreComment = true\n",
        )
        .unwrap();
        let out = Command::new(&pyright_python)
            .args([
                "-m",
                "pyright",
                "--outputjson",
                "--pythonpath",
                &pyright_python,
            ])
            .current_dir(dir)
            .output()
            .expect("run pyright");
        let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
            panic!(
                "pyright output: {e}: {}",
                String::from_utf8_lossy(&out.stderr)
            )
        });
        json["summary"]["errorCount"].as_u64().expect("errorCount")
    };
    let native = pyright_errors(&tests);
    let bridge = pyright_errors(&p.dir.join("py_bridge"));
    println!("pyright errors: native {native}, bridge {bridge}");
    assert!(
        native <= bridge,
        "pyright: native package has {native} errors, bridge package {bridge}"
    );
    run(
        Command::new(&python)
            .args(["-m", "pytest", "-q", "-p", "no:cacheprovider"])
            .args(pytest_timeout_args(&python))
            .current_dir(&tests)
            .env("BAML_NATIVE_LIBRARY", &p.lib)
            .env("PYTHONPATH", &tests),
        "pytest",
    );
}

#[test]
fn native_typescript_stress_project() {
    let Ok(modules) = std::env::var("BAML_NATIVE_E2E_NODE_MODULES") else {
        eprintln!(
            "skipped: set BAML_NATIVE_E2E_NODE_MODULES to a node_modules with koffi, vitest and typescript"
        );
        return;
    };
    let p = stress();
    let ts = p.dir.join("ts");
    let link = ts.join("node_modules");
    if !link.exists() {
        std::os::unix::fs::symlink(&modules, &link).unwrap();
    }
    fs::write(
        ts.join("package.json"),
        "{\"type\":\"module\",\"private\":true}",
    )
    .unwrap();
    write_vitest_config(&ts);
    // The SDK tests' tsconfig (strict, nodenext), and a CommonJS build.
    for (module, resolution, pkg) in [
        ("nodenext", "nodenext", "module"),
        ("commonjs", "node10", "commonjs"),
    ] {
        fs::write(
            ts.join("package.json"),
            format!("{{\"type\":\"{pkg}\",\"private\":true}}"),
        )
        .unwrap();
        fs::write(
            ts.join("tsconfig.json"),
            format!(
                "{{\"compilerOptions\":{{\"target\":\"ES2022\",\"module\":\"{module}\",\"moduleResolution\":\"{resolution}\",\"strict\":true,\"esModuleInterop\":true,\"skipLibCheck\":true,\"noEmit\":true,\"types\":[\"node\"]}},\"include\":[\"baml_sdk/**/*.ts\"]}}"
            ),
        )
        .unwrap();
        run(
            Command::new("node")
                .args(["node_modules/typescript/bin/tsc", "-p", "tsconfig.json"])
                .current_dir(&ts),
            &format!("tsc --noEmit ({module})"),
        );
    }
    fs::write(
        ts.join("package.json"),
        "{\"type\":\"module\",\"private\":true}",
    )
    .unwrap();
    run(
        Command::new("node")
            .args(["node_modules/vitest/vitest.mjs", "run"])
            .current_dir(&ts)
            .env("BAML_NATIVE_LIBRARY", &p.lib),
        "vitest",
    );
}

// ============================================================================
// The names of the packages' own files and modules, as function, class,
// enum, alias and namespace names: one program per kind, holding every name.
// A user symbol must never replace a module the package imports (Python
// binds `_baml_codecs` and `_baml_native` as attributes of the root), and the
// loader export must never clash with a user symbol (TypeScript
// `initNative`, also next to a function `initNative_`).
// ============================================================================

const FILE_NAMES: &[&str] = &[
    "_baml_codecs",
    "_baml_native",
    "_baml_rt",
    "_baml_ffi",
    "index",
    "initNative",
    "initNative_",
    "init_native",
    "init_native_",
    "__init__",
    "_baml_sources",
    "_invocation_types",
    "_inlinedbaml",
    "_typemap",
];

fn file_name_program(kind: &str, dir: &Path) {
    let src = dir.join("baml_src");
    fs::create_dir_all(&src).unwrap();
    let mut main = String::from("function ok(x: int) -> int { x }\n");
    for (i, n) in FILE_NAMES.iter().enumerate() {
        match kind {
            "function" => {
                let _ = writeln!(main, "function {n}(x: int) -> int {{ x + {i} }}");
            }
            "class" => {
                let _ = writeln!(
                    main,
                    "class {n} {{\n  a: int\n}}\nfunction f{i}(x: {n}) -> {n} {{ x }}"
                );
            }
            "enum" => {
                let _ = writeln!(
                    main,
                    "enum {n} {{\n  A\n  B\n}}\nfunction f{i}(x: {n}) -> {n} {{ x }}"
                );
            }
            "alias" => {
                let _ = writeln!(
                    main,
                    "type {n} = int | string\nfunction f{i}(x: {n}) -> {n} {{ x }}"
                );
            }
            _ => {
                // On canary, folders starting with `_` are transparent folders
                // (not namespaces: `baml_base::namespace::is_transparent_folder`).
                if n.starts_with('_') {
                    continue;
                }
                let ns = src.join(n);
                fs::create_dir_all(&ns).unwrap();
                fs::write(
                    ns.join("main.baml"),
                    format!("function g{i}(x: int) -> int {{ x + {i} }}\n"),
                )
                .unwrap();
            }
        }
    }
    fs::write(src.join("main.baml"), main).unwrap();
    fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"names\"\n\n\
         [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\nbackend = \"native\"\n\n\
         [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\nbackend = \"native\"\n",
    )
    .unwrap();
}

/// Finds every function by the value it returns, under whatever name the
/// generator gave it (a reserved name gets `_` appended).
const FILE_NAMES_PY: &str = r#"
import asyncio, sys
import baml_sdk as pkg
from baml_sdk._baml_native import init as rt_init

async def main():
    kind, names = sys.argv[1], sys.argv[2:]
    cands = lambda n: [n + "_" * k for k in range(4)]
    assert await pkg.ok(5) == 5
    assert not hasattr(pkg, "ok_sync")
    assert callable(pkg.init_native) and pkg.init_native is rt_init
    seen = set()
    for i, n in enumerate(names):
        if kind == "function":
            for c in cands(n):
                f = getattr(pkg, c, None)
                if f is not None and f is not rt_init and asyncio.iscoroutinefunction(f):
                    seen.add(await f(0))
        elif kind == "namespace":
            if n.startswith("_"):
                seen.add(i)
                continue
            for c in cands(n):
                ns = getattr(pkg, c, None)
                if ns is not None and hasattr(ns, f"g{i}"):
                    seen.add(await getattr(ns, f"g{i}")(0))
                    break
        else:
            f = getattr(pkg, f"f{i}")
            if kind == "class":
                assert (await f({"a": i})).a == i
            elif kind == "enum":
                assert await f("B") == "B"
            else:
                assert await f(i) == i
            seen.add(i)
    assert seen >= set(range(len(names))), (kind, sorted(seen))
    print("ok")

asyncio.run(main())
"#;

const FILE_NAMES_TS: &str = r#"
import { expect, it } from "vitest";
import * as pkg from "./baml_sdk/index.js";
import { initNative as rtInitNative } from "./baml_sdk/_baml_native.js";

it("every function is reachable", async () => {
  const p: any = pkg;
  const [kind, ...names] = JSON.parse(process.env.NAMES_ARGS!);
  const cands = (n: string) => [0, 1, 2, 3].map((k) => n + "_".repeat(k));
  expect(await p.ok(5)).toBe(5);
  expect(p.ok_sync).toBeUndefined();
  expect(Object.keys(p).some((k) => k.startsWith("initNative") && p[k] === rtInitNative)).toBe(true);
  const seen = new Set<number>();
  for (let i = 0; i < names.length; i++) {
    const n = names[i];
    if (kind === "function") {
      for (const c of cands(n)) {
        if (typeof p[c] === "function" && p[c] !== rtInitNative) seen.add(await p[c](0));
      }
    } else if (kind === "namespace") {
      if (n.startsWith("_")) {
        seen.add(i);
        continue;
      }
      for (const c of cands(n)) {
        if (p[c] && typeof p[c][`g${i}`] === "function") {
          seen.add(await p[c][`g${i}`](0));
          break;
        }
      }
    } else {
      const f = p[`f${i}`];
      if (kind === "class") expect((await f({ a: i })).a).toBe(i);
      else if (kind === "enum") expect(await f("B")).toBe("B");
      else expect(await f(i)).toBe(i);
      seen.add(i);
    }
  }
  for (let i = 0; i < names.length; i++) expect(seen.has(i)).toBe(true);
});
"#;

#[test]
fn native_packages_take_their_own_file_names_as_symbol_names() {
    let (Ok(python), Ok(modules)) = (
        std::env::var("BAML_NATIVE_E2E_PYTHON"),
        std::env::var("BAML_NATIVE_E2E_NODE_MODULES"),
    ) else {
        eprintln!("skipped: set BAML_NATIVE_E2E_PYTHON and BAML_NATIVE_E2E_NODE_MODULES");
        return;
    };
    ensure_libs();
    for kind in ["function", "class", "enum", "alias", "namespace"] {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_sdk_file_names")
            .join(std::process::id().to_string())
            .join(kind);
        let _ = fs::remove_dir_all(&dir);
        file_name_program(kind, &dir);
        let out = cli(&[
            "bridge",
            "build",
            "--sdk-only",
            "--project-dir",
            dir.to_str().unwrap(),
        ]);
        assert!(
            out.status.success(),
            "{kind}: generate failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let lib = dir.join(if cfg!(target_os = "macos") {
            "libnames.dylib"
        } else {
            "libnames.so"
        });
        pack(&dir, &lib);
        let mut args = vec![kind.to_string()];
        args.extend(FILE_NAMES.iter().map(ToString::to_string));
        // Python: import and call.
        fs::write(dir.join("py/check.py"), FILE_NAMES_PY).unwrap();
        run(
            Command::new(&python)
                .arg("check.py")
                .args(&args)
                .current_dir(dir.join("py"))
                .env("BAML_NATIVE_LIBRARY", &lib),
            &format!("python, {kind} names"),
        );
        // TypeScript: strict tsc, then import and call.
        let ts = dir.join("ts");
        std::os::unix::fs::symlink(&modules, ts.join("node_modules")).unwrap();
        fs::write(
            ts.join("package.json"),
            "{\"type\":\"module\",\"private\":true}",
        )
        .unwrap();
        fs::write(
            ts.join("tsconfig.json"),
            "{\"compilerOptions\":{\"target\":\"ES2022\",\"module\":\"nodenext\",\"moduleResolution\":\"nodenext\",\"strict\":true,\"skipLibCheck\":true,\"noEmit\":true,\"types\":[\"node\"]},\"include\":[\"baml_sdk/**/*.ts\"]}",
        )
        .unwrap();
        run(
            Command::new("node")
                .args(["node_modules/typescript/bin/tsc", "-p", "tsconfig.json"])
                .current_dir(&ts),
            &format!("tsc, {kind} names"),
        );
        fs::write(ts.join("check.test.ts"), FILE_NAMES_TS).unwrap();
        write_vitest_config(&ts);
        run(
            Command::new("node")
                .args(["node_modules/vitest/vitest.mjs", "run"])
                .current_dir(&ts)
                .env("BAML_NATIVE_LIBRARY", &lib)
                .env("NAMES_ARGS", serde_json::to_string(&args).unwrap()),
            &format!("vitest, {kind} names"),
        );
    }
}

#[test]
fn bridge_build_builds_shared_library_by_default_and_respects_sdk_only() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_one_command")
        .join(std::process::id().to_string());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"one_cmd\"\n\n\
         [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\nbackend = \"native\"\n\n\
         [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\nbackend = \"native\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("baml_src/main.baml"),
        "function add(a: int, b: int) -> int { a + b }\n",
    )
    .unwrap();

    let lib_name = if cfg!(target_os = "macos") {
        "baml_one_cmd.dylib"
    } else {
        "baml_one_cmd.so"
    };
    let py_lib = dir.join("py/baml_sdk").join(lib_name);
    let ts_lib = dir.join("ts/baml_sdk").join(lib_name);

    // 1. `--sdk-only` writes SDK sources without compiling the shared library.
    let out = cli(&[
        "bridge",
        "build",
        "--sdk-only",
        "--project-dir",
        dir.to_str().unwrap(),
    ]);
    assert!(
        out.status.success(),
        "bridge build --sdk-only failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(dir.join("py/baml_sdk/__init__.py").is_file());
    assert!(dir.join("ts/baml_sdk/index.ts").is_file());
    assert!(
        !py_lib.exists(),
        "--sdk-only must not write {}",
        py_lib.display()
    );
    assert!(
        !ts_lib.exists(),
        "--sdk-only must not write {}",
        ts_lib.display()
    );

    // 2. Plain `baml bridge build` builds both SDK sources AND the shared
    //    library into every native bridge directory in one command.
    let libs = ensure_libs();
    let out = Command::new(common::baml_cli())
        .args(["bridge", "build", "--project-dir", dir.to_str().unwrap()])
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_BOUNDARY_LIB", &libs.boundary)
        .env("BAML_NATIVE_STD_LIB_DIR", &libs.std_dir)
        .output()
        .expect("run baml bridge build");
    assert!(
        out.status.success(),
        "bridge build (default) failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(py_lib.is_file(), "expected {}", py_lib.display());
    assert!(ts_lib.is_file(), "expected {}", ts_lib.display());
    assert!(fs::metadata(&py_lib).unwrap().len() > 0);
    assert!(fs::metadata(&ts_lib).unwrap().len() > 0);

    // 3. When Python is configured, importing and calling works with zero
    //    manual `init_native` or `BAML_NATIVE_LIBRARY` setup.
    if let Ok(python) = std::env::var("BAML_NATIVE_E2E_PYTHON") {
        run(
            Command::new(&python)
                .args([
                    "-c",
                    "import asyncio, baml_sdk; assert not hasattr(baml_sdk, 'add_sync'); assert asyncio.run(baml_sdk.add(20, 22)) == 42",
                ])
                .current_dir(dir.join("py"))
                .env_remove("BAML_NATIVE_LIBRARY"),
            "python zero-config native bridge call",
        );
    }
}

#[test]
fn native_sysop_overrides_python_and_typescript() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_sysops")
        .join(std::process::id().to_string());
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("baml_src")).unwrap();
    fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"sysop_test\"\n\n\
         [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"py\"\nbackend = \"native\"\n\n\
         [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\nbackend = \"native\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("baml_src/main.baml"),
        "function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n\
         function fetch_text(url: string) -> string {\n\
             let resp = baml.http.fetch(url);\n\
             resp.text()\n\
         }\n\
         function check_file(path: string) -> bool {\n\
             baml.fs.exists(path)\n\
         }\n",
    )
    .unwrap();

    let libs = ensure_libs();
    let out = Command::new(common::baml_cli())
        .args(["bridge", "build", "--project-dir", dir.to_str().unwrap()])
        .env("BAML_HOME", common::shared_baml_home())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("DO_NOT_TRACK", "1")
        .env("BAML_TELEMETRY", "off")
        .env("BAML_BOUNDARY_LIB", &libs.boundary)
        .env("BAML_NATIVE_STD_LIB_DIR", &libs.std_dir)
        .output()
        .expect("run baml bridge build for sysops");
    assert!(
        out.status.success(),
        "bridge build for sysops failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let explicit_python = std::env::var("BAML_NATIVE_E2E_PYTHON").ok();
    let python = explicit_python
        .clone()
        .unwrap_or_else(|| "python3".to_string());
    let python_ok = Command::new(&python)
        .args(["-c", "import pydantic"])
        .status()
        .is_ok_and(|s| s.success());
    if !python_ok {
        assert!(
            explicit_python.is_none(),
            "BAML_NATIVE_E2E_PYTHON={python:?} could not run `import pydantic`"
        );
        eprintln!(
            "skipping python sysop overrides: `{python}` missing or lacks pydantic (set BAML_NATIVE_E2E_PYTHON)"
        );
    } else {
        // 1. Static env dict + custom HTTP handler + denied fs.
        run(
            Command::new(&python)
                .args([
                    "-c",
                    r#"
import asyncio, baml_sdk
baml_sdk.init_native(sysops={
    "env": {"MY_SECRET": "from-py-map"},
    "http": lambda req: {
        "status": 200,
        "headers": {"content-type": "text/plain"},
        "body": f"py:{req['method']}:{req['url']}",
    },
    "fs": "denied",
})
async def main():
    assert await baml_sdk.read_env("MY_SECRET") == "from-py-map"
    assert await baml_sdk.read_env("PATH") is None
    assert await baml_sdk.fetch_text("https://example.invalid/async") == "py:GET:https://example.invalid/async"
    try:
        await baml_sdk.check_file("/tmp")
        raise AssertionError("expected fs denied error")
    except Exception as e:
        assert "disabled by host policy" in str(e), f"unexpected error: {e}"
asyncio.run(main())
"#,
                ])
                .current_dir(dir.join("py"))
                .env_remove("BAML_NATIVE_LIBRARY"),
            "python sysop overrides (static env, http, denied fs)",
        );

        // 2. Dynamic Python callable env override.
        run(
            Command::new(&python)
                .args([
                    "-c",
                    r#"
import asyncio, baml_sdk
baml_sdk.init_native(sysops={
    "env": lambda k: f"dyn:{k}" if k == "DYN_KEY" else None,
})
async def main():
    assert await baml_sdk.read_env("DYN_KEY") == "dyn:DYN_KEY"
    assert await baml_sdk.read_env("OTHER_KEY") is None
asyncio.run(main())
"#,
                ])
                .current_dir(dir.join("py"))
                .env_remove("BAML_NATIVE_LIBRARY"),
            "python dynamic callable env override",
        );
    }

    if let Some(modules) = std::env::var_os("BAML_NATIVE_E2E_NODE_MODULES") {
        let ts = dir.join("ts");
        std::os::unix::fs::symlink(&modules, ts.join("node_modules")).unwrap();
        fs::write(
            ts.join("package.json"),
            "{\"type\":\"module\",\"private\":true}",
        )
        .unwrap();
        fs::write(
            ts.join("sysops.test.ts"),
            r#"
import { describe, it, expect } from "vitest";
import { initNative, read_env, fetch_text, check_file } from "./baml_sdk/index.js";

describe("native sysop overrides", () => {
  it("intercepts http, overrides env, and denies fs", async () => {
    initNative({
      sysops: {
        env: { MY_SECRET: "from-ts-map" },
        http: async (req) => ({
          status: 200,
          headers: { "content-type": "text/plain" },
          body: `ts:${req.method}:${req.url}`,
        }),
        fs: "denied",
      },
    });
    expect(await read_env("MY_SECRET")).toBe("from-ts-map");
    expect(await read_env("PATH")).toBeNull();
    expect(await fetch_text("https://example.invalid/ts")).toBe("ts:GET:https://example.invalid/ts");
    await expect(check_file("/tmp")).rejects.toThrow(/disabled by host policy/);
  });
});
"#,
        )
        .unwrap();
        write_vitest_config(&ts);
        run(
            Command::new("node")
                .args(["node_modules/vitest/vitest.mjs", "run"])
                .current_dir(&ts)
                .env_remove("BAML_NATIVE_LIBRARY"),
            "vitest native sysop overrides",
        );
    }
}

#[test]
fn two_different_generated_python_and_typescript_sdks_are_fully_isolated() {
    let libs = ensure_libs();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("native_sdk_two_sdks")
        .join(std::process::id().to_string());
    let _ = fs::remove_dir_all(&dir);

    let alpha_dir = dir.join("proj_alpha");
    fs::create_dir_all(alpha_dir.join("baml_src")).unwrap();
    fs::write(
        alpha_dir.join("baml.toml"),
        format!(
            "[package]\nname = \"alpha\"\n\n\
             [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_alpha\"\ndestination = \"{}\"\nbackend = \"native\"\n\n\
             [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_alpha\"\ndestination = \"{}\"\nbackend = \"native\"\n",
            dir.join("py").display(),
            dir.join("ts").display(),
        ),
    )
    .unwrap();
    fs::write(
        alpha_dir.join("baml_src/main.baml"),
        "class Tag {\n\
             label: string\n\
             count: int\n\
         }\n\
         function describe(t: Tag) -> string {\n\
             `alpha:${t.label}:${t.count}`\n\
         }\n\
         function apply(x: int, cb: (int) -> int) -> int {\n\
             cb(x) + 100\n\
         }\n\
         function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n",
    )
    .unwrap();

    let beta_dir = dir.join("proj_beta");
    fs::create_dir_all(beta_dir.join("baml_src")).unwrap();
    fs::write(
        beta_dir.join("baml.toml"),
        format!(
            "[package]\nname = \"beta\"\n\n\
             [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_beta\"\ndestination = \"{}\"\nbackend = \"native\"\n\n\
             [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\npackage_name = \"sdk_beta\"\ndestination = \"{}\"\nbackend = \"native\"\n",
            dir.join("py").display(),
            dir.join("ts").display(),
        ),
    )
    .unwrap();
    fs::write(
        beta_dir.join("baml_src/main.baml"),
        "class Tag {\n\
             code: int\n\
             active: bool\n\
         }\n\
         function describe(t: Tag) -> string {\n\
             `beta:${t.code}:${t.active}`\n\
         }\n\
         function apply(x: int, cb: (int) -> int) -> int {\n\
             cb(x) + 200\n\
         }\n\
         function read_env(key: string) -> string? {\n\
             baml.env.get(key)\n\
         }\n",
    )
    .unwrap();

    for (name, proj) in [("alpha", &alpha_dir), ("beta", &beta_dir)] {
        let out = Command::new(common::baml_cli())
            .args(["bridge", "build", "--project-dir", proj.to_str().unwrap()])
            .env("BAML_HOME", common::shared_baml_home())
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("CI", "true")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .env("DO_NOT_TRACK", "1")
            .env("BAML_TELEMETRY", "off")
            .env("BAML_BOUNDARY_LIB", &libs.boundary)
            .env("BAML_NATIVE_STD_LIB_DIR", &libs.std_dir)
            .output()
            .expect("run baml bridge build for multi-sdk");
        assert!(
            out.status.success(),
            "bridge build ({name}) failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    if let Some(py) = std::env::var_os("BAML_NATIVE_E2E_PYTHON") {
        run(
            Command::new(&py)
                .args([
                    "-c",
                    r#"
import asyncio
import sdk_alpha
import sdk_beta

sdk_alpha.init_native(sysops={"env": {"SDK_TAG": "from-alpha"}})
sdk_beta.init_native(sysops={"env": {"SDK_TAG": "from-beta"}})

async def check_one(i: int):
    d_a, d_b, app_a, app_b, env_a, env_b = await asyncio.gather(
        sdk_alpha.describe(sdk_alpha.Tag(label="hi", count=i)),
        sdk_beta.describe(sdk_beta.Tag(code=i, active=True)),
        sdk_alpha.apply(i, lambda x: x * 2),
        sdk_beta.apply(i, lambda x: x * 3),
        sdk_alpha.read_env("SDK_TAG"),
        sdk_beta.read_env("SDK_TAG"),
    )
    assert d_a == f"alpha:hi:{i}", d_a
    assert d_b == f"beta:{i}:true", d_b
    assert app_a == i * 2 + 100, app_a
    assert app_b == i * 3 + 200, app_b
    assert env_a == "from-alpha", env_a
    assert env_b == "from-beta", env_b

async def main():
    await asyncio.gather(*(check_one(i) for i in range(4)))
    print("py multi-sdk ok")

asyncio.run(main())
"#,
                ])
                .current_dir(dir.join("py"))
                .env_remove("BAML_NATIVE_LIBRARY"),
            "python two-sdk isolation",
        );
    }

    if let Some(modules) = std::env::var_os("BAML_NATIVE_E2E_NODE_MODULES") {
        let ts = dir.join("ts");
        std::os::unix::fs::symlink(&modules, ts.join("node_modules")).unwrap();
        fs::write(
            ts.join("package.json"),
            "{\"type\":\"module\",\"private\":true}",
        )
        .unwrap();
        fs::write(
            ts.join("multi.test.ts"),
            r#"
import { describe, it, expect } from "vitest";
import * as sdkAlpha from "./sdk_alpha/index.js";
import * as sdkBeta from "./sdk_beta/index.js";

describe("two different generated TypeScript SDKs", () => {
  it("run concurrently with isolated runtimes, types, callbacks, and env overrides", async () => {
    sdkAlpha.initNative({ sysops: { env: { SDK_TAG: "from-alpha" } } });
    sdkBeta.initNative({ sysops: { env: { SDK_TAG: "from-beta" } } });

    await Promise.all(
      [0, 1, 2, 3].map(async (i) => {
        const [dA, dB, appA, appB, envA, envB] = await Promise.all([
          sdkAlpha.describe(new sdkAlpha.Tag({ label: "hi", count: i })),
          sdkBeta.describe(new sdkBeta.Tag({ code: i, active: true })),
          sdkAlpha.apply(i, (x) => x * 2),
          sdkBeta.apply(i, (x) => x * 3),
          sdkAlpha.read_env("SDK_TAG"),
          sdkBeta.read_env("SDK_TAG"),
        ]);
        expect(dA).toBe(`alpha:hi:${i}`);
        expect(dB).toBe(`beta:${i}:true`);
        expect(appA).toBe(i * 2 + 100);
        expect(appB).toBe(i * 3 + 200);
        expect(envA).toBe("from-alpha");
        expect(envB).toBe("from-beta");
      }),
    );
  });
});
"#,
        )
        .unwrap();
        write_vitest_config(&ts);
        run(
            Command::new("node")
                .args(["node_modules/vitest/vitest.mjs", "run"])
                .current_dir(&ts)
                .env_remove("BAML_NATIVE_LIBRARY"),
            "vitest two-sdk isolation",
        );
    }
}
