//! `baml test`, which runs only the tests the changes since `--since`
//! (default `HEAD`) can affect, against a real git repository.

mod common;
use std::{path::Path, process::Command};

use common::git;

const MATH: &str = r#"
function add(a: int, b: int) -> int {
    a + b
}

function mul(a: int, b: int) -> int {
    a * b
}

test "adds" {
    assert.equal(add(1, 2), 3)
}

test "multiplies" {
    assert.equal(mul(2, 3), 6)
}
"#;

const STATE: &str = r#"
const LOG: string[] = [];

function record(entry: string) -> int {
    LOG.push(entry);
    LOG.length()
}

function count() -> int {
    LOG.length()
}

test "writes" {
    assert.is_true(record("a") > 0)
}

test "reads" {
    assert.is_true(count() >= 0)
}

test "alone" {
    assert.equal(1, 1)
}
"#;

/// A project with two source files, outside git.
fn write_project(dir: &Path) {
    std::fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"incremental_e2e\"\n",
    )
    .unwrap();
    std::fs::write(dir.join(".gitignore"), ".baml-home/\n").unwrap();
    let src = dir.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("math.baml"), MATH).unwrap();
    std::fs::write(src.join("state.baml"), STATE).unwrap();
}

/// A committed project with two source files.
fn create_project(dir: &Path) {
    write_project(dir);
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    run_env(dir, args, &[])
}

/// [`run`], with `env` set on top of the isolated environment.
fn run_env(dir: &Path, args: &[&str], env: &[(&str, &Path)]) -> std::process::Output {
    let home = dir.join(".baml-home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    common::isolate_git(&mut Command::new(common::baml_cli()))
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("CI", "1")
        .env("BAML_HOME", home)
        .envs(env.iter().copied())
        .output()
        .unwrap()
}

/// The test IDs `baml test --list --since HEAD --incremental` prints.
fn listed(dir: &Path) -> Vec<String> {
    let output = run(dir, &["test", "--list", "--since", "HEAD", "--incremental"]);
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let mut ids: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    ids.sort();
    ids
}

fn edit(dir: &Path, file: &str, from: &str, to: &str) {
    let path = dir.join("baml_src").join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains(from), "`{from}` is not in {file}");
    std::fs::write(&path, text.replacen(from, to, 1)).unwrap();
}

fn names(ids: &[String]) -> Vec<String> {
    let mut names: Vec<String> = ids
        .iter()
        .map(|id| {
            let name = id.rsplit("::").next().unwrap_or(id);
            name.split_whitespace().next().unwrap_or(name).to_string()
        })
        .collect();
    names.sort();
    names
}

#[test]
fn no_change_selects_no_tests() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    assert_eq!(listed(tmp.path()), Vec::<String>::new());
}

/// A git hook for another repository exports `GIT_DIR` and `GIT_INDEX_FILE`;
/// the comparison still reads the project's own repository.
#[test]
fn another_repositorys_git_environment_is_ignored() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    let other = tempfile::tempdir().unwrap();
    git(other.path(), &["init", "--quiet"]);
    let git_dir = other.path().join(".git");
    let index = git_dir.join("index");
    let output = run_env(
        tmp.path(),
        &["test", "--list", "--since", "HEAD", "--incremental"],
        &[("GIT_DIR", &git_dir), ("GIT_INDEX_FILE", &index)],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let ids: Vec<String> = stdout
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    assert_eq!(names(&ids), ["adds"]);
    assert!(!index.exists(), "the other repository's index was written");
}

#[test]
fn a_changed_function_selects_its_tests() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    assert_eq!(names(&listed(tmp.path())), ["adds"]);
}

#[test]
fn repeated_registrations_keep_the_priority_of_their_declaration() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let base = r#"
testset "many" {
    for (let i in [1, 2, 3]) {
        test "case" { assert.is_true(i > 0) }
    }
    test "case" { assert.equal(4, 4) }
}
"#;
    std::fs::write(tmp.path().join("baml_src/repeated.baml"), base).unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "repeated tests"]);
    edit(tmp.path(), "repeated.baml", "equal(4, 4)", "equal(5, 5)");
    for list in [false, true] {
        // `--all --since HEAD` ranks every registration without pruning.
        let mut all_args = vec![
            "test",
            "--all",
            "--since",
            "HEAD",
            "--output-format",
            "jsonl",
        ];
        if list {
            all_args.push("--list");
        }
        let all_output = run(tmp.path(), &all_args);
        assert!(all_output.status.success(), "{all_output:?}");
        let all_report: std::collections::HashMap<String, f64> =
            String::from_utf8_lossy(&all_output.stdout)
                .lines()
                .map(|line| {
                    serde_json::from_str::<serde_json::Value>(line).expect("JSON report line")
                })
                .filter_map(|line| {
                    Some((line["id"].as_str()?.to_owned(), line["priority"].as_f64()?))
                })
                .collect();
        assert!(all_report["root::many::case#4"] > 0.99, "{all_report:?}");
        for name in ["case", "case#2", "case#3"] {
            assert!(
                all_report[&format!("root::many::{name}")] < 1e-12,
                "{all_report:?}"
            );
        }

        // Default `--since HEAD` prunes the 3 unchanged loop iterations while
        // keeping `case#4` with its disambiguated name and priority.
        let mut args = vec!["test", "--since", "HEAD", "--output-format", "jsonl"];
        if list {
            args.push("--list");
        }
        let output = run(tmp.path(), &args);
        assert!(output.status.success(), "{output:?}");
        let report: std::collections::HashMap<String, f64> =
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .map(|line| {
                    serde_json::from_str::<serde_json::Value>(line).expect("JSON report line")
                })
                .filter_map(|line| {
                    Some((line["id"].as_str()?.to_owned(), line["priority"].as_f64()?))
                })
                .collect();
        assert_eq!(report.len(), 1, "{report:?}");
        assert!(report["root::many::case#4"] > 0.99, "{report:?}");
    }
}

#[test]
fn a_duplicate_testset_name_keeps_its_declaration_priority() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let source = r#"
test "fails first" { assert.equal(1, 1) }
testset "sui" + "te" {
    test "unchanged" { assert.equal(1, 1) }
}
testset "suite" {
    test "also high priority" { assert.equal(2, 2) }
}
"#;
    std::fs::write(tmp.path().join("baml_src/duplicate.baml"), source).unwrap();
    git(tmp.path(), &["add", "."]);
    git(
        tmp.path(),
        &["commit", "--quiet", "-m", "duplicate testsets"],
    );
    edit(
        tmp.path(),
        "duplicate.baml",
        "equal(1, 1) }\ntestset",
        "equal(1, 0) }\ntestset",
    );
    edit(tmp.path(), "duplicate.baml", "equal(2, 2)", "equal(3, 3)");
    let output = run(
        tmp.path(),
        &[
            "test",
            "--since",
            "HEAD",
            "--fail-fast=tiered",
            "--max-concurrency",
            "1",
            "--output-format",
            "jsonl",
        ],
    );
    assert!(!output.status.success(), "{output:?}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let target = stdout
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("JSON report line"))
        .find(|line| line["id"] == "root::suite#2::also high priority")
        .unwrap_or_else(|| panic!("missing test report in {output:?}"));
    assert_eq!(target["status"], "pass", "{target:?}");
    assert!(target["priority"].as_f64().unwrap() > 0.99, "{target:?}");
}

#[test]
fn a_comment_selects_no_tests() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a + b", "a + b // the sum");
    assert_eq!(listed(tmp.path()), Vec::<String>::new());
}

#[test]
fn committed_staged_and_untracked_changes_all_count() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    // Committed after the base.
    edit(tmp.path(), "math.baml", "a * b", "b * a");
    git(tmp.path(), &["commit", "--quiet", "-am", "mul"]);
    // Staged.
    edit(
        tmp.path(),
        "state.baml",
        "assert.equal(1, 1)",
        "assert.equal(2, 2)",
    );
    git(tmp.path(), &["add", "."]);
    // Untracked.
    std::fs::write(
        tmp.path().join("baml_src/extra.baml"),
        "test \"extra\" {\n    assert.equal(3, 3)\n}\n",
    )
    .unwrap();
    let output = run(
        tmp.path(),
        &["test", "--list", "--since", "HEAD~1", "--incremental"],
    );
    assert!(output.status.success());
    let ids: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    assert_eq!(names(&ids), ["alone", "extra", "multiplies"]);
}

#[test]
fn shared_mutable_state_selects_the_readers_too() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(
        tmp.path(),
        "state.baml",
        "LOG.push(entry);",
        "LOG.push(entry);\n    LOG.push(entry);",
    );
    assert_eq!(names(&listed(tmp.path())), ["reads", "writes"]);
}

#[test]
fn the_selected_tests_run_and_the_others_do_not() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a * b", "b * a");
    let output = run(tmp.path(), &["test", "--since", "HEAD", "--incremental"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("multiplies"), "stdout:\n{stdout}");
    for other in ["adds", "writes", "reads", "alone"] {
        assert!(!stdout.contains(other), "`{other}` ran:\n{stdout}");
    }
    assert!(stderr.contains("1 of 5"), "stderr:\n{stderr}");
}

#[test]
fn the_cli_state_directory_is_not_a_change() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    // The project doesn't gitignore CLI state. Seed it independently of
    // whether telemetry is enabled for the test process.
    let state = tmp.path().join(".baml/btel");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("query.sqlite"), []).unwrap();
    assert_eq!(listed(tmp.path()), Vec::<String>::new());
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    assert_eq!(names(&listed(tmp.path())), ["adds"]);
}

#[test]
fn a_changed_tracked_input_in_the_cli_state_directory_runs_all_tests() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let input = tmp.path().join(".baml/fixture.json");
    std::fs::create_dir_all(input.parent().unwrap()).unwrap();
    std::fs::write(&input, "1").unwrap();
    assert_eq!(listed(tmp.path()).len(), 5, "new untracked input");
    git(tmp.path(), &["add", ".baml/fixture.json"]);
    git(tmp.path(), &["commit", "--quiet", "-m", "track input"]);
    std::fs::write(&input, "2").unwrap();
    assert_eq!(listed(tmp.path()).len(), 5);
}

#[test]
fn a_line_ending_change_in_a_tracked_input_runs_all_tests() {
    for (attributes, checkout, changed) in [
        ("text eol=lf", "fixture\n", "fixture\r\n"),
        ("text eol=crlf", "fixture\r\n", "fixture\n"),
        ("crlf", "fixture\n", "fixture\r\n"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        create_project(tmp.path());
        git(tmp.path(), &["config", "core.autocrlf", "false"]);
        git(tmp.path(), &["config", "core.eol", "lf"]);
        let input = tmp.path().join("fixture.txt");
        std::fs::write(
            tmp.path().join(".gitattributes"),
            format!("fixture.txt {attributes}\n"),
        )
        .unwrap();
        std::fs::write(&input, checkout).unwrap();
        git(tmp.path(), &["add", ".gitattributes", "fixture.txt"]);
        git(
            tmp.path(),
            &["commit", "--quiet", "-m", "track normalized input"],
        );
        assert!(listed(tmp.path()).is_empty(), "{attributes}");
        std::fs::write(&input, changed).unwrap();
        assert_eq!(listed(tmp.path()).len(), 5, "{attributes}");
    }
}

#[test]
fn changed_ancestor_attributes_run_all_tests_for_a_nested_project() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path();
    let project = repo.join("parent/project");
    std::fs::create_dir_all(&project).unwrap();
    write_project(&project);
    let input = project.join("fixture.txt");
    let attrs = repo.join("parent/.gitattributes");
    std::fs::write(&input, "fixture\n").unwrap();
    std::fs::write(&attrs, "project/fixture.txt -text\n").unwrap();
    git(repo, &["init", "--quiet", "--initial-branch=main"]);
    git(repo, &["add", "."]);
    git(repo, &["commit", "--quiet", "-m", "LF checkout"]);
    assert!(listed(&project).is_empty());

    std::fs::write(&attrs, "project/fixture.txt text eol=crlf\n").unwrap();
    std::fs::write(&input, "fixture\r\n").unwrap();
    let (selected, stderr) = list_with(&project, &["--since", "HEAD", "--incremental"]);
    assert_eq!(selected.len(), 5);
    assert!(stderr.contains("parent/.gitattributes"), "{stderr}");

    git(repo, &["add", "parent/.gitattributes"]);
    git(repo, &["commit", "--quiet", "-m", "CRLF checkout"]);
    assert!(listed(&project).is_empty());
}

#[test]
fn a_test_that_reads_the_environment_runs_with_no_change() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join("baml_src/env.baml"),
        r#"
test "environment" {
    assert.is_true((baml.env.get("CHANGED_SINCE_E2E") ?? "") == "")
}
"#,
    )
    .unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "env"]);
    assert_eq!(names(&listed(tmp.path())), ["environment"]);
}

/// `create_project` with `[test.incremental]` set to `facts` and a test that
/// reads an environment variable, committed.
fn create_project_vouching(dir: &Path, facts: &str) {
    create_project(dir);
    std::fs::write(
        dir.join("baml.toml"),
        format!("[package]\nname = \"incremental_e2e\"\n\n[test.incremental]\n{facts}"),
    )
    .unwrap();
    std::fs::write(
        dir.join("baml_src/env.baml"),
        r#"
test "environment" {
    assert.is_true((baml.env.get("CHANGED_SINCE_E2E") ?? "") == "")
}
"#,
    )
    .unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "vouch"]);
}

#[test]
fn vouched_facts_narrow_the_selection() {
    let tmp = tempfile::tempdir().unwrap();
    create_project_vouching(
        tmp.path(),
        "assume_isolated_globals = true\nignore_effects = [\"Env\"]\n",
    );
    assert_eq!(listed(tmp.path()), Vec::<String>::new());
    edit(
        tmp.path(),
        "state.baml",
        "LOG.push(entry);",
        "LOG.push(entry);\n    LOG.push(entry);",
    );
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, ["writes"]);
    assert!(
        stderr.contains("assuming isolated globals; ignoring Env"),
        "stderr:\n{stderr}"
    );
}

#[test]
fn an_unknown_effect_name_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    create_project_vouching(tmp.path(), "ignore_effects = [\"Clocks\"]\n");
    let output = run(
        tmp.path(),
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "stderr:\n{stderr}");
    assert!(
        stderr.contains("[test.incremental].ignore_effects")
            && stderr.contains("`Clocks` is not an effect"),
        "stderr:\n{stderr}"
    );
}

#[test]
fn a_changed_manifest_runs_every_test() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"incremental_e2e\"\n\n# a comment\n",
    )
    .unwrap();
    let output = run(
        tmp.path(),
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    assert!(output.status.success());
    let ids: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    assert_eq!(ids.len(), 5, "{ids:?}");
    assert!(String::from_utf8_lossy(&output.stderr).contains("baml.toml"));
}

#[test]
fn a_base_that_does_not_compile_runs_every_test() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a + b", "a + undefined_name");
    git(tmp.path(), &["commit", "--quiet", "-am", "broken"]);
    edit(tmp.path(), "math.baml", "a + undefined_name", "a + b");
    let output = run(
        tmp.path(),
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    assert!(output.status.success());
    let ids = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("::"))
        .count();
    assert_eq!(ids, 5);
}

#[test]
fn an_unknown_revision_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let output = run(
        tmp.path(),
        &["test", "--list", "--since", "no-such-rev", "--incremental"],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no-such-rev"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn an_unreadable_index_runs_the_full_registry() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join(".git/index"), b"invalid").unwrap();
    let output = run(tmp.path(), &["test", "--since", "HEAD", "--incremental"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains("could not compare"), "{stderr}");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for name in ["adds", "multiplies", "writes", "reads", "alone"] {
        assert!(stdout.contains(name), "{stdout}");
    }
}

/// The test names a `baml test --list` with `args` prints, and its standard
/// error.
fn list_with(dir: &Path, args: &[&str]) -> (Vec<String>, String) {
    let output = run(dir, &[&["test", "--list"], args].concat());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    let ids: Vec<String> = stdout
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    (names(&ids), stderr)
}

#[test]
fn a_bare_run_narrows_to_the_changes_since_head() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a * b", "b * a");
    let output = run(tmp.path(), &["test"]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "stdout:\n{stdout}\nstderr:\n{stderr}"
    );
    assert!(stdout.contains("multiplies"), "stdout:\n{stdout}");
    assert!(!stdout.contains("adds"), "stdout:\n{stdout}");
    assert!(
        stderr.contains("Selected 1 of 5 test declarations") && stderr.contains("--all"),
        "stderr:\n{stderr}"
    );
    // `--incremental` is still accepted, and is the default.
    assert_eq!(list_with(tmp.path(), &["--incremental"]).0, ["multiplies"]);
}

#[test]
fn all_runs_every_test_and_still_excludes() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let (names, stderr) = list_with(tmp.path(), &["--all", "-x", "alone"]);
    assert_eq!(names, ["adds", "multiplies", "reads", "writes"], "{stderr}");
    assert!(!stderr.contains("test declarations"), "{stderr}");
}

#[test]
fn a_named_test_runs_even_when_unaffected() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    assert_eq!(list_with(tmp.path(), &["-i", "alone"]).0, ["alone"]);
}

#[test]
fn outside_git_every_test_runs() {
    let tmp = tempfile::tempdir().unwrap();
    write_project(tmp.path());
    let (names, stderr) = list_with(tmp.path(), &[]);
    assert_eq!(names, EVERY_TEST, "{stderr}");
}

#[test]
fn all_fails_fast_only_when_asked() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    // `adds` registers first; one at a time, a fail-fast run skips the rest.
    edit(tmp.path(), "math.baml", "add(1, 2), 3", "add(1, 2), 4");
    let output = |args: &[&str]| {
        let output = run(
            tmp.path(),
            &[&["test", "--max-concurrency", "1"], args].concat(),
        );
        assert!(!output.status.success());
        format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        )
    };
    let full = output(&["--all"]);
    assert!(
        full.contains("5 total") && !full.contains("skipped"),
        "{full}"
    );
    let fast = output(&["--all", "--fail-fast=immediate"]);
    assert!(fast.contains("skipped"), "{fast}");
}

#[test]
fn many_tests_selected_for_their_effects_warn() {
    let tmp = tempfile::tempdir().unwrap();
    create_project_vouching(tmp.path(), "");
    let (names, stderr) = list_with(tmp.path(), &[]);
    assert_eq!(names, ["environment"], "{stderr}");
    assert!(
        stderr.contains("were selected only because they have effects")
            && stderr.contains("Env: 1")
            && stderr.contains("`ignore_effects`"),
        "{stderr}"
    );
    let tmp = tempfile::tempdir().unwrap();
    create_project_vouching(tmp.path(), "ignore_effects = [\"Env\"]\n");
    let (names, stderr) = list_with(tmp.path(), &[]);
    assert!(names.is_empty(), "{stderr}");
    assert!(!stderr.contains("selected only because"), "{stderr}");
}

/// The test IDs `baml test --list --since HEAD --incremental` prints, and its
/// standard error.
fn listed_with_reason(dir: &Path) -> (Vec<String>, String) {
    let output = run(dir, &["test", "--list", "--since", "HEAD", "--incremental"]);
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{stderr}",
        String::from_utf8_lossy(&output.stdout)
    );
    let ids: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| line.trim().to_string())
        .collect();
    (names(&ids), stderr)
}

const EVERY_TEST: [&str; 5] = ["adds", "alone", "multiplies", "reads", "writes"];

#[test]
fn a_skip_worktree_source_is_compared_on_disk() {
    // Git does not report edits to a file marked skip-worktree; the loaded
    // bytes are compared with the revision's instead.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    git(
        tmp.path(),
        &["update-index", "--skip-worktree", "baml_src/math.baml"],
    );
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    assert_eq!(listed_with_reason(tmp.path()).0, ["adds"]);
}

#[test]
fn an_assume_unchanged_file_runs_every_test() {
    // Git hides edits to it, and it is not a source the analysis can compare.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join("fixture.json"), "{}\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "fixture"]);
    git(
        tmp.path(),
        &["update-index", "--assume-unchanged", "fixture.json"],
    );
    std::fs::write(tmp.path().join("fixture.json"), "{\"a\": 1}\n").unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("assume-unchanged"), "{stderr}");
}

#[test]
fn an_assume_unchanged_baml_file_the_project_does_not_load_runs_every_test() {
    // A `.baml` fixture outside `baml_src/` is not a source, so nothing
    // compares its bytes, and a test can read it.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join("fixture.baml"), "// v1\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "fixture"]);
    git(
        tmp.path(),
        &["update-index", "--assume-unchanged", "fixture.baml"],
    );
    std::fs::write(tmp.path().join("fixture.baml"), "// v2\n").unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("assume-unchanged"), "{stderr}");
}

#[test]
fn deleting_a_baml_file_the_project_does_not_load_runs_every_test() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join("fixture.baml"), "// v1\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "fixture"]);
    std::fs::remove_file(tmp.path().join("fixture.baml")).unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("fixture.baml"), "{stderr}");
}

#[test]
fn deleting_a_file_of_a_package_inside_the_project_runs_every_test() {
    // Not a source of the project around it, but a test can read it.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    let inner = tmp.path().join("baml_src/inner");
    std::fs::create_dir(&inner).unwrap();
    std::fs::write(inner.join("baml.toml"), "[package]\nname = \"inner\"\n").unwrap();
    std::fs::write(inner.join("fixture.baml"), "// v1\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "inner"]);
    std::fs::remove_file(inner.join("fixture.baml")).unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("inner/fixture.baml"), "{stderr}");
}

#[test]
fn a_folder_that_becomes_a_package_runs_every_test() {
    // The project stops loading the folder's files, which did not change.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::create_dir(tmp.path().join("baml_src/inner")).unwrap();
    git(
        tmp.path(),
        &["mv", "baml_src/state.baml", "baml_src/inner/state.baml"],
    );
    git(tmp.path(), &["commit", "--quiet", "-m", "inner"]);
    std::fs::write(
        tmp.path().join("baml_src/inner/baml.toml"),
        "[package]\nname = \"inner\"\n",
    )
    .unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, ["adds", "multiplies"], "{stderr}");
    assert!(stderr.contains("inner/baml.toml"), "{stderr}");
}

#[test]
fn a_file_with_a_content_filter_runs_every_test() {
    // `ident` and `filter` make git compare converted content, so an edit
    // can go unreported.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join("notes.txt"), "$Id$\n").unwrap();
    std::fs::write(tmp.path().join(".gitattributes"), "notes.txt ident\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "ident"]);
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("ident"), "{stderr}");
}

#[test]
fn a_new_source_directory_runs_every_test() {
    // At the revision the project had nothing to load.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    for file in ["math.baml", "state.baml"] {
        git(tmp.path(), &["mv", &format!("baml_src/{file}"), file]);
    }
    git(tmp.path(), &["commit", "--quiet", "-m", "flat"]);
    std::fs::create_dir_all(tmp.path().join("baml_src")).unwrap();
    std::fs::write(tmp.path().join("baml_src/math.baml"), MATH).unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, ["adds", "multiplies"], "{stderr}");
    assert!(stderr.contains("baml_src"), "{stderr}");
}

#[test]
fn a_deleted_source_selects_nothing_else() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    git(tmp.path(), &["config", "core.autocrlf", "input"]);
    std::fs::remove_file(tmp.path().join("baml_src/state.baml")).unwrap();
    assert_eq!(listed_with_reason(tmp.path()).0, Vec::<String>::new());
}

#[test]
fn a_deleted_source_that_others_used_selects_them() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join("baml_src/helper.baml"),
        "function helper() -> int {\n    1\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("baml_src/helper2.baml"),
        "function helper2() -> int {\n    2\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("baml_src/uses.baml"),
        "test \"uses\" {\n    assert.equal(helper2(), 2)\n}\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "helper"]);
    // Delete `helper2.baml` and move a changed `helper2` into `helper.baml`;
    // `uses.baml` is untouched, so only the deleted source explains it.
    std::fs::remove_file(tmp.path().join("baml_src/helper2.baml")).unwrap();
    std::fs::write(
        tmp.path().join("baml_src/helper.baml"),
        "function helper() -> int {\n    1\n}\n\nfunction helper2() -> int {\n    3\n}\n",
    )
    .unwrap();
    assert_eq!(listed_with_reason(tmp.path()).0, ["uses"]);
}

#[test]
fn a_source_git_ignores_but_the_loader_reads_runs_every_test() {
    // `.ignore` re-includes a file `.gitignore` excludes: the loader reads
    // it, git does not report it, so git cannot say what it was at the
    // revision.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join(".gitignore"),
        ".baml-home/\nbaml_src/local.baml\n",
    )
    .unwrap();
    std::fs::write(tmp.path().join(".ignore"), "!baml_src/local.baml\n").unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "ignore rules"]);
    std::fs::write(
        tmp.path().join("baml_src/local.baml"),
        "test \"local\" {\n    assert.equal(1, 1)\n}\n",
    )
    .unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    let mut every: Vec<&str> = EVERY_TEST.to_vec();
    every.push("local");
    every.sort_unstable();
    assert_eq!(names, every, "{stderr}");
    assert!(stderr.contains("local.baml"), "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_source_reached_through_a_symlink_to_an_ignored_directory_runs_every_test() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(tmp.path().join(".gitignore"), ".baml-home/\ngenerated/\n").unwrap();
    std::fs::create_dir_all(tmp.path().join("generated")).unwrap();
    std::os::unix::fs::symlink("../generated", tmp.path().join("baml_src/gen")).unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "link"]);
    std::fs::write(
        tmp.path().join("generated/gen.baml"),
        "test \"generated\" {\n    assert.equal(1, 1)\n}\n",
    )
    .unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    let mut every: Vec<&str> = EVERY_TEST.to_vec();
    every.push("generated");
    every.sort_unstable();
    assert_eq!(names, every, "{stderr}");
}

#[test]
fn a_submodule_runs_every_test() {
    // Git does not report untracked files inside a submodule.
    let tmp = tempfile::tempdir().unwrap();
    let library = tempfile::tempdir().unwrap();
    std::fs::write(library.path().join("README.md"), "library\n").unwrap();
    git(
        library.path(),
        &["init", "--quiet", "--initial-branch=main"],
    );
    git(library.path(), &["add", "."]);
    git(library.path(), &["commit", "--quiet", "-m", "library"]);
    create_project(tmp.path());
    git(
        tmp.path(),
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "--quiet",
            library.path().to_str().unwrap(),
            "baml_src/vendor",
        ],
    );
    git(tmp.path(), &["commit", "--quiet", "-m", "submodule"]);
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, EVERY_TEST, "{stderr}");
    assert!(stderr.contains("submodule"), "{stderr}");
}

#[test]
fn list_why_explains_selection_and_ranks_blockers_in_text_and_json() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("baml.toml"), "[package]\nname = \"why_e2e\"\n").unwrap();
    std::fs::write(dir.join(".gitignore"), ".baml-home/\n.baml/\n").unwrap();
    std::fs::create_dir_all(dir.join("baml_src")).unwrap();
    std::fs::write(
        dir.join("baml_src/main.baml"),
        r#"
function pure_add(a: int, b: int) -> int { a + b }

test "reads env 1" {
    let _ = baml.env.get("FOO");
    assert.is_true(true)
}

test "reads env 2" {
    let _ = baml.env.get("BAR");
    assert.is_true(true)
}

test "pure math" {
    assert.equal(pure_add(1, 2), 3)
}
"#,
    )
    .unwrap();
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);

    let output = run(dir, &["test", "--list", "--why", "--since", "HEAD"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("root::reads env 1"), "{stdout}");
    assert!(stdout.contains("root::reads env 2"), "{stdout}");
    assert!(!stdout.contains("root::pure math"), "{stdout}");
    assert!(
        stdout.contains("Why tests were selected since `HEAD`:"),
        "{stdout}"
    );
    assert!(stdout.contains("Pruning blockers:"), "{stdout}");
    assert!(stdout.contains("[effect] Env"), "{stdout}");

    // JSON output carries structured `why` entries when `--why` is passed.
    let json_out = run(
        dir,
        &[
            "test",
            "--list",
            "--why",
            "--since",
            "HEAD",
            "--output-format",
            "json",
        ],
    );
    assert!(json_out.status.success());
    let json: serde_json::Value = serde_json::from_slice(&json_out.stdout).unwrap();
    let blockers = json["why"][0]["blockers"].as_array().unwrap();
    assert_eq!(blockers[0]["kind"], "effect");
    assert_eq!(blockers[0]["name"], "Env");
    assert_eq!(blockers[0]["tests"], 2);
}

#[test]
fn nested_testset_pruning_runs_only_affected_leaf_in_vm_and_native() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("baml.toml"), "[package]\nname = \"nested_e2e\"\n").unwrap();
    std::fs::write(dir.join(".gitignore"), ".baml-home/\n.baml/\n").unwrap();
    std::fs::create_dir_all(dir.join("baml_src")).unwrap();
    std::fs::write(
        dir.join("baml_src/main.baml"),
        r#"
function f1() -> int { 1 }
function f2() -> int { 2 }

testset "outer" {
    testset "mid_a" {
        test "a1" { assert.equal(f1(), 1) }
        test "a2" { assert.equal(f2(), 2) }
    }
    testset "mid_b" {
        for (let x in [10, 20]) {
            test "dyn" { assert.is_true(x > 0) }
        }
    }
}
"#,
    )
    .unwrap();
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);

    // Edit f1 -> only `root::outer::mid_a::a1` should run (in both VM and --native).
    edit(
        dir,
        "main.baml",
        "function f1() -> int { 1 }",
        "function f1() -> int { 1 + 0 }",
    );

    for extra in [&[][..], &["--native"][..]] {
        let mut args = vec!["test", "--since", "HEAD", "--output-format", "json"];
        args.extend_from_slice(extra);
        let output = run(dir, &args);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "args={args:?}\nstderr:\n{stderr}");
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let ids: Vec<&str> = json["tests"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        assert_eq!(ids, vec!["root::outer::mid_a::a1"], "args={args:?}\n{json}");
    }

    // Now edit f2 as well -> native cache key must include `nested_only` and run both a1 and a2.
    edit(
        dir,
        "main.baml",
        "function f2() -> int { 2 }",
        "function f2() -> int { 2 + 0 }",
    );
    let output = run(
        dir,
        &[
            "test",
            "--native",
            "--since",
            "HEAD",
            "--output-format",
            "json",
        ],
    );
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let mut ids: Vec<&str> = json["tests"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["id"].as_str())
        .collect();
    ids.sort_unstable();
    assert_eq!(
        ids,
        vec!["root::outer::mid_a::a1", "root::outer::mid_a::a2"],
        "{json}"
    );
}
