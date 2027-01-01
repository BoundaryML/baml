//! Execute the shared BAML runtime corpus with Cargo's prebuilt CLI.
//!
//! This test belongs to `baml_cli` so `CARGO_BIN_EXE_baml-cli` selects the exact
//! binary built by the outer invocation, including its profile and features.
//! Compiler snapshots remain in `baml_tests::corpus`.

#[test]
fn baml_test() {
    run_baml_tests(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../baml_tests/baml_src"),
        "medium",
    );
}

#[test]
fn tracing_disabled() {
    run_baml_tests(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/trace_disabled"),
        "off",
    );
}

/// Provider/cloud credential env vars scrubbed before spawning the offline
/// corpus runner so a test accidentally placed outside `testset "live"` fails
/// immediately instead of silently making a paid API call.
const SCRUBBED_CREDENTIAL_ENV_VARS: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GOOGLE_API_KEY",
    "GEMINI_API_KEY",
    "AZURE_OPENAI_API_KEY",
    "AWS_ACCESS_KEY_ID",
    "AWS_SECRET_ACCESS_KEY",
    "AWS_SESSION_TOKEN",
    "VERTEX_PROJECT",
    "VERTEX_LOCATION",
    "GOOGLE_APPLICATION_CREDENTIALS",
    "BOUNDARY_API_KEY",
    "COHERE_API_KEY",
    "OPENROUTER_API_KEY",
];

fn run_baml_tests(project: &str, telemetry: &str) {
    let tmp = tempfile::tempdir().expect("tempdir for corpus home");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"));
    cmd.args(["test", "--project-dir", project])
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_TELEMETRY", telemetry)
        .env("BAML_HOME", &home);
    for var in SCRUBBED_CREDENTIAL_ENV_VARS {
        cmd.env_remove(var);
    }
    let status = cmd.status().expect("baml_cli test should not fail");
    assert!(status.success());
}
