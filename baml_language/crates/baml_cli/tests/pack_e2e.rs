// End-to-end tests for `baml pack`.
//
// Scope: the pack → embed → run pipeline, and only that. Everything the
// packaged binary does once it's running (auto-CLI parsing, output
// formatting, JSON coercion, target resolution with scripts, ...)
// shares code with `baml run` and is covered by unit tests in
// `run_command::tests` and `pack_command::tests`. Re-running those
// assertions through a subprocess would just slow the suite down.
//
// What stays e2e:
//   - The envelope actually round-trips (pack writes, host reads).
//   - The host actually dispatches and produces stdout.
//   - The target-identifier / `.baml` hermetic / `--function` paths
//     each reach a working binary.
//   - The baked-in `output-format` is honored, not ignored.
//   - `log.*` reaches stdio only when `BAML_LOG` asks, and then on stderr.
//   - `baml.sys.exit(n)` crosses the process boundary and becomes the
//     shell exit code.
//
// See `tests/common/mod.rs` for the HACK note on how binaries get
// discovered (TL;DR: we shell out to `cargo build` until artifact deps
// stabilize).

mod common;

use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
};

use common::BuiltPaths;
use sys_native::SysOpsExt as _;

// ============================================================================
// Helpers
// ============================================================================

/// Variables a packed program reads that the tests set on purpose and nowhere
/// else. CI sets `BAML_LOG` for other jobs.
const CONTROLLED_VARS: [&str; 5] = [
    "BAML_GC_GROWTH",
    "BAML_GC_MIN_GROWTH",
    "ACME_GC_GROWTH",
    "BAML_LOG",
    "ACME_LOG",
];

/// A command that does not inherit the developer's or CI's values for
/// [`CONTROLLED_VARS`], so neither `baml pack` nor a packed program sees a
/// value a test did not set.
fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut command = Command::new(program);
    for name in CONTROLLED_VARS {
        command.env_remove(name);
    }
    command
}

fn pack(built: &BuiltPaths, dir: &Path, pack_args: &[&str]) -> PathBuf {
    let out_bin = dir.join("out");
    let mut cmd = command(&built.baml_cli);
    cmd.arg("build")
        .arg("--vm")
        .arg("--project-dir")
        .arg(dir)
        .arg("-o")
        .arg(&out_bin);
    // Isolate BAML_HOME under target/tmp; see `common::shared_baml_home`.
    cmd.env("BAML_HOME", common::shared_baml_home());
    // Ignore inherited agent env (CLAUDECODE/AI_AGENT/…): it would make the
    // agent-skill check apply.
    cmd.env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1");
    for arg in pack_args {
        cmd.arg(arg);
    }
    let output = cmd.output().expect("spawn baml-cli pack");
    assert!(
        output.status.success(),
        "pack failed: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    assert!(out_bin.exists(), "packed binary not produced");
    out_bin
}

fn run(binary: &Path, args: &[&str]) -> Output {
    let mut cmd = command(binary);
    for arg in args {
        cmd.arg(arg);
    }
    cmd.output().expect("spawn packed binary")
}

fn pack_project(
    built: &BuiltPaths,
    source: &str,
    pack_args: &[&str],
) -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    common::write_project(tmp.path(), source);
    let bin = pack(built, tmp.path(), pack_args);
    (tmp, bin)
}

// ============================================================================
// Tests
// ============================================================================

/// The application has one version regardless of transport. Exercise source
/// execution (including a warm cache), a real packed host, and generated SDK
/// bytecode through the runtime that bridges use, all before package `$init`.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn package_version_reaches_source_pack_and_bridge_before_initialization() {
    let built = common::ensure_built();
    let project = tempfile::tempdir().unwrap();
    let source = format!(
        r#"
function version(key: string) -> string {{
    match (trace.current_context().metadata.get(key)) {{
        let value: string => value,
        _ => "<unset>",
    }}
}}
const initial_baml_version = version("baml.ctx.baml_version");
const initial_app_version = version("baml.ctx.app_version");
function main() -> string {{
    assert.equal(initial_baml_version, {baml_version:?});
    assert.equal(version("baml.ctx.baml_version"), initial_baml_version);
    assert.equal(version("baml.ctx.app_version"), initial_app_version);
    initial_app_version
}}
"#,
        baml_version = baml_version::CANONICAL_VERSION
    );
    common::write_project(project.path(), &source);
    let cli = |args: &[&str]| {
        command(&built.baml_cli)
            .args(args)
            .current_dir(project.path())
            .env("BAML_HOME", common::shared_baml_home())
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .env("DO_NOT_TRACK", "1")
            .env("BOUNDARY_API_KEY", "local")
            .env_remove("BAML_CONTEXT")
            .output()
            .unwrap()
    };
    for version in [
        None,
        Some("1.2.3+build.4"),
        Some("2.0.0-beta.1"),
        Some(""),
        Some(" \t "),
        Some(" 3.4.5+build.6 "),
        Some("build-canary"),
        None,
    ] {
        let setting = version
            .map(|value| format!("version = {value:?}\n"))
            .unwrap_or_default();
        std::fs::write(
            project.path().join("baml.toml"),
            format!(
                r#"[package]
name = "version_context"
{setting}
[telemetry.build.env_var_names]
BAML_TELEMETRY = "BAML_TELEMETRY"
[bridge.rust]
language = "rust"
destination = "generated"
naming_convention = "preserve-case"
"#
            ),
        )
        .unwrap();
        let expected = version
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("<unset>");
        for _ in 0..2 {
            let output = cli(&["run", "main", "--output-format", "json"]);
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                serde_json::from_slice::<String>(&output.stdout).unwrap(),
                expected
            );
        }
        let packed = cli(&["build", "--vm", "main", "--output", "app"]);
        assert!(
            packed.status.success(),
            "{}",
            String::from_utf8_lossy(&packed.stderr)
        );
        let output = command(project.path().join("app"))
            .env("BAML_HOME", project.path().join("packed-home"))
            .env("BOUNDARY_API_KEY", "local")
            .env("DO_NOT_TRACK", "1")
            .env(
                "BAML_CONTEXT",
                if expected != "<unset>" {
                    r#"{"metadata":{"baml.ctx.baml_version":"spoofed","baml.ctx.app_version":"spoofed"}}"#
                } else {
                    r#"{"metadata":{"baml.ctx.baml_version":"spoofed"}}"#
                },
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            serde_json::from_slice::<String>(&output.stdout).unwrap(),
            expected
        );

        let generated = cli(&["bridge", "build"]);
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let bytes = std::fs::read(
            project
                .path()
                .join("generated/baml_sdk/src/_inlinedbaml.bin"),
        )
        .unwrap();
        let runtime = bex_project::prepare_from_bytecode(&bytes, sys_native::SysOps::native())
            .unwrap()
            .with_artifact_telemetry(btel_settings::artifact::ArtifactTelemetry {
                recording_level: btel_settings::artifact::RecordingLevel::Off,
                ..Default::default()
            })
            .build()
            .unwrap();
        let result = runtime
            .call_function(
                "main",
                vec![],
                bex_engine::FunctionCallContextBuilder::new(bex_engine::CallId::next()).build(),
                true,
            )
            .await
            .unwrap();
        assert_eq!(
            result,
            bex_engine::BexExternalValue::String(expected.into())
        );
        runtime.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn artifact_recording_level_requires_explicit_permission_and_off_skips_auth() {
    use wiremock::{Mock, MockServer, ResponseTemplate, matchers::method};
    let built = common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    let bin = pack(built, temp.path(), &["main"]);
    let output = command(&bin)
        .env("BAML_TELEMETRY", "invalid")
        .env("BOUNDARY_API_KEY", "local")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "ambient BAML_TELEMETRY must not override the baked default: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    std::fs::write(
        temp.path().join("baml.toml"),
        r#"[package]
name = "test_app"
[telemetry.build.env_var_names]
BAML_TELEMETRY = "ACME_TELEMETRY"
"#,
    )
    .unwrap();
    let bin = pack(built, temp.path(), &["main"]);
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(401))
        .expect(0)
        .mount(&server)
        .await;
    let output = command(&bin)
        .env("BAML_TELEMETRY", "invalid")
        .env("ACME_TELEMETRY", "off")
        .env("BOUNDARY_API_KEY", "bdry_secret_test")
        .env("BOUNDARY_API_URL", server.uri())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "status: {}; stdout: {}; stderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");

    // A value that is not a level never stops the program, and records nothing.
    for level in ["false", "invalid"] {
        let output = command(&bin)
            .env("ACME_TELEMETRY", level)
            .env("BOUNDARY_API_KEY", "bdry_secret_test")
            .env("BOUNDARY_API_URL", server.uri())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{level}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn artifact_initial_failure_warning_is_customizable_and_ignore_is_silent() {
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{method, path_regex},
    };
    let built = common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    for action in ["warn", "ignore"] {
        std::fs::write(
            temp.path().join("baml.toml"),
            format!(
                r#"[package]
name = "test_app"
[telemetry.build]
on_initial_telemetry_failure = "{action}"
initial_telemetry_warning_message = "Telemetry unavailable; continuing."
"#
            ),
        )
        .unwrap();
        let bin = pack(built, temp.path(), &["main"]);
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path_regex(r"/heartbeat$"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        let output = command(&bin)
            .env("BOUNDARY_API_KEY", "bdry_secret_test")
            .env("BOUNDARY_API_URL", server.uri())
            .env("BOUNDARY_PROJECT", "acme/app")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            if action == "warn" {
                r#"warning: Telemetry unavailable; continuing.
"#
            } else {
                ""
            }
        );
    }
}

/// Pack root `main`, run it, observe its return value on stdout.
/// Validates the whole pipeline: envelope roundtrip, host dispatch,
/// output formatting, auto-CLI parameter binding — all together.
/// If this breaks, every other e2e test will too.
#[test]
fn pack_e2e_root_main() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        "function main(name: string) -> string { \"hi, \" + name }\n",
        &["main"],
    );
    let out = run(&bin, &["--name", "Ada"]);
    assert!(
        out.status.success(),
        "packed binary exited {:?}; stderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("hi, Ada"));
}

/// The packed envelope carries the root's enriched `PackageInterface`, and the
/// standalone host carries the transient runtime compiler. No source files are
/// available after packing: this is the end-to-end exit criterion for lexical
/// `Package.current()` plus alias-mounted `Package.compile`.
#[test]
fn pack_e2e_current_package_compiles_and_runs_skill() {
    let built = common::ensure_built();
    let source = r####"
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
` },
    packages = { "app": reflect.Package.current() },
  )
  let run = skill.get_function<(AgentState) -> AgentAction>("root.Run")
  run(AgentState { goal: "binary", history: [] }).summary
}
"####;
    let (_tmp, bin) = pack_project(built, source, &["main"]);
    let out = run(&bin, &[]);
    assert!(
        out.status.success(),
        "packed runtime-compile binary exited {:?}; stdout:\n{}\nstderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("packed plan: binary"),
        "unexpected packed output: {}",
        String::from_utf8_lossy(&out.stdout),
    );
}

/// `baml pack` keeps packaging progress, but should not emit the compile
/// file-count status pair reserved for `check` and `generate`.
#[test]
fn pack_e2e_omits_compile_file_status() {
    let built = common::ensure_built();
    let tmp = tempfile::tempdir().unwrap();
    common::write_project(
        tmp.path(),
        "function main() -> string { \"packed quietly\" }\n",
    );
    let out_bin = tmp.path().join("out");

    let output = command(&built.baml_cli)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        // Ignore inherited agent env (CLAUDECODE/AI_AGENT/…): it would flip
        // `--output-preset auto` to `agent` and hide progress lines.
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", common::shared_baml_home())
        .arg("build")
        .arg("--vm")
        .arg("--project-dir")
        .arg(tmp.path())
        .arg("-o")
        .arg(&out_bin)
        .arg("main")
        .output()
        .expect("spawn baml-cli pack");

    assert!(
        output.status.success(),
        "pack failed: {:?}\nstdout: {}\nstderr: {}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
    );
    common::assert_no_compile_file_status(&String::from_utf8_lossy(&output.stderr));
}

/// `--function` produces a subcommand-mode binary even with a single
/// target. The function name becomes `argv[1]` and parameter flags
/// follow it — a different dispatch path than the positional `pack
/// <target>` form, which produces a no-subcommand binary.
#[test]
fn pack_e2e_function_target() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        "function Greet(who: string) -> string { \"hello \" + who }\n",
        &["--function", "Greet"],
    );
    let out = run(&bin, &["Greet", "--who", "World"]);
    assert!(
        out.status.success(),
        "packed binary exited {:?}; stderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("hello World"));
}

/// `--file <path>` takes the hermetic-load path — a different
/// project-loading code path from the project-based pack above.
#[test]
fn pack_e2e_hermetic_baml_file() {
    let built = common::ensure_built();
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("hello.baml");
    std::fs::write(&src, "function main() -> string { \"hermetic\" }\n").unwrap();
    let out_bin = tmp.path().join("out");
    let status = command(&built.baml_cli)
        .env("BAML_HOME", common::shared_baml_home())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .arg("build")
        .arg("--vm")
        .arg("--file")
        .arg(&src)
        .arg("main")
        .arg("-o")
        .arg(&out_bin)
        .status()
        .expect("spawn baml-cli pack");
    assert!(status.success());
    let run_out = run(&out_bin, &[]);
    assert!(
        run_out.status.success(),
        "hermetic binary failed; stderr:\n{}",
        String::from_utf8_lossy(&run_out.stderr),
    );
    assert!(String::from_utf8_lossy(&run_out.stdout).contains("hermetic"));
}

/// A packed binary picks its output format at run time, like `baml run`:
/// text by default, `--output-format json` among a typed target's flags.
#[test]
fn pack_e2e_output_format_is_a_runtime_flag() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        "class Point {\n    x: int,\n}\n\nfunction main(x: int) -> Point {\n    Point { x: x }\n}\n",
        &["main"],
    );

    let text = run(&bin, &["--x", "42"]);
    assert!(text.status.success(), "{text:?}");
    let stdout = String::from_utf8(text.stdout).unwrap();
    assert!(stdout.contains("42"), "{stdout}");
    assert!(
        serde_json::from_str::<serde_json::Value>(stdout.trim()).is_err(),
        "the default is text, not JSON: {stdout}"
    );

    let json = run(&bin, &["--x", "42", "--output-format", "json"]);
    assert!(json.status.success(), "{json:?}");
    let parsed: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(parsed, serde_json::json!({"x": 42}));
}

/// A packed program's stdio is its own: its `log.*` events stay off it unless
/// `BAML_LOG` sets a level, and then they go to stderr, leaving stdout to the
/// program.
#[test]
fn pack_e2e_logs_stay_off_stdio_unless_baml_log_sets_a_level() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        "function main() -> string {\n    log.error(\"oops\");\n    log.info(\"hello\");\n    \"done\"\n}\n",
        &["main"],
    );
    let run_with = |level: Option<&str>| {
        let mut cmd = command(&bin);
        if let Some(level) = level {
            cmd.env("BAML_LOG", level);
        }
        cmd.output().expect("spawn packed binary")
    };
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();

    let silent = run_with(None);
    assert!(silent.status.success(), "{silent:?}");
    assert_eq!(text(silent.stdout).trim(), "\"done\"");
    let stderr = text(silent.stderr);
    assert!(
        !stderr.contains("oops") && !stderr.contains("hello"),
        "{stderr}"
    );

    let errors = run_with(Some("ERROR"));
    assert!(errors.status.success(), "{errors:?}");
    assert_eq!(text(errors.stdout).trim(), "\"done\"");
    let stderr = text(errors.stderr);
    assert!(stderr.contains("[ERROR] oops"), "{stderr}");
    assert!(!stderr.contains("hello"), "{stderr}");

    let info = run_with(Some("info"));
    assert!(info.status.success(), "{info:?}");
    assert_eq!(text(info.stdout).trim(), "\"done\"");
    let stderr = text(info.stderr);
    assert!(
        stderr.contains("[ERROR] oops") && stderr.contains("[INFO] hello"),
        "{stderr}"
    );

    let invalid = run_with(Some("loud"));
    assert!(!invalid.status.success(), "{invalid:?}");
    assert!(invalid.stdout.is_empty(), "{invalid:?}");
    let stderr = text(invalid.stderr);
    assert!(
        stderr.contains(
            r#"BAML_LOG must be one of off, error, warn, info, debug, trace, got "loud""#
        ),
        "{stderr}"
    );
}

/// A publisher renames the log variable as it does the GC ones: the program
/// reads only the name it carries.
#[test]
fn pack_e2e_publisher_renames_the_log_variable() {
    let built = common::ensure_built();
    let tmp = tempfile::tempdir().unwrap();
    common::write_project(
        tmp.path(),
        "function main() -> string {\n    log.info(\"hello\");\n    \"done\"\n}\n",
    );
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"pack_e2e\"\n\n[build.env_var_names]\nBAML_LOG = \"ACME_LOG\"\n",
    )
    .unwrap();
    let bin = pack(built, tmp.path(), &["main"]);
    let run_with = |vars: &[(&str, &str)]| {
        let mut cmd = command(&bin);
        // The assertions read stderr whole, so no saved Boundary login on the
        // machine may add a telemetry warning to it.
        cmd.env("BAML_TELEMETRY", "off");
        cmd.envs(vars.iter().copied());
        cmd.output().expect("spawn packed binary")
    };
    let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();

    // The standard name, even an invalid value, is someone else's variable.
    for value in ["info", "loud"] {
        let ignored = run_with(&[("BAML_LOG", value)]);
        assert!(ignored.status.success(), "{value}: {ignored:?}");
        assert_eq!(text(ignored.stdout).trim(), "\"done\"");
        assert_eq!(text(ignored.stderr), "", "{value}");
    }

    let logged = run_with(&[("ACME_LOG", "info")]);
    assert!(logged.status.success(), "{logged:?}");
    assert_eq!(text(logged.stdout).trim(), "\"done\"");
    assert!(text(logged.stderr).contains("[INFO] hello"));

    let invalid = run_with(&[("ACME_LOG", "loud")]);
    assert!(!invalid.status.success(), "{invalid:?}");
    let stderr = text(invalid.stderr);
    assert!(
        stderr.contains(
            r#"ACME_LOG must be one of off, error, warn, info, debug, trace, got "loud""#
        ),
        "{stderr}"
    );
}

/// `baml.sys.exit(n)` must cross the subprocess boundary unchanged.
/// Exercises: `baml.panics.Exit` unwind → engine detects the class →
/// `EngineError::Exit` → `DispatchResult::Exit` → `clamp_exit_code`
/// → `std::process::exit(n)` → shell observes `n`.
#[test]
fn pack_e2e_sys_exit_propagates_to_shell() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        "function main() -> never {\n  baml.sys.exit(42)\n}\n",
        &["main"],
    );
    let out = run(&bin, &[]);
    assert_eq!(out.status.code(), Some(42));
}

/// Pack a **manifest-less** `baml_src/`-only project (no `baml.toml`) and
/// run the resulting binary. Proves the whole pack pipeline works without a
/// manifest; `-o` overrides the artifact path, so the dir-name fallback in
/// `resolve_project_name` is covered separately by the unit tests.
#[test]
fn pack_e2e_manifest_less_baml_src() {
    let built = common::ensure_built();
    let tmp = tempfile::tempdir().unwrap();
    // No baml.toml — sources live under baml_src/.
    let src = tmp.path().join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(
        src.join("main.baml"),
        "function main(name: string) -> string { \"hi, \" + name }\n",
    )
    .unwrap();

    let bin = pack(built, tmp.path(), &["main"]);
    let out = run(&bin, &["--name", "Ada"]);
    assert!(
        out.status.success(),
        "manifest-less packed binary exited {:?}; stderr:\n{}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr),
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("hi, Ada"));
}

fn run_with_context(binary: &Path, args: &[&str], context: Option<&str>, stdin: &str) -> Output {
    use std::io::Write as _;
    let mut cmd = command(binary);
    cmd.args(args)
        .env_remove("BAML_CONTEXT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(context) = context {
        cmd.env("BAML_CONTEXT", context);
    }
    let mut child = cmd.spawn().expect("spawn packed binary");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

/// `BAML_CONTEXT` is the packed-binary equivalent of `baml run --context`:
/// same sources, same shape, same stdin rules, in both dispatch modes.
#[test]
fn pack_e2e_baml_context_env() {
    const CONTEXT: &str = r#"{"distinct_id":"pipe-user","metadata":{"phase":"launch"}}"#;
    let built = common::ensure_built();
    let source = include_str!("fixtures/launch_context/baml_src/main.baml");
    let (tmp, single) = pack_project(built, source, &["Check"]);
    let (_multi_tmp, multi) = pack_project(built, source, &["--function", "Check"]);
    let context_file = tmp.path().join("context.json");
    std::fs::write(&context_file, CONTEXT).unwrap();
    let at_file = format!("@{}", context_file.display());

    let succeeds = |out: &Output, expected: &str| {
        assert!(
            out.status.success(),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), expected);
    };
    for (bin, prefix) in [(&single, &[][..]), (&multi, &["Check"][..])] {
        let args = |rest: &[&'static str]| -> Vec<&'static str> {
            prefix.iter().chain(rest).copied().collect()
        };
        for context in [CONTEXT, at_file.as_str()] {
            succeeds(
                &run_with_context(bin, &args(&["--value", "x"]), Some(context), ""),
                r#""x""#,
            );
        }
        succeeds(
            &run_with_context(bin, &args(&["--value", "x"]), Some("-"), CONTEXT),
            r#""x""#,
        );
        succeeds(
            &run_with_context(
                bin,
                &args(&["--json-args", "-"]),
                Some(CONTEXT),
                r#"{"value":"json"}"#,
            ),
            r#""json""#,
        );

        // Help never reads the context, so an empty stdin is fine.
        let out = run_with_context(bin, &args(&["--help"]), Some("-"), "");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        let out = run_with_context(bin, &args(&["--json-args", "-"]), Some("-"), CONTEXT);
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("only one stdin consumer"),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );

        // Set but empty is a source, as with clap `env` flags on `baml run`.
        for context in ["[]", ""] {
            let out = run_with_context(bin, &args(&["--value", "x"]), Some(context), "");
            assert!(!out.status.success(), "{context:?}");
            assert!(out.stdout.is_empty());
            assert!(String::from_utf8_lossy(&out.stderr).contains("invalid BAML_CONTEXT"));
        }

        // Without a context the fixture's assertions fail.
        let out = run_with_context(bin, &args(&["--value", "x"]), None, "");
        assert!(!out.status.success());
        assert!(!String::from_utf8_lossy(&out.stderr).contains("BAML_CONTEXT"));
    }
}

/// A packed host launches an ordinary child with inherited streams and forwards
/// its exit status after normal runtime shutdown.
#[test]
#[cfg(unix)]
fn pack_child_preserves_streams_environment_and_status() {
    use std::{io::Write as _, process::Stdio};
    let built = common::ensure_built();
    let (tmp, bin) = pack_project(
        built,
        r#"
        function main() -> never {
            let status = baml.sys.run("sh", args = ["-c", "printf '%s:%s:%s:' $$ \"$BAML_HANDOFF\" \"${BAML_HANDOFF_REMOVE-unset}\"; cat; printf err >&2; exit 23"], env = map { "BAML_HANDOFF": "overlay", "BAML_HANDOFF_REMOVE": null });
            baml.sys.exit(status.exit_code)
        }
    "#,
        &["main"],
    );
    let mut child = command(bin)
        .env("BAML_HANDOFF_REMOVE", "inherited")
        // A saved Boundary login on the machine would add a warning to stderr;
        // isolate BAML_HOME so local recordings stay inside the test tempdir.
        .env("BAML_HOME", tmp.path().join("baml-home"))
        .env("BOUNDARY_API_KEY", "local")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    child.stdin.take().unwrap().write_all(b"input").unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(23));
    let stdout = String::from_utf8(output.stdout).unwrap();
    let (child_pid, rest) = stdout.split_once(':').unwrap();
    assert_ne!(child_pid.parse::<u32>().unwrap(), pid);
    assert_eq!(rest, "overlay:unset:input");
    assert_eq!(output.stderr, b"err");
}

#[test]
#[cfg(windows)]
fn pack_child_preserves_full_windows_exit_status() {
    let built = common::ensure_built();
    let (_tmp, bin) = pack_project(
        built,
        r#"function main() -> never { let status = baml.sys.run("cmd", args = ["/c", "exit -23"]); baml.sys.exit(status.exit_code) }"#,
        &["main"],
    );
    assert_eq!(run(&bin, &[]).status.code(), Some(-23));
}

/// Runtime shutdown drops its reaper/handles without terminating an OS child.
#[test]
#[cfg(unix)]
fn pack_child_survives_cleanup_and_runtime_shutdown() {
    let built = common::ensure_built();
    let (tmp, bin) = pack_project(
        built,
        r#"
        function main(marker: string) -> void {
            let child = baml.sys.subprocess("sh",
                args = ["-c", "sleep 5; printf completed > \"$1\"", "sh", marker],
                stdin = "ignore", stdout = "ignore", stderr = "ignore");
            child.close();
            baml.sys.collect_garbage();
        }
        "#,
        &["main"],
    );
    let marker = tmp.path().join("completed");
    let output = command(bin).arg("--marker").arg(&marker).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !marker.exists(),
        "the host must exit while its child is still running"
    );
    // The shell creates the file before `printf` writes to it, so wait for
    // the text and not for the file.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    let written = || std::fs::read_to_string(&marker).unwrap_or_default();
    while written() != "completed" && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(written(), "completed");
}

/// `[pack.gc]` and its variable names reach a real packed binary: the program
/// runs with the baked policy, reads only the variables the artifact carries
/// (a renamed one replaces the standard name), and refuses a bad value at
/// startup. `baml run` reads the standard variables and ignores `[pack.gc]`.
#[test]
fn pack_e2e_gc_settings_are_baked_and_overridable() {
    let built = common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    common::write_project(temp.path(), "function main() -> int { 7 }\n");
    let manifest = |gc: &str| {
        std::fs::write(
            temp.path().join("baml.toml"),
            format!("[package]\nname = \"test_app\"\n{gc}"),
        )
        .unwrap();
    };
    let run_with =
        |bin: &Path, env: &[(&str, &str)]| command(bin).envs(env.iter().copied()).output().unwrap();

    // A setting that cannot work fails the pack, naming the key.
    for bad in [
        "[build.gc]\ngrowth = 0.1",
        "[build.gc]\nmin_growth = \"32MB\"",
        "[build.gc]\nmin_budget = \"8MiB\"",
        "[telemetry.bridge.gc]\ngrowth = 2",
    ] {
        manifest(bad);
        let output = command(&built.baml_cli)
            .args(["build", "--vm", "--project-dir"])
            .arg(temp.path())
            .arg("-o")
            .arg(temp.path().join("bad"))
            .arg("main")
            .env("BAML_HOME", common::shared_baml_home())
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{bad} packed");
        assert!(stderr.contains(".gc"), "{bad}: {stderr}");
    }

    // `baml pack` runs no target, so the packer's own GC variables, even bad
    // ones, neither fail the pack nor reach the binary.
    manifest("");
    let packed = temp.path().join("packed_with_env");
    let output = command(&built.baml_cli)
        .args(["build", "--vm", "--project-dir"])
        .arg(temp.path())
        .arg("-o")
        .arg(&packed)
        .arg("main")
        .env("BAML_HOME", common::shared_baml_home())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_GC_GROWTH", "fast")
        .env("BAML_GC_MIN_GROWTH", "0")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "pack read the packer's GC variables: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let output = run_with(&packed, &[]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n");

    manifest(
        "[build.gc]\ngrowth = 0.5\nmin_growth = \"2MiB\"\n[build.env_var_names]\nBAML_GC_GROWTH = \"ACME_GC_GROWTH\"\n",
    );
    let bin = pack(built, temp.path(), &["main"]);
    let ok = |output: &Output, what: &str| {
        assert!(
            output.status.success(),
            "{what}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "7\n", "{what}");
    };
    ok(&run_with(&bin, &[]), "baked policy");
    ok(
        &run_with(&bin, &[("BAML_GC_GROWTH", "not a number")]),
        "the renamed standard variable is not read",
    );
    ok(
        &run_with(
            &bin,
            &[("ACME_GC_GROWTH", "8"), ("BAML_GC_MIN_GROWTH", "64MiB")],
        ),
        "valid overrides",
    );
    for (name, value) in [("ACME_GC_GROWTH", "0.1"), ("BAML_GC_MIN_GROWTH", "0")] {
        let output = run_with(&bin, &[(name, value)]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(!output.status.success(), "{name}={value} ran");
        assert!(stderr.contains(name), "{name}={value}: {stderr}");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "", "nothing ran");
    }

    // Source runs use the standard names; `[pack.gc]` does not apply there.
    let baml_run = |env: &[(&str, &str)]| {
        command(&built.baml_cli)
            .args(["run", "main"])
            .current_dir(temp.path())
            .env("BAML_HOME", common::shared_baml_home())
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .env("BOUNDARY_API_KEY", "local")
            .envs(env.iter().copied())
            .output()
            .unwrap()
    };
    for (env, what) in [
        (("ACME_GC_GROWTH", "0.1"), "baml run ignores pack names"),
        (("BAML_GC_GROWTH", "2.5"), "baml run with growth"),
    ] {
        let output = baml_run(&[env]);
        assert!(
            output.status.success(),
            "{what}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = baml_run(&[("BAML_GC_GROWTH", "fast")]);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("BAML_GC_GROWTH"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The baked policy reaches the collector of a real packed binary, through
/// the host's envelope-to-engine glue: counted as `baml.gc` telemetry spans,
/// `[pack.gc]` and the same values from the environment collect equally often,
/// and more often than the defaults.
#[test]
fn pack_e2e_gc_settings_reach_the_collector() {
    const SOURCE: &str = r#"
class Node { left: Node?, right: Node? }
function tree(depth: int) -> Node {
  if (depth <= 0) { return Node { left: null, right: null }; }
  Node { left: tree(depth - 1), right: tree(depth - 1) }
}
function count(node: Node) -> int {
  let l = node.left;
  let r = node.right;
  if (l == null || r == null) { return 1; }
  1 + count(l) + count(r)
}
function main() -> int {
  let total = 0;
  for (let i = 0; i < 400; i += 1) { total += count(tree(10)); }
  total
}
"#;
    let built = common::ensure_built();
    let temp = tempfile::tempdir().unwrap();
    let pack_with = |name: &str, gc: &str| {
        let dir = temp.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        common::write_project(&dir, SOURCE);
        std::fs::write(
            dir.join("baml.toml"),
            format!(
                "[package]\nname = \"gc_probe\"\n[telemetry.build.env_var_names]\nBAML_TELEMETRY = \"BAML_TELEMETRY\"\n{gc}"
            ),
        )
        .unwrap();
        pack(built, &dir, &["main"])
    };
    // One run in a fresh project, recording at `low`; its collections, less
    // the one at shutdown.
    let mut runs = 0;
    let mut collections = |bin: &Path, env: &[(&str, &str)]| {
        runs += 1;
        let dir = temp.path().join(format!("run{runs}"));
        std::fs::create_dir_all(dir.join("baml_src")).unwrap();
        std::fs::write(dir.join("baml.toml"), "[package]\nname = \"run\"\n").unwrap();
        let home = dir.join(".baml");
        let output = command(bin)
            .current_dir(&dir)
            .env("BAML_HOME", &home)
            .env("BAML_TELEMETRY", "low")
            .env_remove("BOUNDARY_API_KEY")
            .env_remove("BOUNDARY_PROJECT")
            .envs(env.iter().copied())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "818800\n");
        let query = command(&built.baml_cli)
            .current_dir(&dir)
            .env("BAML_HOME", &home)
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .args([
                "--color",
                "never",
                "--output-format",
                "json",
                "local",
                "recordings",
                "query",
            ])
            .arg("SELECT context_metadata FROM spans WHERE span_name = 'baml.gc'")
            .output()
            .unwrap();
        assert!(
            query.status.success(),
            "{}",
            String::from_utf8_lossy(&query.stderr)
        );
        let rows: serde_json::Value = serde_json::from_slice(&query.stdout).unwrap();
        rows["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["trigger"] != "shutdown")
            .count()
    };

    let defaults = pack_with("defaults", "");
    let baked = pack_with("baked", "[build.gc]\ngrowth = 2\nmin_growth = \"1MiB\"\n");
    let at_defaults = collections(&defaults, &[]);
    let from_manifest = collections(&baked, &[]);
    let from_env = collections(
        &defaults,
        &[("BAML_GC_GROWTH", "2"), ("BAML_GC_MIN_GROWTH", "1MiB")],
    );
    assert_eq!(
        from_manifest, from_env,
        "the same policy, baked or from the environment"
    );
    assert!(
        from_manifest > at_defaults,
        "[pack.gc] {from_manifest} vs defaults {at_defaults} collections"
    );
}

// ============================================================================
// ELF PT_LOAD page-alignment regression tests (BoundaryML/baml#5865)
// ============================================================================

const ELF_PT_LOAD: u32 = 1;
const ELF_PT_NOTE: u32 = 4;
const ELF_PT_PHDR: u32 = 6;
const ELF_EHDR_SIZE: usize = 64;
const ELF_PHENT_SIZE: usize = 56;
const ELF_SHENT_SIZE: usize = 64;

/// Build a minimal little-endian 64-bit aarch64 ELF whose `PT_LOAD` segments
/// are laid out 64 KiB apart, declare `p_align = load_align`, and whose RW
/// segment has a `.bss` tail (`p_memsz > p_filesz`) ending mid-16 KiB-page.
///
/// - `pie = true` models `aarch64-unknown-linux-gnu` (`ET_DYN`, bias 0,
///   `PT_PHDR`, minimal section table with `.shstrtab`).
/// - `pie = false` models `aarch64-unknown-linux-musl` (`ET_EXEC`, bias
///   `0x40_0000`, no `PT_PHDR`, stripped).
fn synthetic_aarch64_elf(pie: bool, load_align: u64) -> Vec<u8> {
    const ALIGN_64K: u64 = 0x1_0000;

    let base_vaddr: u64 = if pie { 0 } else { 0x40_0000 };
    let phnum: u16 = if pie { 3 } else { 2 };
    let rw_offset: u64 = 0x1800;
    let rw_vaddr: u64 = base_vaddr + ALIGN_64K + rw_offset;
    let rw_filesz: u64 = 0x400;
    // `.bss` ends mid-16 KiB-page (`base + 0x155d8` / `0x4183a0`), matching
    // baml-wrapper-0.4.0 so 4 KiB alignment collides at 16 KiB and 64 KiB.
    let rw_memsz: u64 = if pie { 0x3dd8 } else { 0x6ba0 };

    let mut buf = vec![0u8; usize::try_from(rw_offset + rw_filesz).unwrap()];
    let write_phdr = |out: &mut [u8],
                      p_type: u32,
                      p_flags: u32,
                      p_offset: u64,
                      p_vaddr: u64,
                      p_filesz: u64,
                      p_memsz: u64,
                      p_align: u64| {
        out[0..4].copy_from_slice(&p_type.to_le_bytes());
        out[4..8].copy_from_slice(&p_flags.to_le_bytes());
        out[8..16].copy_from_slice(&p_offset.to_le_bytes());
        out[16..24].copy_from_slice(&p_vaddr.to_le_bytes());
        out[24..32].copy_from_slice(&p_vaddr.to_le_bytes());
        out[32..40].copy_from_slice(&p_filesz.to_le_bytes());
        out[40..48].copy_from_slice(&p_memsz.to_le_bytes());
        out[48..56].copy_from_slice(&p_align.to_le_bytes());
    };

    let mut ph_cursor = ELF_EHDR_SIZE;
    if pie {
        let phdr_bytes = u64::from(phnum) * (ELF_PHENT_SIZE as u64);
        write_phdr(
            &mut buf[ph_cursor..ph_cursor + ELF_PHENT_SIZE],
            ELF_PT_PHDR,
            4, // PF_R
            ELF_EHDR_SIZE as u64,
            base_vaddr + (ELF_EHDR_SIZE as u64),
            phdr_bytes,
            phdr_bytes,
            8,
        );
        ph_cursor += ELF_PHENT_SIZE;
    }
    write_phdr(
        &mut buf[ph_cursor..ph_cursor + ELF_PHENT_SIZE],
        ELF_PT_LOAD,
        5, // PF_R | PF_X
        0,
        base_vaddr,
        rw_offset,
        rw_offset,
        load_align,
    );
    ph_cursor += ELF_PHENT_SIZE;
    write_phdr(
        &mut buf[ph_cursor..ph_cursor + ELF_PHENT_SIZE],
        ELF_PT_LOAD,
        6, // PF_R | PF_W
        rw_offset,
        rw_vaddr,
        rw_filesz,
        rw_memsz,
        load_align,
    );

    let (e_shoff, e_shentsize, e_shnum, e_shstrndx) = if pie {
        let shstr_off = buf.len() as u64;
        let shstrtab = b"\0.shstrtab\0";
        buf.extend_from_slice(shstrtab);
        while !buf.len().is_multiple_of(8) {
            buf.push(0);
        }
        let shoff = buf.len() as u64;
        buf.extend_from_slice(&[0u8; ELF_SHENT_SIZE]); // SHT_NULL
        let mut sh = [0u8; ELF_SHENT_SIZE];
        sh[0..4].copy_from_slice(&1u32.to_le_bytes()); // ".shstrtab"
        sh[4..8].copy_from_slice(&3u32.to_le_bytes()); // SHT_STRTAB
        sh[24..32].copy_from_slice(&shstr_off.to_le_bytes());
        sh[32..40].copy_from_slice(&(shstrtab.len() as u64).to_le_bytes());
        sh[48..56].copy_from_slice(&1u64.to_le_bytes());
        buf.extend_from_slice(&sh);
        (shoff, u16::try_from(ELF_SHENT_SIZE).unwrap(), 2u16, 1u16)
    } else {
        (0u64, 0u16, 0u16, 0u16)
    };

    buf[0..4].copy_from_slice(b"\x7fELF");
    buf[4] = 2; // ELFCLASS64
    buf[5] = 1; // ELFDATA2LSB
    buf[6] = 1; // EV_CURRENT
    buf[16..18].copy_from_slice(&(if pie { 3u16 } else { 2u16 }).to_le_bytes());
    buf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
    buf[20..24].copy_from_slice(&1u32.to_le_bytes());
    buf[24..32].copy_from_slice(&(base_vaddr + 0x1000).to_le_bytes());
    buf[32..40].copy_from_slice(&(ELF_EHDR_SIZE as u64).to_le_bytes());
    buf[40..48].copy_from_slice(&e_shoff.to_le_bytes());
    buf[52..54].copy_from_slice(&u16::try_from(ELF_EHDR_SIZE).unwrap().to_le_bytes());
    buf[54..56].copy_from_slice(&u16::try_from(ELF_PHENT_SIZE).unwrap().to_le_bytes());
    buf[56..58].copy_from_slice(&phnum.to_le_bytes());
    buf[58..60].copy_from_slice(&e_shentsize.to_le_bytes());
    buf[60..62].copy_from_slice(&e_shnum.to_le_bytes());
    buf[62..64].copy_from_slice(&e_shstrndx.to_le_bytes());
    buf
}

/// One ELF64 program header; field names mirror `Elf64_Phdr`.
#[derive(Debug, Clone, Copy)]
#[allow(clippy::struct_field_names)]
struct ElfPhdr {
    p_type: u32,
    p_offset: u64,
    p_vaddr: u64,
    p_filesz: u64,
    p_memsz: u64,
    p_align: u64,
}

/// Statically verify a packed ELF64 binary's `PT_LOAD` layout and relocated
/// program/section metadata at the file's largest `PT_LOAD` `p_align`.
/// `expect_metadata` requires the `PT_PHDR` entry and section table of a host
/// that has them to survive packing; without it they are checked if present.
fn assert_packed_elf_layout(
    bytes: &[u8],
    expected_min_align: u64,
    expect_metadata: bool,
    label: &str,
) {
    assert!(bytes.len() >= 64 && &bytes[0..4] == b"\x7fELF" && bytes[4] == 2 && bytes[5] == 1);

    let r16 = |off: usize| u16::from_le_bytes(bytes[off..off + 2].try_into().unwrap());
    let r32 = |off: usize| u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap());
    let r64 = |off: usize| u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());

    let e_phoff = usize::try_from(r64(0x20)).unwrap();
    let e_shoff = usize::try_from(r64(0x28)).unwrap();
    let e_phentsize = usize::from(r16(0x36));
    let e_phnum = usize::from(r16(0x38));
    let e_shentsize = usize::from(r16(0x3a));
    let e_shnum = usize::from(r16(0x3c));
    let e_shstrndx = usize::from(r16(0x3e));

    assert!(e_phentsize >= ELF_PHENT_SIZE && e_phoff + e_phnum * e_phentsize <= bytes.len());
    let phdrs: Vec<ElfPhdr> = (0..e_phnum)
        .map(|i| {
            let off = e_phoff + i * e_phentsize;
            ElfPhdr {
                p_type: r32(off),
                p_offset: r64(off + 8),
                p_vaddr: r64(off + 16),
                p_filesz: r64(off + 32),
                p_memsz: r64(off + 40),
                p_align: r64(off + 48),
            }
        })
        .collect();

    let loads: Vec<ElfPhdr> = phdrs
        .iter()
        .copied()
        .filter(|p| p.p_type == ELF_PT_LOAD)
        .collect();
    assert!(loads.len() >= 2, "{label}: expected at least 2 PT_LOADs");

    let max_align = loads
        .iter()
        .map(|p| p.p_align)
        .filter(|a| a.is_power_of_two())
        .max()
        .unwrap_or(0x1000)
        .max(0x1000);
    assert!(
        max_align >= expected_min_align,
        "{label}: max_align {max_align:#x}"
    );

    let mask = max_align - 1;
    let mut ranges: Vec<(usize, u64, u64, ElfPhdr)> = loads
        .iter()
        .enumerate()
        .filter_map(|(idx, seg)| {
            assert!(
                seg.p_filesz <= seg.p_memsz,
                "{label}: PT_LOAD[{idx}] filesz > memsz"
            );
            assert!(
                seg.p_offset + seg.p_filesz <= bytes.len() as u64,
                "{label}: PT_LOAD[{idx}] EOF"
            );
            if seg.p_align > 1 {
                assert!(
                    seg.p_align.is_power_of_two(),
                    "{label}: PT_LOAD[{idx}] non-pow2 align"
                );
                assert_eq!(
                    seg.p_vaddr % seg.p_align,
                    seg.p_offset % seg.p_align,
                    "{label}: PT_LOAD[{idx}] vaddr/offset congruence"
                );
            }
            (seg.p_memsz > 0).then(|| {
                (
                    idx,
                    seg.p_vaddr & !mask,
                    (seg.p_vaddr + seg.p_memsz + mask) & !mask,
                    *seg,
                )
            })
        })
        .collect();
    ranges.sort_by_key(|&(_, start, _, _)| start);
    for pair in ranges.windows(2) {
        let (ia, sa, ea, a) = pair[0];
        let (ib, sb, eb, b) = pair[1];
        assert!(
            ea <= sb,
            "{label}: PT_LOAD[{ia}] ({:#x}..{:#x} -> {sa:#x}..{ea:#x}, align={:#x}) overlaps \
             PT_LOAD[{ib}] ({:#x}..{:#x} -> {sb:#x}..{eb:#x}, align={:#x}) at page size {max_align:#x}",
            a.p_vaddr,
            a.p_vaddr + a.p_memsz,
            a.p_align,
            b.p_vaddr,
            b.p_vaddr + b.p_memsz,
            b.p_align,
        );
    }

    let first_bias = i128::from(loads[0].p_vaddr) - i128::from(loads[0].p_offset);
    let appended = loads
        .iter()
        .copied()
        .find(|s| s.p_offset == e_phoff as u64)
        .unwrap_or_else(|| panic!("{label}: no PT_LOAD starts at relocated e_phoff {e_phoff:#x}"));
    assert_eq!(
        appended.p_align, max_align,
        "{label}: appended PT_LOAD p_align"
    );
    assert_eq!(
        i128::from(appended.p_vaddr) - i128::from(appended.p_offset),
        first_bias,
        "{label}: appended PT_LOAD must preserve first_load_bias for AT_PHDR"
    );

    if expect_metadata {
        assert!(
            phdrs.iter().any(|p| p.p_type == ELF_PT_PHDR),
            "{label}: packed output dropped PT_PHDR"
        );
        assert!(
            e_shoff != 0 && e_shnum > 0,
            "{label}: packed output dropped the section table"
        );
    }
    if let Some(pt_phdr) = phdrs.iter().find(|p| p.p_type == ELF_PT_PHDR) {
        assert_eq!(
            pt_phdr.p_offset, appended.p_offset,
            "{label}: PT_PHDR offset"
        );
        assert_eq!(pt_phdr.p_vaddr, appended.p_vaddr, "{label}: PT_PHDR vaddr");
        assert_eq!(
            pt_phdr.p_filesz,
            (e_phnum * e_phentsize) as u64,
            "{label}: PT_PHDR filesz"
        );
    }

    let sui_note = phdrs
        .iter()
        .copied()
        .find(|p| {
            p.p_type == ELF_PT_NOTE
                && p.p_offset >= appended.p_offset
                && p.p_offset + p.p_filesz <= appended.p_offset + appended.p_filesz
        })
        .unwrap_or_else(|| panic!("{label}: missing PT_NOTE inside appended PT_LOAD"));
    assert_eq!(
        sui_note.p_vaddr - appended.p_vaddr,
        sui_note.p_offset - appended.p_offset,
        "{label}: PT_NOTE vaddr/offset delta"
    );
    let note_off = usize::try_from(sui_note.p_offset).unwrap();
    let note_len = usize::try_from(sui_note.p_filesz).unwrap();
    assert!(note_len >= 16 && &bytes[note_off + 12..note_off + 16] == b"SUI\0");

    if e_shoff != 0 && e_shnum > 0 {
        assert!(e_shentsize >= ELF_SHENT_SIZE);
        let shstr_hdr = e_shoff + e_shstrndx * e_shentsize;
        let shstr_off = usize::try_from(r64(shstr_hdr + 24)).unwrap();
        let shstr_len = usize::try_from(r64(shstr_hdr + 32)).unwrap();
        let shstr = &bytes[shstr_off..shstr_off + shstr_len];
        let (mut saw_phdrs, mut saw_note) = (false, false);
        for i in 0..e_shnum {
            let off = e_shoff + i * e_shentsize;
            let tail = &shstr[usize::try_from(r32(off)).unwrap()..];
            let name =
                std::str::from_utf8(&tail[..tail.iter().position(|&b| b == 0).unwrap()]).unwrap();
            if name == ".sui.phdrs" {
                saw_phdrs = true;
                assert_eq!(
                    r64(off + 16),
                    appended.p_vaddr,
                    "{label}: .sui.phdrs sh_addr"
                );
                assert_eq!(
                    r64(off + 24),
                    appended.p_offset,
                    "{label}: .sui.phdrs sh_offset"
                );
                assert_eq!(
                    r64(off + 48),
                    appended.p_align,
                    "{label}: .sui.phdrs sh_addralign"
                );
            } else if name == ".note.sui" {
                saw_note = true;
                assert_eq!(
                    r64(off + 16),
                    sui_note.p_vaddr,
                    "{label}: .note.sui sh_addr"
                );
                assert_eq!(
                    r64(off + 24),
                    sui_note.p_offset,
                    "{label}: .note.sui sh_offset"
                );
                assert_eq!(
                    r64(off + 32),
                    sui_note.p_filesz,
                    "{label}: .note.sui sh_size"
                );
            }
        }
        assert!(
            saw_phdrs && saw_note,
            "{label}: missing .sui.phdrs or .note.sui section"
        );
    }
}

/// Regression test for BoundaryML/baml#5865: `baml pack` for aarch64 Linux must
/// align its appended `PT_LOAD` segment to the host's maximum `PT_LOAD`
/// alignment, and to at least 64 KiB on aarch64 whatever the host declares,
/// rather than 4 KiB, so the read-only note segment never shares a 16 KiB or
/// 64 KiB page with the RW segment's `.bss`.
#[test]
fn pack_e2e_elf_pt_load_segments_do_not_overlap_at_max_page_size() {
    let built = common::ensure_built();
    let tmp = tempfile::tempdir().unwrap();
    common::write_project(tmp.path(), "function main() -> int { 42 }\n");

    for (label, target, pie, load_align) in [
        (
            "aarch64-gnu-pie",
            "aarch64-unknown-linux-gnu",
            true,
            0x1_0000,
        ),
        (
            "aarch64-musl-exec",
            "aarch64-unknown-linux-musl",
            false,
            0x1_0000,
        ),
        // A host that declares only 4 KiB alignment still gets a 64 KiB one.
        (
            "aarch64-gnu-pie-4k-align",
            "aarch64-unknown-linux-gnu",
            true,
            0x1000,
        ),
    ] {
        let host_path = tmp.path().join(format!("host-{label}"));
        std::fs::write(&host_path, synthetic_aarch64_elf(pie, load_align)).unwrap();
        let out_path = tmp.path().join(format!("packed-{label}"));

        let output = command(&built.baml_cli)
            .env("BAML_HOME", common::shared_baml_home())
            .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
            .args(["build", "--vm", "--project-dir"])
            .arg(tmp.path())
            .args(["--target", target, "--host-binary"])
            .arg(&host_path)
            .arg("-o")
            .arg(&out_path)
            .arg("main")
            .output()
            .expect("spawn baml-cli pack");
        assert!(
            output.status.success(),
            "{label}: pack failed: {:?}\nstdout: {}\nstderr: {}",
            output.status.code(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );

        let packed_bytes = std::fs::read(&out_path).unwrap();
        // Only the PIE fixture carries `PT_PHDR` and a section table.
        assert_packed_elf_layout(&packed_bytes, 0x1_0000, pie, label);
    }

    #[cfg(target_os = "linux")]
    {
        let native_bin = pack(built, tmp.path(), &["main"]);
        let native_bytes = std::fs::read(&native_bin).unwrap();
        assert_packed_elf_layout(&native_bytes, 0x1000, false, "native-linux");
        let out = run(&native_bin, &[]);
        assert!(
            out.status.success(),
            "native packed binary failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
    }
}
