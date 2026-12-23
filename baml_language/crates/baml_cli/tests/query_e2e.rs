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

fn query(project: &Path, sql: &str) -> (i32, Value) {
    let output = cli(
        project,
        &[
            "local",
            "recordings",
            "query",
            "--output-format",
            "json",
            sql,
        ],
        &[],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let json = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "{sql}: {e}\nstdout: {stdout}\nstderr: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap_or(-1), json)
}

fn leaf_calls(json: &Value) -> i64 {
    json["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row[0] == "user.Leaf")
        .map_or(0, |row| row[1].as_i64().unwrap())
}

/// Every completed invocation per function, over each ended `baml run`.
const STATS: &str =
    "SELECT function_name, SUM(invocation_count) FROM profiler GROUP BY function_name";

#[test]
fn launch_context_reaches_processes_roots_and_futures_without_nested_overrides() {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("baml_src")).unwrap();
    std::fs::write(
        project.path().join("baml_src/main.baml"),
        include_str!("../../baml_tests/baml_src/trace_context/query.baml"),
    )
    .unwrap();
    let context = r#"{"distinct_id":"launch-user","metadata":{"root":"launch","count":42,"ratio":1.5,"enabled":true}}"#;
    std::fs::write(project.path().join("context.json"), context).unwrap();
    for source in [context, "@context.json"] {
        let output = cli(
            project.path(),
            &["run", "launch_context_main", "--context", source],
            &[("BAML_TELEMETRY", "high")],
        );
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "16");
    }
    let (code, processes) = query(
        project.path(),
        "SELECT context_distinct_id, context_metadata['root'], context_metadata['count'],
          context_metadata['ratio'], context_metadata['enabled'] FROM processes
         WHERE context_distinct_id = 'launch-user'",
    );
    assert_eq!(code, 0, "{processes}");
    assert_eq!(
        processes["rows"],
        serde_json::json!([
            ["launch-user", "launch", 42, 1.5, true],
            ["launch-user", "launch", 42, 1.5, true]
        ])
    );
    let (code, spans) = query(
        project.path(),
        "SELECT context_distinct_id, COUNT(*) FROM spans
         WHERE span_name IN ('user.launch_context_leaf', 'user.query_context_leaf')
         GROUP BY context_distinct_id ORDER BY context_distinct_id",
    );
    assert_eq!(code, 0, "{spans}");
    assert_eq!(
        spans["rows"],
        serde_json::json!([["launch-user", 4], ["query-user", 4]])
    );
    // Test registration adds a startup future in each run. Count the launch
    // futures here to check that their context still reaches spawned work.
    let (code, future) = query(
        project.path(),
        "SELECT COUNT(*) FROM spans WHERE span_type = 'future'
         AND span_name <> '$init'
         AND context_distinct_id = 'launch-user' AND context_metadata['root'] = 'launch'",
    );
    assert_eq!(code, 0, "{future}");
    assert_eq!(future["rows"], serde_json::json!([[4]]));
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
fn fresh_query_processes_index_once_and_then_only_new_files() {
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir(project.path().join("baml_src")).unwrap();
    std::fs::write(project.path().join("baml_src/main.baml"), PROGRAM).unwrap();

    // Before anything ran: an empty answer, and nothing is created.
    let (code, empty) = query(project.path(), "SELECT COUNT(*) FROM spans");
    assert_eq!(code, 0);
    assert_eq!(empty["rows"], serde_json::json!([[0]]));
    assert_eq!(empty["outcome"]["source_missing"], true);
    assert!(!project.path().join(".baml/btel/query.sqlite").exists());

    for mode in ["medium", "high"] {
        let run = cli(
            project.path(),
            &["run", "main"],
            &[("BAML_TELEMETRY", mode)],
        );
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
    }
    let (code, first) = query(project.path(), STATS);
    assert_eq!(code, 0, "{first}");
    let refresh = &first["outcome"]["refresh"];
    assert_eq!(
        refresh["schema_rebuilt"], true,
        "the first query creates the index"
    );
    let files = refresh["files_decoded"].as_u64().unwrap();
    assert!(files >= 2);
    assert_eq!(leaf_calls(&first), 2 * 25);
    assert_eq!(first["outcome"]["unsealed"], false);

    // Each `baml run` is its own process, which said how it ended and which
    // sources it ran (while omitting OS argv regardless of destination).
    let (code, ended) = query(
        project.path(),
        "SELECT COUNT(*), SUM(status = 'success'), SUM(host = 'baml'),
           SUM(baml_source_code_content_id IS NOT NULL), SUM(command IS NULL)
         FROM processes",
    );
    assert_eq!(code, 0, "{ended}");
    assert_eq!(ended["rows"], serde_json::json!([[2, 2, 2, 2, 2]]));

    for _ in 0..2 {
        let (_, again) = query(project.path(), STATS);
        let refresh = &again["outcome"]["refresh"];
        assert_eq!(refresh["files_decoded"], 0, "{refresh}");
        assert_eq!(refresh["files_unchanged"].as_u64(), Some(files));
        assert_eq!(leaf_calls(&again), 2 * 25);
    }

    let run = cli(project.path(), &["run", "main"], &[]);
    assert!(run.status.success());
    let (_, grown) = query(project.path(), STATS);
    let refresh = &grown["outcome"]["refresh"];
    assert_eq!(refresh["files_unchanged"].as_u64(), Some(files));
    assert_eq!(refresh["files_applied"], refresh["files_decoded"]);
    assert_eq!(
        leaf_calls(&grown),
        3 * 25,
        "new evidence counted exactly once"
    );

    // The profiler counts timing-only and retained calls once each.
    let (code, outcomes) = query(
        project.path(),
        "SELECT SUM(invocation_count), SUM(return_count), SUM(error_count),
           SUM(panic_error_count), SUM(future_cancel_count), SUM(missing_count)
         FROM profiler WHERE function_name = 'user.Work'",
    );
    assert_eq!(code, 0);
    assert_eq!(outcomes["rows"], serde_json::json!([[81, 81, 0, 0, 0, 0]]));
    assert_eq!(outcomes["outcome"]["query"]["cas_loads"], 0);

    // Retained calls exist only for the high-mode run; values render as NULL
    // because nothing captured them, and that is not unavailability.
    let (code, calls) = query(
        project.path(),
        "SELECT span_name, output_value['x'] FROM spans WHERE span_name = 'user.Work'",
    );
    assert_eq!(code, 0);
    assert_eq!(calls["rows"].as_array().unwrap().len(), 27);
    assert_eq!(calls["outcome"]["status"], "complete");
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
