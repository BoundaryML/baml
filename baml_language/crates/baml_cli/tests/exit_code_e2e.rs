// End-to-end tests for CLI exit codes on compilation errors.
//
// These tests verify that `baml-cli` commands return non-zero exit codes
// when compilation errors occur. This is critical for CI/CD pipelines and
// scripting use cases where the exit code is used to determine success or
// failure.

mod common;
use std::{
    io::{BufRead as _, BufReader, Read as _},
    path::Path,
    process::{Command, Output, Stdio},
};

use common::git;

// ============================================================================
// Helpers
// ============================================================================

/// Run a baml-cli command and return the output (stdout, stderr, exit code).
///
/// `BAML_HOME` and `HOME` are pointed inside the project so tests never read
/// developer state.
///
/// Tests here take the CLI from `common::baml_cli()`, never `ensure_built()`:
/// nothing in this suite runs `baml pack`, and `ensure_built`'s in-test
/// `cargo build -p baml_pack_host` freshness check costs ~10s per test
/// process under nextest even when fully fresh.
fn run_baml_cli(built: &Path, dir: &Path, args: &[&str]) -> Output {
    run_baml_cli_with_env(built, dir, args, &[])
}

fn run_baml_cli_with_env(built: &Path, dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let home = dir.join(".baml-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let mut cmd = Command::new(built);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.current_dir(dir);
    cmd.env("HOME", dir);
    cmd.env("BAML_CLI_ALLOW_DIRECT", "1");
    // Ignore the inherited CLAUDECODE/AI_AGENT/… environment: it flips
    // `--output-preset auto` to `agent`, which disables the progress lines some
    // assertions read.
    cmd.env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1");
    cmd.env("BAML_HOME", &home);
    // Tests are quiet unless they explicitly exercise the inherited log level.
    cmd.env_remove("BAML_LOG");
    cmd.envs(env.iter().copied());
    cmd.output().expect("spawn baml-cli")
}

fn gofmt_is_available() -> bool {
    Command::new("gofmt").arg("-h").output().is_ok()
}

/// Create a minimal project structure with the given source code.
fn create_project(dir: &Path, source: &str) {
    std::fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"test_project\"\n",
    )
    .unwrap();
    let src = dir.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("main.baml"), source).unwrap();
}

/// Create a project with a `[generator.py]` section in `baml.toml` for
/// testing the generate command.
fn create_project_with_generator(dir: &Path, source: &str) {
    create_project(dir, source);
    std::fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.py]\n\
         language = \"python/pydantic\"\n\
         destination = \"..\"\n\
         naming_convention = \"preserve-case\"\n",
    )
    .unwrap();
}

fn create_project_with_go_generator(dir: &Path, source: &str) {
    create_project(dir, source);
    std::fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.go_client]\n\
         language = \"go\"\n\
         destination = \".\"\n\
         naming_convention = \"language\"\n\
         sdk_import_path = \"example.com/test-project/baml_sdk\"\n",
    )
    .unwrap();
}

// ============================================================================
// Tests for `baml check` exit codes
// ============================================================================

/// `baml check` with no `--project-dir` is sugar for `baml check --project-dir .`.
#[test]
fn check_defaults_from_to_current_directory() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    );

    let output = run_baml_cli(built, tmp.path(), &["check"]);

    assert!(
        output.status.success(),
        "Expected exit code 0 for `baml check` defaulting to cwd, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Compilation errors must result in a non-zero exit code for `baml check`.
#[test]
fn check_compilation_error_returns_nonzero_exit_code() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        "function broken() -> MissingType {\n  \"never\"\n}\n",
    );

    let output = run_baml_cli(built, tmp.path(), &["check", "--project-dir", "."]);

    assert!(
        !output.status.success(),
        "Expected non-zero exit code for compilation error in `baml check`",
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for compilation error",
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("MissingType") || stderr.contains("unresolved"),
        "Expected error message to mention the unresolved type, got: {stderr}",
    );
}

// ============================================================================
// Tests for `baml generate` exit codes
// ============================================================================

/// Compilation errors must result in a non-zero exit code for `baml generate`.
/// This is critical for CI/CD pipelines that use exit codes to gate deployments.
/// Wrong MIR stops the compile. `BAML_UNSAFE_COMPILATION` runs it anyway.
#[test]
fn wrong_mir_stops_the_compile_unless_told_otherwise() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        r"
//baml:trust_me_bro
function untested(x: int | string) -> int throws never {
    `
        bb0: {
            _0 = narrow copy _1;
            return;
        }
    `
}

function main() -> int {
    untested(7)
}
",
    );
    let source = Path::new("baml_src").join("main.baml");
    let function = format!("`user.untested` ({}:3)", source.display());
    let built = common::baml_cli();
    let run = |args: &[&str], unsafe_compilation| {
        let env = [("BAML_UNSAFE_COMPILATION", unsafe_compilation)];
        let output = run_baml_cli_with_env(&built, tmp.path(), args, &env);
        let [stdout, stderr] =
            [output.stdout, output.stderr].map(|out| String::from_utf8(out).unwrap());
        assert!(stderr.contains(&function), "{stderr}");
        assert!(!stderr.contains("panicked"), "{stderr}");
        (output.status.success(), stdout, stderr)
    };
    // The report holds the source and the MIR, and names the way around.
    let (passed, printed, report) = run(&["run", "main"], "0");
    assert_eq!((passed, printed.as_str()), (false, ""));
    for part in [
        "error: internal compiler error",
        "BAML_UNSAFE_COMPILATION=1",
        "function untested(x: int | string)",
        "_0 = narrow copy _1; // int | string -> int",
    ] {
        assert!(report.contains(part), "no {part:?} in {report}");
    }
    let (passed, printed, warning) = run(&["run", "main"], "1");
    assert_eq!((passed, printed.as_str()), (true, "7\n"));
    assert!(
        warning.contains("warning: internal compiler error"),
        "{warning}"
    );
    // `baml mir` prints wrong MIR too.
    let (_, printed, _) = run(&["mir", "--function", "user.untested"], "0");
    assert!(printed.contains("_0 = narrow copy _1;"), "{printed}");
}

#[test]
fn generate_compilation_error_returns_nonzero_exit_code() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    // Create a project with an unresolved type error
    create_project_with_generator(
        tmp.path(),
        "function test_func() -> UndefinedType {\n  \"never called\"\n}\n",
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );

    assert!(
        !output.status.success(),
        "Expected non-zero exit code for compilation error, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for compilation error, got: {:?}",
        output.status.code(),
    );

    // Verify the error message mentions the unresolved type
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("UndefinedType") || stderr.contains("unresolved"),
        "Expected error message to mention the unresolved type, got: {stderr}",
    );
}

#[test]
fn generate_reports_identifier_renames_on_stderr() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "enum Choice {\n  None\n}\n\nfunction pick() -> Choice { Choice.None }\n",
    );
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.py]\n\
         language = \"python/pydantic\"\n\
         destination = \"generated\"\n\
         naming_convention = \"preserve-case\"\n",
    )
    .unwrap();

    let verbose = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    assert!(
        verbose.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&verbose.stderr)
    );
    let verbose_stderr = String::from_utf8_lossy(&verbose.stderr);
    assert!(
        verbose_stderr.contains("1 identifier rename →"),
        "{verbose_stderr}"
    );
    assert!(
        verbose_stderr
            .contains("Renamed enum variant `user.Choice.None`: `None` → `None_` (Python keyword)"),
        "{verbose_stderr}"
    );
    assert!(
        verbose_stderr.contains(&format!(
            "Building bridges with CLI version: {}",
            baml_version::CANONICAL_VERSION
        )),
        "Expected generate output to include CLI version, got: {verbose_stderr}",
    );
    assert!(
        verbose_stderr.contains("Compiling 1 file(s)"),
        "`baml generate` should keep compile progress, got: {verbose_stderr}",
    );
}

#[test]
fn generate_typescript_language_naming_convention_returns_diagnostic() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    );
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.ts_client]\n\
         language = \"typescript/node\"\n\
         destination = \".\"\n\
         naming_convention = \"language\"\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.lines().any(|line| line.trim() == "E0019"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(
            "bridge `ts_client` with `language = \"typescript/node\"` requires `naming_convention = \"preserve-case\"`"
        ),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("panicked at"), "stderr: {stderr}");
}

/// `naming_convention = "language"` respells the Rust and Python SDKs'
/// bindings in each language's casing; the runtime keeps the BAML names.
#[test]
fn generate_language_naming_convention_respells_rust_and_python_bindings() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), "");
    let namespace = tmp.path().join("baml_src/deploymentGroups");
    std::fs::create_dir_all(&namespace).unwrap();
    std::fs::write(
        namespace.join("tokens.baml"),
        "class Page {\n  nextCursor: string?,\n}\n\n\
         function createToken(groupId: string) -> Page {\n  Page { nextCursor: groupId }\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.rust]\n\
         language = \"rust\"\n\
         destination = \"rust\"\n\
         naming_convention = \"language\"\n\n\
         [bridge.py]\n\
         language = \"python/pydantic\"\n\
         destination = \"python\"\n\
         naming_convention = \"language\"\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let rust = std::fs::read_to_string(
        tmp.path()
            .join("rust/baml_sdk/src/deployment_groups/mod.rs"),
    )
    .unwrap();
    assert!(rust.contains("pub async fn create_token("), "{rust}");
    assert!(rust.contains("pub fn create_token_sync("), "{rust}");
    assert!(!rust.contains("pub fn create_token("), "{rust}");
    assert!(
        rust.contains("\"user.deploymentGroups.createToken\""),
        "{rust}"
    );
    assert!(rust.contains("pub next_cursor:"), "{rust}");
    assert!(rust.contains("fields.take(\"nextCursor\")"), "{rust}");

    let python = std::fs::read_to_string(
        tmp.path()
            .join("python/baml_sdk/deployment_groups/__init__.py"),
    )
    .unwrap();
    assert!(python.contains("create_token "), "{python}");
    assert!(
        python.contains("param_aliases={\"group_id\": \"groupId\"}"),
        "{python}"
    );
    assert!(
        python.contains(
            "next_cursor: typing.Optional[str] = pydantic.Field(default=None, alias=\"nextCursor\")"
        ),
        "{python}"
    );
}

#[test]
fn generate_go_writes_sdk_through_cli() {
    if !gofmt_is_available() {
        return;
    }
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project_with_go_generator(
        tmp.path(),
        "class FormerType {\n  value: string\n}\n\nfunction echo(value: string) -> string { value }\n",
    );
    let sdk = tmp.path().join("baml_sdk");
    std::fs::create_dir(&sdk).unwrap();
    std::fs::write(sdk.join("user-notes.txt"), "keep me").unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    assert!(
        output.status.success(),
        "Go generation failed: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let functions = std::fs::read_to_string(sdk.join("functions.go"))
        .expect("Go functions.go should be generated");
    assert!(
        functions.contains("func Echo("),
        "generated Go:\n{functions}"
    );
    let bootstrap = std::fs::read_to_string(sdk.join("internal/bootstrap/bootstrap.go"))
        .expect("Go bootstrap should be generated");
    assert!(bootstrap.contains("func Ensure() error"));
    assert_eq!(
        std::fs::read_to_string(sdk.join(".gitignore")).unwrap(),
        baml_sdkgen_types::GENERATED_GITIGNORE
    );
    assert!(sdk.join("types.go").is_file());
    assert_eq!(
        std::fs::read_to_string(sdk.join("user-notes.txt")).unwrap(),
        "keep me"
    );

    std::fs::write(
        tmp.path().join("baml_src/main.baml"),
        "function echo(value: string) -> string { value }\n",
    )
    .unwrap();
    let second = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    assert!(
        second.status.success(),
        "second Go generation failed:\n{}",
        String::from_utf8_lossy(&second.stderr)
    );
    assert!(
        !sdk.join("types.go").exists(),
        "types.go from the removed class must not survive regeneration"
    );
    assert_eq!(
        std::fs::read_to_string(sdk.join("user-notes.txt")).unwrap(),
        "keep me"
    );
}

/// Lines of `stderr` that report one skipped symbol, by its FQN.
fn skipped_symbols(stderr: &str) -> Vec<&str> {
    stderr
        .lines()
        .filter_map(|line| line.trim().strip_prefix("warning: skipped `"))
        .filter_map(|rest| rest.split_once('`').map(|(fqn, _)| fqn))
        .collect()
}

#[test]
fn generate_go_warns_for_each_skipped_project_symbol() {
    if !gofmt_is_available() {
        return;
    }
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project_with_go_generator(
        tmp.path(),
        "function echo_times<T>(x: T, times: int = 1) -> T { x }\n\
         function echo_with<T>(x: T, f: (T) -> T) -> T { f(x) }\n\
         function optional_callback<T>(x: T, f: (a: T, b?: T) -> T) -> T { f(x) }\n",
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(
        stderr.contains(
            "warning: skipped `user.optional_callback`: parameter `f`: optional callback parameter `b` mentions a type parameter, which Go cannot represent yet"
        ),
        "stderr: {stderr}"
    );
    // The standard library's skips collapse into one line.
    assert_eq!(
        skipped_symbols(&stderr),
        ["user.optional_callback"],
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(
            "standard-library and dependency symbol(s) the Go bridge cannot represent yet (run with --show-all-skips to list them)"
        ),
        "stderr: {stderr}"
    );
    let functions = std::fs::read_to_string(tmp.path().join("baml_sdk/functions.go")).unwrap();
    assert!(functions.contains("func EchoTimes[T any]("), "{functions}");
    assert!(functions.contains("func EchoWith[T any]("), "{functions}");
    assert!(!functions.contains("func OptionalCallback"), "{functions}");

    let all = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", ".", "--show-all-skips"],
    );
    let all_stderr = String::from_utf8_lossy(&all.stderr);
    assert!(all.status.success(), "stderr: {all_stderr}");
    let all_skipped = skipped_symbols(&all_stderr);
    assert!(
        all_skipped.contains(&"user.optional_callback"),
        "stderr: {all_stderr}"
    );
    assert!(
        all_skipped.iter().any(|fqn| !fqn.starts_with("user.")),
        "--show-all-skips should list the standard library's skips: {all_stderr}"
    );
    assert!(
        !all_stderr.contains("--show-all-skips to list them"),
        "stderr: {all_stderr}"
    );
}

#[test]
fn generate_rust_summarizes_standard_library_skips() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    );
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n\
         [bridge.rust_client]\n\
         language = \"rust\"\n\
         destination = \".\"\n\
         naming_convention = \"preserve-case\"\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert_eq!(
        skipped_symbols(&stderr),
        [] as [&str; 0],
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(
            "standard-library and dependency symbol(s) the Rust bridge cannot represent yet (run with --show-all-skips to list them)"
        ),
        "stderr: {stderr}"
    );
}

// ============================================================================
// Tests for `baml run` exit codes
// ============================================================================

/// Compilation errors must result in a non-zero exit code for `baml run --list`.
#[test]
fn run_list_compilation_error_returns_nonzero_exit_code() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        "function broken() -> MissingType {\n  \"never\"\n}\n",
    );

    let output = run_baml_cli(built, tmp.path(), &["run", "--list", "--project-dir", "."]);

    assert!(
        !output.status.success(),
        "Expected non-zero exit code for compilation error in `baml run --list`",
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for compilation error",
    );
}

const MAIN_AND_OTHER: &str = "function main() -> string {\n    \"from main\"\n}\n\nfunction other_main() -> string {\n    \"from other_main\"\n}\n";

/// With no target, a project runs its `main`.
#[test]
fn run_without_target_runs_project_main() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), MAIN_AND_OTHER);

    let output = run_baml_cli(built, tmp.path(), &["run"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "\"from main\""
    );
}

/// A named target wins over the default entry point.
#[test]
fn run_with_target_ignores_project_main() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), MAIN_AND_OTHER);

    let output = run_baml_cli(built, tmp.path(), &["run", "other_main"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "\"from other_main\""
    );
}

/// A `main` script without `--function` passes its arguments to the `main`
/// function, as script validation promises.
#[test]
fn run_without_target_runs_main_script_without_function() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function main(name: string) -> string {\n    \"hello \" + name\n}\n",
    );
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n\n[scripts]\nmain = [\"--\", \"--name\", \"Ada\"]\n",
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["run"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "\"hello Ada\""
    );
}

/// Telemetry flags belong to `baml generate`, so passing one to
/// `generate add` is a usage error.
#[test]
fn generate_add_with_embed_telemetry_is_a_usage_error() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), MAIN_AND_OTHER);

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "bridge",
            "add",
            "--embed-telemetry",
            "--language",
            "python/pydantic2",
        ],
    );

    assert_eq!(output.status.code(), Some(2), "{output:?}");
}

/// An opt-out that cannot be saved is a failure, even when `DO_NOT_TRACK`
/// already disables telemetry for this process.
#[test]
fn telemetry_disable_fails_when_the_preference_cannot_be_saved() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    // A directory where the preference file belongs makes the write fail.
    std::fs::create_dir_all(tmp.path().join(".baml-home/telemetry.toml")).unwrap();

    let output = run_baml_cli_with_env(
        built,
        tmp.path(),
        &["telemetry", "disable"],
        &[("DO_NOT_TRACK", "1")],
    );

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("could not save the telemetry preference"),
        "{output:?}"
    );
}

/// A project with no `main` has nothing to default to, so a bare `baml run`
/// shows what can be run instead.
#[test]
fn run_without_target_or_main_prints_help() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), "function answer() -> int {\n    42\n}\n");

    let output = run_baml_cli(built, tmp.path(), &["run"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Usage: baml run"),
        "{output:?}"
    );
}

/// Outside any project a bare `baml run` still prints the help.
#[test]
fn run_without_target_outside_a_project_prints_help() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    let output = run_baml_cli(built, tmp.path(), &["run"]);

    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Usage: baml run"),
        "{output:?}"
    );
}

/// `baml run` should only emit the program output for a formatted project.
/// Compile progress remains reserved for `baml check` and `baml generate`.
#[test]
fn run_valid_project_outputs_only_program_output() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(tmp.path(), "function answer() -> int {\n    42\n}\n");
    // Installed skills keep the passive skill check quiet, so stderr stays
    // exactly the program's own output.
    let skill_dir = tmp.path().join(".agents/skills/baml-core");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        common::installed_skill_content(),
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["run", "answer", "--project-dir", "."]);

    assert!(
        output.status.success(),
        "Expected exit code 0 for valid run, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("42"), "Expected run result, got:\n{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.trim().is_empty(),
        "Expected empty stderr, got:\n{stderr}"
    );
}

/// `baml run` defaults to INFO and streams the selected levels before printing
/// the target's return value. `--log` and `BAML_LOG` override the default.
#[test]
fn run_log_sources_surface_filtered_logs_for_targets_and_expressions() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
class LoggedConversion {
    value string

    implements baml.FromJson {
        function from_json(j: baml.json.json) -> Self throws baml.json.DecodeError {
            log.warn("from-json-detail");
            LoggedConversion {
                value: baml.json.to<string>(baml.json.field(j, "value"))
            }
        }
    }

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            log.error("to-json-detail");
            self.value
        }
    }
}

function logged_conversion(input: LoggedConversion) -> LoggedConversion {
    log.debug("conversion-debug-detail");
    log.info("conversion-target-detail");
    input
}
"#,
    );

    let expression_source = r#"
log.debug("expression-debug-detail");
log.info("expression-info-detail");
log.warn("expression-warn-detail");
log.error("expression-error-detail");
7
"#;
    let log_lines = [
        "[DEBUG] expression-debug-detail",
        "[INFO] expression-info-detail",
        "[WARN] expression-warn-detail",
        "[ERROR] expression-error-detail",
    ];
    for (threshold, expected) in [
        (None, [false, true, true, true]),
        (Some("OFF"), [false, false, false, false]),
        (Some("ERROR"), [false, false, false, true]),
        (Some("WARN"), [false, false, true, true]),
        (Some("INFO"), [false, true, true, true]),
        (Some("DEBUG"), [true, true, true, true]),
        (Some("TRACE"), [true, true, true, true]),
    ] {
        let mut args = vec!["run", "--project-dir", "."];
        if let Some(threshold) = threshold {
            args.extend(["--log", threshold]);
        }
        args.extend(["-e", expression_source]);

        let expression = run_baml_cli(built, tmp.path(), &args);
        assert!(
            expression.status.success(),
            "logged expression failed at threshold {threshold:?}; stdout: {}\nstderr: {}",
            String::from_utf8_lossy(&expression.stdout),
            String::from_utf8_lossy(&expression.stderr),
        );
        let stdout = String::from_utf8_lossy(&expression.stdout);
        let lines: Vec<_> = stdout.lines().collect();
        let result_line = lines
            .iter()
            .position(|line| line.trim() == "7")
            .expect("expression return value");
        for (log_line, should_be_visible) in log_lines.into_iter().zip(expected) {
            assert_eq!(
                stdout.contains(log_line),
                should_be_visible,
                "unexpected discovery for `{log_line}` at threshold {threshold:?}; stdout: {stdout}"
            );
            if should_be_visible {
                let log_line = lines
                    .iter()
                    .position(|line| line.contains(log_line))
                    .expect("visible expression log");
                assert!(
                    log_line < result_line,
                    "expression logs must be flushed before the return value at threshold {threshold:?}: {stdout}"
                );
            }
        }
    }

    let conversion = run_baml_cli_with_env(
        built,
        tmp.path(),
        &[
            "run",
            "logged_conversion",
            "--project-dir",
            ".",
            "--log",
            "INFO",
            "--output-format",
            "json",
            "--",
            "--json-args",
            r#"{"input":{"value":"hook-result"}}"#,
        ],
        &[("BAML_LOG", "ERROR")],
    );
    assert!(
        conversion.status.success(),
        "logged conversion failed; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&conversion.stdout),
        String::from_utf8_lossy(&conversion.stderr),
    );
    // A structured stdout holds only the result, so the logs are on stderr.
    let stderr = String::from_utf8_lossy(&conversion.stderr);
    for expected in [
        "[WARN] from-json-detail",
        "[INFO] conversion-target-detail",
        "[ERROR] to-json-detail",
    ] {
        assert!(stderr.contains(expected), "stderr: {stderr}");
    }
    assert!(
        !stderr.contains("conversion-debug-detail"),
        "`--log INFO` must override BAML_LOG=ERROR while still filtering debug: {stderr}"
    );
    let from_json_pos = stderr.find("[WARN] from-json-detail").unwrap();
    let target_pos = stderr.find("[INFO] conversion-target-detail").unwrap();
    let to_json_pos = stderr.find("[ERROR] to-json-detail").unwrap();
    assert!(
        from_json_pos < target_pos && target_pos < to_json_pos,
        "conversion-hook logs must retain FromJson/target/ToJson order: {stderr}"
    );
    let result: serde_json::Value = serde_json::from_slice(&conversion.stdout)
        .unwrap_or_else(|error| panic!("{error}: {conversion:?}"));
    assert!(
        result.to_string().contains("hook-result"),
        "serialized result: {result}"
    );
}

#[test]
fn run_expression_serialization_failure_returns_target_error() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
class BrokenConversion {
    value int

    implements baml.ToJson {
        function to_json(self) -> baml.json.json throws baml.json.SerializationError {
            throw baml.json.SerializationError {
                message: "serialize-boom",
                path: "",
                reason: "serialize-boom"
            }
        }
    }
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "run",
            "--project-dir",
            ".",
            "--output-format",
            "json",
            "-e",
            "BrokenConversion { value: 1 }",
        ],
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains("failed to serialize output"), "{stderr}");
    assert!(stderr.contains("serialize-boom"), "{stderr}");
}

/// The formatter advisory is the allowed `baml run` stderr exception.
#[test]
fn run_unformatted_project_keeps_format_warning() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(tmp.path(), "function answer()->int {\n42\n}\n");

    let output = run_baml_cli(built, tmp.path(), &["run", "answer", "--project-dir", "."]);

    assert!(
        output.status.success(),
        "Expected exit code 0 for valid run, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("42"), "Expected run result, got:\n{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("code is unformatted"),
        "Expected format warning, got:\n{stderr}"
    );
    common::assert_no_compile_file_status(&stderr);
}

#[test]
fn run_formatted_crlf_project_has_no_format_warning() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(tmp.path(), "function answer() -> int {\r\n    42\r\n}\r\n");

    let output = run_baml_cli(built, tmp.path(), &["run", "answer", "--project-dir", "."]);

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "stderr: {stderr}");
    assert!(!stderr.contains("code is unformatted"), "stderr: {stderr}");
}

// ============================================================================
// Tests for `baml test` exit codes
// ============================================================================

/// The no-project diagnostic must recommend the public source-path option.
#[test]
fn test_no_project_error_recommends_project() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    let output = run_baml_cli(built, tmp.path(), &["test"]);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert!(!output.status.success(), "unexpected success: {stderr}");
    assert!(
        stderr.contains("--project-dir <DIR>"),
        "unexpected error: {stderr}"
    );
    assert!(
        !stderr.contains("--file <PATH>"),
        "unexpected error: {stderr}"
    );
}

/// Compilation errors must result in a non-zero exit code for `baml test`.
#[test]
fn test_compilation_error_returns_nonzero_exit_code() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        "function broken() -> MissingType {\n  \"never\"\n}\n",
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert!(
        !output.status.success(),
        "Expected non-zero exit code for compilation error in `baml test`",
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for compilation error",
    );
}

/// `baml test` with no tests has nothing to fail, so it succeeds.
#[test]
fn test_no_tests_succeeds() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    // Valid project with no tests
    create_project(
        tmp.path(),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "Expected exit code 0 for no tests found, got: {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
    // Nothing ran, so the aggregate verdict is a pass.
    let output = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "--output-format", "json"],
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {output:?}"));
    assert_eq!(report["summary"]["outcome"], "pass", "{report}");
}

/// `--test-timeout` fails a test that outlives it; `none` removes the deadline.
#[test]
fn test_timeout_flag_bounds_each_test() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        r#"
test "slow" {
  baml.sys.sleep(baml.time.Duration.from_milliseconds(1500n));
  assert.is_true(true)
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "--test-timeout", "100ms"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr: {stderr}");
    assert!(stderr.contains("timed out after 100ms"), "stderr: {stderr}");

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "--test-timeout", "none"],
    );
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "--test-timeout", "soon"],
    );
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid duration"));
}

/// The `--project-dir <DIR>` invocation recommended by project discovery accepts
/// an explicit directory with a `baml_src/` and no `baml.toml`.
#[test]
fn test_accepts_explicit_directory_as_project() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let source_dir = tmp.path().join("project/baml_src");
    std::fs::create_dir_all(&source_dir).unwrap();
    std::fs::write(
        source_dir.join("standalone.baml"),
        r#"
function add(a: int, b: int) -> int { a + b }

test "adds" {
  assert.equal(add(2, 3), 5)
}
"#,
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "project"]);

    assert!(
        output.status.success(),
        "Expected explicit directory to succeed, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("1 passed, 0 failed, 1 total"),
        "Expected passing test report, got stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn test_unhandled_spawn_error_uses_host_default() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
function bad() -> int throws string { throw "boom" }

test "passes" {
  spawn { bad() };
  baml.sys.sleep(baml.time.Duration.from_milliseconds(50n));
  assert.is_true(true)
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for failing tests, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("FAIL testing::unhandled_spawn_error"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

/// A detached task that panics with nobody awaiting it fails the run. A panic
/// is not an error, but an unobserved one reaches the same report a thrown
/// error does. The test body returns before the task has necessarily run;
/// the runner waits for background futures at exit (`--shutdown-timeout`),
/// so the report does not depend on timing.
#[test]
fn test_detached_spawn_panic_is_reported_as_unhandled_spawn_error() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
function explode() -> int {
  baml.sys.panic("boom")
}

test "passes" {
  spawn with baml.spawn.Root.new() { explode() };
  assert.is_true(true)
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for an unhandled panic, got: {:?}\nstdout: {stdout}\nstderr: {stderr}",
        output.status.code(),
    );
    assert!(
        stderr.contains("FAIL testing::unhandled_spawn_error"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(r#"baml.panics.UserPanic {message: "boom"}"#),
        "the report names the panic and its payload, stderr: {stderr}"
    );
    assert!(
        stderr.contains("1 passed, 1 failed, 2 total"),
        "the test itself passes; the unhandled panic is the failure, stderr: {stderr}"
    );
}

/// Outside the test runner the same panic is visible too: `baml run` prints
/// the entry point's result, then reports the detached task's panic on stderr
/// and exits 1.
#[test]
fn run_detached_spawn_panic_is_reported_and_fails() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"function explode() -> int {
    baml.sys.panic("boom")
}

function entry() -> string {
    spawn with baml.spawn.Root.new() { explode() };
    "entry returned"
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["run", "entry", "--project-dir", "."]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit code 1 for an unhandled panic, got: {:?}\nstdout: {stdout}\nstderr: {stderr}",
        output.status.code(),
    );
    assert!(
        stdout.contains("entry returned"),
        "the entry point's own result is still printed, stdout: {stdout}"
    );
    assert!(
        stderr.contains("unhandled spawned task failed"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains(r#"baml.panics.UserPanic {message: "boom"}"#),
        "the report names the panic and its payload, stderr: {stderr}"
    );
}

/// A selector that matches no test must NOT print a green aggregate pass
/// line: the aggregate of zero tests is a vacuous pass, but stdout that says
/// PASS when nothing ran misleads anything parsing it.
/// Regression for B-628.
#[test]
fn test_no_match_selector_does_not_print_pass() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    // A project that DOES have tests, so discovery yields a registry — the
    // empty selection has to come from the filter, not an empty project.
    create_project(
        tmp.path(),
        r#"
testset "suite" {
  test "one" { assert.is_true(true) }
  test "two" { assert.is_true(true) }
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "test",
            "--project-dir",
            ".",
            "-i",
            "totally-bogus-selector-xyz",
        ],
    );

    assert_eq!(
        output.status.code(),
        Some(0),
        "Expected exit code 0 for a no-match selector, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");
    assert!(
        !combined.contains("PASS"),
        "A no-match selector must not print a PASS line, got:\nstdout: {stdout}\nstderr: {stderr}",
    );
    assert!(
        combined.contains("no tests selected"),
        "Expected a `no tests selected` message, got:\nstdout: {stdout}\nstderr: {stderr}",
    );
}

/// `baml test` should not emit the compile file-count status pair.
#[test]
fn test_valid_project_omits_compile_file_status() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
test "passes" {
  assert.equal(1, 1)
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert!(
        output.status.success(),
        "Expected exit code 0 for valid test, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("PASS"),
        "Expected passing test output, got:\n{stdout}"
    );
    common::assert_no_compile_file_status(&String::from_utf8_lossy(&output.stderr));
}

/// BAML test log events default to INFO and remain configurable through
/// `--log` or `BAML_LOG` without changing test exit codes.
#[test]
fn test_log_sources_route_filtered_baml_logs_to_stderr_without_changing_exit_codes() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
test "logs" {
  log.debug("debug-detail");
  log.info("info-detail");
  log.warn("warn-detail");
  log.warn({"user": "ada", "attempts": [1, 2]});
  log.error("error-detail");
  assert.is_true(true)
}

test "fails" {
  log.error("failure-detail");
  assert.is_true(false)
}
"#,
    );

    let info = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "-i", "::logs"],
    );
    assert!(
        info.status.success(),
        "expected default INFO log mode to pass; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&info.stdout),
        String::from_utf8_lossy(&info.stderr),
    );
    let stdout = String::from_utf8_lossy(&info.stdout);
    let stderr = String::from_utf8_lossy(&info.stderr);
    assert!(stdout.contains("PASS"), "stdout: {stdout}");
    assert!(
        format!("{stdout}{stderr}").contains("1 passed, 0 failed, 1 total"),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    // Logs are status, so they go to stderr: stdout carries only the result.
    assert!(!stdout.contains("detail"), "stdout: {stdout}");
    assert!(stderr.contains("[INFO] info-detail"), "stderr: {stderr}");
    assert!(stderr.contains("[WARN] warn-detail"), "stderr: {stderr}");
    assert!(
        stderr.contains(r#"[WARN] {"user": "ada", "attempts": [1, 2]}"#),
        "stderr: {stderr}"
    );
    for implementation_detail in ["BamlOutboundValue", "MapValue", "ListValue", "Some("] {
        assert!(
            !stderr.contains(implementation_detail),
            "stderr leaked `{implementation_detail}`: {stderr}"
        );
    }
    assert!(stderr.contains("[ERROR] error-detail"), "stderr: {stderr}");
    assert!(!stderr.contains("debug-detail"), "stderr: {stderr}");

    let quiet = run_baml_cli(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "-i", "::logs", "--log", "OFF"],
    );
    assert!(
        quiet.status.success(),
        "expected --log OFF to pass; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&quiet.stdout),
        String::from_utf8_lossy(&quiet.stderr),
    );
    let quiet_stdout = String::from_utf8_lossy(&quiet.stdout);
    assert!(quiet_stdout.contains("PASS"), "stdout: {quiet_stdout}");
    let quiet_stderr = String::from_utf8_lossy(&quiet.stderr);
    assert!(!quiet_stderr.contains("detail"), "stderr: {quiet_stderr}");

    // Uppercase is intentional: this is the documented shell spelling and
    // guards clap's case-insensitive environment value parsing.
    let error = run_baml_cli_with_env(
        built,
        tmp.path(),
        &["test", "--project-dir", ".", "-i", "::logs"],
        &[("BAML_LOG", "ERROR")],
    );
    assert!(error.status.success(), "BAML_LOG=ERROR must pass");
    let error_stderr = String::from_utf8_lossy(&error.stderr);
    assert!(
        error_stderr.contains("[ERROR] error-detail"),
        "stderr: {error_stderr}"
    );
    for filtered in ["debug-detail", "info-detail", "warn-detail"] {
        assert!(
            !error_stderr.contains(filtered),
            "BAML_LOG=ERROR leaked `{filtered}`: {error_stderr}"
        );
    }

    let failure = run_baml_cli(
        built,
        tmp.path(),
        &[
            "test",
            "--project-dir",
            ".",
            "-i",
            "::fails",
            "--log",
            "ERROR",
        ],
    );
    assert_eq!(
        failure.status.code(),
        Some(1),
        "--log must preserve the test-failure exit code; stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&failure.stdout),
        String::from_utf8_lossy(&failure.stderr),
    );
    assert!(
        String::from_utf8_lossy(&failure.stderr).contains("[ERROR] failure-detail"),
        "stderr: {}",
        String::from_utf8_lossy(&failure.stderr),
    );
}

/// A redirected stderr stream carries a test's logs while it is still
/// running, rather than releasing them only with the final report.
#[test]
fn test_logs_flag_streams_logs_during_long_running_test() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
test "streams" {
  log.info("stream-start");
  baml.sys.sleep(baml.time.Duration.from_milliseconds(750n));
  log.info("stream-end");
  assert.is_true(true)
}
"#,
    );

    // Warm the compile cache without executing the sleeping test.
    let listed = run_baml_cli(built, tmp.path(), &["test", "--project-dir", ".", "--list"]);
    assert!(
        listed.status.success(),
        "failed to prepare streaming test: {}",
        String::from_utf8_lossy(&listed.stderr),
    );

    let home = tmp.path().join(".baml-home");
    std::fs::create_dir_all(&home).unwrap();
    let mut child = Command::new(built)
        .args(["test", "--project-dir", ".", "--log", "INFO"])
        .current_dir(tmp.path())
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        // Ignore inherited agent env (CLAUDECODE/AI_AGENT/...): it would flip
        // `--output-preset auto` to `agent` and hide progress lines.
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", &home)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn baml-cli with piped streams");

    let mut stderr = BufReader::new(child.stderr.take().expect("child stderr is piped"));
    let mut captured = String::new();
    loop {
        let mut line = String::new();
        let read = stderr.read_line(&mut line).expect("read streamed log line");
        assert_ne!(read, 0, "stderr ended before the first log: {captured}");
        captured.push_str(&line);
        if line.contains("[INFO] stream-start") {
            break;
        }
    }
    assert!(
        child.try_wait().expect("query child status").is_none(),
        "the first log was buffered until the test process exited: {captured}"
    );

    stderr
        .read_to_string(&mut captured)
        .expect("read remaining stderr");
    let output = child.wait_with_output().expect("wait for baml-cli");
    assert!(
        output.status.success(),
        "streaming test failed; stderr: {captured}\nstdout: {}",
        String::from_utf8_lossy(&output.stdout),
    );
    assert!(captured.contains("[INFO] stream-end"), "stderr: {captured}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("PASS"),
        "{output:?}"
    );
}

/// Failing `assert.equal` should surface both operand values and keep stack
/// traces user-facing (no internal `Span`/`FileId` debug structs).
#[test]
fn test_assert_equal_failure_shows_values_without_internal_span_debug() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
test "assert-equal-failure" {
  assert.equal(4611686018427387903, -4611686018427387904)
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected test failure exit code for failing assert.equal, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr
            .contains("assertion failed: left = 4611686018427387903, right = -4611686018427387904"),
        "Expected assert.equal failure message to include left/right values, got: {stderr}",
    );
    assert!(
        !stderr.contains("Span {"),
        "User-facing test output should not include internal Span debug data: {stderr}",
    );
    assert!(
        !stderr.contains("FileId("),
        "User-facing test output should not include internal FileId debug data: {stderr}",
    );
}

/// Non-assertion errors should retain their type, fields, and BAML stack
/// context instead of producing a bare `FAIL` line.
#[test]
fn test_thrown_error_prints_rendered_error_context() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
class ProviderFailure {
  message string
  status int
}

function fail_request() -> void {
  throw ProviderFailure {
    message: "provider rejected request",
    status: 429,
  }
}

test "provider-failure" {
  fail_request()
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected test failure exit code for thrown error, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("user.ProviderFailure"),
        "Expected the thrown error type in stderr, got: {stderr}",
    );
    assert!(
        stderr.contains(r#"message: "provider rejected request""#),
        "Expected the thrown error message in stderr, got: {stderr}",
    );
    assert!(
        stderr.contains("status: 429"),
        "Expected the thrown error fields in stderr, got: {stderr}",
    );
    assert!(
        stderr.contains("main.baml"),
        "Expected BAML source context in stderr, got: {stderr}",
    );
    assert!(
        !stderr.contains("Span {") && !stderr.contains("FileId("),
        "User-facing test output should not include internal source debug data: {stderr}",
    );
}

#[test]
fn test_unfiltered_testset_run_honors_pass_rate_runner() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
testset "suite" with testing.PassRate(0.6) {
  test "one" { assert.is_true(true) }
  test "two" { assert.is_true(true) }
  test "three" { assert.is_true(false) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        output.status.success(),
        "Expected unfiltered `baml test` to honor PassRate and pass, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        stdout,
        stderr,
    );
    assert!(
        combined.contains("AGGREGATE PASS [outcome=pass; 1 tolerated failure]"),
        "Expected unfiltered aggregate output to identify tolerated failures, got:\n{combined}"
    );
    assert!(combined.contains("PASS root::suite::one"), "{combined}");
    assert!(
        combined.contains("TOLERATED root::suite::three"),
        "{combined}"
    );
    assert!(
        combined.contains("aggregate passed — 2 passed, 1 tolerated failure, 3 total"),
        "Expected unfiltered aggregate summary to report tolerated leaf totals, got:\n{combined}"
    );
}

#[test]
fn test_filtered_testset_leaf_runs_under_parent_runner() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
testset "suite" with testing.PassRate(0.0) {
  test "failing leaf" { assert.is_true(false) }
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "test",
            "--project-dir",
            ".",
            "-i",
            "root::suite::failing leaf",
        ],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert!(
        output.status.success(),
        "Expected filtered leaf to run under parent PassRate and pass, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        stdout,
        stderr,
    );
    assert!(
        combined.contains("AGGREGATE PASS [outcome=pass; 1 tolerated failure]"),
        "Expected filtered leaf output to identify tolerated failures, got:\n{combined}"
    );
    assert!(
        combined.contains("TOLERATED root::suite::failing leaf"),
        "{combined}"
    );
    assert!(
        combined.contains("aggregate passed — 0 passed, 1 tolerated failure, 1 total"),
        "Expected filtered leaf output to report selected leaf totals, got:\n{combined}"
    );
}

#[test]
fn test_mixed_testset_run_keeps_tolerated_failures_out_of_failed_total() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
testset "tolerant" with testing.PassRate(0.0) {
  test "tolerated failure" { assert.is_true(false) }
}

testset "hard" {
  test "passes" { assert.is_true(true) }
  test "fails" { assert.is_true(false) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let combined = format!("{stdout}{stderr}");

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected hard failing sibling testset to fail the command, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        stdout,
        stderr,
    );
    assert!(
        combined.contains("1 passed, 1 failed, 1 tolerated failure, 3 total"),
        "Expected tolerated leaf to stay out of hard failure count, got:\n{combined}"
    );
}

#[test]
fn test_unfiltered_testset_run_reports_failed_child_name() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
testset "suite" {
  test "one" { assert.is_true(true) }
  test "two" { assert.is_true(false) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected unfiltered failing testset to fail, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        stdout,
        stderr,
    );
    assert!(
        stdout.contains("FAIL root::suite::two"),
        "Expected output to include the canonical failed child ID, got:\n{stdout}"
    );
}

#[test]
fn test_unfiltered_testset_run_fails_when_aggregate_outcome_fails() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
function AlwaysFail(children: testing.TestSetChild[]) -> testing.TestSetReport {
  let report = testing.Sequential()(children)
  testing.TestSetReport {
    outcome: "fail",
    passed: report.passed,
    failed: 0,
    total: report.total,
    failed_names: report.failed_names,
    results: report.results,
  }
}

testset "suite" with AlwaysFail {
  test "one" { assert.is_true(true) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected failing aggregate outcome to fail even with zero failed children, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
}

#[test]
fn test_fail_fast_does_not_report_skipped_leaf_as_passed() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
testset "suite" with testing.FailFast() {
  test "first fails" { assert.is_true(false) }
  test "never runs" { assert.is_true(true) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(1), "{combined}");
    assert!(
        combined.contains("FAIL root::suite::first fails"),
        "{combined}"
    );
    assert!(
        !combined.contains("PASS root::suite::never runs"),
        "{combined}"
    );
    assert!(
        combined.contains("0 passed, 1 failed, 1 total"),
        "{combined}"
    );
}

#[test]
fn test_legacy_custom_runner_does_not_invent_identity_for_skipped_leaf() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    create_project(
        tmp.path(),
        r#"
function FirstOnlyWithoutNames(children: testing.TestSetChild[]) -> testing.TestSetReport {
  let report = testing.Sequential()([children[0]])
  testing.TestSetReport {
    outcome: report.outcome,
    passed: report.passed,
    failed: report.failed,
    total: report.total,
    failed_names: report.failed_names,
    results: report.results,
  }
}

testset "suite" with FirstOnlyWithoutNames {
  test "first runs" { assert.is_true(true) }
  test "never runs" { assert.is_true(true) }
}
"#,
    );

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);
    let combined = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.status.success(), "{combined}");
    assert!(
        !combined.contains("PASS root::suite::first runs"),
        "{combined}"
    );
    assert!(
        !combined.contains("PASS root::suite::never runs"),
        "{combined}"
    );
    assert!(
        combined.contains("1 passed, 0 failed, 1 total"),
        "{combined}"
    );
}

// ============================================================================
// Tests for project-less introspection (`baml fmt` without a `baml.toml`).
// The most expensive thing an agent can do is fail fast and burn a turn, so
// these read-only commands fall back to a no-op / stdlib-only "default state"
// instead of erroring.
// ============================================================================

/// `baml fmt` with no explicit source and no discoverable project is a no-op
/// success. An explicit `--project-dir` is different: it opts into that source tree.
#[test]
fn fmt_without_from_or_project_is_noop_success() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();

    let output = run_baml_cli(built, tmp.path(), &["fmt"]);

    assert!(
        output.status.success(),
        "Expected exit 0 for `baml fmt` with no project, got: {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
}

// ============================================================================
// Tests for `baml fmt --check`: list unformatted files, never write, exit 1
// when anything would change (the `cargo fmt --check` / `ruff format --check`
// contract).
// ============================================================================

const FORMATTED_BAML: &str = "function a() -> int {\n    1\n}\n";
const UNFORMATTED_BAML: &str = "function b(  ) -> int {   2 }\n";

fn fmt_check_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    for (name, contents) in files {
        std::fs::write(src.join(name), contents).unwrap();
    }
    tmp
}

#[test]
fn fmt_check_formatted_project_succeeds() {
    let built = &common::baml_cli();
    let tmp = fmt_check_project(&[("a.baml", FORMATTED_BAML)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[test]
fn fmt_check_lists_unformatted_files_without_writing() {
    let built = &common::baml_cli();
    let tmp = fmt_check_project(&[("a.baml", FORMATTED_BAML), ("b.baml", UNFORMATTED_BAML)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check"]);

    assert_eq!(
        output.status.code(),
        Some(baml_cli::ExitCode::Failure.into()),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let listed: Vec<&str> = stdout.lines().collect();
    assert_eq!(listed.len(), 1, "stdout: {stdout}");
    assert!(listed[0].ends_with("b.baml"), "stdout: {stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains(
            "1 of 2 file(s) would be reformatted; run `baml fmt` without `--check` to fix"
        ),
        "stderr: {stderr}"
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("baml_src/b.baml")).unwrap(),
        UNFORMATTED_BAML,
    );
}

#[test]
fn fmt_check_explicit_path_only_checks_that_file() {
    let built = &common::baml_cli();
    let tmp = fmt_check_project(&[("a.baml", FORMATTED_BAML), ("b.baml", UNFORMATTED_BAML)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check", "baml_src/a.baml"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A file that can't be formatted is an error, not a formatting difference,
/// and the error exit code wins even when other files are unformatted.
#[test]
fn fmt_check_parse_error_is_error_not_unformatted() {
    let built = &common::baml_cli();
    let tmp = fmt_check_project(&[
        ("b.baml", UNFORMATTED_BAML),
        ("broken.baml", "function c( -> {\n"),
    ]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check"]);

    assert_eq!(
        output.status.code(),
        Some(baml_cli::ExitCode::Failure.into()),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("baml_src/b.baml")).unwrap(),
        UNFORMATTED_BAML,
    );
}

#[test]
fn fmt_check_conflicts_with_dry_run() {
    let built = &common::baml_cli();
    let tmp = fmt_check_project(&[("a.baml", FORMATTED_BAML)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check", "--dry-run"]);

    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("cannot be used with"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A Windows checkout has CRLF line endings; only the layout counts.
#[test]
fn fmt_check_formatted_crlf_project_succeeds() {
    let built = &common::baml_cli();
    let crlf = FORMATTED_BAML.replace('\n', "\r\n");
    let tmp = fmt_check_project(&[("a.baml", &crlf)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt", "--check"]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "");
}

#[test]
fn fmt_keeps_crlf_line_endings() {
    let built = &common::baml_cli();
    let crlf = UNFORMATTED_BAML.replace('\n', "\r\n");
    let tmp = fmt_check_project(&[("b.baml", &crlf)]);

    let output = run_baml_cli(built, tmp.path(), &["fmt"]);

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("baml_src/b.baml")).unwrap(),
        "function b() -> int {\r\n    2\r\n}\r\n",
    );
}

// ============================================================================
// Folders and namespaces
// ============================================================================

fn write_files(dir: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let path = dir.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
}

/// The same name reaches a function from `run`, `test` and `describe`, and
/// `_` folders, folders without BAML and nested packages add nothing to it.
#[test]
fn folders_are_namespaces_in_every_command() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function main() -> int { root.billing.stripe.fee() }\n",
    );
    write_files(
        tmp.path(),
        &[
            (
                "baml_src/billing/stripe/_internal/fee.baml",
                "function fee() -> int { 3 }\n\ntest \"fee\" { assert.equal(fee(), 3) }\n",
            ),
            // No BAML in it, so its name doesn't matter.
            ("baml_src/test/words.txt", "hello\n"),
            (
                "baml_src/vendored/baml.toml",
                "[package]\nname = \"vendored\"\n",
            ),
            (
                "baml_src/vendored/main.baml",
                "function main() -> int { missing() }\n",
            ),
        ],
    );
    let stdout = |args: &[&str]| {
        let output = run_baml_cli(built, tmp.path(), args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };

    assert_eq!(stdout(&["run", "main"]).trim(), "3");
    assert_eq!(stdout(&["run", "billing.stripe.fee"]).trim(), "3");
    assert!(stdout(&["describe", "root.billing.stripe.fee"]).contains("function fee"));
    let tests = stdout(&["test", "--list"]);
    assert!(tests.contains("root.billing.stripe"), "{tests}");
}

/// One error per folder, and none for the names that don't resolve only
/// because of it. A file that is run by itself has no folders.
#[test]
fn misnamed_folders_are_the_only_errors() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function main() -> int { root.my_billing.fee() + root.tools.two() }\n",
    );
    write_files(
        tmp.path(),
        &[
            (
                "baml_src/my-billing/fee.baml",
                "function fee() -> int { 3 }\nfunction twice() -> int { fee() + fee() }\n",
            ),
            (
                "baml_src/ns_tools/two.baml",
                "function two() -> int { 2 }\n",
            ),
        ],
    );

    let output = run_baml_cli(built, tmp.path(), &["check"]);
    assert!(!output.status.success());
    let errors = String::from_utf8_lossy(&output.stderr);
    assert_eq!(errors.matches("E0197").count(), 2, "{errors}");
    for message in [
        "`baml_src/my-billing/` can't be a namespace",
        "rename `baml_src/ns_tools/` to `tools/`",
    ] {
        assert!(errors.contains(message), "{errors}");
    }
    assert!(!errors.contains("E0003"), "{errors}");
    assert!(!errors.contains("unresolved"), "{errors}");

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "run",
            "--file",
            "baml_src/my-billing/fee.baml",
            "-e",
            "twice()",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "6");
}

/// A name that can't be used stops every command that builds the project, with
/// the line to write.
#[test]
fn an_unusable_package_name_says_what_to_write() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    write_files(
        tmp.path(),
        &[
            ("baml.toml", "[package]\nname = \"my-app\"\n"),
            ("baml_src/main.baml", "function main() -> int { 1 }\n"),
        ],
    );
    for command in [
        &["check"][..],
        &["run"],
        &["test"],
        &["bridge", "build"],
        &["fmt"],
    ] {
        let output = run_baml_cli(built, tmp.path(), command);
        assert!(!output.status.success(), "{command:?}");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(
            errors.contains("`my-app` can't be a package name")
                && errors.contains("\n\n    name = \"my_app\"\n"),
            "{command:?}: {errors}"
        );
    }
}

/// Only `baml_src/` is read. Without one, every command that reads the project
/// gives the same error, however the project is named.
#[test]
fn a_project_without_baml_src_says_to_create_it() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let main = ("main.baml", "function main() -> int { 1 }\n");
    write_files(
        tmp.path(),
        &[("baml.toml", "[package]\nname = \"app\"\n"), main],
    );
    let elsewhere = tempfile::tempdir().unwrap();
    write_files(elsewhere.path(), &[main]);
    let elsewhere = elsewhere.path().to_str().unwrap();

    for command in [
        &["check"][..],
        &["run"],
        &["test"],
        &["bridge", "build"],
        &["describe"],
        &["fmt"],
    ] {
        let mut with_dir = command.to_vec();
        with_dir.extend(["--project-dir", elsewhere]);
        for args in [command.to_vec(), with_dir] {
            let output = run_baml_cli(built, tmp.path(), &args);
            assert!(!output.status.success(), "{args:?}");
            let errors = String::from_utf8_lossy(&output.stderr);
            assert_eq!(
                errors.matches("has no `baml_src/` folder").count(),
                1,
                "{args:?}: {errors}"
            );
            assert!(
                errors.contains("move the `.baml` files into it"),
                "{args:?}: {errors}"
            );
        }
    }

    std::fs::create_dir(tmp.path().join("baml_src")).unwrap();
    std::fs::rename(
        tmp.path().join("main.baml"),
        tmp.path().join("baml_src/main.baml"),
    )
    .unwrap();
    write_files(
        tmp.path(),
        &[("stray.baml", "function main() -> int { 2 }\n")],
    );
    let output = run_baml_cli(built, tmp.path(), &["run", "main"]);
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1");
}

// ============================================================================
// Tests for manifest-less execution: `baml.toml` is opt-in, a `baml_src/`
// directory alone is a valid project for run/test/generate/pack.
// ============================================================================

/// `baml run --list` works on a `baml_src/`-only project (no `baml.toml`).
#[test]
fn run_list_without_baml_toml_using_baml_src_succeeds() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    // No baml.toml — just a baml_src/ directory with a function.
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["run", "--list", "--project-dir", "."]);

    assert!(
        output.status.success(),
        "Expected exit 0 for `baml run --list` on a baml_src-only project, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("greet"),
        "Expected the function list to include `greet`, got:\n{stdout}",
    );
}

/// `baml run <fn>` actually *executes* a function in a manifest-less
/// `baml_src/` project — the headline of this change, proven end-to-end
/// (not just `--list`). `answer` is pure (no LLM), so it runs hermetically.
#[test]
fn run_execute_function_without_baml_toml_succeeds() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function answer() -> int {\n  42\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["run", "answer", "--project-dir", "."]);

    assert!(
        output.status.success(),
        "Expected exit 0 executing a function on a baml_src-only project, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("42"),
        "Expected the result `42`, got:\n{stdout}"
    );
}

/// A unit return carries no information, so `baml run` prints nothing for it —
/// however the unit type is spelled (`void`, `null`, an alias, `null | null`).
/// The decision is the declared type's, not the returned value's: a type that
/// merely admits the unit value (`int?`) still prints its `null`, and so does
/// `-e`, whose synthetic main is declared `-> unknown`. JSON output always
/// prints a document.
#[test]
fn run_prints_nothing_for_a_unit_return() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        r#"
function as_void() -> void {
}

function as_null() -> null {
  null
}

function optional_null() -> int? {
  null
}

type Nothing = null

function via_alias() -> Nothing {
  null
}

function via_union() -> null | null {
  null
}

function null_tuple() -> (null,) {
  (null,)
}

function nested_null_tuple() -> ((null,), null) {
  ((null,), null)
}

function optional_null_tuple() -> (null,)? {
  null
}
"#,
    );

    let stdout_of = |args: &[&str]| {
        let output = run_baml_cli(built, tmp.path(), args);
        assert!(
            output.status.success(),
            "Expected exit 0 for `baml {}`, got: {:?}\nstdout: {}\nstderr: {}",
            args.join(" "),
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };

    assert_eq!(stdout_of(&["run", "as_void", "--project-dir", "."]), "");
    assert_eq!(stdout_of(&["run", "as_null", "--project-dir", "."]), "");
    assert_eq!(stdout_of(&["run", "via_alias", "--project-dir", "."]), "");
    assert_eq!(stdout_of(&["run", "via_union", "--project-dir", "."]), "");
    assert_eq!(
        stdout_of(&["run", "optional_null", "--project-dir", "."]),
        "null"
    );
    // Tuple identity survives even when every slot contains the unit value.
    for (target, expected) in [
        ("null_tuple", "(null,)"),
        ("nested_null_tuple", "((null,), null)"),
        ("optional_null_tuple", "null"),
    ] {
        assert_eq!(stdout_of(&["run", target, "--project-dir", "."]), expected);
    }
    assert_eq!(
        stdout_of(&["run", "-e", "as_void()", "--project-dir", "."]),
        "null"
    );
    // A statement-only expression has no value of its own: it evaluates to
    // the unit value, like any block with no final expression.
    assert_eq!(
        stdout_of(&["run", "-e", "as_void();", "--project-dir", "."]),
        "null"
    );
    // JSON output is a document a consumer parses, so it prints one even for
    // a unit return.
    for target in ["as_void", "as_null", "via_union"] {
        assert_eq!(
            stdout_of(&[
                "run",
                target,
                "--project-dir",
                ".",
                "--output-format",
                "json"
            ]),
            "null",
            "{target}"
        );
    }
}

/// Associated type projections that resolve to concrete value types must still
/// produce stdout through `baml run`. This catches a real boundary bug where the
/// VM metadata erased `(Class as Interface).Assoc` to the unit type; dispatch
/// prints nothing for a unit return, so a value-returning function silently
/// produced no output.
#[test]
fn run_prints_concrete_associated_type_projection_return() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        r#"
interface PublicIdentity {
  type Key
  key: Self.Key
}

class AccountRecord {
  public_key: string

  implements PublicIdentity {
    type Key = string
    key as public_key
  }
}

function get_public_key() -> (AccountRecord as PublicIdentity).Key {
  let account = AccountRecord { public_key: "visible-key" }
  return account.upcast<PublicIdentity<Key = string>>().key
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "run",
            "get_public_key",
            "--project-dir",
            ".",
            "--features",
            "beta",
        ],
    );

    assert!(
        output.status.success(),
        "Expected exit 0 for projected associated type return, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("visible-key"),
        "Expected projected string return to be printed, got:\n{stdout}"
    );
}

/// `baml run --list` reads VM function metadata, so concrete associated
/// projections must resolve while generic signatures stay visible for users and
/// agents instead of inheriting runtime erasure.
#[test]
fn run_list_prints_resolved_associated_projection_metadata() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        r#"
interface PublicIdentity {
  type Key
  key: Self.Key
}

class AccountRecord {
  public_key: string

  implements PublicIdentity {
    type Key = string
    key as public_key
  }
}

interface Repository {
  type Record
  function find(self) -> Self.Record throws never
}

class UserRecord {
  name: string
}

class UserRepository {
  value: UserRecord

  implements Repository {
    type Record = UserRecord

    function find(self) -> Self.Record {
      return self.value
    }
  }
}

class GenericBox<T> {
  value: T

  function get(self) -> T {
    return self.value
  }
}

interface BoxLike {
  type Item
  function get(self) -> Self.Item throws never
}

function get_public_key(account: AccountRecord) -> (AccountRecord as PublicIdentity).Key {
  return account.upcast<PublicIdentity<Key = string>>().key
}

function read_item<T extends BoxLike>(box: T) -> T.Item {
  return box.get()
}
"#,
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "--list", "--project-dir", ".", "--features", "beta"],
    );

    assert!(
        output.status.success(),
        "Expected exit 0 listing projected associated type metadata, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    for expected in [
        "get_public_key(account: AccountRecord) -> string",
        "GenericBox.get<T>(self: GenericBox<T>) -> T",
        // The projection renders fully determined — lowering resolves the
        // declaring interface, so `T.Item` prints as its canonical
        // `(T as BoxLike).Item` triple.
        "read_item<T extends BoxLike>(box: T) -> (T as BoxLike).Item",
    ] {
        assert!(
            stdout.contains(expected),
            "Expected `baml run --list` output to contain `{expected}`, got:\n{stdout}"
        );
    }
    // Interface-machinery bodies (impl-block methods, interface defaults) are
    // anonymous at runtime: they are not runnable entries, so the listing must
    // not offer them. Asserted on the bare `find(` fragment so the pin holds
    // whatever display spelling a leaked body would carry (`find` names
    // nothing else in this fixture).
    assert!(
        !stdout.contains("find("),
        "Impl-block method bodies must not be listed as runnable entries:\n{stdout}"
    );
    assert!(
        !stdout.contains("read_item(box: unknown) -> unknown"),
        "Generic associated projection signatures must not be erased in list output:\n{stdout}"
    );
    assert!(
        !stdout.contains("-> null"),
        "Projected value-returning functions must not be listed as returning unit:\n{stdout}"
    );

    let json_output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "run",
            "--list",
            "--output-format",
            "json",
            "--project-dir",
            ".",
            "--features",
            "beta",
        ],
    );
    assert!(
        json_output.status.success(),
        "Expected JSON list exit 0, got: {:?}\nstdout: {}\nstderr: {}",
        json_output.status.code(),
        String::from_utf8_lossy(&json_output.stdout),
        String::from_utf8_lossy(&json_output.stderr),
    );
    let value: serde_json::Value =
        serde_json::from_slice(&json_output.stdout).expect("parse run --list JSON output");
    let functions = value["functions"]
        .as_array()
        .expect("JSON list has functions array");
    let read_item = functions
        .iter()
        .find(|f| f["name"].as_str() == Some("read_item"))
        .expect("read_item listed in JSON");
    let generic_params: Vec<&str> = read_item["generic_params"]
        .as_array()
        .expect("read_item has generic_params")
        .iter()
        .map(|v| v.as_str().expect("generic param is string"))
        .collect();
    assert_eq!(generic_params, vec!["T extends BoxLike"]);
    assert_eq!(read_item["params"][0]["type"].as_str(), Some("T"));
    assert_eq!(
        read_item["return_type"].as_str(),
        Some("(T as BoxLike).Item")
    );

    let generic_box_get = functions
        .iter()
        .find(|f| f["name"].as_str() == Some("GenericBox.get"))
        .expect("GenericBox.get listed in JSON");
    let generic_box_params: Vec<&str> = generic_box_get["generic_params"]
        .as_array()
        .expect("GenericBox.get has generic_params")
        .iter()
        .map(|v| v.as_str().expect("generic param is string"))
        .collect();
    assert_eq!(generic_box_params, vec!["T"]);
    assert_eq!(
        generic_box_get["params"][0]["type"].as_str(),
        Some("GenericBox<T>")
    );
    assert_eq!(generic_box_get["return_type"].as_str(), Some("T"));
}

/// `baml run -e <expr>` picks up a manifest-less `baml_src/` project's
/// definitions (the `has_explicit_project` marker now accepts `baml_src/`).
#[test]
fn run_expr_without_baml_toml_picks_up_baml_src_context() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function answer() -> int {\n  42\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "-e", "answer()", "--project-dir", "."],
    );

    assert!(
        output.status.success(),
        "Expected exit 0 for `run -e` referencing a baml_src-only project fn, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("42"),
        "Expected the result `42`, got:\n{stdout}"
    );
}

/// `--file` supplies hermetic standalone context to `-e`, just as
/// `--project` supplies project context.
#[test]
fn run_expr_picks_up_standalone_file_context() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("defines_foo.baml"),
        "function foo() -> int {\n  42\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "--file", "defines_foo.baml", "-e", "foo()"],
    );

    assert!(
        output.status.success(),
        "Expected exit 0 for `run --file defines_foo.baml -e 'foo()'`, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

/// The synthetic expression source must not replace a selected standalone
/// file that happens to use the same default filename.
#[test]
fn run_expr_preserves_standalone_file_named_expr() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("__expr__.baml"),
        "function foo() -> int {\n  42\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "--file", "__expr__.baml", "-e", "foo()"],
    );

    assert!(
        output.status.success(),
        "Expected declarations from `__expr__.baml` to remain available\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

/// An explicitly selected standalone file is always compiled with the
/// expression, even when the expression does not reference its declarations.
#[test]
fn run_expr_checks_standalone_file_context() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("__expr__.baml"),
        "function broken() -> MissingType {\n  1\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "--file", "__expr__.baml", "-e", "2 + 2"],
    );

    assert!(
        !output.status.success(),
        "Expected the standalone file's error to fail expression evaluation\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("MissingType"),
        "Expected diagnostics from the standalone file, got:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

/// Project fallback must not replace a real root-level source file with the
/// synthetic expression source when their default paths collide.
#[test]
fn run_expr_preserves_project_file_named_expr() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n",
    )
    .unwrap();
    std::fs::create_dir(tmp.path().join("baml_src")).unwrap();
    std::fs::write(
        tmp.path().join("baml_src/__expr__.baml"),
        "function foo() -> int {\n  42\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "-e", "foo()", "--project-dir", "."],
    );

    assert!(
        output.status.success(),
        "Expected declarations from the project `__expr__.baml` to remain available\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

/// Diagnostics from a colliding root-level project source must also survive
/// creation of the synthetic expression source.
#[test]
fn run_expr_checks_project_file_named_expr() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"test_project\"\n",
    )
    .unwrap();
    std::fs::create_dir(tmp.path().join("baml_src")).unwrap();
    std::fs::write(
        tmp.path().join("baml_src/__expr__.baml"),
        "function broken() -> MissingType {\n  1\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "-e", "broken()", "--project-dir", "."],
    );

    assert!(
        !output.status.success(),
        "Expected the project file's error to fail expression evaluation\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("MissingType"),
        "Expected diagnostics from the project file, got:\n{}",
        String::from_utf8_lossy(&output.stderr),
    );
}

/// B-359: an expression that only needs the standard library must not compile
/// or diagnose the surrounding project. Unrelated project errors should not
/// block `-e` from being used as an interactive probe.
#[test]
fn run_expr_ignores_unrelated_project_compile_errors() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function broken() -> int {\n  Int.parse(\"1\")\n}\n",
    );

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["run", "-e", "int.parse(\"42\")", "--project-dir", "."],
    );

    assert!(
        output.status.success(),
        "Expected an independent expression to ignore unrelated project errors, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("unresolved name: Int"),
        "Unrelated project diagnostic leaked into expression evaluation:\n{stderr}"
    );
}

/// An expression is evaluated as a block of statements, whatever its first
/// tokens: text that would open a map literal after a bare `{` (a lone name,
/// a leading string, nothing at all) is still the expression's value.
#[test]
fn run_expr_is_a_block_whatever_it_starts_with() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), "function num() -> int {\n  4\n}\n");

    for (expression, printed) in [
        ("\"hello\"", "\"hello\""),
        ("\"a\" + \"b\"", "\"ab\""),
        ("true", "true"),
        ("null", "null"),
        ("let num = 5; num", "5"),
        ("", "null"),
        ("// nothing", "null"),
    ] {
        let output = run_baml_cli(
            built,
            tmp.path(),
            &["run", "-e", expression, "--project-dir", "."],
        );
        assert!(
            output.status.success(),
            "Expected `-e {expression:?}` to evaluate, got: {:?}\nstdout: {}\nstderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            printed,
            "{expression:?}"
        );
    }
}

/// An expression that ends in a value is checked as the body of a function
/// returning `unknown`, so a value typed by a `let type T = …` of the expression
/// leaves it. One that ends in a statement has no such value and returns what
/// its `return`s say, `null` when it has none.
#[test]
fn run_expr_takes_its_value_from_a_final_expression_or_its_returns() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    create_project(
        tmp.path(),
        "function make<T>() -> T[] {\n  []\n}\n\nfunction note() -> void {}\n",
    );

    for (expression, printed) in [
        ("let type T = int.type(); make<T>()", "[]"),
        ("let type T = int.type(); make<T>();", "null"),
        ("note();", "null"),
        ("return;", "null"),
        ("return 5;", "5"),
        ("if (true) { return; } note();", "null"),
    ] {
        let output = run_baml_cli(
            built,
            tmp.path(),
            &["run", "-e", expression, "--project-dir", "."],
        );
        assert!(
            output.status.success(),
            "Expected `-e {expression:?}` to evaluate, got: {:?}\nstdout: {}\nstderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            printed,
            "{expression:?}"
        );
    }
}

/// `baml test` reaches test discovery on a manifest-less `baml_src/`
/// project: a project with no test blocks reports that no tests were selected,
/// proving the loader accepted it rather than bailing on the missing manifest.
#[test]
fn test_without_baml_toml_using_baml_src_reaches_discovery() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(built, tmp.path(), &["test", "--project-dir", "."]);

    assert_eq!(
        output.status.code(),
        Some(0),
        "Expected exit code 0 on a manifest-less project, got: {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no tests selected"),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr),
    );
}

// ============================================================================
// `baml run --file` script mode + shebang execution
// ============================================================================

/// Executing an actual `#!` script through the OS kernel: the implicit
/// `main` entry point runs, and arguments passed after a `--` separator at
/// the call site (`./script.baml -- alpha …`) flow into `baml.sys.argv()`.
/// (There is no bare-shebang passthrough, so the `--` is required.)
#[cfg(unix)]
#[test]
fn run_file_script_mode_passes_args_after_separator_as_argv() {
    use std::os::unix::fs::PermissionsExt;

    let built = &common::baml_cli();
    let cli = built.display();

    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("script.baml");
    std::fs::write(
        &script,
        format!(
            "#!/usr/bin/env -S BAML_CLI_ALLOW_DIRECT=1 {cli} run --file\n\
             function main() -> string[] {{\n    baml.sys.argv()\n}}\n"
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    // The kernel turns `./script.baml -- alpha --beta gamma` into
    // `… run --file <script> -- alpha --beta gamma`.
    let output = Command::new(&script)
        .args(["--", "alpha", "--beta", "gamma"])
        .current_dir(tmp.path())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", common::shared_baml_home())
        .output()
        .expect("execute the shebang script directly");

    assert!(
        output.status.success(),
        "Expected exit 0 running a shebang script, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    // The tokens after `--` land in argv verbatim — including the `--beta`
    // flag, which is NOT consumed as a run-level option.
    for needle in ["alpha", "--beta", "gamma", "main"] {
        assert!(
            stdout.contains(needle),
            "Expected argv to contain `{needle}`, got:\n{stdout}"
        );
    }
}

/// A shebang can name a *specific* function to run, not just `main`: the
/// function name goes in the shebang before `--file`
/// (`#! … run greet --file`), and the kernel appends the script path as the
/// `--file` value. The named function runs; `main` does not.
#[cfg(unix)]
#[test]
fn shebang_can_name_a_specific_function() {
    use std::os::unix::fs::PermissionsExt;

    let built = &common::baml_cli();
    let cli = built.display();

    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("multi.baml");
    // `run greet --file` selects `greet`; the kernel appends this script's
    // path right after `--file`, so it becomes the `--file` value.
    std::fs::write(
        &script,
        format!(
            "#!/usr/bin/env -S BAML_CLI_ALLOW_DIRECT=1 {cli} run greet --file\n\
             function greet() -> string {{\n    \"greetings from the named function\"\n}}\n\
             function main() -> string {{\n    \"this is main, not greet\"\n}}\n"
        ),
    )
    .unwrap();
    let mut perms = std::fs::metadata(&script).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script, perms).unwrap();

    let output = Command::new(&script)
        .current_dir(tmp.path())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", common::shared_baml_home())
        .output()
        .expect("execute the shebang script directly");

    assert!(
        output.status.success(),
        "Expected exit 0 dispatching a named function from a shebang, got: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("greetings from the named function"),
        "Expected `greet` output, got:\n{stdout}"
    );
    assert!(
        !stdout.contains("this is main"),
        "Expected `greet` to run, not `main`, got:\n{stdout}"
    );
}

/// Generators are declared in `baml.toml`'s `[generator.<name>]` sections,
/// so a manifest-less `baml_src/`-only project has nowhere to declare one:
/// `baml generate` reports the missing-generator hint rather than producing
/// output.
#[test]
fn generate_without_baml_toml_reports_no_generators() {
    let built = &common::baml_cli();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function greet(name: string) -> string {\n  \"Hello, \" + name\n}\n",
    )
    .unwrap();

    let output = run_baml_cli(
        built,
        tmp.path(),
        &["bridge", "build", "--project-dir", "."],
    );

    assert_eq!(
        output.status.code(),
        Some(1),
        "Expected exit 1 for a manifest-less project with no generators, got: {:?}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stderr),
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("[bridge"),
        "Expected a missing-generator hint, got: {stderr}",
    );
}

// ============================================================================
// `baml test --since` / `--fail-fast`
// ============================================================================

const CHANGE_AWARE: &str = "\
function leaf(n: int) -> int {
    n + 1
}

function other(n: int) -> int {
    n
}

test \"leaf one\" {
    assert.equal(leaf(1), 2);
}

test \"leaf two\" {
    assert.equal(leaf(2), 3);
}

test \"other\" {
    assert.equal(other(1), 1);
}
";

/// Break `leaf` after committing: its tests fail, `other` still passes.
fn changed_project() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path(), CHANGE_AWARE);
    git(tmp.path(), &["init", "-q"]);
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "-qm", "base"]);
    create_project(tmp.path(), &CHANGE_AWARE.replace("n + 1", "n + 10"));
    tmp
}

#[test]
fn test_since_with_fail_fast_skips_tests_unrelated_to_the_failure() {
    let built = &common::baml_cli();
    let tmp = changed_project();
    let output = run_baml_cli(
        built,
        tmp.path(),
        &[
            "test",
            "--all",
            "--since",
            "HEAD",
            "--fail-fast",
            "--max-concurrency",
            "1",
        ],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    // Both tests of the edited function run; the unrelated one never starts.
    assert!(stdout.contains("FAIL root::leaf one"), "{stdout}");
    assert!(stdout.contains("FAIL root::leaf two"), "{stdout}");
    assert!(stdout.contains("SKIP root::other"), "{stdout}");
    assert!(stderr.contains("2 failed, 2 total, 1 skipped"), "{stderr}");
}

#[test]
fn test_all_with_since_runs_everything() {
    let built = &common::baml_cli();
    let tmp = changed_project();
    let output = run_baml_cli(built, tmp.path(), &["test", "--all", "--since", "HEAD"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(
        output.status.code(),
        Some(1),
        "stdout: {stdout}\nstderr: {stderr}"
    );
    assert!(stdout.contains("PASS root::other"), "{stdout}");
    assert!(!stdout.contains("SKIP"), "{stdout}");
}

#[test]
fn test_since_names_an_unknown_revision() {
    let built = &common::baml_cli();
    let tmp = changed_project();
    let output = run_baml_cli(built, tmp.path(), &["test", "--since", "no-such-rev"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_ne!(output.status.code(), Some(0), "{stderr}");
    assert!(
        stderr.contains("unknown revision `no-such-rev`"),
        "{stderr}"
    );
}
