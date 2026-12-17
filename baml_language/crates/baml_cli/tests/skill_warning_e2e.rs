//! End-to-end tests for local embedded-skill validation, 3-command escalation,
//! 10-minute reset, CI suppression, and detected-agent enforcement.

mod common;

use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

const SKILL_OUTDATED_WARNING: &str = "the installed BAML skill does not match this toolchain";
const SKILL_MISSING_WARNING: &str = "no BAML skill is installed in this project";
const SKILL_OUTDATED_ERROR: &str = "the installed BAML skill does not match this toolchain";
const SKILL_MISSING_ERROR: &str = "the BAML skill for this toolchain";

const AGENT_VARS: &[&str] = &[
    "CLAUDECODE",
    "CODEX_SANDBOX",
    "PI_CODING_AGENT",
    "OPENCODE_CLIENT",
    "AI_AGENT",
    "CURSOR_TRACE_ID",
    "REPL_ID",
    "ANTIGRAVITY_AGENT",
    "AGENT",
    "DEV_BAML_CLI_DISABLE_AGENT_DETECTION",
];

fn project_with_skill(content: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let skill_dir = dir.path().join(".agents/skills/baml-core");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(skill_dir.join("SKILL.md"), content).unwrap();
    dir
}

fn base_command(args: &[&str], cwd: &Path, baml_home: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_baml-cli"));
    command
        .args(args)
        .current_dir(cwd)
        .env("HOME", cwd.parent().unwrap_or(cwd))
        .env("BAML_HOME", baml_home)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DO_NOT_TRACK", "1")
        .env_remove("CI");
    for variable in AGENT_VARS {
        command.env_remove(variable);
    }
    command
}

fn run_undetected(args: &[&str], cwd: &Path, baml_home: &Path) -> Output {
    base_command(args, cwd, baml_home).output().unwrap()
}

fn run_as_detected_agent(args: &[&str], cwd: &Path, baml_home: &Path) -> Output {
    base_command(args, cwd, baml_home)
        .env("AGENT", "1")
        .output()
        .unwrap()
}

fn counter_state_files(state_dir: &Path) -> Vec<std::path::PathBuf> {
    fs::read_dir(state_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("json"))
        .collect()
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
    let baml_home = tempfile::tempdir().unwrap();

    for args in [["telemetry"].as_slice(), ["help", "check"].as_slice()] {
        let stderr = stderr_of(&run_undetected(args, empty.path(), baml_home.path()));
        assert!(!has_skill_message(&stderr), "{stderr}");
    }
}

#[test]
fn detected_agent_cannot_run_without_skill() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let output = run_as_detected_agent(&["init"], project.path(), baml_home.path());
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_ERROR), "{stderr}");
    assert!(stderr.contains("Why:"), "{stderr}");
    assert!(stderr.contains("baml skill add"), "{stderr}");
    assert!(!stderr.contains("--agent-skill-check"), "{stderr}");
    assert!(!stderr.contains("CI=true"), "{stderr}");
    assert!(!project.path().join("baml.toml").exists());
}

#[test]
fn antigravity_agent_env_var_is_detected() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let output = base_command(&["init"], project.path(), baml_home.path())
        .env("ANTIGRAVITY_AGENT", "1")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_ERROR), "{stderr}");
    assert!(!project.path().join("baml.toml").exists());
}

#[test]
fn detected_agent_rejects_outdated_skill() {
    let project = project_with_skill("old");
    let baml_home = tempfile::tempdir().unwrap();
    let output = run_as_detected_agent(&["init"], project.path(), baml_home.path());
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_OUTDATED_ERROR), "{stderr}");
    assert!(stderr.contains("skill version unknown"), "{stderr}");
    assert!(stderr.contains("baml skill add"), "{stderr}");
    assert!(!stderr.contains("--agent-skill-check"), "{stderr}");
    assert!(!project.path().join("baml.toml").exists());
}

/// In a workspace, installing without a folder goes to the top. The command in
/// the error replaces the copy that is in the way.
#[test]
fn the_error_about_an_outdated_skill_names_the_folder_it_is_in() {
    let workspace = project_with_skill(&common::installed_skill_content());
    let baml_home = tempfile::tempdir().unwrap();
    fs::write(workspace.path().join("baml.workspace.toml"), "").unwrap();
    let web = fs::canonicalize(workspace.path()).unwrap().join("apps/web");
    fs::create_dir_all(web.join(".agents/skills/baml-core")).unwrap();
    fs::write(web.join(".agents/skills/baml-core/SKILL.md"), "old").unwrap();
    let dry_run = ["fmt", "--dry-run"];
    let check = || run_as_detected_agent(&dry_run, &web, baml_home.path());

    let stderr = stderr_of(&check());
    // Windows canonicalizes to a `\\?\` path, which messages don't show.
    let shown = web.to_str().unwrap().trim_start_matches(r"\\?\");
    let install = ["skill", "add", "--project-dir", shown];
    // The folder is quoted if its name needs it.
    assert!(
        stderr.contains("`baml skill add --project-dir ") && stderr.contains(shown),
        "{stderr}"
    );
    let installed = run_as_detected_agent(&install, &web, baml_home.path());
    assert!(installed.status.success(), "{}", stderr_of(&installed));
    assert!(!has_skill_message(&stderr_of(&check())));
}

#[test]
fn matching_skill_allows_detected_agent() {
    let project = project_with_skill(&common::installed_skill_content());
    let baml_home = tempfile::tempdir().unwrap();
    let output = run_as_detected_agent(&["init"], project.path(), baml_home.path());

    assert!(output.status.success(), "{}", stderr_of(&output));
    assert!(project.path().join("baml.toml").is_file());
}

#[test]
fn selected_project_uses_its_skill() {
    let cwd = tempfile::tempdir().unwrap();
    let project = project_with_skill(&common::installed_skill_content());
    let baml_home = tempfile::tempdir().unwrap();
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
        baml_home.path(),
    );

    assert!(output.status.success(), "{}", stderr_of(&output));
}

#[test]
fn selected_project_does_not_use_cwd_skill() {
    let cwd = project_with_skill(&common::installed_skill_content());
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let source_dir = project.path().join("baml_src");
    fs::create_dir_all(&source_dir).unwrap();
    fs::write(
        source_dir.join("main.baml"),
        "function main() -> string { \"hello\" }\n",
    )
    .unwrap();

    let project_arg = project.path().to_str().unwrap();
    let canonical_project = dunce::canonicalize(project.path()).unwrap();
    let output = run_as_detected_agent(
        &["check", "--project-dir", project_arg],
        cwd.path(),
        baml_home.path(),
    );
    let stderr = stderr_of(&output);

    assert_eq!(output.status.code(), Some(1), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_ERROR), "{stderr}");
    let expected_project_arg = if cfg!(windows) {
        format!("\"{}\"", canonical_project.display())
    } else {
        canonical_project.display().to_string()
    };
    assert!(
        stderr.contains(&format!(
            "baml skill add --project-dir {expected_project_arg}"
        )),
        "{stderr}"
    );
}

#[test]
fn nested_project_dir_recovery_targets_resolved_project_root() {
    let cwd = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let source_dir = project.path().join("baml_src");
    fs::create_dir_all(&source_dir).unwrap();
    fs::write(
        source_dir.join("main.baml"),
        "function main() -> string { \"hello\" }\n",
    )
    .unwrap();

    let canonical_root = dunce::canonicalize(project.path()).unwrap();
    let nested_arg = source_dir.to_str().unwrap();

    // Detected agent targeting nested `P/baml_src` is told to add the skill at `P`, not `P/baml_src`.
    let blocked = run_as_detected_agent(
        &["fmt", "--dry-run", "--project-dir", nested_arg],
        cwd.path(),
        baml_home.path(),
    );
    let blocked_stderr = stderr_of(&blocked);
    assert_eq!(blocked.status.code(), Some(1), "{blocked_stderr}");
    let expected_root_arg = if cfg!(windows) {
        format!("\"{}\"", canonical_root.display())
    } else {
        canonical_root.display().to_string()
    };
    assert!(
        blocked_stderr.contains(&format!("baml skill add --project-dir {expected_root_arg}")),
        "{blocked_stderr}"
    );
    assert!(
        blocked_stderr.contains(
            &canonical_root
                .join(".agents")
                .join("skills")
                .join("baml-core")
                .join("SKILL.md")
                .display()
                .to_string()
        ),
        "{blocked_stderr}"
    );

    // Following the exact suggested command installs into `P` and unblocks retrying `P/baml_src`.
    let add = run_as_detected_agent(
        &[
            "skill",
            "add",
            "--project-dir",
            canonical_root.to_str().unwrap(),
        ],
        cwd.path(),
        baml_home.path(),
    );
    assert!(add.status.success(), "{}", stderr_of(&add));

    let retry = run_as_detected_agent(
        &["fmt", "--dry-run", "--project-dir", nested_arg],
        cwd.path(),
        baml_home.path(),
    );
    assert!(retry.status.success(), "{}", stderr_of(&retry));
}

#[test]
fn bypass_flag_is_removed_and_rejected() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let output = base_command(
        &["--agent-skill-check", "off", "init"],
        project.path(),
        baml_home.path(),
    )
    .output()
    .unwrap();

    assert_eq!(
        output.status.code(),
        Some(2),
        "expected clap usage error, got: {}",
        stderr_of(&output)
    );
    assert!(!project.path().join("baml.toml").exists());
}

#[test]
fn undetected_mode_warns_three_times_then_errors_on_fourth_command() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    // Command 1: warns 1/3 and succeeds.
    let out1 = run_undetected(&["init"], project.path(), baml_home.path());
    let err1 = stderr_of(&out1);
    assert!(out1.status.success(), "{err1}");
    assert!(err1.contains(SKILL_MISSING_WARNING), "{err1}");
    assert!(err1.contains("warning 1/3"), "{err1}");
    assert!(err1.contains("Why:"), "{err1}");
    assert!(err1.contains("baml skill add"), "{err1}");

    // Command 2: warns 2/3 and succeeds.
    let out2 = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let err2 = stderr_of(&out2);
    assert!(out2.status.success(), "{err2}");
    assert!(err2.contains("warning 2/3"), "{err2}");

    // Command 3: warns 3/3 and succeeds.
    let out3 = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let err3 = stderr_of(&out3);
    assert!(out3.status.success(), "{err3}");
    assert!(err3.contains("warning 3/3"), "{err3}");
    assert!(err3.contains("the next command will fail"), "{err3}");

    // Command 4: fails with error and blocks execution.
    let out4 = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let err4 = stderr_of(&out4);
    assert_eq!(out4.status.code(), Some(1), "{err4}");
    assert!(err4.contains(SKILL_MISSING_ERROR), "{err4}");
    assert!(err4.contains("Why:"), "{err4}");
    assert!(err4.contains("baml skill add"), "{err4}");
    assert!(!err4.contains("--agent-skill-check"), "{err4}");

    // Installing the skill removes the persisted counter file before command 5 runs.
    let state_dir = baml_home.path().join("skill_check");
    assert_eq!(counter_state_files(&state_dir).len(), 1);
    let add = run_undetected(&["skill", "add"], project.path(), baml_home.path());
    assert!(add.status.success(), "{}", stderr_of(&add));
    assert_eq!(
        counter_state_files(&state_dir).len(),
        0,
        "`baml skill add` must clear the persisted counter"
    );

    let out5 = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let err5 = stderr_of(&out5);
    assert!(out5.status.success(), "{err5}");
    assert!(!has_skill_message(&err5), "{err5}");
}

#[test]
fn matching_skill_clears_counter_without_skill_add() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    // Reach blocked state (3 warnings -> 4th errors).
    for args in [&["init"][..], &["fmt", "--dry-run"], &["fmt", "--dry-run"]] {
        assert!(
            run_undetected(args, project.path(), baml_home.path())
                .status
                .success()
        );
    }
    assert_eq!(
        run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path())
            .status
            .code(),
        Some(1)
    );

    // Manually place a matching skill (without running `baml skill add`) and run a checked command.
    common::install_matching_skill(project.path());
    let ok = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    assert!(ok.status.success(), "{}", stderr_of(&ok));
    let state_dir = baml_home.path().join("skill_check");
    assert_eq!(
        counter_state_files(&state_dir).len(),
        0,
        "observing a matching skill must clear the persisted counter"
    );

    // Remove the skill again and confirm the counter reset back to warning 1/3.
    fs::remove_dir_all(project.path().join(".agents")).unwrap();
    let after = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let stderr = stderr_of(&after);
    assert!(after.status.success(), "{stderr}");
    assert!(stderr.contains("warning 1/3"), "{stderr}");
}

#[test]
fn counter_resets_after_ten_minutes() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    // Reach blocked state (3 warnings -> 4th errors).
    assert!(
        run_undetected(&["init"], project.path(), baml_home.path())
            .status
            .success()
    );
    assert!(
        run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path())
            .status
            .success()
    );
    assert!(
        run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path())
            .status
            .success()
    );
    assert_eq!(
        run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path())
            .status
            .code(),
        Some(1)
    );

    // Backdate every recorded timestamp in the counter file by >10 minutes.
    let state_dir = baml_home.path().join("skill_check");
    let entries = counter_state_files(&state_dir);
    assert_eq!(entries.len(), 1, "expected 1 state file, got {entries:?}");
    fs::write(&entries[0], r#"{"version":1,"timestamps":[100,110,120]}"#).unwrap();

    // Next command resets to warning 1/3 and succeeds.
    let after = run_undetected(&["fmt", "--dry-run"], project.path(), baml_home.path());
    let stderr = stderr_of(&after);
    assert!(after.status.success(), "{stderr}");
    assert!(stderr.contains("warning 1/3"), "{stderr}");
}

#[test]
fn ci_true_never_warns_or_errors_even_with_agent_env() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    for ci_value in ["true", "1"] {
        let mut cmd = base_command(&["init"], project.path(), baml_home.path());
        cmd.env("CI", ci_value).env("AGENT", "1");
        let output = cmd.output().unwrap();
        let stderr = stderr_of(&output);
        assert!(!has_skill_message(&stderr), "CI={ci_value}: {stderr}");
    }

    // Run 5 checked commands with CI=true + AGENT=1: never warns, never errors,
    // and never creates any counter state files.
    for _ in 0..5 {
        let output = base_command(&["fmt", "--dry-run"], project.path(), baml_home.path())
            .env("CI", "true")
            .env("AGENT", "1")
            .output()
            .unwrap();
        let stderr = stderr_of(&output);
        assert!(output.status.success(), "{stderr}");
        assert!(!has_skill_message(&stderr), "{stderr}");
    }
    assert!(
        !baml_home.path().join("skill_check").exists(),
        "CI=true must not write counter state"
    );
}

#[test]
fn ci_false_does_not_suppress_skill_check() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    let output = base_command(&["init"], project.path(), baml_home.path())
        .env("CI", "false")
        .output()
        .unwrap();
    let stderr = stderr_of(&output);
    assert!(output.status.success(), "{stderr}");
    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn missing_project_skill_prompts_install() {
    let empty = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        empty.path(),
        baml_home.path(),
    ));

    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
    assert!(!stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
}

#[test]
fn empty_skill_directory_still_prompts_install() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    fs::create_dir_all(project.path().join(".agents/skills/baml-core")).unwrap();

    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        project.path(),
        baml_home.path(),
    ));
    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn archived_old_skill_does_not_count_as_installed() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let archived = project
        .path()
        .join(".claude/skills/baml-old_skills/baml-core");
    fs::create_dir_all(&archived).unwrap();
    fs::write(archived.join("SKILL.md"), "old").unwrap();

    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        project.path(),
        baml_home.path(),
    ));
    assert!(stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn stale_project_skill_prompts_upgrade() {
    let project = project_with_skill("old");
    let baml_home = tempfile::tempdir().unwrap();
    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        project.path(),
        baml_home.path(),
    ));

    assert!(stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
    assert!(!stderr.contains(SKILL_MISSING_WARNING), "{stderr}");
}

#[test]
fn matching_project_skill_is_silent() {
    let project = project_with_skill(&common::installed_skill_content());
    let baml_home = tempfile::tempdir().unwrap();
    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        project.path(),
        baml_home.path(),
    ));

    assert!(!has_skill_message(&stderr), "{stderr}");
}

#[test]
fn matching_project_skill_takes_precedence_over_stale_parent() {
    let tree = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let parent_skill = tree.path().join(".agents/skills/baml-core/SKILL.md");
    fs::create_dir_all(parent_skill.parent().unwrap()).unwrap();
    fs::write(parent_skill, "old").unwrap();
    let project = tree.path().join("project");
    let project_skill = project.join(".agents/skills/baml-core/SKILL.md");
    fs::create_dir_all(project_skill.parent().unwrap()).unwrap();
    fs::write(project_skill, common::installed_skill_content()).unwrap();

    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        &project,
        baml_home.path(),
    ));
    assert!(!has_skill_message(&stderr), "{stderr}");
}

#[test]
fn stale_copy_in_either_agent_directory_prompts_upgrade() {
    let project = project_with_skill(&common::installed_skill_content());
    let baml_home = tempfile::tempdir().unwrap();
    let skill = project.path().join(".claude/skills/baml-core/SKILL.md");
    fs::create_dir_all(skill.parent().unwrap()).unwrap();
    fs::write(skill, "old").unwrap();

    let stderr = stderr_of(&run_undetected(
        &["bridge", "build"],
        project.path(),
        baml_home.path(),
    ));
    assert!(stderr.contains(SKILL_OUTDATED_WARNING), "{stderr}");
}

#[test]
fn skill_add_and_deprecated_agent_install_never_nag() {
    let empty = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    let add = run_as_detected_agent(&["skill", "add"], empty.path(), baml_home.path());
    let add_stderr = stderr_of(&add);
    assert!(add.status.success(), "{add_stderr}");
    assert!(!has_skill_message(&add_stderr), "{add_stderr}");

    let alias_dir = tempfile::tempdir().unwrap();
    let alias = run_as_detected_agent(&["agent", "install"], alias_dir.path(), baml_home.path());
    let alias_stderr = stderr_of(&alias);
    assert!(alias.status.success(), "{alias_stderr}");
    assert!(!has_skill_message(&alias_stderr), "{alias_stderr}");
    assert!(
        alias_stderr.contains("`baml agent install` has been renamed to `baml skill add`"),
        "{alias_stderr}"
    );
}
