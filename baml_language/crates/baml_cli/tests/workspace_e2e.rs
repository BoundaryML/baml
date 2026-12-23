//! The commands that act on several packages, in a workspace on disk.

mod common;
#[path = "common/native.rs"]
#[expect(dead_code, reason = "only native workspace test needs this")]
mod native;
use std::{path::Path, process::Command};

use common::git;

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// `apps/desk` uses `packages/auth`, under another name that the workspace
/// shares; `packages/search` uses nothing.
fn create_workspace(dir: &Path) {
    write(
        dir,
        "baml.workspace.toml",
        "[dependencies]\nidentity = { path = \"packages/auth\" }\n",
    );
    write(
        dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n\n[dependencies]\nidentity = { workspace = true }\n",
    );
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "function main() -> string {\n    identity.oauth.greet(\"ada\")\n}\n\n\
         test \"same\" {\n    assert.equal(main(), \"hi ada\")\n}\n",
    );
    write(
        dir,
        "packages/auth/baml.toml",
        "[package]\nname = \"auth\"\n\n[test]\ndefault = \"quick\"\n\n\
         [test.profiles.quick]\nargs = [\"-x\", \"slow\"]\n\n\
         [test.profiles.ci]\nargs = [\"-i\", \"slow\"]\n",
    );
    write(
        dir,
        "packages/auth/baml_src/oauth/greet.baml",
        "function greet(name: string) -> string {\n    \"hi \" + name\n}\n\n\
         test \"same\" {\n    assert.is_true(true)\n}\n\n\
         test \"slow\" {\n    assert.is_true(true)\n}\n",
    );
    write(
        dir,
        "packages/search/baml.toml",
        "[package]\nname = \"search\"\n",
    );
    write(
        dir,
        "packages/search/baml_src/index.baml",
        "function find() -> int {\n    1\n}\n\ntest \"same\" {\n    assert.equal(find(), 1)\n}\n",
    );
    write(dir, "docs/notes.md", "");
}

/// Runs in `from`, a folder of the workspace at `dir`: exit code, stdout and
/// stderr.
fn run(dir: &Path, from: &str, args: &[&str]) -> (i32, String, String) {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join("config.toml"),
        "[update]\nauto_check = false\n",
    )
    .unwrap();
    let output = common::isolate_git(&mut Command::new(common::baml_cli()))
        .args(args)
        .current_dir(dir.join(from))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
        .env("BAML_HOME", home.path())
        .output()
        .unwrap();
    (
        output.status.code().unwrap(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

/// The tests `baml test --list` prints, as `package id`.
fn listed(dir: &Path, from: &str, args: &[&str]) -> Vec<String> {
    let mut command = vec!["test", "--list"];
    command.extend(args);
    let (code, stdout, stderr) = run(dir, from, &command);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    let mut tests: Vec<String> = stdout
        .lines()
        .filter(|line| line.contains("::"))
        .map(|line| {
            let mut words = line.split_whitespace();
            format!("{} {}", words.next().unwrap(), words.next().unwrap())
        })
        .collect();
    tests.sort();
    tests
}

#[test]
fn test_runs_the_packages_it_is_pointed_at() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let all = [
        "auth root.oauth::same",
        "desk root::same",
        "search root::same",
    ];
    assert_eq!(listed(dir, "", &[]), all);
    assert_eq!(listed(dir, "docs", &[]), all);
    assert_eq!(listed(dir, "packages/auth/baml_src", &["--workspace"]), all);
    assert_eq!(listed(dir, "packages/auth/baml_src/oauth", &[]), all[..1]);
    assert_eq!(listed(dir, "packages/auth", &["-p", "search"]), all[2..]);
    assert_eq!(listed(dir, "", &["-p", "desk", "-p", "search"]), all[1..]);

    let (code, stdout, stderr) = run(dir, "", &["test"]);
    assert_eq!(code, 0, "{stdout}\n{stderr}");
    for name in all {
        assert!(stdout.contains(&format!("PASS {name}")), "{stdout}");
    }
    assert!(stderr.contains("3 passed, 0 failed, 3 total"), "{stderr}");
}

#[test]
fn a_profile_applies_where_it_exists() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    // `auth` has `ci`; the others run as they do without a profile.
    assert_eq!(
        listed(dir, "", &["--profile", "ci"]),
        [
            "auth root.oauth::slow",
            "desk root::same",
            "search root::same"
        ]
    );
    // `desk` has none at all, and `auth` falls back to its default.
    write(
        dir,
        "packages/search/baml.toml",
        "[package]\nname = \"search\"\n\n[test.profiles.night]\nargs = [\"-x\", \"same\"]\n",
    );
    assert_eq!(
        listed(dir, "", &["--profile", "night"]),
        ["auth root.oauth::same", "desk root::same"]
    );
    let (code, _, stderr) = run(dir, "", &["test", "--profile", "nope"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("[test.profiles.nope]"), "{stderr}");
}

#[test]
fn json_results_name_the_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let (code, stdout, stderr) = run(
        dir,
        "",
        &[
            "test",
            "-p",
            "desk",
            "-p",
            "search",
            "--output-format",
            "json",
        ],
    );
    assert_eq!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    let names: Vec<&str> = report["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|test| test["package"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["desk", "search"]);
}

#[test]
fn a_failure_in_one_package_fails_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "packages/search/baml_src/index.baml",
        "test \"same\" {\n    assert.equal(1, 2)\n}\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["test"]);
    assert_ne!(code, 0);
    assert!(stdout.contains("FAIL search root::same"), "{stdout}");
    assert!(stderr.contains("2 passed, 1 failed, 3 total"), "{stderr}");
}

#[test]
fn since_covers_the_packages_a_package_uses() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    // Add an unrelated test in `desk` that does not call `identity`.
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "function main() -> string {\n    identity.oauth.greet(\"ada\")\n}\n\n\
         test \"same\" {\n    assert.equal(main(), \"hi ada\")\n}\n\n\
         test \"local only\" {\n    assert.equal(1 + 1, 2)\n}\n",
    );
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);
    let since = ["--since", "HEAD", "--incremental"];
    // With no changes, cross-package analysis prunes every test in `desk`.
    assert!(listed(dir, "", &since).is_empty());

    // Editing `packages/auth` selects ONLY the test in `desk` that calls
    // `identity.oauth.greet`, leaving `desk root::local only` pruned!
    write(
        dir,
        "packages/auth/baml_src/oauth/greet.baml",
        "function greet(name: string) -> string {\n    \"hello \" + name\n}\n\n\
         test \"same\" {\n    assert.is_true(true)\n}\n\n\
         test \"slow\" {\n    assert.is_true(true)\n}\n",
    );
    assert_eq!(listed(dir, "", &since), ["desk root::same"]);
}

#[test]
fn run_acts_on_one_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    for (from, args) in [
        ("", &["run", "main", "-p", "desk"][..]),
        ("packages/auth", &["run", "main", "-p", "desk"]),
        ("apps/desk", &["run", "main"]),
    ] {
        let (code, stdout, stderr) = run(dir, from, args);
        assert_eq!((code, stdout.trim()), (0, "\"hi ada\""), "{stderr}");
    }
    for args in [
        &["run", "main"][..],
        &["describe"],
        &["build", "main", "-o", "desk.out"],
        &["bridge", "build"],
    ] {
        let (code, _, stderr) = run(dir, "docs", args);
        assert_eq!(code, 2, "{stderr}");
        assert!(
            stderr.contains("Pass `-p <NAME>`") && stderr.contains("`desk`, `auth`, `search`"),
            "{stderr}"
        );
    }
}

#[test]
fn generate_acts_on_one_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "packages/search/baml.toml",
        "[package]\nname = \"search\"\n\n[bridge.client]\nlanguage = \"python/pydantic\"\n\
         naming_convention = \"preserve-case\"\ndestination = \"client\"\n",
    );
    let client = dir.join("packages/search/client/baml_sdk");
    for (from, args) in [
        ("", &["bridge", "build", "-p", "search"][..]),
        ("packages/search", &["bridge", "build"]),
    ] {
        let (code, stdout, stderr) = run(dir, from, args);
        assert_eq!(code, 0, "{stdout}\n{stderr}");
        assert!(client.is_dir());
        std::fs::remove_dir_all(&client).unwrap();
    }
}

#[test]
fn files_in_no_package_stop_every_command() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(dir, "main.baml", "");
    for (from, args) in [
        ("", &["check"][..]),
        ("packages/auth", &["test"]),
        ("", &["run", "main", "-p", "desk"]),
    ] {
        let (code, _, stderr) = run(dir, from, args);
        assert_ne!(code, 0);
        assert!(stderr.contains("main.baml"), "{stderr}");
    }
}

const PYTHON: &str = "[bridge.client]\nlanguage = \"python/pydantic\"\n\
                      naming_convention = \"preserve-case\"\n";

/// Two packages that write to one folder would replace each other's client, so
/// nothing is written, also when only one of them is generated.
#[test]
fn generate_refuses_two_packages_with_the_same_output_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let manifest = |name: &str, package: &str| {
        format!(
            "[package]\nname = \"{name}\"\n\n{PYTHON}destination = \"../../clients\"\n\
             package_name = \"{package}\"\n"
        )
    };
    write(dir, "packages/search/baml.toml", &manifest("search", "api"));
    write(dir, "packages/auth/baml.toml", &manifest("auth", "api"));
    for package in ["auth", "search"] {
        let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", package]);
        assert_ne!(code, 0, "{stderr}");
        assert!(
            stderr.contains("`[bridge.client]` of `auth`")
                && stderr.contains("`[bridge.client]` of `search`")
                && stderr.contains("both write to"),
            "{stderr}"
        );
        assert!(!dir.join("clients").exists());
    }

    write(
        dir,
        "packages/auth/baml.toml",
        &manifest("auth", "auth_api"),
    );
    for package in ["auth", "search"] {
        let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", package]);
        assert_eq!(code, 0, "{stderr}");
    }
    assert!(dir.join("clients/api").is_dir() && dir.join("clients/auth_api").is_dir());
}

/// The client another package writes to the default folder is no leftover.
#[test]
fn generate_does_not_offer_to_delete_the_client_of_another_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "packages/auth/baml.toml",
        &format!("[package]\nname = \"auth\"\n\n{PYTHON}destination = \"../../clients\"\n"),
    );
    write(
        dir,
        "packages/search/baml.toml",
        &format!(
            "[package]\nname = \"search\"\n\n{PYTHON}destination = \"../../clients\"\n\
             package_name = \"search_api\"\n"
        ),
    );
    let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", "auth"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", "search"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("clients/baml_sdk"), "{stderr}");
}

fn json_summary(dir: &Path, args: &[&str]) -> serde_json::Value {
    let args = [&["test", "--output-format", "json"], args].concat();
    let (code, stdout, stderr) = run(dir, "", &args);
    assert_ne!(code, 0, "{stderr}");
    let report: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    report["summary"].clone()
}

/// A package that doesn't compile fails the run, in the summary as well.
#[test]
fn the_summary_says_that_a_package_could_not_be_tested() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "packages/search/baml_src/index.baml",
        "function find() -> int {\n    \"no\"\n}\n",
    );
    let summary = json_summary(dir, &[]);
    assert_eq!(summary["outcome"], "fail", "{summary}");
    assert_eq!(summary["passed"], 2, "{summary}");
    assert!(
        summary["messages"].to_string().contains("`search`"),
        "{summary}"
    );
}

/// Stopping at the first failure leaves the tests of later packages out, and
/// the summary doesn't claim to know how many there are.
#[test]
fn stopping_early_says_that_tests_were_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "test \"same\" {\n    assert.equal(1, 2)\n}\n",
    );
    let summary = json_summary(dir, &["--fail-fast=immediate"]);
    assert_eq!(summary["failed"], 1, "{summary}");
    assert_eq!(summary["total"], 1, "{summary}");
    assert_eq!(summary["skipped_unknown"], true, "{summary}");
}

/// `describe` needs no dependency of another package; `check` does.
#[test]
fn a_broken_dependency_elsewhere_does_not_stop_describe() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n\n[dependencies]\nidentity = { path = \"../nope\" }\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["describe", "find", "-p", "search"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("find"), "{stdout}");
    let (code, _, stderr) = run(dir, "", &["check", "-p", "search"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("does not exist"), "{stderr}");
}

#[test]
fn choosing_a_package_outside_any_project_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [
        &["describe", "-p", "nope"][..],
        &["fmt", "-p", "nope"],
        &["fmt", "--workspace"],
    ] {
        let (code, _, stderr) = run(tmp.path(), "", args);
        assert_ne!(code, 0, "{args:?}: {stderr}");
    }
}

/// A file that is named is never passed over, even when it is ignored or next
/// to the folder the package reads.
#[test]
fn naming_a_file_the_package_does_not_read_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.toml", "[package]\nname = \"shop\"\n");
    write(
        dir,
        "baml_src/main.baml",
        "function main() -> int {\n    1\n}\n",
    );
    write(dir, "extra.baml", "function extra() -> int {\n    1\n}\n");
    let check = |path: &str| run(dir, "", &["check", "--project-dir", path]);
    let (code, _, stderr) = check("extra.baml");
    assert_ne!(code, 0, "{stderr}");
    assert!(stderr.contains("only reads `"), "{stderr}");
    assert!(!stderr.contains("project of its own"), "{stderr}");
    assert_eq!(check("baml_src/main.baml").0, 0);
    assert_eq!(check(".").0, 0);

    write(dir, "drafts/.ignore", "a.baml\n");
    write(dir, "drafts/a.baml", "");
    assert_ne!(check("drafts/a.baml").0, 0);
    assert_ne!(check("drafts").0, 0);
}

/// Boundary Cloud is asked without choosing a package; only recordings on this
/// computer belong to one.
#[test]
fn only_local_recordings_need_a_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let sql = "SELECT 1";
    let (_, _, cloud) = run(dir, "", &["cloud", "recordings", "query", sql]);
    assert!(!cloud.contains("Pass `-p"), "{cloud}");
    let (code, _, local) = run(dir, "", &["local", "recordings", "query", sql]);
    assert_ne!(code, 0);
    assert!(local.contains("`desk`"), "{local}");
}

/// Using a package without depending on it says what to add, and adding that
/// makes it work.
#[test]
fn a_package_that_is_not_declared_says_what_to_add() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let manifest = "[package]\nname = \"search\"\n\n[dependencies]\n";
    let uses = |name: &str| {
        let text = format!("function find() -> string {{\n    {name}.oauth.greet(\"a\")\n}}\n");
        write(dir, "packages/search/baml_src/index.baml", &text);
    };
    let check = || run(dir, "", &["check", "-p", "search"]);

    uses("auth");
    let (code, _, stderr) = check();
    assert_ne!(code, 0);
    let line = "auth = { path = \"../auth\" }";
    assert!(stderr.contains(line), "{stderr}");
    assert!(stderr.contains("baml.toml"), "{stderr}");
    write(
        dir,
        "packages/search/baml.toml",
        &format!("{manifest}{line}\n"),
    );
    let (code, _, stderr) = check();
    assert_eq!(code, 0, "{stderr}");

    // Under another name.
    write(
        dir,
        "packages/search/baml.toml",
        &format!("{manifest}identity = {{ workspace = true }}\n"),
    );
    let (_, _, stderr) = check();
    assert!(stderr.contains("write `identity.` instead"), "{stderr}");

    // The line for an app, and when the workspace shares the package.
    write(dir, "packages/search/baml.toml", manifest);
    write(dir, "apps/desk/baml.toml", "[package]\nname = \"desk\"\n");
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "function main() -> string {\n    auth.oauth.greet(\"a\")\n}\n",
    );
    let desk = || run(dir, "apps/desk", &["check"]).2;
    let stderr = desk();
    assert!(
        stderr.contains("auth = { path = \"../../packages/auth\" }"),
        "{stderr}"
    );
    write(
        dir,
        "baml.workspace.toml",
        "[dependencies]\nauth = { path = \"packages/auth\" }\n",
    );
    let stderr = desk();
    assert!(stderr.contains("auth = { workspace = true }"), "{stderr}");

    // Nothing can depend on an app, and other names stay as they are.
    uses("desk");
    let stderr = check().2;
    assert!(stderr.contains("nothing can depend on an app"), "{stderr}");
    assert!(!stderr.contains("[dependencies]"), "{stderr}");
    uses("nope");
    assert!(!check().2.contains("[dependencies]"));

    // A type says it too, next to a name.
    write(
        dir,
        "packages/search/baml_src/index.baml",
        "function find(user: auth.User) -> string {\n    auth.oauth.greet(\"a\")\n}\n",
    );
    let stderr = check().2;
    assert!(stderr.contains("E0002"), "{stderr}");
    assert_eq!(
        stderr.matches("auth = { workspace = true }").count(),
        2,
        "{stderr}"
    );
}

/// The standard library is the same for every package, so only other names
/// need one.
#[test]
fn describe_finds_the_standard_library_from_the_top() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    for name in ["baml.json", "Array", "python", "string", "String.split"] {
        let (code, stdout, stderr) = run(dir, "", &["describe", name]);
        assert_eq!(code, 0, "{name}: {stderr}");
        assert!(!stdout.is_empty(), "{name}");
    }
    // `message` is a parameter in the standard library.
    for args in [
        &["describe", "find"][..],
        &["describe", "message"],
        &["describe", "root"],
        &["describe"],
    ] {
        let (code, _, stderr) = run(dir, "", args);
        assert_eq!(code, 2, "{args:?}: {stderr}");
        assert!(stderr.contains("`baml describe -p desk`"), "{stderr}");
    }
    assert_eq!(run(dir, "", &["describe", "find", "-p", "search"]).0, 0);
}

/// `--workspace` resolves, searches, and lists across every workspace member
/// from the workspace root, and `--no-refs` / `--body` compose cleanly with it.
#[test]
fn describe_workspace_flag_resolves_searches_and_lists_across_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);

    // 1. Bare symbol lookup across workspace members.
    let (code, stdout, stderr) = run(
        dir,
        "",
        &["describe", "--workspace", "find", "--no-refs", "--body"],
    );
    assert_eq!(code, 0, "describe --workspace find failed: {stderr}");
    assert!(stdout.contains("function find"), "{stdout}");
    assert!(
        !stdout.contains("references ("),
        "--no-refs should omit references section:\n{stdout}"
    );

    // 2. Qualified `<member>.<symbol>` lookup across workspace.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "search.find"]);
    assert_eq!(code, 0, "describe --workspace search.find failed: {stderr}");
    assert!(stdout.contains("function find"), "{stdout}");

    // 3. Listing all workspace symbols.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace"]);
    assert_eq!(code, 0, "describe --workspace list failed: {stderr}");
    assert!(stdout.contains("find"), "{stdout}");

    // 4. `--workspace --search` finds symbols across workspace members.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "--search", "find"]);
    assert_eq!(code, 0, "describe --workspace --search failed: {stderr}");
    assert!(stdout.contains("find"), "{stdout}");
}

/// Regression tests for `--workspace` edge cases: member-scoped fallback,
/// non-primary nested `--body`, shared namespace aggregation, `--json`
/// package export, built-in shadowing, and broken dependencies.
#[test]
fn describe_workspace_edge_cases() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);

    // Add a shared `util` namespace in both `auth` and `search`, a `Filter`
    // class in `search` with a field named `greet` (to verify exact-name tier
    // precedence across members), plus a workspace member named `string`.
    write(
        dir,
        "packages/auth/baml_src/util/a.baml",
        "function auth_helper() -> int {\n    1\n}\n",
    );
    write(
        dir,
        "packages/search/baml_src/util/b.baml",
        "function search_helper() -> int {\n    2\n}\n\n\
         class Filter {\n    greet: string,\n}\n",
    );
    write(
        dir,
        "packages/string/baml.toml",
        "[package]\nname = \"string\"\n",
    );
    write(
        dir,
        "packages/string/baml_src/s.baml",
        "function custom_str() -> string {\n    \"ok\"\n}\n",
    );

    // 1. Member-qualified `search.main` must NOT leak `desk`'s `main`, and
    //    `search.string.length` must NOT resolve builtin `string.length`.
    let (code, stdout, _) = run(dir, "", &["describe", "--workspace", "search.main"]);
    assert_ne!(
        code, 0,
        "search.main should not resolve desk's main:\n{stdout}"
    );
    let (code, stdout, _) = run(
        dir,
        "",
        &["describe", "--workspace", "search.string.length"],
    );
    assert_ne!(
        code, 0,
        "search.string.length must not resolve builtin string.length:\n{stdout}"
    );

    // 2. Exact-name fallback for a nested symbol in a non-primary member keeps
    //    `--body` AND applies global tier precedence (auth's function `greet`
    //    beats search's field `Filter.greet`).
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "greet", "--body"]);
    assert_eq!(
        code, 0,
        "describe --workspace greet --body failed: {stderr}"
    );
    assert!(
        stdout.contains("\"hi \" + name"),
        "expected function body for non-primary member symbol:\n{stdout}"
    );
    assert!(
        !stdout.contains("Filter"),
        "top-level function `greet` in auth must take precedence over field `Filter.greet` in search:\n{stdout}"
    );

    // 3. Shared namespace `util` and full workspace listing qualify rows with
    //    their owning member name so paths round-trip cleanly.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "util"]);
    assert_eq!(code, 0, "describe --workspace util failed: {stderr}");
    assert!(stdout.contains("auth.util.auth_helper"), "{stdout}");
    assert!(stdout.contains("search.util.search_helper"), "{stdout}");
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace"]);
    assert_eq!(code, 0, "describe --workspace failed: {stderr}");
    assert!(stdout.contains("search.find"), "{stdout}");

    // 3b. Workspace `--search` emits owning member names (`auth.oauth.greet`)
    //     rather than another member's dependency alias (`identity.oauth.greet`).
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "--search", "greet"]);
    assert_eq!(
        code, 0,
        "describe --workspace --search greet failed: {stderr}"
    );
    assert!(stdout.contains("auth.oauth.greet"), "{stdout}");
    assert!(
        !stdout.contains("identity.oauth.greet"),
        "workspace search should emit member name `auth`, not dep alias `identity`:\n{stdout}"
    );

    // 4. Built-in type methods beat a workspace member named `string`, while
    //    `string.custom_str` (not a builtin method on `String`) falls through
    //    to the `string` workspace member.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "string.length"]);
    assert_eq!(
        code, 0,
        "describe --workspace string.length failed: {stderr}"
    );
    assert!(stdout.contains("method length"), "{stdout}");
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "string.custom_str"]);
    assert_eq!(
        code, 0,
        "describe --workspace string.custom_str should fall through to `string` member: {stderr}"
    );
    assert!(stdout.contains("function custom_str"), "{stdout}");

    // 4b. Explicitly scoped workspace listings (`search`, `search.util`) and
    //     spelling suggestions (including scoped misses like `search.fnd`)
    //     emit member-qualified workspace-addressable paths.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "search"]);
    assert_eq!(code, 0, "describe --workspace search failed: {stderr}");
    assert!(stdout.contains("search.find"), "{stdout}");
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "search.util"]);
    assert_eq!(code, 0, "describe --workspace search.util failed: {stderr}");
    assert!(stdout.contains("search.util.search_helper"), "{stdout}");
    let (code, _, stderr) = run(dir, "", &["describe", "--workspace", "fin"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("search.find"),
        "expected qualified suggestion `search.find` in stderr:\n{stderr}"
    );
    let (code, _, stderr) = run(dir, "", &["describe", "--workspace", "search.fnd"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("search.find"),
        "expected member-qualified suggestion `search.find` for scoped miss:\n{stderr}"
    );

    // 4d. Plain piped `--body` on a class with methods AND on a dependency
    //     function prints full source (while omitting `--body` keeps the
    //     dependency function signature-only).
    write(
        dir,
        "packages/search/baml_src/counter.baml",
        "class Counter {\n    n: int,\n    function next(self) -> int {\n        self.n + 1\n    }\n}\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "Counter", "--body"]);
    assert_eq!(
        code, 0,
        "describe --workspace Counter --body failed: {stderr}"
    );
    assert!(
        stdout.contains("self.n + 1"),
        "expected full class method body in plain `--body` output:\n{stdout}"
    );
    let (code, stdout, stderr) = run(
        dir,
        "",
        &["describe", "--workspace", "desk.identity.oauth.greet"],
    );
    assert_eq!(
        code, 0,
        "describe --workspace desk.identity.oauth.greet failed: {stderr}"
    );
    assert!(
        !stdout.contains("\"hi \" + name"),
        "without `--body`, dependency function should remain signature-only:\n{stdout}"
    );
    let (code, stdout, stderr) = run(
        dir,
        "",
        &[
            "describe",
            "--workspace",
            "desk.identity.oauth.greet",
            "--body",
        ],
    );
    assert_eq!(
        code, 0,
        "describe --workspace desk.identity.oauth.greet --body failed: {stderr}"
    );
    assert!(
        stdout.contains("\"hi \" + name"),
        "expected dependency function body in plain `--body` output:\n{stdout}"
    );

    // 4d2. Package did-you-mean suggests `string.root` when bare `string`
    //      collides with the builtin type, and `string.root` opens the member.
    let (code, _, stderr) = run(dir, "", &["describe", "--workspace", "strin"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("string.root"),
        "expected unambiguous `string.root` package suggestion:\n{stderr}"
    );
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "string.root"]);
    assert_eq!(code, 0, "describe --workspace string.root failed: {stderr}");
    assert!(stdout.contains("string.custom_str"), "{stdout}");

    // 4e. Local namespace shadowed by a dependency alias (`desk.identity.lookup`)
    //     and local function colliding with builtin member (`string.length`)
    //     use `.root.` qualification in workspace listings and round-trip cleanly.
    write(
        dir,
        "apps/desk/baml_src/identity/lookup.baml",
        "function lookup() -> int {\n    99\n}\n",
    );
    write(
        dir,
        "packages/string/baml_src/len.baml",
        "function length() -> int {\n    7\n}\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace"]);
    assert_eq!(code, 0, "describe --workspace failed: {stderr}");
    assert!(
        stdout.contains("desk.root.identity.lookup"),
        "expected `.root.` qualification for dep-shadowed local path:\n{stdout}"
    );
    assert!(
        stdout.contains("string.root.length"),
        "expected `.root.` qualification for builtin-shadowed local path:\n{stdout}"
    );
    let (code, stdout, stderr) = run(
        dir,
        "",
        &["describe", "--workspace", "desk.root.identity.lookup"],
    );
    assert_eq!(code, 0, "desk.root.identity.lookup failed: {stderr}");
    assert!(stdout.contains("function lookup"), "{stdout}");
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "string.root.length"]);
    assert_eq!(code, 0, "string.root.length failed: {stderr}");
    assert!(stdout.contains("function length"), "{stdout}");

    // 4c. Unique dependency alias (`identity`) resolves across workspace members.
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "identity"]);
    assert_eq!(code, 0, "describe --workspace identity failed: {stderr}");
    assert!(stdout.contains("auth.oauth.greet"), "{stdout}");

    // 4f. External (non-member) dependency with a free `implement` method keeps
    //     its receiver (`desk.helpers.Meters.scale`) in workspace `--search`,
    //     and a dependency aliased as `string` resolves `string.dep_str` in
    //     aggregate workspace lookup when no `string` member exists.
    let ext_parent = tempfile::tempdir().unwrap();
    let ext_dir = ext_parent.path().join("ws");
    let dep_dir = ext_parent.path().join("helpers");
    write(&ext_dir, "baml.workspace.toml", "");
    write(&dep_dir, "baml.toml", "[package]\nname = \"helpers\"\n");
    write(
        &dep_dir,
        "baml_src/meters.baml",
        "interface Scale {\n    function scale(self) -> int\n}\n\n\
         class Meters {\n    n: int,\n}\n\n\
         implement Scale for Meters {\n    function scale(self) -> int {\n        self.n * 2\n    }\n}\n\n\
         function dep_str() -> string {\n    \"dep\"\n}\n",
    );
    write(
        &ext_dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n\n[dependencies]\n\
         helpers = { path = \"../../../helpers\" }\n\
         string = { path = \"../../../helpers\" }\n",
    );
    write(
        &ext_dir,
        "apps/desk/baml_src/main.baml",
        "function main() -> int {\n    1\n}\n",
    );
    let (code, stdout, stderr) = run(
        &ext_dir,
        "",
        &["describe", "--workspace", "--search", "scale"],
    );
    assert_eq!(
        code, 0,
        "describe --workspace --search scale failed: {stderr}"
    );
    assert!(
        stdout.contains("desk.helpers.Meters.scale"),
        "expected receiver preserved in external dep impl-method search hit:\n{stdout}"
    );
    let (code, stdout, stderr) = run(
        &ext_dir,
        "",
        &["describe", "--workspace", "desk.helpers.Meters.scale"],
    );
    assert_eq!(
        code, 0,
        "describe --workspace desk.helpers.Meters.scale failed: {stderr}"
    );
    assert!(stdout.contains("method scale"), "{stdout}");
    let (code, stdout, stderr) = run(&ext_dir, "", &["describe", "--workspace", "string.dep_str"]);
    assert_eq!(
        code, 0,
        "describe --workspace string.dep_str should resolve dep alias `string`: {stderr}"
    );
    assert!(stdout.contains("function dep_str"), "{stdout}");
    let (code, stdout, stderr) = run(&ext_dir, "", &["describe", "--workspace", "string.length"]);
    assert_eq!(
        code, 0,
        "describe --workspace string.length should still resolve builtin: {stderr}"
    );
    assert!(stdout.contains("method length"), "{stdout}");

    // 5. `--output-format json --workspace baml` uses the package export schema (not a flat listing).
    let (code, stdout, stderr) = run(
        dir,
        "",
        &["describe", "--output-format", "json", "--workspace", "baml"],
    );
    assert_eq!(
        code, 0,
        "describe --output-format json --workspace baml failed: {stderr}"
    );
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    assert!(
        json.is_object(),
        "expected export_package JSON object (not a flat listing array), got:\n{stdout}"
    );

    // 6. A broken dependency in one workspace member does not stop `describe --workspace`.
    write(
        dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n\n[dependencies]\nidentity = { path = \"../nope\" }\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["describe", "--workspace", "find"]);
    assert_eq!(
        code, 0,
        "describe --workspace should be lenient on broken deps: {stderr}"
    );
    assert!(stdout.contains("function find"), "{stdout}");

    // 7. Standalone project with `baml_src/` and a manifest missing `[package]`
    //    succeeds under `describe --workspace` (matching `resolve_leniently`),
    //    while explicit `-p demo` preserves manifest validation and missing
    //    `baml_src/` still fails.
    let standalone_parent = tempfile::tempdir().unwrap();
    let standalone_dir = standalone_parent.path().join("demo");
    write(&standalone_dir, "baml.toml", "# missing package table\n");
    write(
        &standalone_dir,
        "baml_src/a.baml",
        "function hello() -> int {\n    1\n}\n",
    );
    let (code, stdout, stderr) = run(&standalone_dir, "", &["describe", "--workspace", "hello"]);
    assert_eq!(
        code, 0,
        "describe --workspace should tolerate standalone manifest errors: {stderr}"
    );
    assert!(stdout.contains("function hello"), "{stdout}");
    let (code, _, stderr) = run(&standalone_dir, "", &["describe", "-p", "demo", "hello"]);
    assert_ne!(
        code, 0,
        "explicit `describe -p demo` on standalone project with invalid manifest must still fail"
    );
    assert!(
        stderr.contains("[package]"),
        "expected missing `[package]` manifest diagnostic, got:\n{stderr}"
    );

    let no_src = tempfile::tempdir().unwrap();
    write(no_src.path(), "baml.toml", "[package]\nname = \"no_src\"\n");
    let (code, _, stderr) = run(no_src.path(), "", &["describe", "--workspace", "hello"]);
    assert_ne!(
        code, 0,
        "describe --workspace must still fail when baml_src/ is missing"
    );
    assert!(
        stderr.contains("baml_src"),
        "expected missing baml_src/ diagnostic, got:\n{stderr}"
    );

    // 8. Manifestless standalone directory containing `.` (`team.demo`) emits
    //    lookup-safe `root.*` paths that round-trip cleanly.
    let dotted_parent = tempfile::tempdir().unwrap();
    let dotted_dir = dotted_parent.path().join("team.demo");
    write(
        &dotted_dir,
        "baml_src/a.baml",
        "function hi() -> int {\n    1\n}\n",
    );
    let (code, stdout, stderr) = run(&dotted_dir, "", &["describe", "--workspace"]);
    assert_eq!(
        code, 0,
        "describe --workspace in team.demo failed: {stderr}"
    );
    assert!(stdout.contains("root.hi"), "{stdout}");
    let (code, stdout, stderr) = run(&dotted_dir, "", &["describe", "--workspace", "root.hi"]);
    assert_eq!(code, 0, "describe --workspace root.hi failed: {stderr}");
    assert!(stdout.contains("function hi"), "{stdout}");

    // 9. A standalone folder named `baml` without a validated manifest must NOT
    //    hijack `describe --output-format json --workspace baml` from stdlib.
    let baml_parent = tempfile::tempdir().unwrap();
    let baml_dir = baml_parent.path().join("baml");
    write(
        &baml_dir,
        "baml_src/local.baml",
        "function local_only() -> int {\n    1\n}\n",
    );
    let (code, stdout, stderr) = run(
        &baml_dir,
        "",
        &["describe", "--output-format", "json", "--workspace", "baml"],
    );
    assert_eq!(
        code, 0,
        "describe --output-format json --workspace baml failed: {stderr}"
    );
    let json: serde_json::Value = serde_json::from_str(&stdout).expect("valid json");
    assert!(
        json.is_object() && !stdout.contains("local_only"),
        "expected embedded stdlib export (not local_only), got:\n{stdout}"
    );

    // 10. Two workspace members forming a dependency cycle still load under
    //     `describe --workspace`, and stderr warns which cyclic alias was omitted.
    let cyclic = tempfile::tempdir().unwrap();
    let cyclic_dir = cyclic.path();
    write(
        cyclic_dir,
        "baml.workspace.toml",
        "[workspace]\nmembers = [\"packages/*\"]\n",
    );
    write(
        cyclic_dir,
        "packages/alpha/baml.toml",
        "[package]\nname = \"alpha\"\n\n[dependencies]\nbeta_dep = { path = \"../beta\" }\n",
    );
    write(
        cyclic_dir,
        "packages/alpha/baml_src/a.baml",
        "function alpha_fn() -> int {\n    1\n}\n",
    );
    write(
        cyclic_dir,
        "packages/beta/baml.toml",
        "[package]\nname = \"beta\"\n\n[dependencies]\nalpha_dep = { path = \"../alpha\" }\n",
    );
    write(
        cyclic_dir,
        "packages/beta/baml_src/b.baml",
        "function beta_fn() -> int {\n    2\n}\n",
    );
    let (code, stdout, stderr) = run(cyclic_dir, "", &["describe", "--workspace"]);
    assert_eq!(
        code, 0,
        "describe --workspace should tolerate cyclic members leniently: {stderr}"
    );
    assert!(stdout.contains("alpha.alpha_fn"), "{stdout}");
    assert!(stdout.contains("beta.beta_fn"), "{stdout}");
    assert!(
        stderr.contains("omitting dependency")
            && (stderr.contains("`alpha_dep`") || stderr.contains("`beta_dep`"))
            && stderr.contains("dependency cycle"),
        "expected warning naming omitted cyclic dependency alias, got:\n{stderr}"
    );
}

#[test]
fn codequality_and_generate_add_take_a_package() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    for command in [
        &["codequality"][..],
        &["bridge", "add", "--language", "rust"],
    ] {
        let (code, _, stderr) = run(dir, "", command);
        assert_eq!(code, 2, "{stderr}");
        assert!(stderr.contains(" -p desk`"), "{stderr}");
        assert!(!stderr.contains("--project-dir"), "{stderr}");
    }
    let (code, stdout, stderr) = run(dir, "", &["codequality", "--files", "-p", "search"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(stdout.contains("index.baml"), "{stdout}");

    // A second bridge gets a folder of its own.
    let add = |args: &[&str]| {
        let (code, _, stderr) = run(dir, "", args);
        assert_eq!(code, 0, "{stderr}");
    };
    add(&[
        "bridge",
        "add",
        "-p",
        "search",
        "--language",
        "python/pydantic2",
    ]);
    add(&[
        "bridge",
        "add",
        "-p",
        "search",
        "--language",
        "typescript/node",
    ]);
    let manifest = std::fs::read_to_string(dir.join("packages/search/baml.toml")).unwrap();
    assert_eq!(manifest.matches("destination").count(), 1, "{manifest}");
    let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", "search"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("packages/search/baml_sdk").is_dir());
    assert!(dir.join("packages/search/client2/baml_sdk").is_dir());

    // Without it, one would replace the other's client.
    let shared = manifest.replace("destination = \"client2\"\n", "");
    write(dir, "packages/search/baml.toml", &shared);
    let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", "search"]);
    assert_ne!(code, 0);
    assert!(stderr.contains("one would replace the other"), "{stderr}");
}

/// Several packages can have the same mistake, so each one says where.
#[test]
fn generate_names_the_manifest_with_the_mistake() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    write(
        dir,
        "packages/search/baml.toml",
        "[package]\nname = \"search\"\n\n[bridge.a]\nlanguage = \"pythn\"\n",
    );
    let (code, _, stderr) = run(dir, "", &["bridge", "build", "-p", "search"]);
    assert_ne!(code, 0);
    assert!(
        stderr.contains("nothing was generated for `search`"),
        "{stderr}"
    );
}

#[test]
fn a_package_inside_a_package_is_created_next_to_it_instead() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    std::fs::create_dir_all(dir.join("packages/auth/inner")).unwrap();
    for from in ["packages/auth/inner", "packages/auth/baml_src/oauth"] {
        let (code, _, stderr) = run(dir, from, &["init"]);
        assert_ne!(code, 0);
        assert!(stderr.contains("Run `baml new "), "{stderr}");
        assert!(!stderr.contains("--workspace"), "{stderr}");
    }
    let (code, _, stderr) = run(dir, "packages/auth/inner", &["new", "inner"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(dir.join("packages/inner/baml.toml").is_file());
}

#[test]
fn files_that_are_not_read_are_warned_about_once() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    let code = "function broken() -> int {\n    \"\"\n}\n";
    write(dir, "packages/auth/baml_src/env/a.baml", code);
    write(dir, "packages/auth/baml_src/.env/b.baml", code);
    write(dir, "packages/auth/extra.baml", code);
    write(dir, ".ignore", "env/\n");
    for command in ["check", "test"] {
        let (code, _, stderr) = run(dir, "", &[command]);
        assert_eq!(code, 0, "{stderr}");
        assert_eq!(stderr.matches("doesn't read").count(), 2, "{stderr}");
        assert!(stderr.contains("env/a.baml` in"), "{stderr}");
        assert!(stderr.contains("`packages/auth/extra.baml`"), "{stderr}");
        assert!(!stderr.contains("b.baml"), "{stderr}");
    }
}

/// What every test run of a workspace would say is left out, and an error in a
/// package that others use is printed once.
#[test]
fn test_output_has_no_repetition() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "-qm", "base"]);
    let (code, _, stderr) = run(dir, "", &["test"]);
    assert_eq!(code, 0, "{stderr}");
    assert!(!stderr.contains("cannot be narrowed"), "{stderr}");
    let (_, _, stderr) = run(dir, "", &["test", "--since", "HEAD"]);
    assert!(!stderr.contains("cannot be narrowed"), "{stderr}");

    // `search` has a `greet.baml` too, so both need their folders.
    write(dir, "packages/search/baml_src/oauth/greet.baml", "");
    write(
        dir,
        "packages/auth/baml_src/oauth/greet.baml",
        "function greet(name: string) -> string {\n    1\n}\n",
    );
    let (code, _, stderr) = run(dir, "", &["test"]);
    assert_ne!(code, 0);
    assert_eq!(stderr.matches("E0001").count(), 1, "{stderr}");
    assert!(
        stderr.contains("auth/baml_src/oauth/greet.baml:"),
        "{stderr}"
    );
    assert!(stderr.contains("`desk`, `auth`"), "{stderr}");
}

/// New packages all have a `main.baml`, so its name alone says nothing.
#[test]
fn errors_show_where_a_file_is_in_the_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    create_workspace(dir);
    write(
        dir,
        "packages/auth/baml_src/bad.baml",
        "function bad() -> int { \"x\" }\n",
    );
    for format in ["human", "agent", "concise"] {
        for from in ["", "apps/desk"] {
            let args = ["check", "--diagnostic-format", format];
            let (code, _, stderr) = run(dir, from, &args);
            assert_eq!(code, 1, "{stderr}");
            assert!(
                stderr.contains("packages/auth/baml_src/bad.baml:1:"),
                "{format}: {stderr}"
            );
        }
    }
}

/// The standard library can be read whatever is wrong with the packages.
#[test]
fn describe_finds_the_standard_library_in_a_broken_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.workspace.toml", "");
    for _ in ["no packages yet", "one with a bad name"] {
        let (code, stdout, stderr) = run(dir, "", &["describe", "String.split"]);
        assert_eq!(code, 0, "{stderr}");
        assert!(stdout.contains("method split"), "{stdout}");
        let (code, _, stderr) = run(dir, "", &["describe", "Nothing.here"]);
        assert_eq!(code, 1, "{stderr}");
        assert!(stderr.contains("packages"), "{stderr}");
        write(
            dir,
            "packages/auth/baml.toml",
            "[package]\nname = \"au-th\"\n",
        );
        write(dir, "packages/auth/baml_src/a.baml", "");
    }
}

#[test]
fn new_needs_the_name_of_a_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    create_workspace(dir);
    for path in [".", ".."] {
        let (code, _, stderr) = run(dir, "docs", &["new", path]);
        assert_eq!(code, 1, "{path}: {stderr}");
    }
    assert!(!dir.join("packages/baml.toml").exists());
    assert!(!dir.join("baml.toml").exists());
}

/// The folder `generate add` chooses is free, whatever the generators are
/// called.
#[test]
fn generate_add_chooses_a_free_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let python = "language = \"python/pydantic\"\nnaming_convention = \"language\"\n";
    write(
        dir,
        "baml.toml",
        &format!(
            "[package]\nname = \"shop\"\n\n[bridge.client1]\n{python}\n\
             [bridge.custom]\n{python}destination = \"client2\"\n"
        ),
    );
    write(dir, "baml_src/a.baml", "class A {\n    x int\n}\n");
    let (code, _, stderr) = run(dir, "", &["bridge", "add", "--language", "typescript/node"]);
    assert_eq!(code, 0, "{stderr}");
    let (code, _, stderr) = run(dir, "", &["bridge", "build"]);
    assert_eq!(code, 0, "{stderr}");
}

#[test]
fn since_scopes_workspace_manifest_changes_to_affected_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(
        dir,
        "baml.workspace.toml",
        "[dependencies]\n\
         auth = { path = \"packages/auth\" }\n\
         extra = { path = \"packages/extra\" }\n",
    );
    write(
        dir,
        "packages/auth/baml.toml",
        "[package]\nname = \"auth\"\n",
    );
    write(
        dir,
        "packages/auth/baml_src/auth.baml",
        "function token() -> string { \"ok\" }\n\
         test \"auth_ok\" { assert.equal(token(), \"ok\") }\n",
    );
    write(
        dir,
        "packages/extra/baml.toml",
        "[package]\nname = \"extra\"\n",
    );
    write(
        dir,
        "packages/extra/baml_src/extra.baml",
        "function tag() -> string { \"v1\" }\n\
         test \"extra_ok\" { assert.equal(tag(), \"v1\") }\n",
    );
    write(
        dir,
        "packages/extra_v2/baml.toml",
        "[package]\nname = \"extra_v2\"\n",
    );
    write(
        dir,
        "packages/extra_v2/baml_src/extra.baml",
        "function tag() -> string { \"v2\" }\n",
    );
    // `app_extra` depends on `extra` via `{ workspace = true }`.
    write(
        dir,
        "apps/app_extra/baml.toml",
        "[package]\nname = \"app_extra\"\n[dependencies]\nextra = { workspace = true }\n",
    );
    write(
        dir,
        "apps/app_extra/baml_src/main.baml",
        "test \"uses_extra\" { assert.equal(extra.tag(), \"v1\") }\n",
    );
    // `app_alone` has no workspace dependencies.
    write(
        dir,
        "apps/app_alone/baml.toml",
        "[package]\nname = \"app_alone\"\n",
    );
    write(
        dir,
        "apps/app_alone/baml_src/main.baml",
        "test \"alone_ok\" { assert.equal(1, 1) }\n",
    );

    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "base"]);

    let since = ["--since", "HEAD", "--incremental"];
    // Clean tree: `app_alone`, `auth`, and `extra` have no changes -> skipped;
    // `app_extra` uses another package so it runs.
    assert_eq!(listed(dir, "apps/app_alone", &since), Vec::<String>::new());
    assert_eq!(listed(dir, "packages/auth", &since), Vec::<String>::new());

    // 1. Editing an unrelated `[dependencies]` entry or comments in `baml.workspace.toml`
    //    must NOT invalidate `app_alone` or `auth`, while `app_extra` IS invalidated with
    //    the workspace dependency reason.
    write(
        dir,
        "baml.workspace.toml",
        "# comment\n\
         [dependencies]\n\
         auth = { path = \"./packages/auth\" }\n\
         extra = { path = \"packages/extra_v2\" }\n",
    );
    assert_eq!(listed(dir, "apps/app_alone", &since), Vec::<String>::new());
    assert_eq!(listed(dir, "packages/auth", &since), Vec::<String>::new());
    let (_, stdout, stderr) = run(
        dir,
        "apps/app_extra",
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    assert!(stdout.contains("root::uses_extra"), "{stdout}\n{stderr}");
    assert!(
        stderr.contains("workspace dependency `extra` changed in `baml.workspace.toml`"),
        "{stderr}"
    );

    // 2. Changing `[toolchain]` in `baml.workspace.toml` invalidates EVERY package,
    //    including `app_alone`.
    write(
        dir,
        "baml.workspace.toml",
        "[toolchain]\nchannel = \"canary\"\n\
         [dependencies]\n\
         auth = { path = \"packages/auth\" }\n\
         extra = { path = \"packages/extra\" }\n",
    );
    assert_eq!(
        listed(dir, "apps/app_alone", &since),
        ["app_alone root::alone_ok"]
    );
    let (_, _, stderr) = run(
        dir,
        "apps/app_alone",
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    assert!(
        stderr.contains("`[toolchain]` changed in `baml.workspace.toml`"),
        "{stderr}"
    );

    // 3. Changing `[rust]` in `baml.workspace.toml` invalidates EVERY package.
    write(
        dir,
        "baml.workspace.toml",
        "[rust]\nprofile = \"dev\"\n\
         [dependencies]\n\
         auth = { path = \"packages/auth\" }\n\
         extra = { path = \"packages/extra\" }\n",
    );
    assert_eq!(
        listed(dir, "apps/app_alone", &since),
        ["app_alone root::alone_ok"]
    );
    let (_, _, stderr) = run(
        dir,
        "apps/app_alone",
        &["test", "--list", "--since", "HEAD", "--incremental"],
    );
    assert!(
        stderr.contains("`[rust]` changed in `baml.workspace.toml`"),
        "{stderr}"
    );
}

#[test]
fn workspace_member_cannot_set_rust_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.workspace.toml", "");
    write(
        dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n[rust]\nprofile = \"dev\"\n",
    );
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "function main() -> int { 1 }\n",
    );
    let (code, _, stderr) = run(dir, "", &["check"]);
    assert_ne!(code, 0, "expected error for member [rust].profile");
    assert!(
        stderr.contains("`[rust].profile` cannot be set in a workspace member"),
        "{stderr}"
    );

    // Also rejected when set on a reached workspace dependency rather than the root app.
    write(
        dir,
        "apps/desk/baml.toml",
        "[package]\nname = \"desk\"\n[dependencies]\nlib = { path = \"../../packages/lib\" }\n",
    );
    write(
        dir,
        "packages/lib/baml.toml",
        "[package]\nname = \"lib\"\n[rust]\nprofile = \"dev\"\n",
    );
    write(
        dir,
        "packages/lib/baml_src/lib.baml",
        "function one() -> int { 1 }\n",
    );
    let (code, _, stderr) = run(dir, "", &["check", "-p", "desk"]);
    assert_ne!(
        code, 0,
        "expected error for dependency member [rust].profile"
    );
    assert!(
        stderr.contains("`[rust].profile` cannot be set in a workspace member"),
        "{stderr}"
    );
}

#[test]
fn rust_info_command_outputs_json_for_workspace() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.workspace.toml", "[rust]\nprofile = \"dev\"\n");
    write(dir, "apps/desk/baml.toml", "[package]\nname = \"desk\"\n");
    write(
        dir,
        "apps/desk/baml_src/main.baml",
        "rust function ping() -> string\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["__rust-info"]);
    assert_eq!(code, 0, "{stderr}");
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(parsed["needs_rust"], true);
    assert_eq!(parsed["rust_profile"], "dev");
    assert!(parsed["rust_version"].as_str().is_some());
    assert!(parsed["target_dir"].as_str().is_some());
}

#[test]
fn workspace_native_why_records_isolated_reflection_package_once() {
    if cfg!(windows) {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.workspace.toml", "");
    write(
        dir,
        "packages/alpha/baml.toml",
        "[package]\nname = \"alpha\"\n",
    );
    write(
        dir,
        "packages/alpha/baml_src/main.baml",
        "test \"a\" { assert.equal(1 + 1, 2) }\n",
    );
    write(
        dir,
        "packages/beta/baml.toml",
        "[package]\nname = \"beta\"\n",
    );
    write(
        dir,
        "packages/beta/baml_src/main.baml",
        "function probe() -> int { reflect.Package.current().functions().length() }\ntest \"b\" { assert.is_true(probe() > 0) }\n",
    );

    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    git(&["add", "."]);
    git(&["commit", "--quiet", "-m", "base"]);

    let built = native::ensure_native_built();
    let out = native::baml_cli_cmd(
        &built.baml_cli,
        &[
            "test",
            "--native",
            "--list",
            "--why",
            "--output-format",
            "json",
            "--since",
            "HEAD",
        ],
    )
    .current_dir(dir)
    .env("CI", "1")
    .env("DEV_BAML_CLI_DISABLE_AGENT_DETECTION", "1")
    .output()
    .unwrap();
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{stderr}");
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    let why = parsed["why"].as_array().expect("why array in JSON report");
    let packages: Vec<&str> = why
        .iter()
        .filter_map(|entry| entry["package"].as_str())
        .collect();
    assert_eq!(
        packages,
        vec!["alpha", "beta"],
        "each workspace package (including isolated reflection package) must appear once in why: {parsed}"
    );
}

#[test]
fn workspace_since_deduplicates_output_short_circuits_and_runs_pure_packages_deterministically() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(
        dir,
        "baml.workspace.toml",
        "[dependencies]\nauth = { path = \"packages/auth\" }\n",
    );
    write(dir, ".gitignore", ".baml/\n");
    // 0-test library package.
    write(
        dir,
        "packages/auth/baml.toml",
        "[package]\nname = \"auth\"\n",
    );
    write(
        dir,
        "packages/auth/baml_src/auth.baml",
        "function token() -> string { \"ok\" }\n",
    );
    // Two pure apps with tests.
    write(
        dir,
        "apps/alpha/baml.toml",
        "[package]\nname = \"alpha\"\n[dependencies]\nauth = { workspace = true }\n",
    );
    write(
        dir,
        "apps/alpha/baml_src/main.baml",
        "function a_val() -> int { 1 }\n\
         test \"uses_auth\" { assert.equal(auth.token(), \"ok\") }\n\
         test \"local_a\" { assert.equal(a_val(), 1) }\n",
    );
    write(
        dir,
        "apps/beta/baml.toml",
        "[package]\nname = \"beta\"\n[dependencies]\nauth = { workspace = true }\n",
    );
    write(
        dir,
        "apps/beta/baml_src/main.baml",
        "function b_val() -> int { 2 }\n\
         test \"uses_auth_b\" { assert.equal(auth.token(), \"ok\") }\n\
         test \"local_b\" { assert.equal(b_val(), 2) }\n",
    );
    git(dir, &["init", "--quiet", "--initial-branch=main"]);
    git(dir, &["config", "user.email", "test@example.com"]);
    git(dir, &["config", "user.name", "Test"]);
    git(dir, &["add", "."]);
    git(dir, &["commit", "--quiet", "-m", "init"]);

    // 1. No changes: short-circuits cleanly with 0 tests and NO `Selected 0 of 0` noise.
    let (code, stdout, stderr) = run(dir, "", &["test", "--since", "HEAD"]);
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stderr.contains("Selected 0 of 0"), "{stderr}");
    assert_eq!(
        stderr.matches("`baml test --all` runs every test").count(),
        1,
        "expected single deduplicated selection summary:\n{stderr}"
    );
    assert!(
        stderr.contains("Selected 0 of 4 test declarations"),
        "expected aggregated count across alpha + beta (omitting 0-decl auth):\n{stderr}"
    );

    // 2. Edit shared `auth.token()` -> both pure apps `alpha` and `beta` run
    //    concurrently and emit deterministic canonical package ordering!
    write(
        dir,
        "packages/auth/baml_src/auth.baml",
        "function token() -> string { \"ok\" + \"\" }\n",
    );
    let (code, stdout, stderr) = run(
        dir,
        "",
        &["test", "--since", "HEAD", "--output-format", "json"],
    );
    assert_eq!(code, 0, "stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(!stderr.contains("Selected 0 of 0"), "{stderr}");
    assert_eq!(
        stderr.matches("`baml test --all` runs every test").count(),
        1,
        "expected single selection line:\n{stderr}"
    );
    assert!(
        stderr.contains("Selected 2 of 4 test declarations"),
        "{stderr}"
    );
    let parsed: serde_json::Value = serde_json::from_str(stdout.trim()).unwrap();
    let results: Vec<(&str, &str)> = parsed["tests"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["package"].as_str().unwrap(), t["id"].as_str().unwrap()))
        .collect();
    assert_eq!(
        results,
        vec![("alpha", "root::uses_auth"), ("beta", "root::uses_auth_b")],
        "canonical package order must be preserved under concurrent pure execution:\n{parsed}"
    );
}

#[test]
fn throwing_init_in_zero_test_package_is_not_short_circuited() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    write(dir, "baml.workspace.toml", "");
    write(dir, ".gitignore", ".baml/\n");
    write(
        dir,
        "packages/boom/baml.toml",
        "[package]\nname = \"boom\"\n",
    );
    write(
        dir,
        "packages/boom/baml_src/main.baml",
        "function fail_init() -> int {\n\
             let xs: int[] = [];\n\
             xs[0]\n\
         }\n\
         const BAD: int = fail_init();\n",
    );
    write(dir, "packages/ok/baml.toml", "[package]\nname = \"ok\"\n");
    write(
        dir,
        "packages/ok/baml_src/main.baml",
        "test \"passes\" { assert.equal(1, 1) }\n",
    );
    let (code, stdout, stderr) = run(dir, "", &["test", "--all"]);
    assert_ne!(
        code, 0,
        "panicking $init in 0-test package must not be short-circuited:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );
}
