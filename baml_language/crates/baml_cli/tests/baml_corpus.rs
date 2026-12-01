//! Execute the shared BAML runtime corpus with Cargo's prebuilt CLI.
//!
//! This test belongs to `baml_cli` so `CARGO_BIN_EXE_baml-cli` selects the exact
//! binary built by the outer invocation, including its profile and features.
//! Compiler snapshots remain in `baml_tests::corpus`.

/// Execute `baml test`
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

fn run_baml_tests(project: &str, telemetry: &str) {
    // Isolate the CLI's home per run so tests stay out of the user's real home.
    let tmp = tempfile::tempdir().expect("tempdir for corpus home");
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args(["test", "--project-dir", project])
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("BAML_TELEMETRY", telemetry)
        .env("BAML_HOME", &home)
        .status()
        .expect("baml_cli test should not fail");
    assert!(status.success());
}
