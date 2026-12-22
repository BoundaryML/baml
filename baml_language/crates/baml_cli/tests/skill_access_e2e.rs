//! Coding agents read the BAML skill before they use BAML. People and CI never
//! notice.

mod common;

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const UNFORMATTED: &str = "function answer() -> int {   42   }\n";
const BLOCKED: &str = "read the BAML skill before using BAML";
const REMINDER: &str = "note for AI agents";

/// What Codex sets. A subagent has a thread of its own and its parent's session.
const CODEX: &[(&str, &str)] = &[
    ("CODEX_CI", "1"),
    ("CODEX_THREAD_ID", "thread-1"),
    ("CODEX_SESSION_ID", "thread-1"),
];
const CODEX_SUBAGENT: &[(&str, &str)] = &[
    ("CODEX_CI", "1"),
    ("CODEX_THREAD_ID", "thread-2"),
    ("CODEX_SESSION_ID", "thread-1"),
];
const OTHER_CODEX: &[(&str, &str)] = &[
    ("CODEX_CI", "1"),
    ("CODEX_THREAD_ID", "thread-3"),
    ("CODEX_SESSION_ID", "thread-3"),
];
const CLAUDE: &[(&str, &str)] = &[("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "session-1")];
const GEMINI: &[(&str, &str)] = &[("GEMINI_CLI", "1")];

/// A project, and a machine whose temp folder nothing else uses.
struct Machine {
    root: tempfile::TempDir,
}

impl Machine {
    fn new() -> Self {
        let machine = Self {
            root: tempfile::tempdir().unwrap(),
        };
        fs::create_dir_all(machine.project().join("baml_src")).unwrap();
        fs::create_dir_all(machine.temp()).unwrap();
        fs::write(
            machine.project().join("baml.toml"),
            "[package]\nname = \"shop\"\n",
        )
        .unwrap();
        fs::write(machine.source(), UNFORMATTED).unwrap();
        machine
    }

    fn project(&self) -> PathBuf {
        self.root.path().join("shop")
    }

    fn source(&self) -> PathBuf {
        self.project().join("baml_src/main.baml")
    }

    fn temp(&self) -> PathBuf {
        self.root.path().join("temp")
    }

    fn run(&self, caller: &[(&str, &str)], args: &[&str]) -> Output {
        self.run_in(&self.project(), caller, args)
    }

    fn run_in(&self, folder: &Path, caller: &[(&str, &str)], args: &[&str]) -> Output {
        let mut command = Command::new(common::baml_cli());
        // A clean environment: these tests may themselves be run by an agent.
        command.env_clear();
        for name in ["PATH", "SystemRoot", "USERPROFILE"] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .args(args)
            .current_dir(folder)
            .env("HOME", self.root.path())
            .env("BAML_HOME", self.root.path().join("baml_home"))
            .env("TMPDIR", self.temp())
            .env("TMP", self.temp())
            .env("TEMP", self.temp())
            .env("BAML_CLI_ALLOW_DIRECT", "1")
            .env("DO_NOT_TRACK", "1")
            .envs(caller.iter().copied())
            .output()
            .unwrap()
    }

    fn has_records(&self) -> bool {
        fs::read_dir(self.temp()).unwrap().any(|entry| {
            let name = entry.unwrap().file_name();
            name.to_string_lossy().starts_with(".baml")
        })
    }
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn assert_blocked(output: &Output) {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(stderr(output).contains(BLOCKED), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

fn assert_silent_success(output: &Output) {
    assert!(output.status.success(), "{output:?}");
    let stderr = stderr(output);
    assert!(
        !stderr.contains(BLOCKED) && !stderr.contains(REMINDER),
        "{stderr}"
    );
}

#[test]
fn a_blocked_command_does_nothing_until_the_agent_reads_the_skill() {
    let machine = Machine::new();
    assert_blocked(&machine.run(CODEX, &["fmt"]));
    assert_eq!(fs::read_to_string(machine.source()).unwrap(), UNFORMATTED);
    assert_blocked(&machine.run(CODEX, &["test", "--output-format", "json"]));

    let shown = machine.run(CODEX, &["skill", "show"]);
    assert_silent_success(&shown);
    let guide = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(guide.starts_with(&format!("# BAML {}", baml_version::CANONICAL_VERSION)));

    assert_silent_success(&machine.run(CODEX, &["fmt"]));
    assert_ne!(fs::read_to_string(machine.source()).unwrap(), UNFORMATTED);
}

#[test]
fn one_topic_does_not_count_as_the_skill() {
    let machine = Machine::new();
    let shown = machine.run(CODEX, &["skill", "show", "style"]);
    assert!(String::from_utf8_lossy(&shown.stdout).starts_with("# Style rules"));
    assert_blocked(&machine.run(CODEX, &["check"]));
}

#[test]
fn every_conversation_reads_it_for_itself() {
    let machine = Machine::new();
    machine.run(CODEX, &["skill", "show"]);
    assert_silent_success(&machine.run(CODEX, &["check"]));
    assert_blocked(&machine.run(OTHER_CODEX, &["check"]));
    assert_blocked(&machine.run(CLAUDE, &["check"]));
}

/// Subagents working in parallel don't each read the guide again.
#[test]
fn subagents_use_the_guide_their_parent_read() {
    let machine = Machine::new();
    assert_blocked(&machine.run(CODEX_SUBAGENT, &["check"]));
    machine.run(CODEX, &["skill", "show"]);
    let checked = machine.run(CODEX_SUBAGENT, &["check"]);
    assert!(checked.status.success(), "{checked:?}");
    assert!(!stderr(&checked).contains(BLOCKED), "{checked:?}");
}

/// Install steps, build scripts and benchmarks build and run BAML for agents
/// that may not be working on it: they are reminded, never stopped.
#[test]
fn building_and_running_only_remind_agents() {
    let machine = Machine::new();
    let built = machine.run(CODEX, &["build", "--help"]);
    assert!(built.status.success(), "{built:?}");
    let ran = machine.run(CODEX, &["run", "-e", "1 + 1"]);
    assert!(ran.status.success(), "{ran:?}");
    assert!(stderr(&ran).contains(REMINDER), "{ran:?}");
    assert_blocked(&machine.run(CODEX, &["check"]));
}

#[test]
fn people_and_ci_notice_nothing() {
    let machine = Machine::new();
    for caller in [&[][..], &[("CI", "true")]] {
        assert_silent_success(&machine.run(caller, &["check"]));
        assert_silent_success(&machine.run(caller, &["skill", "show"]));
    }
    assert!(!machine.has_records());
}

#[test]
fn an_agent_in_ci_is_blocked_too() {
    let machine = Machine::new();
    let caller = [CODEX, &[("CI", "true")]].concat();
    assert_blocked(&machine.run(&caller, &["check"]));
}

#[test]
fn commands_that_need_no_skill_stay_open() {
    let machine = Machine::new();
    for args in [
        &["describe", "Array"][..],
        &["help", "check"],
        &["telemetry"],
        &["skill", "status"],
    ] {
        let folder = machine.root.path();
        assert_silent_success(&machine.run_in(folder, CODEX, args));
    }
}

/// An agent that hasn't read the skill can start a project, and hears of it.
#[test]
fn starting_a_project_says_to_read_the_skill() {
    let machine = Machine::new();
    let folder = machine.root.path();
    let created = machine.run_in(folder, CODEX, &["new", "codex"]);
    assert!(created.status.success(), "{created:?}");
    let next = "Next: run `baml skill show` before writing BAML";
    assert!(stderr(&created).contains(next), "{created:?}");
    let text = fs::read_to_string(folder.join("codex/AGENTS.md")).unwrap();
    assert!(text.contains("`baml skill show`"), "{text}");
    assert!(!folder.join("codex/CLAUDE.md").exists());

    let created = machine.run_in(folder, &[], &["new", "person"]);
    assert!(created.status.success(), "{created:?}");
    assert!(!stderr(&created).contains("baml skill show"), "{created:?}");

    machine.run_in(folder, CODEX, &["skill", "show"]);
    let created = machine.run_in(folder, CODEX, &["new", "again"]);
    assert!(!stderr(&created).contains(next), "{created:?}");
}

/// The folder the message names is where the agent works next.
#[test]
fn an_agent_without_an_id_can_follow_the_next_step() {
    let machine = Machine::new();
    let created = machine.run_in(machine.root.path(), GEMINI, &["new", "store"]);
    let project = machine.root.path().join("store").canonicalize().unwrap();
    let project = dunce::simplified(&project).to_str().unwrap();
    assert!(
        stderr(&created).contains(&format!("`baml skill show --project-dir {project}`")),
        "{created:?}"
    );
    machine.run_in(
        machine.root.path(),
        GEMINI,
        &["skill", "show", "--project-dir", project],
    );
    assert_silent_success(&machine.run_in(Path::new(project), GEMINI, &["check"]));
}

/// Claude Code reads `CLAUDE.md` where there is one. The rest of it stays
/// the user's.
#[test]
fn a_claude_file_gets_the_block_too() {
    let machine = Machine::new();
    let claude_file = machine.project().join("CLAUDE.md");
    fs::write(&claude_file, "# Ours\n").unwrap();
    let added = machine.run(&[], &["skill", "add"]);
    assert!(added.status.success(), "{added:?}");
    let text = fs::read_to_string(&claude_file).unwrap();
    assert!(text.starts_with("# Ours\n\n<!-- BEGIN BAML"), "{text}");
    assert!(text.contains("`baml skill show`"), "{text}");
}

#[test]
fn an_agent_without_an_id_is_told_which_folder_to_name() {
    let machine = Machine::new();
    let folder = machine.project().join("baml_src");
    let blocked = machine.run_in(&folder, GEMINI, &["check"]);
    assert_blocked(&blocked);
    let project = machine.project().canonicalize().unwrap();
    let project = dunce::simplified(&project).to_str().unwrap();
    assert!(
        stderr(&blocked).contains(&format!("`baml skill show --project-dir {project}`")),
        "{blocked:?}"
    );

    // As the message says, from anywhere.
    machine.run_in(
        machine.root.path(),
        GEMINI,
        &["skill", "show", "--project-dir", project],
    );
    assert_silent_success(&machine.run_in(&folder, GEMINI, &["check"]));
}

#[test]
fn an_unnamed_agent_is_only_reminded() {
    let machine = Machine::new();
    let caller = &[("AGENT", "1")];
    let checked = machine.run(caller, &["check"]);
    assert!(checked.status.success(), "{checked:?}");
    assert!(stderr(&checked).contains(REMINDER), "{checked:?}");
    machine.run(caller, &["skill", "show"]);
    assert_silent_success(&machine.run(caller, &["check"]));
}

#[cfg(unix)]
#[test]
fn an_agent_that_can_write_nowhere_is_only_reminded() {
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let machine = Machine::new();
    // Root can write anywhere, so there is no folder it can't save in.
    if fs::metadata(machine.temp()).unwrap().uid() == 0 {
        return;
    }
    fs::set_permissions(machine.temp(), fs::Permissions::from_mode(0o500)).unwrap();
    let shown = machine.run(CODEX, &["skill", "show"]);
    let checked = machine.run(CODEX, &["check"]);
    fs::set_permissions(machine.temp(), fs::Permissions::from_mode(0o700)).unwrap();
    assert!(shown.status.success() && !shown.stdout.is_empty());
    assert!(checked.status.success(), "{checked:?}");
    assert!(stderr(&checked).contains(REMINDER), "{checked:?}");
}

/// Subagents get in on the guide the agent that started them read, so one
/// that didn't read it is asked after a mistake.
#[test]
fn a_possible_subagent_is_asked_after_a_failed_check() {
    let machine = Machine::new();
    fs::write(machine.source(), "function answer() -> int { \"no\" }\n").unwrap();
    for (caller, is_asked) in [(CLAUDE, true), (CODEX, true), (GEMINI, false)] {
        machine.run(caller, &["skill", "show"]);
        let checked = machine.run(caller, &["check"]);
        assert_eq!(checked.status.code(), Some(1), "{checked:?}");
        assert_eq!(
            stderr(&checked).contains("haven't read the BAML skill in this conversation"),
            is_asked,
            "{checked:?}"
        );
    }
}

#[test]
fn ids_are_never_stored_or_shown() {
    let machine = Machine::new();
    machine.run(CODEX, &["skill", "show"]);
    let status = machine.run(CODEX, &["skill", "status"]);
    let status = String::from_utf8_lossy(&status.stdout).into_owned();
    assert!(
        status.contains("codex") && status.contains("shown"),
        "{status}"
    );
    assert!(!status.contains("thread-1"), "{status}");
    assert!(machine.has_records());
}
