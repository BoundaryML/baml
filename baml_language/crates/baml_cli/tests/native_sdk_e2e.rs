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
//!   `BAML_NATIVE_E2E_PYRIGHT_PYTHON` optionally names the one pyright
//!   runs with (it needs `baml_bridge` for today's package to resolve);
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
    fmt::Write as _,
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
        let build = |args: &[&str]| {
            let mut cmd = Command::new(&cargo);
            cmd.arg("build").args(args);
            if !cfg!(debug_assertions) {
                cmd.arg("--release");
            }
            assert!(
                cmd.status().expect("spawn cargo").success(),
                "cargo build {args:?} failed"
            );
        };
        let mut std_args = Vec::new();
        for c in STD_CRATES {
            std_args.extend(["-p", c]);
        }
        build(&std_args);
        build(&["-p", "bex2_boundary", "--features", "library"]);
        let aside = bin_dir.join("native-sdk-e2e");
        fs::create_dir_all(&aside).unwrap();
        let boundary = aside.join("libbex2_boundary.a");
        fs::copy(bin_dir.join("libbex2_boundary.a"), &boundary).unwrap();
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
            .replace("  n int\n  s string", "  s string\n  n int")
            .replace("  old_name string\n}", "  new_name string\n}")
            .replace("old_name: \"x\"", "new_name: \"x\"")
            .replace("  a int?\n  b string", "  c int?\n  b string")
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
        "pack",
        "--native",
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
    "_function_registry",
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
                    "class {n} {{\n  a int\n}}\nfunction f{i}(x: {n}) -> {n} {{ x }}"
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
                let ns = src.join(format!("ns_{n}"));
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
         [generator.py]\noutput_type = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"py\"\nbackend = \"native\"\n\n\
         [generator.ts]\noutput_type = \"typescript/node\"\nnaming_convention = \"preserve-case\"\noutput_dir = \"ts\"\nbackend = \"native\"\n",
    )
    .unwrap();
}

/// Finds every function by the value it returns, under whatever name the
/// generator gave it (a reserved name gets `_` appended).
const FILE_NAMES_PY: &str = r#"
import sys
import baml_sdk as pkg

kind, names = sys.argv[1], sys.argv[2:]
cands = lambda n: [n + "_" * k for k in range(4)]
assert pkg.ok_sync(5) == 5
callable(pkg.init_native)
seen = set()
for i, n in enumerate(names):
    if kind == "function":
        for c in cands(n):
            f = getattr(pkg, c + "_sync", None)
            if f is not None:
                seen.add(f(0))
    elif kind == "namespace":
        for c in cands(n):
            ns = getattr(pkg, c, None)
            if ns is not None and hasattr(ns, f"g{i}_sync"):
                seen.add(getattr(ns, f"g{i}_sync")(0))
                break
    else:
        f = getattr(pkg, f"f{i}_sync")
        if kind == "class":
            assert f({"a": i}).a == i
        elif kind == "enum":
            assert f("B") == "B"
        else:
            assert f(i) == i
        seen.add(i)
assert seen >= set(range(len(names))), (kind, sorted(seen))
print("ok")
"#;

const FILE_NAMES_TS: &str = r#"
import { expect, it } from "vitest";
import * as pkg from "./baml_sdk/index.js";

it("every function is reachable", () => {
  const p: any = pkg;
  const [kind, ...names] = JSON.parse(process.env.NAMES_ARGS!);
  const cands = (n: string) => [0, 1, 2, 3].map((k) => n + "_".repeat(k));
  expect(p.ok_sync(5)).toBe(5);
  expect(Object.keys(p).some((k) => k.startsWith("initNative") && typeof p[k] === "function")).toBe(true);
  const seen = new Set<number>();
  names.forEach((n: string, i: number) => {
    if (kind === "function") {
      for (const c of cands(n)) if (typeof p[`${c}_sync`] === "function") seen.add(p[`${c}_sync`](0));
    } else if (kind === "namespace") {
      for (const c of cands(n)) {
        if (p[c] && typeof p[c][`g${i}_sync`] === "function") {
          seen.add(p[c][`g${i}_sync`](0));
          break;
        }
      }
    } else {
      const f = p[`f${i}_sync`];
      if (kind === "class") expect(f({ a: i }).a).toBe(i);
      else if (kind === "enum") expect(f("B")).toBe("B");
      else expect(f(i)).toBe(i);
      seen.add(i);
    }
  });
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
        let out = cli(&["generate", "--project-dir", dir.to_str().unwrap()]);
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
        fs::write(
            ts.join("vitest.config.ts"),
            "import { defineConfig } from \"vitest/config\";\nexport default defineConfig({ test: { environment: \"node\", include: [\"*.test.ts\"], testTimeout: 20000 } });\n",
        )
        .unwrap();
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
