mod common;

use std::{
    path::Path,
    process::{Command, Output},
};

fn baml(dir: &Path, args: &[&str]) -> Output {
    let home = dir.join(".baml-home");
    std::fs::create_dir_all(&home).unwrap();
    Command::new(common::baml_cli())
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .env("BAML_HOME", &home)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BOUNDARY_API_KEY", "local")
        .env("DO_NOT_TRACK", "1")
        .env_remove("BAML_LOG")
        .output()
        .expect("spawn baml-cli")
}

fn project(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("baml.toml"),
        "[package]\nname = \"contract\"\n\n\
         [bridge.py]\n\
         language = \"python/pydantic\"\n\
         destination = \"generated\"\n\
         naming_convention = \"preserve-case\"\n\
         client_mode = \"async\"\n",
    )
    .unwrap();
    std::fs::create_dir(dir.path().join("baml_src")).unwrap();
    std::fs::write(dir.path().join("baml_src/main.baml"), source).unwrap();
    common::install_matching_skill(dir.path());
    dir
}

const SOURCE: &str = "@baml.bridge.Export\nfunction main() -> string {\n    \"hello\"\n}\n\n\
test \"logs\" {\n    log.info(\"noise\");\n    assert.equal(main(), \"hello\");\n}\n";

fn json(dir: &Path, args: &[&str]) -> (Output, serde_json::Value) {
    let mut argv = args.to_vec();
    argv.extend(["--output-format", "json"]);
    let output = baml(dir, &argv);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let value = serde_json::from_str(&stdout).unwrap_or_else(|error| {
        panic!(
            "`baml {}` stdout is not one JSON document: {error}\nstdout: {stdout}\nstderr: {}",
            argv.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output, value)
}

#[test]
fn json_mode_writes_exactly_one_document_for_every_result() {
    let dir = project(SOURCE);
    let dir = dir.path();
    for args in [
        &["fmt", "--check"][..],
        &["fmt", "--dry-run"],
        &["test"],
        &["test", "--list"],
        &["run", "main"],
        &["run", "--list"],
        &["describe"],
        &["describe", "main"],
        &["describe", "baml"],
        &["describe", "match"],
        &["describe", "--search", "read a file"],
        &["codequality"],
        &["codequality", "--functions"],
        &["local", "recordings", "schema"],
        &["local", "recordings", "query", "SELECT COUNT(*) FROM spans"],
        &["query", "SELECT COUNT(*) FROM spans"],
        &["telemetry"],
        &["help", "check"],
    ] {
        json(dir, args);
    }

    let scratch = tempfile::tempdir().unwrap();
    assert!(baml(scratch.path(), &["new", "created"]).status.success());
    json(
        scratch.path(),
        &["skill", "add", "--project-dir", "created"],
    );
}

#[test]
fn run_logs_stay_off_a_structured_stdout() {
    let dir = project("function main() -> string {\n    log.info(\"noise\");\n    \"hello\"\n}\n");
    let (output, value) = json(dir.path(), &["run", "main"]);
    assert_eq!(value, "hello", "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("[INFO] noise"),
        "{output:?}"
    );

    let text = baml(dir.path(), &["run", "main"]);
    assert!(
        String::from_utf8_lossy(&text.stdout).contains("[INFO] noise"),
        "{text:?}"
    );
    let typed = project(
        "function greet(name: string) -> string {\n    log.info(\"noise\");\n    \"hello \" + name\n}\n",
    );
    let output = baml(
        typed.path(),
        &[
            "run",
            "greet",
            "--",
            "--name",
            "Ada",
            "--output-format",
            "json",
        ],
    );
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {output:?}"));
    assert_eq!(value, "hello Ada", "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("[INFO] noise"),
        "{output:?}"
    );
}

#[test]
fn help_for_an_unknown_command_is_a_usage_error() {
    let dir = project(SOURCE);
    let output = baml(dir.path(), &["help", "cloud", "auth", "missing"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn json_mode_reports_failures_as_json() {
    let dir = project("test \"fails\" {\n    assert.is_true(false)\n}\n");
    let (output, report) = json(dir.path(), &["test"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(report["summary"]["failed"], 1, "{report}");
}

fn assert_silent(dir: &Path, args: &[&str]) -> Output {
    let mut last = None;
    for format in ["text", "json"] {
        let mut argv = args.to_vec();
        argv.extend(["--output-format", format]);
        let output = baml(dir, &argv);
        assert!(
            output.stdout.is_empty(),
            "`baml {}` wrote to stdout: {}",
            argv.join(" "),
            String::from_utf8_lossy(&output.stdout)
        );
        last = Some(output);
    }
    last.unwrap()
}

#[test]
fn commands_without_a_result_are_silent_in_every_format() {
    let dir = project(SOURCE);
    for args in [&["check"][..], &["fmt"], &["bridge", "build"]] {
        let output = assert_silent(dir.path(), args);
        assert!(output.status.success(), "{output:?}");
    }

    let scratch = tempfile::tempdir().unwrap();
    common::install_matching_skill(scratch.path());
    for (format, new, init) in [
        ("text", "created_text", "initialized_text"),
        ("json", "created_json", "initialized_json"),
    ] {
        for args in [["new", new], ["init", init]] {
            let output = baml(
                scratch.path(),
                &[args[0], args[1], "--output-format", format],
            );
            assert!(output.status.success(), "{args:?} as {format}: {output:?}");
            assert!(output.stdout.is_empty(), "{args:?} as {format}: {output:?}");
        }
    }
}

#[test]
fn failures_without_a_result_are_silent_in_every_format() {
    let broken = project("function main() -> Missing {\n    1\n}\n");
    let output = assert_silent(broken.path(), &["check"]);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("Missing"),
        "{output:?}"
    );

    let dir = project(SOURCE);
    for args in [
        &["describe", "no_such_symbol"][..],
        &["local", "recordings", "query", "SELECT nonsense FROM spans"],
    ] {
        let output = assert_silent(dir.path(), args);
        assert_eq!(output.status.code(), Some(1), "{args:?}: {output:?}");
    }
}

#[test]
fn jsonl_is_only_for_sequences() {
    let dir = project(SOURCE);
    let output = baml(dir.path(), &["test", "--output-format", "jsonl"]);
    assert!(output.status.success(), "{output:?}");
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    assert_eq!(lines[0]["status"], "pass", "{lines:?}");
    assert_eq!(lines.last().unwrap()["summary"]["passed"], 1, "{lines:?}");

    let output = baml(dir.path(), &["check", "--output-format", "jsonl"]);
    assert_eq!(output.status.code(), Some(2), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn exit_codes_separate_usage_from_failure() {
    let dir = project("function main() -> Missing {\n    1\n}\n");
    assert_eq!(baml(dir.path(), &["check"]).status.code(), Some(1));
    assert_eq!(
        baml(dir.path(), &["check", "--nope"]).status.code(),
        Some(2)
    );
    assert_eq!(baml(dir.path(), &["nope"]).status.code(), Some(2));
}

#[test]
fn command_level_argument_errors_are_usage_errors() {
    let dir = project("function main() -> int {\n    1\n}\n");
    for args in [
        &["run", "--file", "x.baml", "--project-dir", "."][..],
        &["run", "main", "-e", "1"],
        &["run", "-e", "1", "--list"],
        &["build", "main", "-f", "main"],
    ] {
        let output = baml(dir.path(), args);
        assert_eq!(output.status.code(), Some(2), "{args:?}: {output:?}");
    }
}

#[test]
fn test_exit_codes_are_the_common_ones() {
    let failing = project("test \"fails\" {\n    assert.is_true(false)\n}\n");
    assert_eq!(baml(failing.path(), &["test"]).status.code(), Some(1));

    let empty = project("function main() -> int {\n    1\n}\n");
    assert_eq!(baml(empty.path(), &["test"]).status.code(), Some(0));
    assert_eq!(
        baml(empty.path(), &["test", "--list"]).status.code(),
        Some(0)
    );
}
