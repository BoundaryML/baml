//! `baml skill`: how coding agents learn the BAML of this toolchain.
//!
//! The installed skill, and the lines added to `AGENTS.md`, only say to run
//! `baml skill show`, which prints the guide compiled into the CLI. So what is
//! in the project never goes stale.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use baml_env::caller::Caller;
use clap::Args;
use serde::Serialize;

use crate::{
    access::{AccessRule, Pass, RecordScope, SHOW_SKILL, SkillRecord, SkillStatus},
    output::{Command, CommandContext, Outcome, Report, Style, layout::Fields},
    skill_guide::{self, SkillTopic},
};

/// What every agent is told first, in the skill and in `AGENTS.md`.
const INTRO: &str = include_str!("../../../../skills/baml/intro.md");
/// When agents load the skill.
const SKILL_DESCRIPTION: &str =
    "Use when writing, editing, reviewing or debugging BAML code, or running the baml CLI.";
const AGENTS_FILE: &str = "AGENTS.md";
/// Where our part of `AGENTS.md` begins and ends. `baml skill add` replaces
/// what is between them; the rest of the file is the user's.
const BLOCK_BEGIN: &str =
    "<!-- BEGIN BAML: written by `baml skill add`, which replaces everything up to END BAML -->";
const BLOCK_END: &str = "<!-- END BAML -->";
/// Skills that earlier toolchains installed. When the skill changes, its old
/// text goes here, so projects that still have it are told to run
/// `baml skill add`. A file that matches none of these was edited by someone,
/// and is left alone.
const PAST_POINTERS: &[&str] = &[
    "---\nname: baml\ndescription: Use when writing, editing, reviewing or debugging BAML code, or running the baml CLI.\n---\n\nRun `baml skill show` and follow it before working with BAML.\nIt prints the guide for the BAML version installed here.\nFor one topic, run `baml skill show <topic>`.\n",
];
/// What earlier toolchains added to `AGENTS.md`, without markers.
const PAST_AGENTS_LINES: &[&str] = &[
    "## BAML\n\nBAML isn't TypeScript, and it has changed since AI models were trained on it.\nRun `baml skill show` before you write, edit or review `.baml` files.\n",
];

/// The skill `baml skill add` installs: only the intro, which points at the
/// guide, so an installed copy can't hold guidance for another version.
fn pointer_skill() -> String {
    format!("---\nname: {SKILL_NAME}\ndescription: {SKILL_DESCRIPTION}\n---\n\n{INTRO}")
}

/// Our part of `AGENTS.md`.
fn agents_block() -> String {
    format!("{BLOCK_BEGIN}\n{INTRO}{BLOCK_END}\n")
}
/// Claude Code reads `.claude/skills`, other agents `.agents/skills`.
const SKILLS_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];
const SKILL_NAME: &str = "baml";
/// The skill older toolchains installed, with the whole guide in it.
const RETIRED_SKILL_NAME: &str = "baml-core";
/// Where they kept the copy they replaced. Agents don't look for skills this
/// deep.
const OLD_SKILLS_DIR: &str = "baml-old_skills";

#[derive(clap::Subcommand, Clone, Debug)]
pub(crate) enum SkillCommand {
    #[command(about = "Add the BAML skill to this project, for coding agents")]
    Add(SkillAddArgs),

    #[command(about = "Print the BAML guide for coding agents")]
    Show(SkillShowArgs),

    #[command(about = "Show whether the agent running this has read the guide")]
    Status(SkillStatusArgs),
}

/// Add the BAML skill to this project, for coding agents.
///
/// The skill tells them to read `baml skill show` before they work with BAML.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Add the skill:
    baml skill add

  Add it in a specific project:
    baml skill add --project-dir ./my-project")]
pub(crate) struct SkillAddArgs {}

/// Print the BAML guide for coding agents.
///
/// It matches this version of BAML. Without a topic, prints the core, which
/// lists the topics.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Print the core of the guide:
    baml skill show

  Print one topic:
    baml skill show style")]
pub(crate) struct SkillShowArgs {
    /// One part of the guide that the core leaves out.
    #[arg(value_enum, value_name = "TOPIC")]
    pub topic: Option<SkillTopic>,
}

/// Show whether the agent running this has read the guide.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  See who BAML thinks is running it:
    baml skill status")]
pub(crate) struct SkillStatusArgs {}

/// What `baml skill add` did.
#[derive(Debug, Serialize)]
pub(crate) struct SkillAdded {
    pub root: PathBuf,
    /// Skill files, relative to `root`.
    pub skills: Vec<PathBuf>,
    /// Whether lines were added to `AGENTS.md`, which may have had them.
    pub agents_file_changed: bool,
    /// Folders of older skills that were moved, relative to `root`.
    pub moved: Vec<MovedSkill>,
}

#[derive(Debug, Serialize)]
pub(crate) struct MovedSkill {
    pub from: PathBuf,
    pub to: PathBuf,
}

impl Report for SkillAdded {
    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        writeln!(
            out,
            "Added the BAML skill in {}:",
            dunce::simplified(&self.root).display()
        )?;
        for file in &self.skills {
            writeln!(out, "  {}", file.display())?;
        }
        if self.agents_file_changed {
            writeln!(out, "  {AGENTS_FILE}")?;
        }
        for moved in &self.moved {
            writeln!(
                out,
                "Moved the old skill {} to {}",
                moved.from.display(),
                moved.to.display()
            )?;
        }
        Ok(())
    }
}

impl Command for SkillAddArgs {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = SkillAdded;

    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<SkillAdded>> {
        let root = match &cx.project_dir {
            Some(dir) => explicit_install_root(dir)?,
            None => detect_install_root()?,
        };
        Ok(Outcome::ok(install(root)?))
    }
}

/// The guide, or one topic of it.
#[derive(Debug, Serialize)]
pub(crate) struct Guide {
    version: &'static str,
    text: String,
}

impl Report for Guide {
    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        out.write_all(self.text.as_bytes())
    }
}

impl Command for SkillShowArgs {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = Guide;

    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<Guide>> {
        // Only the core lets an agent use BAML: a topic doesn't say how to
        // work with it. Nowhere to save this is fine: the agent then gets
        // reminders instead of being blocked.
        if let (None, Some(agent)) = (self.topic, cx.caller.agent()) {
            let _ = SkillRecord::of(agent, cx.project_dir.as_deref()).save();
        }
        if cx.caller.agent().is_some() {
            warn_if_pointer_outdated(cx.project_dir.as_deref());
        }
        Ok(Outcome::ok(Guide {
            version: baml_version::CANONICAL_VERSION,
            text: match self.topic {
                Some(topic) => topic.text().to_owned(),
                None => skill_guide::core(),
            },
        }))
    }
}

/// Who runs the CLI, and whether BAML will ask them to read the guide.
#[derive(Debug, Serialize)]
pub(crate) struct AccessReport {
    version: &'static str,
    caller: &'static str,
    is_ci: bool,
    outdated_skill_files: Vec<PathBuf>,
    agent: Option<AgentReport>,
}

#[derive(Debug, Serialize)]
struct AgentReport {
    name: String,
    detected_by: &'static str,
    remembered_by: &'static str,
    skill: SkillStatus,
    record: PathBuf,
}

impl Report for AccessReport {
    fn text(&self, out: &mut dyn Write, style: &Style) -> io::Result<()> {
        let mut fields = vec![("BAML".into(), self.version.to_owned())];
        if !self.outdated_skill_files.is_empty() {
            let files = self
                .outdated_skill_files
                .iter()
                .map(|file| dunce::simplified(file).display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            fields.push((
                "skill file".into(),
                format!("outdated ({files}): run `baml skill add`"),
            ));
        }
        let Some(agent) = &self.agent else {
            fields.push(("caller".into(), self.caller.to_owned()));
            fields.push(("skill".into(), "not needed".to_owned()));
            return Fields::new(fields).write(out, style);
        };
        let skill = match agent.skill {
            SkillStatus::Shown => "shown".to_owned(),
            SkillStatus::NotShown => format!("not shown: run `{SHOW_SKILL}`"),
            SkillStatus::CannotSave => "unknown: the record can't be written".to_owned(),
        };
        fields.extend([
            (
                "caller".into(),
                format!("agent {} (from {})", agent.name, agent.detected_by),
            ),
            ("remembered by".into(), agent.remembered_by.to_owned()),
            ("skill".into(), skill),
            ("record".into(), agent.record.display().to_string()),
        ]);
        Fields::new(fields).write(out, style)
    }
}

impl Command for SkillStatusArgs {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = AccessReport;

    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<AccessReport>> {
        let agent = cx.caller.agent().map(|agent| {
            let record = SkillRecord::of(agent, cx.project_dir.as_deref());
            AgentReport {
                name: agent.identity.label().to_owned(),
                detected_by: agent.detected_by,
                remembered_by: match record.scope {
                    RecordScope::Work(_) => "conversation and its subagents",
                    RecordScope::Project { .. } => "project, for four hours",
                },
                skill: record.status(),
                record: record.path().to_path_buf(),
            }
        });
        Ok(Outcome::ok(AccessReport {
            version: baml_version::CANONICAL_VERSION,
            caller: match &cx.caller {
                Caller::Person => "person",
                Caller::Ci => "ci",
                Caller::Agent(_) => "agent",
            },
            is_ci: cx.caller.is_ci(),
            outdated_skill_files: outdated_pointers(cx.project_dir.as_deref()),
            agent,
        }))
    }
}

/// Adds the skill for a package that was just created, unless the repo or the
/// workspace around it has it. A problem with it doesn't undo the package.
pub(crate) fn add_to_new_package(package: &Path) {
    let root = detect_install_root_in(
        package,
        git_toplevel(package).as_deref(),
        user_home_dir().as_deref(),
    );
    let top = agent_folder(Some(package));
    let has_skill = root
        .ancestors()
        .take_while(|folder| *folder == root || folder.starts_with(&top))
        .any(has_pointer);
    if has_skill {
        return;
    }
    match install(root) {
        Ok(added) => crate::reporter::Reporter::new().status(
            "Added",
            format!(
                "the BAML skill for coding agents, in {}",
                dunce::simplified(&added.root).display()
            ),
        ),
        Err(error) => crate::reporter::print_warning(format_args!(
            "couldn't add the BAML skill for coding agents: {error:#}. Run `baml skill add` to \
             try again."
        )),
    }
}

/// Pointer skills older than this toolchain's, in the folders from
/// `project_dir` up to the agent folder.
pub(crate) fn outdated_pointers(project_dir: Option<&Path>) -> Vec<PathBuf> {
    let top = agent_folder(project_dir);
    let start = project_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|start| start.canonicalize().ok())
        .unwrap_or_else(|| top.clone());
    outdated_pointers_in(&start, &top, PAST_POINTERS)
}

fn outdated_pointers_in(start: &Path, top: &Path, past_pointers: &[&str]) -> Vec<PathBuf> {
    let folders = start
        .ancestors()
        .take_while(|folder| folder.starts_with(top))
        .chain(std::iter::once(top))
        .collect::<std::collections::BTreeSet<_>>();
    let mut outdated = Vec::new();
    for folder in folders {
        for dir in SKILLS_DIRS {
            let file = folder.join(dir).join(SKILL_NAME).join("SKILL.md");
            let is_old = fs::read_to_string(&file).is_ok_and(|installed| {
                past_pointers.contains(&installed.replace("\r\n", "\n").as_str())
            });
            if is_old {
                outdated.push(file);
            }
        }
        let file = folder.join(AGENTS_FILE);
        let is_old = fs::read_to_string(&file)
            .is_ok_and(|text| agents_file_state(&text) == AgentsFileState::Outdated);
        if is_old {
            outdated.push(file);
        }
    }
    outdated
}

#[derive(Debug, PartialEq, Eq)]
enum AgentsFileState {
    Current,
    /// Our block from another version, or the lines older toolchains added.
    Outdated,
    Missing,
    /// A begin marker without an end, which we can't safely replace.
    Broken,
}

fn agents_file_state(text: &str) -> AgentsFileState {
    let text = text.replace("\r\n", "\n");
    match block_bounds(&text) {
        Some(Ok(bounds)) if text[bounds.clone()] == agents_block() => AgentsFileState::Current,
        Some(Ok(_)) => AgentsFileState::Outdated,
        Some(Err(())) => AgentsFileState::Broken,
        None if PAST_AGENTS_LINES.iter().any(|lines| text.contains(lines)) => {
            AgentsFileState::Outdated
        }
        None => AgentsFileState::Missing,
    }
}

/// Where our block is, from its begin marker through the end of its end
/// marker's line.
fn block_bounds(text: &str) -> Option<std::result::Result<std::ops::Range<usize>, ()>> {
    let start = text.find(BLOCK_BEGIN)?;
    let Some(end) = text[start..].find(BLOCK_END) else {
        return Some(Err(()));
    };
    let mut end = start + end + BLOCK_END.len();
    if text[end..].starts_with('\n') {
        end += 1;
    }
    Some(Ok(start..end))
}

/// `AGENTS.md` with our block brought up to date: replaced where it is,
/// put in place of the lines older toolchains added, or added at the end.
/// None when nothing would change.
fn updated_agents_file(text: &str) -> Result<Option<String>> {
    let text = text.replace("\r\n", "\n");
    let block = agents_block();
    let updated = match block_bounds(&text) {
        Some(Ok(bounds)) => format!("{}{block}{}", &text[..bounds.start], &text[bounds.end..]),
        Some(Err(())) => anyhow::bail!(
            "{AGENTS_FILE} has a `{BLOCK_BEGIN}` line without `{BLOCK_END}`. Remove that line, \
             or add the end line after it, then run `baml skill add` again."
        ),
        None => match PAST_AGENTS_LINES.iter().find(|lines| text.contains(*lines)) {
            Some(lines) => text.replacen(lines, &block, 1),
            None => {
                let gap = match text.as_str() {
                    "" => "",
                    text if text.ends_with("\n\n") => "",
                    text if text.ends_with('\n') => "\n",
                    _ => "\n\n",
                };
                format!("{text}{gap}{block}")
            }
        },
    };
    Ok((updated != text).then_some(updated))
}

/// Tells whoever runs `command` that the project's pointer skill is older than
/// this toolchain's.
pub(crate) fn warn_if_pointer_outdated(project_dir: Option<&Path>) {
    let outdated = outdated_pointers(project_dir);
    if let Some(file) = outdated.first() {
        crate::reporter::print_note(format_args!(
            "the BAML skill in {} is older than this toolchain's. Run `baml skill add` to \
             update it.",
            dunce::simplified(file).display()
        ));
    }
}

/// Whether agents that work in `folder` are sent to the guide.
fn has_pointer(folder: &Path) -> bool {
    SKILLS_DIRS
        .iter()
        .any(|dir| folder.join(dir).join(SKILL_NAME).join("SKILL.md").is_file())
}

/// Writes the skill into the project at `root`.
fn install(root: PathBuf) -> Result<SkillAdded> {
    let mut skills = Vec::new();
    let mut moved = Vec::new();
    for skills_dir in SKILLS_DIRS.map(Path::new) {
        let file = skills_dir.join(SKILL_NAME).join("SKILL.md");
        write_atomic(&root.join(&file), &pointer_skill())?;
        skills.push(file);
        moved.extend(retire_old_skill(&root, skills_dir)?);
    }
    let agents_file_changed = add_to_agents_file(&root)?;
    note_claude_file(&root);
    Ok(SkillAdded {
        root,
        skills,
        agents_file_changed,
        moved,
    })
}

/// Adds our block to `AGENTS.md`, or brings it up to date. The rest of the
/// file is the user's.
fn add_to_agents_file(root: &Path) -> Result<bool> {
    let path = root.join(AGENTS_FILE);
    let context = || format!("failed to update {}", path.display());
    let current = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(context),
    };
    let Some(updated) = updated_agents_file(&current).with_context(context)? else {
        return Ok(false);
    };
    write_atomic(&path, &updated).with_context(context)?;
    Ok(true)
}

/// Claude Code skips `AGENTS.md` where there is a `CLAUDE.md`. That file is the
/// user's, so only say what to add.
fn note_claude_file(root: &Path) {
    let claude_file = root.join("CLAUDE.md");
    let Ok(text) = fs::read_to_string(&claude_file) else {
        return;
    };
    let is_agents_file =
        claude_file.canonicalize().ok() == root.join(AGENTS_FILE).canonicalize().ok();
    if !is_agents_file && !text.contains("@AGENTS.md") && !text.contains(SHOW_SKILL) {
        crate::reporter::print_note(
            "note: this repo has a CLAUDE.md, so Claude Code may not read AGENTS.md.\n\
             To fix that, add the line `@AGENTS.md` to CLAUDE.md.",
        );
    }
}

/// Moves the skill of an older toolchain out of the way of agents. Moved, not
/// deleted, since someone may have edited it.
fn retire_old_skill(root: &Path, skills_dir: &Path) -> Result<Option<MovedSkill>> {
    let from = skills_dir.join(RETIRED_SKILL_NAME);
    if !root.join(&from).is_dir() {
        return Ok(None);
    }
    let to = skills_dir.join(OLD_SKILLS_DIR).join(RETIRED_SKILL_NAME);
    let target = root.join(&to);
    let context = || format!("failed to move the old skill to {}", target.display());
    if target.exists() {
        fs::remove_dir_all(&target).with_context(context)?;
    }
    fs::create_dir_all(root.join(skills_dir).join(OLD_SKILLS_DIR)).with_context(context)?;
    fs::rename(root.join(&from), &target).with_context(context)?;
    Ok(Some(MovedSkill { from, to }))
}

/// Creates or replaces `path`, so a reader never sees half of it.
fn write_atomic(path: &Path, content: &str) -> Result<()> {
    let context = || format!("failed to write {}", path.display());
    let parent = path.parent().with_context(context)?;
    fs::create_dir_all(parent).with_context(context)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).with_context(context)?;
    file.write_all(content.as_bytes()).with_context(context)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))
            .with_context(context)?;
    }
    file.persist(path).with_context(context)?;
    Ok(())
}

fn explicit_install_root(dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    dir.canonicalize()
        .with_context(|| format!("failed to resolve {}", dir.display()))
}

fn detect_install_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("failed to read current directory")?;
    let canonical = cwd
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", cwd.display()))?;
    Ok(detect_install_root_in(
        &canonical,
        git_toplevel(&canonical).as_deref(),
        user_home_dir().as_deref(),
    ))
}

/// Pick the install root for project-local agent skills.
///
/// Inside a git repo, the top of the workspace wins, else the nearest baml.toml
/// (else baml_src) owner, but the walk never leaves the repo; with no project
/// marker the repo root is used, since that is where agent harnesses discover `.claude/skills/`.
/// Outside a git repo the walk stops before the user's home directory —
/// a stray `~/baml_src` must not pull installs into `$HOME` — or, when no
/// home directory is known, doesn't leave the current directory at all; the
/// fallback is always the current directory. All inputs must be
/// pre-canonicalized.
fn detect_install_root_in(cwd: &Path, git_toplevel: Option<&Path>, home: Option<&Path>) -> PathBuf {
    // A toplevel that doesn't contain cwd (an exported GIT_DIR/GIT_WORK_TREE
    // pointing at a dotfiles worktree in $HOME) is not the project being
    // worked in; neither is one rooted at — or containing — the home
    // directory itself, which would reopen the stray-~/baml_src hole this
    // function exists to close. Ignore both rather than install there.
    let git_toplevel = git_toplevel.filter(|toplevel| {
        cwd.starts_with(toplevel) && !home.is_some_and(|home| home.starts_with(toplevel))
    });
    let ancestors: Vec<PathBuf> = match (git_toplevel, home) {
        (Some(toplevel), _) => cwd
            .ancestors()
            .take_while(|dir| dir.starts_with(toplevel))
            .map(Path::to_path_buf)
            .collect(),
        (None, Some(home)) => cwd
            .ancestors()
            .take_while(|dir| *dir != home)
            .map(Path::to_path_buf)
            .collect(),
        // No git scope and no known home boundary: a walk could climb
        // arbitrarily far and adopt a stray marker directory, so don't walk
        // at all. Installing at cwd is always safe.
        (None, None) => vec![cwd.to_path_buf()],
    };
    if let Some(top) = ancestors
        .iter()
        .find(|dir| dir.join(baml_db::BAML_WORKSPACE_TOML).is_file())
    {
        return top.clone();
    }
    baml_db::find_baml_project_root_from_ancestors(
        ancestors,
        |dir| dir.join(baml_db::BAML_TOML).is_file(),
        |dir| dir.join(baml_db::BAML_SRC_DIR).is_dir(),
    )
    .unwrap_or_else(|| match git_toplevel {
        Some(toplevel) => toplevel.to_path_buf(),
        None => cwd.to_path_buf(),
    })
}

/// The top of the git repo containing `dir`, if any. A worktree's or a
/// submodule's `.git` is a file.
fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|dir| dir.join(".git").exists())
        .map(Path::to_path_buf)
}

/// The folder that stands for the work of an agent that gives no ID: the git
/// repo, or else the project. The same from anywhere inside it.
pub(crate) fn agent_folder(project_dir: Option<&Path>) -> PathBuf {
    let start = project_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let start = start
        .canonicalize()
        .or_else(|_| std::path::absolute(&start))
        .unwrap_or(start);
    let home = user_home_dir();
    git_toplevel(&start)
        .filter(|top| !home.as_ref().is_some_and(|home| home.starts_with(top)))
        .unwrap_or_else(|| detect_install_root_in(&start, None, home.as_deref()))
}

/// The user's canonicalized home directory (`HOME`, or `USERPROFILE` on
/// Windows). Not [`baml_release::baml_home`], which is `~/.baml` state
/// storage and overridable via `BAML_HOME`.
fn user_home_dir() -> Option<PathBuf> {
    baml_env::os_var("HOME")
        .or_else(|| baml_env::os_var("USERPROFILE"))
        .map(PathBuf::from)
        .and_then(|home| home.canonicalize().ok())
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, OnceLock};

    use super::*;

    #[test]
    fn the_skill_and_agents_file_say_the_same_thing() {
        let skill = pointer_skill();
        assert!(skill.starts_with(&format!("---\nname: {SKILL_NAME}\n")));
        assert!(skill.ends_with(INTRO) && agents_block().contains(INTRO));
        assert!(INTRO.contains("`baml skill show`"));
        assert!(INTRO.len() < 1_000);
        assert!(!INTRO.contains(BLOCK_BEGIN) && !INTRO.contains(BLOCK_END));
    }

    #[test]
    fn the_skill_wording_is_pinned() {
        // Changing `intro.md` or the skill? Add the old `pointer_skill()` to
        // `PAST_POINTERS` first, so projects that have it are told to update,
        // then pin the new text's hash here.
        use sha2::{Digest as _, Sha256};
        let hash = Sha256::digest(pointer_skill().as_bytes());
        let hash: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(hash, PINNED_SKILL_HASH);
        assert!(!PAST_POINTERS.contains(&pointer_skill().as_str()));
    }

    const PINNED_SKILL_HASH: &str =
        "1e0ec39f092dca1a20e99eb13a7b849eea1e6192f7c059255fbd0108f9d1f73e";

    #[test]
    fn agents_file_block_is_added_replaced_and_kept() {
        let block = agents_block();
        let added = updated_agents_file("# Ours\n").unwrap().unwrap();
        assert_eq!(added, format!("# Ours\n\n{block}"));
        assert_eq!(updated_agents_file(&added).unwrap(), None);
        assert_eq!(agents_file_state(&added), AgentsFileState::Current);

        // Another version's block is replaced, and only it.
        let old = format!("# Ours\n\n{BLOCK_BEGIN}\nold\n{BLOCK_END}\n\n# More of ours\n");
        assert_eq!(agents_file_state(&old), AgentsFileState::Outdated);
        assert_eq!(
            updated_agents_file(&old).unwrap().unwrap(),
            format!("# Ours\n\n{block}\n# More of ours\n")
        );

        // The lines older toolchains added, without markers.
        let older = format!("# Ours\n\n{}\n# More\n", PAST_AGENTS_LINES[0]);
        assert_eq!(agents_file_state(&older), AgentsFileState::Outdated);
        assert_eq!(
            updated_agents_file(&older).unwrap().unwrap(),
            format!("# Ours\n\n{block}\n# More\n")
        );

        // Windows line ends.
        assert_eq!(
            updated_agents_file(&added.replace('\n', "\r\n")).unwrap(),
            None
        );

        let broken = format!("{BLOCK_BEGIN}\nno end\n");
        assert_eq!(agents_file_state(&broken), AgentsFileState::Broken);
        assert!(updated_agents_file(&broken).is_err());
        assert_eq!(agents_file_state("# Ours\n"), AgentsFileState::Missing);
    }

    #[test]
    fn only_known_old_pointers_are_outdated() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let package = root.join("app");
        let old = "old pointer\n";
        let write = |folder: &Path, dir: &str, text: &str| {
            let file = folder.join(dir).join(SKILL_NAME).join("SKILL.md");
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        };
        write(&root, ".claude/skills", "old pointer\r\n");
        write(&root, ".agents/skills", "edited by hand\n");
        write(&package, ".agents/skills", &pointer_skill());
        fs::write(package.join(AGENTS_FILE), agents_block()).unwrap();
        fs::write(root.join(AGENTS_FILE), PAST_AGENTS_LINES[0]).unwrap();
        assert_eq!(
            outdated_pointers_in(&package, &root, &[old]),
            vec![
                root.join(".claude/skills/baml/SKILL.md"),
                root.join(AGENTS_FILE)
            ]
        );
        assert_eq!(
            outdated_pointers_in(&package, &root, &[]),
            vec![root.join(AGENTS_FILE)]
        );
    }

    #[test]
    fn install_moves_the_old_skill_and_keeps_unrelated_ones() {
        let project = tempfile::tempdir().unwrap();
        let file = |path: &str| project.path().join(path);
        for (path, content) in [
            ("AGENTS.md", "# Ours"),
            (".agents/skills/other/SKILL.md", "other"),
            (".claude/skills/baml-core/SKILL.md", "edited"),
            (".claude/skills/baml-old_skills/baml-core/SKILL.md", "older"),
        ] {
            fs::create_dir_all(file(path).parent().unwrap()).unwrap();
            fs::write(file(path), content).unwrap();
        }

        let added = install(project.path().to_path_buf()).unwrap();
        assert_eq!(added.moved.len(), 1);
        for path in [
            ".agents/skills/baml/SKILL.md",
            ".claude/skills/baml/SKILL.md",
        ] {
            assert_eq!(fs::read_to_string(file(path)).unwrap(), pointer_skill());
        }
        let read = |path: &str| fs::read_to_string(file(path)).unwrap();
        assert_eq!(read(".agents/skills/other/SKILL.md"), "other");
        assert_eq!(
            read(".claude/skills/baml-old_skills/baml-core/SKILL.md"),
            "edited"
        );
        assert!(!file(".claude/skills/baml-core").exists());
        assert!(added.agents_file_changed);
        let agents_file = format!("# Ours\n\n{}", agents_block());
        assert_eq!(read("AGENTS.md"), agents_file);

        let again = install(project.path().to_path_buf()).unwrap();
        assert!(again.moved.is_empty() && !again.agents_file_changed);
        assert_eq!(read("AGENTS.md"), agents_file);
    }

    #[test]
    fn install_root_prefers_baml_toml_within_git_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let toplevel = tmp.path().canonicalize().unwrap();
        let project = toplevel.join("services/x");
        let cwd = project.join("deep");
        fs::create_dir_all(&cwd).unwrap();
        fs::write(project.join("baml.toml"), "[package]\nname = \"x\"\n").unwrap();

        let root = detect_install_root_in(&cwd, Some(&toplevel), None);

        assert_eq!(root, project);
    }

    #[test]
    fn install_root_never_escapes_git_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let outer = tmp.path().canonicalize().unwrap();
        // A baml_src above the repo must not pull the install outside it.
        fs::create_dir_all(outer.join("baml_src")).unwrap();
        let toplevel = outer.join("repo");
        let cwd = toplevel.join("sub");
        fs::create_dir_all(&cwd).unwrap();

        let root = detect_install_root_in(&cwd, Some(&toplevel), None);

        assert_eq!(root, toplevel);
    }

    #[test]
    fn install_root_ignores_git_toplevel_that_is_not_an_ancestor() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        // Dotfiles bare-repo pattern: exported GIT_DIR/GIT_WORK_TREE make git
        // report a worktree (often $HOME) unrelated to the directory the user
        // is actually in. The project markers next to cwd must still win.
        let foreign_worktree = base.join("home");
        let project = base.join("opt/project");
        let cwd = project.join("sub");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&foreign_worktree).unwrap();
        fs::write(project.join("baml.toml"), "[package]\nname = \"x\"\n").unwrap();

        let root = detect_install_root_in(&cwd, Some(&foreign_worktree), Some(&foreign_worktree));

        assert_eq!(root, project);
    }

    #[test]
    fn install_root_ignores_git_toplevel_at_or_above_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        // A repo rooted at $HOME (dotfiles-as-git-repo) must not turn the
        // stray-marker hole back on: the home boundary still applies.
        fs::create_dir_all(home.join("baml_src")).unwrap();
        let cwd = home.join("nomad");
        fs::create_dir_all(&cwd).unwrap();

        let root = detect_install_root_in(&cwd, Some(&home), Some(&home));

        assert_eq!(root, cwd);
    }

    #[test]
    fn install_root_without_known_home_stays_at_cwd() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().canonicalize().unwrap();
        // No git scope and no home boundary: never adopt a marker above cwd.
        fs::create_dir_all(base.join("baml_src")).unwrap();
        let cwd = base.join("a/b");
        fs::create_dir_all(&cwd).unwrap();

        let root = detect_install_root_in(&cwd, None, None);

        assert_eq!(root, cwd);
    }

    #[test]
    fn install_root_ignores_stray_baml_src_at_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        // Regression: a stray ~/baml_src used to make installs from ~/some/dir
        // land the skills in $HOME.
        fs::create_dir_all(home.join("baml_src")).unwrap();
        let cwd = home.join("nomad");
        fs::create_dir_all(&cwd).unwrap();

        let root = detect_install_root_in(&cwd, None, Some(&home));

        assert_eq!(root, cwd);
    }

    #[test]
    fn install_root_accepts_baml_src_owner_below_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let project = home.join("work");
        let cwd = project.join("sub");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(project.join("baml_src")).unwrap();

        let root = detect_install_root_in(&cwd, None, Some(&home));

        assert_eq!(root, project);
    }

    #[test]
    fn install_root_is_the_top_of_the_workspace() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        let desk = home.join("desk");
        let package = desk.join("packages/auth");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("baml.toml"), "").unwrap();
        assert_eq!(detect_install_root_in(&package, None, Some(&home)), package);

        fs::write(desk.join("baml.workspace.toml"), "").unwrap();
        assert_eq!(detect_install_root_in(&package, None, Some(&home)), desk);
    }

    #[test]
    fn install_root_in_home_itself_is_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().canonicalize().unwrap();
        fs::create_dir_all(home.join("baml_src")).unwrap();

        let root = detect_install_root_in(&home, None, Some(&home));

        assert_eq!(root, home);
    }

    #[test]
    fn root_detection_prefers_nearest_baml_toml() {
        let _guard = cwd_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        let nested = root.join("a/b");
        fs::create_dir_all(&nested).unwrap();
        fs::write(root.join("baml.toml"), "[package]\nname = \"x\"\n").unwrap();

        let old = std::env::current_dir().unwrap();
        std::env::set_current_dir(&nested).unwrap();
        let detected = detect_install_root().unwrap();
        std::env::set_current_dir(old).unwrap();

        assert_eq!(detected, root.canonicalize().unwrap());
    }

    #[test]
    fn root_detection_accepts_baml_src_only_project() {
        let _guard = cwd_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("project");
        let nested = root.join("baml_src/nested");
        fs::create_dir_all(&nested).unwrap();

        let old = std::env::current_dir().unwrap();
        std::env::set_current_dir(&nested).unwrap();
        let detected = detect_install_root().unwrap();
        std::env::set_current_dir(old).unwrap();

        assert_eq!(detected, root.canonicalize().unwrap());
    }

    #[test]
    fn root_detection_falls_back_to_current_dir_outside_git() {
        let _guard = cwd_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let old = std::env::current_dir().unwrap();
        std::env::set_current_dir(tmp.path()).unwrap();
        let detected = detect_install_root().unwrap();
        std::env::set_current_dir(old).unwrap();

        assert_eq!(detected, tmp.path().canonicalize().unwrap());
    }

    #[test]
    fn explicit_dir_is_used_without_walk_up() {
        let _guard = cwd_lock().lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let project = tmp.path().join("project");
        let nested = project.join("nested");
        let explicit = tmp.path().join("custom");
        fs::create_dir_all(&nested).unwrap();
        fs::write(project.join("baml.toml"), "[package]\nname = \"x\"\n").unwrap();

        let old = std::env::current_dir().unwrap();
        std::env::set_current_dir(&nested).unwrap();
        let root = explicit_install_root(&explicit).unwrap();
        std::env::set_current_dir(old).unwrap();

        assert_eq!(root, explicit.canonicalize().unwrap());
    }

    fn cwd_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }
}
