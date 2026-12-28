//! `baml query` in fresh processes over recordings made by `baml run`.
use std::{io::Write as _, path::Path, process::Command};

use serde_json::Value;

// `Leaf` declares a span so the optimizer keeps its call: an inlined
// function has no record of its own. `Work` is kept because it recurses, and
// declares nothing, so only a high-mode run retains its calls.
const PROGRAM: &str = r"
/// baml:$trace=trace.span
function Leaf(n: int) -> int { n + 1 }
function Work(n: int) -> int {
    if (n == 0) {
        return 0;
    }
    Leaf(n - 1) + Work(n - 1)
}
function main() -> int {
    let child = spawn { Work(5) };
    Work(20) + (await child)
}
";

fn cli(project: &Path, args: &[&str], envs: &[(&str, &str)]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args(args)
        .current_dir(project)
        .env("CI", "true")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env_remove("BAML_TELEMETRY")
        .envs(envs.iter().copied())
        .output()
        .expect("run CLI")
}

/// A JSON Lines row is keyed by column name, so two columns with one name
/// cannot both be shown.
#[test]
fn jsonl_rejects_duplicate_column_names() {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("baml_src")).unwrap();
    std::fs::write(project.path().join("baml_src/main.baml"), PROGRAM).unwrap();
    let run = |format: &str| {
        cli(
            project.path(),
            &[
                "local",
                "recordings",
                "query",
                "--output-format",
                format,
                "SELECT 1 AS x, 2 AS x",
            ],
            &[],
        )
    };

    let jsonl = run("jsonl");
    assert_eq!(jsonl.status.code(), Some(1), "{jsonl:?}");
    assert!(jsonl.stdout.is_empty(), "{jsonl:?}");
    assert!(
        String::from_utf8_lossy(&jsonl.stderr).contains("column `x` appears more than once"),
        "{jsonl:?}"
    );

    // The positional formats keep both values.
    let json = run("json");
    assert_eq!(json.status.code(), Some(0), "{json:?}");
    let report: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["rows"], serde_json::json!([[1, 2]]));
}

#[test]
fn schema_invalid_sql_and_stdin() {
    let project = tempfile::tempdir().unwrap();
    let schema = cli(
        project.path(),
        &["local", "recordings", "schema", "spans"],
        &[],
    );
    assert!(schema.status.success());
    let text = String::from_utf8_lossy(&schema.stdout);
    assert!(
        text.contains("input_args") && text.contains("baml_value"),
        "{text}"
    );

    let invalid = cli(
        project.path(),
        &["local", "recordings", "query", "DELETE FROM spans"],
        &[],
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("read-only"));

    let mut child = Command::new(env!("CARGO_BIN_EXE_baml-cli"))
        .args([
            "local",
            "recordings",
            "query",
            "--output-format",
            "jsonl",
            "-",
        ])
        .current_dir(project.path())
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"SELECT COUNT(*) AS n FROM spans")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let lines: Vec<&str> = std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .collect();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert_eq!(serde_json::from_str::<Value>(lines[0]).unwrap()["n"], 0);
    assert!(serde_json::from_str::<Value>(lines[1]).unwrap()["outcome"].is_object());
}
