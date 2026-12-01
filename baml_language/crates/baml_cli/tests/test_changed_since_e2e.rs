//! `baml test --changed-since <REV>` against a real git repository.

mod common;

use std::{path::Path, process::Command};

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

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.com")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.com")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

/// A committed project with two source files.
fn create_project(dir: &Path) {
    std::fs::write(
        dir.join("baml.toml"),
        "[package]\nname = \"changed-since-e2e\"\n",
    )
    .unwrap();
    std::fs::write(dir.join(".gitignore"), ".baml-home/\n").unwrap();
    let src = dir.join("baml_src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("math.baml"), MATH).unwrap();
    std::fs::write(src.join("state.baml"), STATE).unwrap();
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);
}

fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    let home = dir.join(".baml-home");
    std::fs::create_dir_all(&home).unwrap();
    common::share_build_cache(&home);
    std::fs::write(home.join("config.toml"), "[update]\nauto_check = false\n").unwrap();
    Command::new(common::baml_cli())
        .args(args)
        .current_dir(dir)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", home)
        .output()
        .unwrap()
}

/// The test IDs `baml test --list --changed-since HEAD` prints.
fn listed(dir: &Path) -> Vec<String> {
    let output = run(dir, &["test", "--list", "--changed-since", "HEAD"]);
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

#[test]
fn a_changed_function_selects_its_tests() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    assert_eq!(names(&listed(tmp.path())), ["adds"]);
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
    let output = run(tmp.path(), &["test", "--list", "--changed-since", "HEAD~1"]);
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
    let output = run(tmp.path(), &["test", "--changed-since", "HEAD"]);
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
    // A full run writes telemetry under `.baml/`, which this project does not
    // ignore.
    let output = run(tmp.path(), &["test"]);
    assert!(output.status.success());
    assert!(tmp.path().join(".baml").exists());
    assert_eq!(listed(tmp.path()), Vec::<String>::new());
    edit(tmp.path(), "math.baml", "a + b", "b + a");
    assert_eq!(names(&listed(tmp.path())), ["adds"]);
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

#[test]
fn a_changed_manifest_runs_every_test() {
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join("baml.toml"),
        "[package]\nname = \"changed-since-e2e\"\n\n# a comment\n",
    )
    .unwrap();
    let output = run(tmp.path(), &["test", "--list", "--changed-since", "HEAD"]);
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
    let output = run(tmp.path(), &["test", "--list", "--changed-since", "HEAD"]);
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
        &["test", "--list", "--changed-since", "no-such-rev"],
    );
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("no-such-rev"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The test IDs `baml test --list --changed-since HEAD` prints, and its
/// standard error.
fn listed_with_reason(dir: &Path) -> (Vec<String>, String) {
    let output = run(dir, &["test", "--list", "--changed-since", "HEAD"]);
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
    // Without `baml_src/`, the project root is the source directory, so
    // creating it changes which files load.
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
        tmp.path().join("baml_src/uses.baml"),
        "function helper2() -> int {\n    2\n}\n\ntest \"uses\" {\n    assert.equal(helper2(), 2)\n}\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "helper"]);
    // Move `helper2` into `helper.baml` and delete `uses.baml`'s copy.
    std::fs::write(
        tmp.path().join("baml_src/helper.baml"),
        "function helper() -> int {\n    1\n}\n\nfunction helper2() -> int {\n    3\n}\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("baml_src/uses.baml"),
        "test \"uses\" {\n    assert.equal(helper2(), 2)\n}\n",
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
fn deleting_the_source_directory_runs_every_test() {
    // The project root becomes the source directory, so `.baml` files there
    // that were never sources start to load.
    let tmp = tempfile::tempdir().unwrap();
    create_project(tmp.path());
    std::fs::write(
        tmp.path().join("scratch.baml"),
        "test \"scratch\" {\n    assert.equal(1, 2)\n}\n",
    )
    .unwrap();
    git(tmp.path(), &["add", "."]);
    git(tmp.path(), &["commit", "--quiet", "-m", "scratch"]);
    std::fs::rename(
        tmp.path().join("baml_src/math.baml"),
        tmp.path().join("math.baml"),
    )
    .unwrap();
    std::fs::remove_dir_all(tmp.path().join("baml_src")).unwrap();
    let (names, stderr) = listed_with_reason(tmp.path());
    assert_eq!(names, ["adds", "multiplies", "scratch"], "{stderr}");
    assert!(stderr.contains("baml_src"), "{stderr}");
}
