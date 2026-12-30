//! Test-side runtime for the native `sdk_tests/crates/<generator>/` crates.
#![allow(clippy::disallowed_methods)]

use std::{
    env, fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::{Command, Output},
};

mod command;
pub mod fixtures;

pub use command::{assert_stdout_contains, run_command};

/// Shared library filename for a native fixture library built by
/// `sdk_test_codegen`.
pub fn native_fixture_library(workspace_root: &Path, fixture: &str) -> PathBuf {
    let filename = if cfg!(target_os = "windows") {
        format!("{fixture}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{fixture}.dylib")
    } else {
        format!("lib{fixture}.so")
    };
    workspace_root
        .join("target")
        .join("sdk-native-libs")
        .join(fixture)
        .join(filename)
}

/// Shared library filename expected inside a Python or TypeScript `baml_sdk/`.
pub fn native_program_filename() -> &'static str {
    if cfg!(target_os = "windows") {
        "baml_program.dll"
    } else if cfg!(target_os = "macos") {
        "baml_program.dylib"
    } else {
        "baml_program.so"
    }
}

/// Run `cmd` inside `<CARGO_MANIFEST_DIR>/<fixture>/generated/`.
pub fn run_test_cmd(fixture: &str, cmd: &str, cache_subdir: &str, cache_env_var: &str) {
    run_test_cmd_with_env(fixture, cmd, cache_subdir, cache_env_var, &[]);
}

/// Same as [`run_test_cmd`], treating `allowed_exit_codes` as success.
pub fn run_test_cmd_allowing_exit_codes(
    fixture: &str,
    cmd: &str,
    cache_subdir: &str,
    cache_env_var: &str,
    allowed_exit_codes: &[i32],
) {
    run_test_cmd_with_env_allowing_exit_codes(
        fixture,
        cmd,
        cache_subdir,
        cache_env_var,
        &[],
        allowed_exit_codes,
    );
}

/// `<generator crate>/<fixture>/<subdir>`.
pub fn fixture_path(fixture: &str, subdir: &str) -> PathBuf {
    PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"))
        .join(fixture)
        .join(subdir)
}

/// Whether `dir` holds any file whose name ends with `suffix`, at any depth.
pub fn has_file_with_suffix(dir: &Path, suffix: &str) -> bool {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return false,
        Err(error) => panic!("failed to read {}: {error}", dir.display()),
    };
    entries.into_iter().any(|entry| {
        let entry = entry.unwrap_or_else(|error| {
            panic!("failed to read an entry of {}: {error}", dir.display())
        });
        let path = entry.path();
        if path.is_dir() {
            return has_file_with_suffix(&path, suffix);
        }
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.ends_with(suffix))
    })
}

/// Run the Go toolchain against one generated native fixture.
pub fn run_go_test(fixture: &str, is_synthetic: bool) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let dir = manifest.join(fixture).join("generated");
    let workspace_root = workspace_root_from_manifest(&manifest);
    let go = resolve_mise_tool("go").unwrap_or_else(|_| PathBuf::from("go"));

    let mut command = Command::new(&go);
    command
        .args(["test", "./..."])
        .current_dir(&dir)
        .env_remove("GOROOT")
        .env("CGO_ENABLED", "1")
        .env("GOCACHE", workspace_root.join("target/go-build-cache"))
        .env("GOMODCACHE", workspace_root.join("target/go-mod-cache"))
        .env("GOFLAGS", "-modcacherw");
    if !is_synthetic {
        let lib = native_fixture_library(workspace_root, fixture);
        assert!(
            lib.is_file(),
            "native shared library for `{fixture}` missing at {} — did setup.sh run?",
            lib.display()
        );
        command.env("BAML_LIBRARY", &lib);
    }

    run_command(
        &mut command,
        &format!("fixture `{fixture}` `{}` test ./...", go.display()),
    );
}

/// Type-check the fixture's native Go SDK with `CGO_ENABLED=0` (purego).
pub fn run_go_vet_purego(fixture: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let dir = manifest.join(fixture).join("generated");
    let workspace_root = workspace_root_from_manifest(&manifest);
    let go = resolve_mise_tool("go").unwrap_or_else(|_| PathBuf::from("go"));

    run_command(
        Command::new(&go)
            .args(["vet", "./baml_sdk/..."])
            .current_dir(&dir)
            .env_remove("GOROOT")
            .env("CGO_ENABLED", "0")
            .env("GOCACHE", workspace_root.join("target/go-build-cache"))
            .env("GOMODCACHE", workspace_root.join("target/go-mod-cache"))
            .env("GOFLAGS", "-modcacherw"),
        &format!(
            "fixture `{fixture}` `{}` vet (CGO_ENABLED=0) ./baml_sdk/...",
            go.display()
        ),
    );
}

/// Same as [`run_test_cmd`] but threads additional environment variables.
pub fn run_test_cmd_with_env(
    fixture: &str,
    cmd: &str,
    cache_subdir: &str,
    cache_env_var: &str,
    extra_env: &[(&str, &str)],
) {
    run_test_cmd_with_env_allowing_exit_codes(
        fixture,
        cmd,
        cache_subdir,
        cache_env_var,
        extra_env,
        &[],
    );
}

fn run_test_cmd_with_env_allowing_exit_codes(
    fixture: &str,
    cmd: &str,
    cache_subdir: &str,
    cache_env_var: &str,
    extra_env: &[(&str, &str)],
    allowed_exit_codes: &[i32],
) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let dir = manifest.join(fixture).join("generated");
    assert!(
        dir.exists(),
        "{fixture}/generated/ not found at {} — did setup.sh run?",
        dir.display()
    );

    let workspace_root = workspace_root_from_manifest(&manifest);
    let cache_dir = workspace_root.join("target").join(cache_subdir);

    assert!(
        !cmd.contains('"') && !cmd.contains('\''),
        "run_test_cmd does not handle quoted args: `{cmd}`"
    );
    let mut words = cmd.split_whitespace();
    let prog = words.next().unwrap_or_else(|| panic!("empty command"));
    let args: Vec<&str> = words.collect();

    let output = run_test_process(prog, &args, &dir, &cache_dir, cache_env_var, extra_env)
        .unwrap_or_else(|e| panic!("failed to spawn `{cmd}` for fixture `{fixture}`: {e}"));
    command::assert_exit_status(
        &output,
        &format!("fixture `{fixture}` `{cmd}`"),
        allowed_exit_codes,
    );
}

pub fn workspace_root_from_manifest(manifest: &Path) -> &Path {
    manifest
        .ancestors()
        .nth(3)
        .expect("sdk-test crate not at <workspace>/sdk_tests/crates/<generator>/")
}

/// Assert the generated TypeScript Node SDK fixture is native ESM output.
pub fn assert_typescript_node_generated_esm(fixture: &str, runtime_dir: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let generated_root = manifest.join(fixture).join("generated");
    let generated = generated_root.join(runtime_dir);
    assert!(
        generated.exists(),
        "{fixture}/generated/ not found at {} - did setup.sh run?",
        generated.display()
    );

    let package_json = fs::read_to_string(generated_root.join("package.json"))
        .unwrap_or_else(|e| panic!("{fixture}: read generated/package.json: {e}"));
    assert!(
        package_json.contains(r#""type": "module""#),
        "{fixture}: generated package.json must mark the fixture as ESM"
    );

    let tsconfig = fs::read_to_string(generated_root.join("tsconfig.node.json"))
        .unwrap_or_else(|e| panic!("{fixture}: read generated/tsconfig.node.json: {e}"));
    assert!(
        tsconfig.contains(r#""module": "nodenext""#)
            && tsconfig.contains(r#""moduleResolution": "nodenext""#),
        "{fixture}: generated tsconfig.json must compile in NodeNext ESM mode"
    );

    let sdk_root = generated.join("baml_sdk");
    let mut saw_esm_syntax = false;
    for path in collect_ts_files(&sdk_root) {
        let rel = path
            .strip_prefix(&generated)
            .unwrap_or(&path)
            .display()
            .to_string();
        let contents =
            fs::read_to_string(&path).unwrap_or_else(|e| panic!("{fixture}: read {rel}: {e}"));

        assert!(
            !contents.contains("module.exports")
                && !contents.contains("exports.")
                && !contents.contains("require("),
            "{fixture}: generated {rel} contains CommonJS syntax"
        );

        if contents.contains("import ") || contents.contains("export ") {
            saw_esm_syntax = true;
        }

        for (line_no, line) in contents.lines().enumerate() {
            if let Some(specifier) = import_from_specifier(line) {
                assert!(
                    !specifier.starts_with('.') || specifier.ends_with(".js"),
                    "{fixture}: generated {rel}:{} has extensionless relative import `{specifier}`",
                    line_no + 1
                );
            }
        }
    }

    assert!(
        saw_esm_syntax,
        "{fixture}: generated baml_sdk did not contain ESM import/export syntax"
    );
}

fn collect_ts_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_ts_files_inner(root, &mut files);
    files
}

fn collect_ts_files_inner(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let path = entry
            .unwrap_or_else(|e| panic!("read {} entry: {e}", dir.display()))
            .path();
        if path.is_dir() {
            collect_ts_files_inner(&path, files);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("ts") {
            files.push(path);
        }
    }
}

fn import_from_specifier(line: &str) -> Option<&str> {
    let from = line.find(" from ")?;
    let rest = line[from + " from ".len()..].trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let rest = &rest[quote.len_utf8()..];
    let end = rest.find(quote)?;
    Some(&rest[..end])
}

fn run_test_process(
    prog: &str,
    args: &[&str],
    dir: &Path,
    cache_dir: &Path,
    cache_env_var: &str,
    extra_env: &[(&str, &str)],
) -> io::Result<Output> {
    let mut command = Command::new(prog);
    command
        .args(args)
        .current_dir(dir)
        .env(cache_env_var, cache_dir);
    for (k, v) in extra_env {
        command.env(k, v);
    }
    let output = command.output();

    match output {
        #[cfg(windows)]
        Err(err) if err.kind() == ErrorKind::NotFound && prog == "pnpm" => {
            let mut fallback = Command::new("pnpm.cmd");
            fallback
                .args(args)
                .current_dir(dir)
                .env(cache_env_var, cache_dir);
            for (k, v) in extra_env {
                fallback.env(k, v);
            }
            fallback.output()
        }
        Err(err) if err.kind() == ErrorKind::NotFound && prog == "uv" => {
            let uv = resolve_mise_tool("uv")?;
            let mut fallback = Command::new(uv);
            fallback
                .args(args)
                .current_dir(dir)
                .env(cache_env_var, cache_dir);
            for (k, v) in extra_env {
                fallback.env(k, v);
            }
            fallback.output()
        }
        other => other,
    }
}

fn resolve_mise_tool(tool: &str) -> io::Result<PathBuf> {
    let output = Command::new("mise").args(["which", tool]).output()?;
    if !output.status.success() {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!(
                "`{tool}` is not on PATH and `mise which {tool}` failed:\n{}.",
                String::from_utf8_lossy(&output.stderr)
            ),
        ));
    }

    let path = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if path.is_empty() {
        return Err(io::Error::new(
            ErrorKind::NotFound,
            format!("`{tool}` is not on PATH and `mise which {tool}` returned an empty path"),
        ));
    }

    Ok(PathBuf::from(path))
}

#[doc(hidden)]
pub fn __check_setup_ran(env_var: &str) {
    if env::var_os(env_var).is_some() {
        return;
    }

    panic!(
        "sdk-test setup script did not run for this test run \
         (env var `{env_var}` is unset).\n\n\
         Fix: run the tests with `cargo nextest run` — it fires setup.sh \
         automatically."
    );
}

#[macro_export]
macro_rules! setup_guard {
    ($env:literal) => {
        mod setup_guard {
            #[test]
            fn ran() {
                $crate::__check_setup_ran($env);
            }
        }
    };
}

#[macro_export]
macro_rules! fixture_manifest {
    ( $( $name:ident ),+ $(,)? ) => {
        mod fixture_manifest {
            const DECLARED: &[&str] = &[ $( stringify!($name) ),+ ];

            #[test]
            fn matches_corpus() {
                $crate::fixtures::assert_shared_manifest(env!("CARGO_MANIFEST_DIR"), DECLARED);
            }
        }
    };
}

/// Python + pydantic2 native SDK test suite.
pub mod python_pydantic2 {
    #[macro_export]
    macro_rules! python_pydantic2_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_PYTHON_PYDANTIC2_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    const CACHE_SUBDIR: &str = "uv-cache";
                    const CACHE_ENV_VAR: &str = "UV_CACHE_DIR";

                    fn cmd(command: &str) {
                        $crate::run_test_cmd(
                            stringify!($name),
                            command,
                            CACHE_SUBDIR,
                            CACHE_ENV_VAR,
                        );
                    }

                    #[test]
                    fn ruff() {
                        cmd("uv run ruff check --config pyproject.toml baml_sdk");
                    }

                    #[test]
                    fn pyright() {
                        cmd("uv run pyright");
                    }

                    #[test]
                    fn pytest() {
                        $crate::run_test_cmd_allowing_exit_codes(
                            stringify!($name),
                            "uv run pytest -v",
                            CACHE_SUBDIR,
                            CACHE_ENV_VAR,
                            &[5],
                        );
                    }
                }
            )+
        };
    }

    pub use crate::python_pydantic2_test_suite as test_suite;
}

/// Rust native SDK test suite.
pub mod rust {
    pub const GENERATED_EDITION: &str = "2024";

    #[macro_export]
    macro_rules! rust_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_RUST_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    const CACHE_SUBDIR: &str = "sdk-rust-target";
                    const CACHE_ENV_VAR: &str = "CARGO_TARGET_DIR";

                    fn cmd_env(command: &str, extra_env: &[(&str, &str)]) {
                        let manifest = ::std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                            .join(stringify!($name))
                            .join("generated")
                            .join("Cargo.toml");
                        assert!(
                            manifest.exists(),
                            "{} is missing — `sdk_test_codegen rust` did not generate \
                             this fixture; refusing to run cargo without it",
                            manifest.display(),
                        );
                        $crate::run_test_cmd_with_env(
                            stringify!($name),
                            command,
                            CACHE_SUBDIR,
                            CACHE_ENV_VAR,
                            extra_env,
                        );
                    }

                    fn cmd(command: &str) {
                        cmd_env(command, &[]);
                    }

                    #[test]
                    fn fmt() {
                        cmd(&format!(
                            "rustfmt --edition {} --check tests/main.rs",
                            $crate::rust::GENERATED_EDITION,
                        ));
                    }

                    #[test]
                    fn clippy() {
                        cmd("cargo clippy --manifest-path Cargo.toml --all-features -- -D warnings");
                    }

                    #[test]
                    fn cargo_test() {
                        let manifest = ::std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
                        let workspace_root = $crate::workspace_root_from_manifest(&manifest);
                        let lib = $crate::native_fixture_library(workspace_root, stringify!($name));
                        assert!(
                            lib.is_file(),
                            "native shared library for `{}` missing at {} — did setup.sh run?",
                            stringify!($name),
                            lib.display()
                        );
                        let lib_str = lib.to_str().expect("library path is valid UTF-8");
                        let env_key = if stringify!($name) == "docstrings_etc" {
                            "DOCSTRINGS_SDK_LIBRARY"
                        } else {
                            "BAML_SDK_LIBRARY"
                        };
                        cmd_env(
                            "cargo test --manifest-path Cargo.toml --all-features",
                            &[(env_key, lib_str)],
                        );
                    }
                }
            )+
        };
    }

    pub use crate::rust_test_suite as test_suite;
}

/// Node TypeScript native SDK test suite.
pub mod typescript {
    #[macro_export]
    macro_rules! typescript_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_TYPESCRIPT_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    fn cmd(command: &str) {
                        $crate::run_test_cmd(
                            stringify!($name),
                            command,
                            "pnpm-store",
                            "npm_config_store_dir",
                        );
                    }

                    #[test]
                    fn esm_node() {
                        $crate::assert_typescript_node_generated_esm(stringify!($name), "node");
                    }

                    #[test]
                    fn tsc_node() {
                        cmd("node node_modules/typescript/bin/tsc --noEmit --project tsconfig.node.json");
                    }

                    #[test]
                    fn vitest_node() {
                        if !$crate::has_file_with_suffix(
                            &$crate::fixture_path(stringify!($name), "generated/node"),
                            ".test.ts",
                        ) {
                            return;
                        }
                        cmd("pnpm exec vitest run --config vitest.node.config.ts");
                    }
                }
            )+
        };
    }

    pub use crate::typescript_test_suite as test_suite;
}

/// Go native SDK test suite.
pub mod go {
    #[macro_export]
    macro_rules! go_test_suite {
        ( $( fixture $name:ident; )+ $( synthetic $synthetic:ident; )* ) => {
            $crate::setup_guard!("SDK_TEST_GO_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            pub(crate) const FIXTURES: &[&str] = &[
                $( stringify!($name), )+
                $( stringify!($synthetic), )*
            ];

            $(
                mod $name {
                    #[test]
                    fn go_test() {
                        $crate::run_go_test(stringify!($name), false);
                    }

                    #[test]
                    fn purego_vet() {
                        $crate::run_go_vet_purego(stringify!($name));
                    }
                }
            )+

            $(
                mod $synthetic {
                    #[test]
                    fn go_test() {
                        $crate::run_go_test(stringify!($synthetic), true);
                    }

                    #[test]
                    fn purego_vet() {
                        $crate::run_go_vet_purego(stringify!($synthetic));
                    }
                }
            )*
        };
    }

    pub use crate::go_test_suite as test_suite;
}
