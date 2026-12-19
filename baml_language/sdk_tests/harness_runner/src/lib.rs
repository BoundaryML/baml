#![allow(clippy::disallowed_methods)]

use std::{
    env, fs,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
    process::{Command, Output},
};

mod command;
pub mod csharp;
pub mod fixtures;

pub use command::{assert_stdout_contains, run_command};

pub fn run_test_cmd(fixture: &str, cmd: &str, cache_subdir: &str, cache_env_var: &str) {
    run_test_cmd_with_env(fixture, cmd, cache_subdir, cache_env_var, &[]);
}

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

pub fn fixture_path(fixture: &str, subdir: &str) -> PathBuf {
    PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set"))
        .join(fixture)
        .join(subdir)
}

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

pub fn engine_library() -> PathBuf {
    let exe = env::current_exe().expect("current test binary path");
    let name = if cfg!(target_os = "windows") {
        "bridge_cffi.dll"
    } else if cfg!(target_os = "macos") {
        "libbridge_cffi.dylib"
    } else {
        "libbridge_cffi.so"
    };
    exe.ancestors()
        .skip(1)
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| {
            panic!(
                "{name} not found above {} — run `cargo build -p bridge_cffi` first \
                 (the nextest setup script does this automatically)",
                exe.display()
            )
        })
}

pub fn run_go_test(fixture: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let dir = manifest.join(fixture).join("generated");
    let workspace_root = workspace_root_from_manifest(&manifest);
    let go = resolve_mise_tool("go").unwrap_or_else(|_| PathBuf::from("go"));

    run_command(
        Command::new(&go)
            .args(["test", "./..."])
            .current_dir(&dir)
            .env_remove("GOROOT")
            .env("CGO_ENABLED", "1")
            .env("GOCACHE", workspace_root.join("target/go-build-cache"))
            .env("GOMODCACHE", workspace_root.join("target/go-mod-cache"))
            .env("GOFLAGS", "-modcacherw")
            .env("BAML_BRIDGE_PATH", go_runtime_library(workspace_root)),
        &format!("fixture `{fixture}` `{}` test ./...", go.display()),
    );
}

fn go_runtime_library(workspace_root: &Path) -> PathBuf {
    let filename = if cfg!(target_os = "macos") {
        "libbridge_cffi.dylib"
    } else if cfg!(target_os = "windows") {
        "bridge_cffi.dll"
    } else {
        "libbridge_cffi.so"
    };
    workspace_root.join("target").join("debug").join(filename)
}

pub fn run_workspace_cmd(relative_dir: &str, cmd: &str, cache_subdir: &str, cache_env_var: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let workspace_root = workspace_root_from_manifest(&manifest);
    let dir = workspace_root.join(relative_dir);
    assert!(
        dir.exists(),
        "workspace command dir not found at {}",
        dir.display()
    );

    let cache_dir = workspace_root.join("target").join(cache_subdir);
    assert!(
        !cmd.contains('"') && !cmd.contains('\''),
        "run_workspace_cmd does not handle quoted args: `{cmd}`"
    );
    let mut words = cmd.split_whitespace();
    let prog = words.next().unwrap_or_else(|| panic!("empty command"));
    let args: Vec<&str> = words.collect();

    let output = run_test_process(prog, &args, &dir, &cache_dir, cache_env_var, &[])
        .unwrap_or_else(|e| panic!("failed to spawn `{cmd}` in `{relative_dir}`: {e}"));
    command::assert_exit_status(
        &output,
        &format!("workspace command `{cmd}` in `{relative_dir}`"),
        &[],
    );
}

pub fn run_java_test_cmd(fixture: &str, cmd: &str, cache_subdir: &str, cache_env_var: &str) {
    let manifest = std::path::PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let lib_name = if cfg!(target_os = "windows") {
        "bridge_java.dll"
    } else if cfg!(target_os = "macos") {
        "libbridge_java.dylib"
    } else {
        "libbridge_java.so"
    };
    let lib = workspace_root_from_manifest(&manifest)
        .join("target")
        .join("debug")
        .join(lib_name);
    let lib_str = lib.to_string_lossy().into_owned();
    run_test_cmd_with_env(
        fixture,
        cmd,
        cache_subdir,
        cache_env_var,
        &[("BAML_BRIDGE_PATH", lib_str.as_str())],
    );
}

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
        "{fixture}/generated/ not found at {} — did build.rs run?",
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

fn workspace_root_from_manifest(manifest: &Path) -> &Path {
    manifest
        .ancestors()
        .nth(3)
        .expect("sdk-test crate not at <workspace>/sdk_tests/crates/<generator>/")
}

pub fn assert_typescript_node_generated_esm(fixture: &str, runtime_dir: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let generated_root = manifest.join(fixture).join("generated");
    let generated = generated_root.join(runtime_dir);
    assert!(
        generated.exists(),
        "{fixture}/generated/ not found at {} - did build.rs run?",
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

pub fn assert_typescript_web_generated_esm(fixture: &str, runtime_dir: &str) {
    let manifest = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR not set; run via `cargo test`"),
    );
    let generated_root = manifest.join(fixture).join("generated");
    let generated = generated_root.join(runtime_dir);
    assert!(
        generated.exists(),
        "{fixture}/generated/ not found at {} - did build.rs run?",
        generated.display()
    );
    let package_json = fs::read_to_string(generated_root.join("package.json"))
        .unwrap_or_else(|e| panic!("{fixture}: read generated/package.json: {e}"));
    assert!(
        package_json.contains(r#""type": "module""#),
        "{fixture}: generated package.json must mark the fixture as ESM"
    );
    let tsconfig = fs::read_to_string(generated_root.join(format!("tsconfig.{runtime_dir}.json")))
        .unwrap_or_else(|e| panic!("{fixture}: read generated/tsconfig.{runtime_dir}.json: {e}"));
    assert!(
        tsconfig.contains(r#""module": "ESNext""#)
            && tsconfig.contains(r#""moduleResolution": "Bundler""#),
        "{fixture}: generated tsconfig.json must use browser ESM resolution"
    );
    let mut saw_web_bridge = false;
    for path in collect_ts_files(&generated.join("baml_sdk")) {
        let contents = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{fixture}: read {}: {e}", path.display()));
        assert!(
            !contents.contains("@boundaryml/baml-bridge\""),
            "{fixture}: generated {} still dispatches through the Node bridge",
            path.display()
        );
        if contents.contains("@boundaryml/baml-bridge-web") {
            saw_web_bridge = true;
        }
        for (line_no, line) in contents.lines().enumerate() {
            if let Some(specifier) = import_from_specifier(line) {
                assert!(
                    !specifier.starts_with('.') || specifier.ends_with(".js"),
                    "{fixture}: generated {}:{} has extensionless relative import `{specifier}`",
                    path.display(),
                    line_no + 1
                );
            }
        }
    }
    assert!(
        saw_web_bridge,
        "{fixture}: generated SDK never imports @boundaryml/baml-bridge-web"
    );
    let inlined_bytecode = fs::read_to_string(generated.join("baml_sdk/_inlinedbaml.ts"))
        .unwrap_or_else(|e| panic!("{fixture}: read generated bytecode module: {e}"));
    let has_bytecode_payload = inlined_bytecode.lines().any(|line| {
        line.starts_with("export const BYTECODE = \"")
            && line.len() > "export const BYTECODE = \"\";".len()
    });
    assert!(
        has_bytecode_payload,
        "{fixture}: generated SDK must contain non-empty BAML bytecode"
    );
    let root = fs::read_to_string(generated.join("baml_sdk/index.ts"))
        .unwrap_or_else(|e| panic!("{fixture}: read generated SDK root: {e}"));
    assert!(
        root.contains("initializeRuntimeFromBlob(_inlinedbaml.BYTECODE, _inlinedbaml.BAML_TOML)"),
        "{fixture}: generated SDK root must initialize the web runtime from emitted bytecode and metadata"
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
        #[cfg(windows)]
        Err(err) if err.kind() == ErrorKind::NotFound && prog == "gradle" => {
            let mut fallback = Command::new("gradle.bat");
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
            let uv = resolve_mise_uv()?;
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

fn resolve_mise_uv() -> io::Result<PathBuf> {
    resolve_mise_tool("uv")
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
         These tests require their `crates/<generator>/setup.sh` to have run \
         first: it generates each fixture's SDK and installs the language \
         toolchain, then sets `{env_var}` via $NEXTEST_ENV.\n\n\
         Fix: run the tests with `cargo nextest run` — it fires setup.sh \
         automatically. Plain `cargo test` cannot."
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
    (ignore = $reason:literal, $env:literal) => {
        mod setup_guard {
            #[test]
            #[ignore = $reason]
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

#[macro_export]
#[doc(hidden)]
macro_rules! __java_gate {
    (on, $name:ident, $body:block) => {
        #[test]
        fn $name() $body
    };
    (later, $name:ident, $body:block) => {
        #[test]
        #[ignore = "generated Java API not complete enough for this fixture yet \
                    — un-ignore as capabilities land"]
        fn $name() $body
    };
}

pub mod java {
    #[macro_export]
    macro_rules! java_test_suite {
        ( $( fixture $name:ident { junit: $junit:ident } )+ ) => {
            $crate::setup_guard!("SDK_TEST_JAVA_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    const CACHE_SUBDIR: &str = "gradle-home";
                    const CACHE_ENV_VAR: &str = "GRADLE_USER_HOME";

                    fn cmd(command: &str) {
                        $crate::run_test_cmd(
                            stringify!($name),
                            command,
                            CACHE_SUBDIR,
                            CACHE_ENV_VAR,
                        );
                    }

                    $crate::__java_gate!($junit, junit, {
                        if !$crate::has_file_with_suffix(
                            &$crate::fixture_path(stringify!($name), "customizable"),
                            ".java",
                        ) {
                            cmd("gradle --no-daemon --console=plain compileTestJava");
                            return;
                        }
                        $crate::run_java_test_cmd(
                            stringify!($name),
                            "gradle --no-daemon --console=plain test",
                            CACHE_SUBDIR,
                            CACHE_ENV_VAR,
                        );
                    });
                }
            )+
        };
    }

    pub use crate::java_test_suite as test_suite;
}

#[macro_export]
#[doc(hidden)]
macro_rules! __swift_gate {
    ( ; $name:ident, $body:block ) => {
        #[test]
        #[cfg_attr(not(target_os = "macos"), ignore = "swift toolchain is macOS-only in CI")]
        fn $name() $body
    };
    ( ($reason:literal) ; $name:ident, $body:block ) => {
        #[test]
        #[ignore = $reason]
        fn $name() $body
    };
}

pub mod swift {
    #[macro_export]
    macro_rules! swift_test_suite {
        ( $( fixture $name:ident $( later $reason:literal )? ; )+ ) => {
            #[cfg(target_os = "macos")]
            $crate::setup_guard!("SDK_TEST_SWIFT_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    $crate::__swift_gate!( $( ($reason) )? ; swift_test, {
                        $crate::run_test_cmd(
                            stringify!($name),
                            "swift test",
                            "swiftpm-cache",
                            "BAML_SWIFTPM_CACHE_DIR",
                        );
                    });
                }
            )+
        };
    }

    pub use crate::swift_test_suite as test_suite;
}

pub mod cpp {
    #[macro_export]
    macro_rules! cpp_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_CPP_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            $(
                mod $name {
                    fn cmd(command: &str) {
                        $crate::run_test_cmd(
                            stringify!($name),
                            command,
                            "cpp-cache",
                            "SDK_TEST_CPP_CACHE_DIR",
                        );
                    }

                    #[test]
                    fn run() {
                        cmd("bash test.sh run");
                    }
                }
            )+
        };
    }

    pub use crate::cpp_test_suite as test_suite;
}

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
                        let engine = $crate::engine_library();
                        cmd_env(
                            "cargo test --manifest-path Cargo.toml --all-features",
                            &[
                                (
                                    "BAML_BRIDGE_PATH",
                                    engine.to_str().expect("engine path is valid UTF-8"),
                                ),
                                ("BAML_BRIDGE_DISABLE_DOWNLOAD", "true"),
                            ],
                        );
                    }
                }
            )+
        };
    }

    pub use crate::rust_test_suite as test_suite;
}

pub mod typescript {
    #[macro_export]
    macro_rules! typescript_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_TYPESCRIPT_SETUP");
            $crate::fixture_manifest!( $( $name ),+ );

            mod bridge_typescript {
                #[test]
                fn attw() {
                    $crate::run_workspace_cmd(
                        "sdks/typescript/bridge_typescript",
                        "pnpm run attw",
                        "pnpm-store",
                        "npm_config_store_dir",
                    );
                }
            }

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
                        $crate::run_go_test(stringify!($name));
                    }
                }
            )+

            $(
                mod $synthetic {
                    #[test]
                    fn go_test() {
                        $crate::run_go_test(stringify!($synthetic));
                    }
                }
            )*
        };
    }

    pub use crate::go_test_suite as test_suite;
}

pub mod typescript_web {
    #[macro_export]
    macro_rules! typescript_web_test_suite {
        ( $( fixture $name:ident; )+ ) => {
            $crate::setup_guard!("SDK_TEST_TYPESCRIPT_WEB_SETUP");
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

                    fn has_tests(runtime: &str) -> bool {
                        $crate::has_file_with_suffix(
                            &$crate::fixture_path(
                                stringify!($name),
                                &format!("generated/{runtime}"),
                            ),
                            ".test.ts",
                        )
                    }

                    #[test]
                    fn esm_web() {
                        $crate::assert_typescript_web_generated_esm(stringify!($name), "web");
                    }

                    #[test]
                    fn esm_workers() {
                        $crate::assert_typescript_web_generated_esm(stringify!($name), "workers");
                    }

                    #[test]
                    fn tsc_web() {
                        cmd("node node_modules/typescript/bin/tsc --noEmit --project tsconfig.web.json");
                    }

                    #[test]
                    fn tsc_workers() {
                        cmd("node node_modules/typescript/bin/tsc --noEmit --project tsconfig.workers.json");
                    }

                    #[test]
                    fn vitest_web() {
                        if !has_tests("web") {
                            return;
                        }
                        cmd("pnpm exec vitest run --config vitest.web.config.ts");
                    }

                    #[test]
                    fn vitest_workers() {
                        if has_tests("workers") {
                            cmd("pnpm exec vitest run --config vitest.workers.config.ts");
                        }
                        cmd("pnpm exec vitest run --config vitest.integration.config.ts");
                    }
                }
            )+
        };
    }

    pub use crate::typescript_web_test_suite as test_suite;
}
