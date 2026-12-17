//! End-to-end tests for the toolchain-owned BAML skill (`baml skill add` and
//! the hidden deprecated `baml agent install` alias).

mod common;

use std::{fs, path::Path, process::Command};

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

fn run_from(project: &Path, baml_home: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_baml-cli"));
    cmd.args(args)
        .current_dir(project)
        .env("HOME", project.parent().unwrap_or(project))
        .env("BAML_HOME", baml_home)
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .env("DO_NOT_TRACK", "1")
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("HTTPS_PROXY", "http://127.0.0.1:1")
        .env("ALL_PROXY", "http://127.0.0.1:1")
        .env("NO_PROXY", "")
        .env_remove("CI");
    for var in AGENT_VARS {
        cmd.env_remove(var);
    }
    cmd.output().unwrap()
}

#[test]
fn init_warns_then_skill_add_silences_authoring_commands() {
    let tree = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let project = tree.path().join("project");
    fs::create_dir_all(&project).unwrap();

    let output = run_from(&project, baml_home.path(), &["init"]);
    assert!(
        output.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no BAML skill is installed in this project")
            && stderr.contains("baml skill add"),
        "{stderr}"
    );

    let output = run_from(&project, baml_home.path(), &["skill", "add"]);
    assert!(
        output.status.success(),
        "skill add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains(".agents/skills/baml-core/SKILL.md") && stdout.contains("do not auto-load"),
        "{stdout}"
    );
    let expected = common::installed_skill_content();
    for dir in [".agents/skills", ".claude/skills"] {
        assert_eq!(
            fs::read_to_string(project.join(dir).join("baml-core/SKILL.md")).unwrap(),
            expected
        );
    }

    // `fmt --dry-run` is an authoring command gated by the same skill check,
    // without paying for compilation and SDK generation just to prove the
    // freshly installed skill is accepted.
    let output = run_from(&project, baml_home.path(), &["fmt", "--dry-run"]);
    assert!(
        output.status.success(),
        "fmt --dry-run failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("BAML skill") && !stderr.contains("baml skill add"),
        "{stderr}"
    );
}

#[test]
fn skill_add_is_network_independent_and_archives_the_previous_skill() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();
    let expected = common::installed_skill_content();
    for dir in [".agents/skills", ".claude/skills"] {
        let skill = project.path().join(dir).join("baml-core/SKILL.md");
        fs::create_dir_all(skill.parent().unwrap()).unwrap();
        fs::write(skill, "old").unwrap();
    }

    let output = run_from(project.path(), baml_home.path(), &["skill", "add"]);
    assert!(
        output.status.success(),
        "skill add failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    for dir in [".agents/skills", ".claude/skills"] {
        let root = project.path().join(dir);
        assert_eq!(
            fs::read_to_string(root.join("baml-core/SKILL.md")).unwrap(),
            expected
        );
        assert_eq!(
            fs::read_to_string(root.join("baml-old_skills/baml-core/SKILL.md")).unwrap(),
            "old"
        );
    }
}

#[test]
fn deprecated_agent_install_alias_warns_and_installs() {
    let project = tempfile::tempdir().unwrap();
    let baml_home = tempfile::tempdir().unwrap();

    let output = run_from(project.path(), baml_home.path(), &["agent", "install"]);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "agent install failed: {stderr}");
    assert!(
        stderr.contains("`baml agent install` has been renamed to `baml skill add`"),
        "{stderr}"
    );

    let expected = common::installed_skill_content();
    for dir in [".agents/skills", ".claude/skills"] {
        assert_eq!(
            fs::read_to_string(project.path().join(dir).join("baml-core/SKILL.md")).unwrap(),
            expected
        );
    }
}
