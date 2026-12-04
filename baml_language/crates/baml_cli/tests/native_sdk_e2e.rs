//! End to end for the native back end of the Python and TypeScript
//! generators: `baml generate` with `backend = "native"`, `baml pack --native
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
//! - `BAML_NATIVE_E2E_NODE_MODULES`: a `node_modules` with koffi, vitest and
//!   typescript.
//!
//! Functions that wait need task switching, which the native runtime has on
//! aarch64 only.
#![cfg(all(unix, target_arch = "aarch64"))]
// The tests report host test output and why they skip.
#![allow(clippy::print_stdout, clippy::print_stderr)]

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

const FIXTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native_sdk");
const COMPLEX_TYPES: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../sdk_tests/fixtures/type_shapes/baml_src/ns_complex_models/types.baml"
);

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

/// Builds `libbex2_boundary.a` and `libbex2_io.a` next to `baml-cli`, where
/// `pack --shared` looks for them (`BAML_BOUNDARY_LIB_PREBUILT=1`: already
/// there).
fn ensure_libs() {
    let bin_dir = common::baml_cli().parent().expect("bin dir").to_path_buf();
    let prebuilt = std::env::var("BAML_BOUNDARY_LIB_PREBUILT").is_ok_and(|v| v == "1");
    if !(prebuilt
        && bin_dir.join("libbex2_boundary.a").is_file()
        && bin_dir.join("libbex2_io.a").is_file())
    {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        for (pkg, features) in [("bex2_boundary", "library,checks"), ("bex2_io", "checks")] {
            let mut cmd = Command::new(&cargo);
            cmd.args(["build", "-p", pkg, "--features", features]);
            if !cfg!(debug_assertions) {
                cmd.arg("--release");
            }
            assert!(
                cmd.status().expect("spawn cargo").success(),
                "cargo build -p {pkg} failed"
            );
        }
    }
}

/// Generates both SDKs and packs the library, once.
fn project() -> &'static Project {
    PROJECT.get_or_init(|| {
        ensure_libs();
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_sdk_e2e")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        copy_dir(Path::new(FIXTURE), &dir);
        fs::copy(COMPLEX_TYPES, dir.join("baml_src/complex.baml")).unwrap();
        fs::write(
            dir.join("baml.toml"),
            "[package]\nname = \"native_sdk\"\n\n\
             [generator.py]\noutput_type = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"py\"\nbackend = \"native\"\n\n\
             [generator.ts]\noutput_type = \"typescript/node\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"ts\"\nbackend = \"native\"\n\n\
             [generator.py_twin]\noutput_type = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"py\"\npackage_name = \"twin_sdk\"\nbackend = \"native\"\n\n\
             [generator.ts_twin]\noutput_type = \"typescript/node\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"ts\"\npackage_name = \"twin_sdk\"\nbackend = \"native\"\n",
        )
        .unwrap();
        let d = dir.to_str().unwrap();
        let out = cli(&["generate", "--project-dir", d]);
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
            .replace("  zip int", "  zip float")
            .replace("\"red\" | \"green\"", "\"green\" | \"red\"")
            .replace("  code int\n  message string", "  message string\n  code int")
            .replace("  Happy\n  Sad", "  Sad\n  Happy")
            .replace(
                "function with_default(a: int, b: int = 10)",
                "function with_default(b: int, a: int = 10)",
            );
        assert_ne!(changed, main);
        fs::write(v2.join("baml_src/main.baml"), changed).unwrap();
        let lib_v2 = v2.join(lib.file_name().unwrap());
        pack(&v2, &lib_v2);
        Project { dir, lib, lib_v2 }
    })
}

fn pack(dir: &Path, out: &Path) {
    let res = cli(&[
        "pack",
        "--native",
        "--shared",
        "--project-dir",
        dir.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
    ]);
    assert!(
        res.status.success(),
        "pack failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );
}

fn run(cmd: &mut Command, what: &str) {
    let out = cmd.output().unwrap_or_else(|e| panic!("{what}: {e}"));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{what} failed:\n{stdout}\n{stderr}");
    println!("{stdout}");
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
    fs::write(
        ts.join("vitest.config.ts"),
        "import { defineConfig } from \"vitest/config\";\nexport default defineConfig({ test: { environment: \"node\", include: [\"*.test.ts\"], testTimeout: 20000 } });\n",
    )
    .unwrap();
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
        ensure_libs();
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join("native_sdk_stress")
            .join(std::process::id().to_string());
        let _ = fs::remove_dir_all(&dir);
        copy_dir(Path::new(STRESS), &dir);
        fs::write(
            dir.join("baml.toml"),
            "[package]\nname = \"native_sdk_stress\"\n\n\
             [generator.py]\noutput_type = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"py\"\nbackend = \"native\"\n\n\
             [generator.ts]\noutput_type = \"typescript/node\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"ts\"\nbackend = \"native\"\n\n\
             [generator.py_bridge]\noutput_type = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"py_bridge\"\n",
        )
        .unwrap();
        let out = cli(&["generate", "--project-dir", dir.to_str().unwrap()]);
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
    // project: the native one may not have more errors.
    let pyright_errors = |dir: &Path| -> u64 {
        fs::write(
            dir.join("pyproject.toml"),
            "[tool.pyright]\ninclude = [\"baml_sdk\"]\nexclude = [\".venv\", \"test_*.py\"]\nreportUnnecessaryTypeIgnoreComment = true\n",
        )
        .unwrap();
        let out = Command::new(&python)
            .args(["-m", "pyright", "--outputjson", "--pythonpath", &python])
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
    fs::write(
        ts.join("vitest.config.ts"),
        "import { defineConfig } from \"vitest/config\";\nexport default defineConfig({ test: { environment: \"node\", include: [\"*.test.ts\"], testTimeout: 20000 } });\n",
    )
    .unwrap();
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
