//! End-to-end tests for local embedded-skill freshness warnings.

mod common;

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const SKILL_OUTDATED_WARNING: &str = "your BAML agent skill does not match this toolchain";
const SKILL_MISSING_WARNING: &str =
    "no baml skill is installed; set it up with `baml agent install`";
const SKILL_OUTDATED_ERROR: &str = "the installed BAML agent skill does not match this toolchain";
const SKILL_MISSING_ERROR: &str = "the BAML agent skill is required but is not installed";

fn project_with_skill(content: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join(".agents/skills/baml-core");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(skill_dir.join("SKILL.md"), content).unwrap();
    dir
}

fn command(skill_check: &str, args: &[&str], cwd: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_baml-cli"));
    command
        .args(["--agent-skill-check", skill_check])
        .args(args)
        .current_dir(cwd)
        .env("HOME", cwd.parent().unwrap_or(cwd))
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DO_NOT_TRACK", "1");
    command
}

fn run_args_from(args: &[&str], cwd: &Path) -> Output {
    command("warn", args, cwd).output().unwrap()
}

fn run_as_detected_agent(args: &[&str], cwd: &Path) -> Output {
    let mut command = command("auto", args, cwd);
    for variable in [
        "CLAUDECODE",
        "CODEX_SANDBOX",
        "PI_CODING_AGENT",
        "OPENCODE_CLIENT",
        "AI_AGENT",
        "CURSOR_TRACE_ID",
        "REPL_ID",
        "AGENT",
    ] {
        command.env_remove(variable);
    }
    command.env("AGENT", "1").output().unwrap()
}

fn has_skill_message(stderr: &str) -> bool {
    [
        SKILL_OUTDATED_WARNING,
        SKILL_MISSING_WARNING,
        SKILL_OUTDATED_ERROR,
        SKILL_MISSING_ERROR,
    ]
    .iter()
    .any(|message| stderr.contains(message))
}

fn stderr_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).to_string()
}

#[test]
fn exempt_commands_never_warn() {
    let empty = tempfile::tempdir().unwrap();

    for args in [["clean"].as_slice(), ["telemetry"].as_slice()] {
        let stderr = stderr_of(&run_args_from(args, empty.path()));
        assert!(!stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
    }
}

#[test]
fn detected_agent_cannot_run_without_skill() {
    let project = tempfile::tempdir().unwrap();
    let output = run_as_detected_agent(&["init"], project.path());
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_ERROR), "{stderr}");
    assert!(!project.path().join("baml.toml").exists());
}

#[test]
fn require_rejects_outdated_skill() {
    let project = project_with_skill("old");
    let output = command("require", &["init"], project.path())
        .output()
        .unwrap();
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_OUTDATED_ERROR), "{stderr}");
    assert!(stderr.contains("skill version unknown"), "{stderr}");
    assert!(!project.path().join("baml.toml").exists());
}

/// In a workspace, installing without a folder goes to the top. The command in
/// the error replaces the copy that is in the way.
#[test]
fn the_error_about_an_outdated_skill_names_the_folder_it_is_in() {
    let workspace = project_with_skill(&common::installed_skill_content());
    fs::write(workspace.path().join("baml.workspace.toml"), "").unwrap();
    let web = fs::canonicalize(workspace.path()).unwrap().join("apps/web");
    fs::create_dir_all(web.join(".agents/skills/baml-core")).unwrap();
    fs::write(web.join(".agents/skills/baml-core/SKILL.md"), "old").unwrap();
    let dry_run = ["fmt", "--dry-run"];
    let check = || command("require", &dry_run, &web).output().unwrap();

    let stderr = stderr_of(&check());
    // Windows canonicalizes to a `\\?\` path, which messages don't show.
    let shown = web.to_str().unwrap().trim_start_matches(r"\\?\");
    let install = ["agent", "install", "--project-dir", shown];
    // The folder is quoted if its name needs it.
    assert!(
        stderr.contains("`baml agent install --project-dir ") && stderr.contains(shown),
        "{stderr}"
    );
    let installed = command("off", &install, &web).output().unwrap();
    assert!(installed.status.success(), "{}", stderr_of(&installed));
    assert!(!has_skill_message(&stderr_of(&check())));
}

#[test]
fn matching_skill_allows_detected_agent() {
    let project = project_with_skill(&common::installed_skill_content());
    let output = run_as_detected_agent(&["init"], project.path());

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(project.path().join("baml.toml").is_file());
}

#[test]
fn selected_project_uses_its_skill() {
    let cwd = tempfile::tempdir().unwrap();
    let project = project_with_skill(&common::installed_skill_content());
    let source_dir = project.path().join("baml_src");
    fs::create_dir_all(&source_dir).unwrap();
    fs::write(
        source_dir.join("main.baml"),
        "function main() -> string { \"hello\" }\n",
    )
    .unwrap();

    let output = run_as_detected_agent(
        &[
            "fmt",
            "--dry-run",
            "--project-dir",
            project.path().to_str().unwrap(),
        ],
        cwd.path(),
    );

    assert!(output.status.success(), "{}", stderr_of(&output));
}

#[test]
fn selected_project_does_not_use_cwd_skill() {
    let cwd = project_with_skill(&common::installed_skill_content());
    let project = tempfile::tempdir().unwrap();
    let source_dir = project.path().join("baml_src");
    fs::create_dir_all(&source_dir).unwrap();
    fs::write(
        source_dir.join("main.baml"),
        "function main() -> string { \"hello\" }\n",
    )
    .unwrap();

    let output = run_as_detected_agent(
        &["check", "--project-dir", project.path().to_str().unwrap()],
        cwd.path(),
    );
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_ERROR), "{stderr}");
}

#[test]
fn off_bypasses_agent_skill_validation() {
    let project = tempfile::tempdir().unwrap();
    let output = command("off", &["init"], project.path())
        .env("AGENT", "1")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);

    assert!(output.status.success(), "{stderr}");
    assert!(!has_skill_message(&stderr), "{stderr}");
    assert!(project.path().join("baml.toml").is_file());
}

#[test]
fn missing_project_skill_prompts_install() {
    let empty = tempfile::tempdir().unwrap();
    let stderr = stderr_of(&run_args_from(&["bridge", "build"], empty.path()));

    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
    assert!(!stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
}

#[test]
fn empty_skill_directory_still_prompts_install() {
    let project = tempfile::tempdir().unwrap();
    fs::create_dir_all(project.path().join(".agents/skills/baml-core")).unwrap();

    let stderr = stderr_of(&run_args_from(&["bridge", "build"], project.path()));
    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn archived_old_skill_does_not_count_as_installed() {
    let project = tempfile::tempdir().unwrap();
    let archived = project
        .path()
        .join(".claude/skills/baml-old_skills/baml-core");
    fs::create_dir_all(&archived).unwrap();
    fs::write(archived.join("SKILL.md"), "old").unwrap();

    let stderr = stderr_of(&run_args_from(&["bridge", "build"], project.path()));
    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn stale_project_skill_prompts_upgrade() {
    let project = project_with_skill("old");
    let stderr = stderr_of(&run_args_from(&["bridge", "build"], project.path()));

    assert!(stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
    assert!(!stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn matching_project_skill_is_silent() {
    let project = project_with_skill(&common::installed_skill_content());
    let stderr = stderr_of(&run_args_from(&["bridge", "build"], project.path()));

    assert!(!has_skill_message(&stderr), "{stderr}");
}

#[test]
fn matching_project_skill_takes_precedence_over_stale_parent() {
    let tree = tempfile::tempdir().unwrap();
    let parent_skill = tree.path().join(".agents/skills/baml-core/SKILL.md");
    fs::create_dir_all(parent_skill.parent().unwrap()).unwrap();
    fs::write(parent_skill, "old").unwrap();
    let project = tree.path().join("project");
    let project_skill = project.join(".agents/skills/baml-core/SKILL.md");
    fs::create_dir_all(project_skill.parent().unwrap()).unwrap();
    fs::write(project_skill, common::installed_skill_content()).unwrap();

    let stderr = stderr_of(&run_args_from(&["bridge", "build"], &project));
    assert!(!has_skill_message(&stderr), "{stderr}");
}

#[test]
fn stale_copy_in_either_agent_directory_prompts_upgrade() {
    let project = project_with_skill(&common::installed_skill_content());
    let skill = project.path().join(".claude/skills/baml-core/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(skill, "old").unwrap();

    let stderr = stderr_of(&run_args_from(&["bridge", "build"], project.path()));
    assert!(stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
}

#[test]
fn agent_command_never_nags() {
    let empty = tempfile::tempdir().unwrap();
    let output = command("require", &["agent", "install"], empty.path())
        .env("AGENT", "1")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);

    assert!(output.status.success(), "{stderr}");
    assert!(!stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}
