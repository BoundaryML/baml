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

/// What every agent is told first, in `AGENTS.md` and `CLAUDE.md`.
const INTRO: &str = include_str!("../../../../skills/baml/intro.md");
/// Written in every project. Most agents read it.
const AGENTS_FILE: &str = "AGENTS.md";
/// Claude Code reads it instead of `AGENTS.md`. Written only where the
/// project already has one: a new one would hide `AGENTS.md` from Claude.
const CLAUDE_FILE: &str = "CLAUDE.md";
/// Where our part of a file begins and ends. `baml skill add` replaces what is
/// between them; the rest of the file is the user's.
const BLOCK_BEGIN: &str =
    "<!-- BEGIN BAML: written by `baml skill add`, which replaces everything up to END BAML -->";
const BLOCK_END: &str = "<!-- END BAML -->";

/// Our part of `AGENTS.md` and `CLAUDE.md`.
pub(crate) fn agents_block() -> String {
    format!("{BLOCK_BEGIN}\n{INTRO}{BLOCK_END}\n")
}

/// Where older toolchains installed their skill, with the whole guide in it.
const SKILLS_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];
const RETIRED_SKILL_NAME: &str = "baml-core";
/// Where they kept the copy they replaced. Agents don't look for skills this
/// deep.
const OLD_SKILLS_DIR: &str = "baml-old_skills";

#[derive(clap::Subcommand, Clone, Debug)]
pub(crate) enum SkillCommand {
    #[command(about = "Tell coding agents in this project about BAML")]
    Add(SkillAddArgs),

    #[command(about = "Print the BAML guide for coding agents")]
    Show(SkillShowArgs),

    #[command(about = "Show whether the agent running this has read the guide")]
    Status(SkillStatusArgs),
}

/// Tell coding agents in this project about BAML.
///
/// Adds a short block to `AGENTS.md`, and to `CLAUDE.md` if there is one, that
/// says what BAML is and to run `baml skill show`. Run it again to bring the
/// block up to date: only the part between its markers is replaced.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Add or update the block:
    baml skill add

  In a specific project:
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
    /// Files whose block was added or brought up to date, relative to `root`.
    pub changed: Vec<PathBuf>,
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
        let root = dunce::simplified(&self.root).display();
        if self.changed.is_empty() {
            writeln!(
                out,
                "BAML's block for coding agents is up to date in {root}"
            )?;
        } else {
            writeln!(out, "Added BAML's block for coding agents in {root}:")?;
        }
        for file in &self.changed {
            writeln!(out, "  {}", file.display())?;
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
    /// Saved once the agent has the guide, not before.
    #[serde(skip)]
    record_when_delivered: Option<SkillRecord>,
}

impl Report for Guide {
    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        out.write_all(self.text.as_bytes())
    }

    /// Nowhere to save this is fine: the agent then gets reminders instead of
    /// being blocked.
    fn after_written(&self) {
        if let Some(record) = &self.record_when_delivered {
            let _ = record.save();
        }
    }
}

impl Command for SkillShowArgs {
    const ACCESS: AccessRule = AccessRule::Open;
    type Output = Guide;

    fn run(&self, cx: &CommandContext, _pass: Pass<Self>) -> Result<Outcome<Guide>> {
        // Only the core lets an agent use BAML: a topic doesn't say how to
        // work with it.
        let record_when_delivered = match (self.topic, cx.caller.agent()) {
            (None, Some(agent)) => Some(SkillRecord::of(agent, cx.project_dir.as_deref())),
            _ => None,
        };
        if cx.caller.agent().is_some() {
            warn_if_agent_files_outdated(cx.project_dir.as_deref());
        }
        Ok(Outcome::ok(Guide {
            version: baml_version::CANONICAL_VERSION,
            text: match self.topic {
                Some(topic) => topic.text().to_owned(),
                None => skill_guide::core(),
            },
            record_when_delivered,
        }))
    }
}

/// Who runs the CLI, and whether BAML will ask them to read the guide.
#[derive(Debug, Serialize)]
pub(crate) struct AccessReport {
    version: &'static str,
    caller: &'static str,
    is_ci: bool,
    outdated_agent_files: Vec<PathBuf>,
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
        if !self.outdated_agent_files.is_empty() {
            let files = self
                .outdated_agent_files
                .iter()
                .map(|file| dunce::simplified(file).display().to_string())
                .collect::<Vec<_>>()
                .join(", ");
            fields.push((
                "agent files".into(),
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
            outdated_agent_files: outdated_agent_files(cx.project_dir.as_deref()),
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
        .any(has_block);
    if has_skill {
        return;
    }
    match install(root) {
        Ok(added) => crate::reporter::Reporter::new().status(
            "Added",
            format!(
                "BAML's block for coding agents, in {}",
                dunce::simplified(&added.root).display()
            ),
        ),
        Err(error) => crate::reporter::print_warning(format_args!(
            "couldn't tell coding agents about BAML: {error:#}. Run `baml skill add` to try \
             again."
        )),
    }
}

/// Agent files whose block is from another version, in the folders from
/// `project_dir` up to the agent folder.
pub(crate) fn outdated_agent_files(project_dir: Option<&Path>) -> Vec<PathBuf> {
    let top = agent_folder(project_dir);
    let start = project_dir
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .and_then(|start| start.canonicalize().ok())
        .unwrap_or_else(|| top.clone());
    outdated_agent_files_in(&start, &top)
}

fn outdated_agent_files_in(start: &Path, top: &Path) -> Vec<PathBuf> {
    folders_up_to(start, top)
        .into_iter()
        .flat_map(|folder| [folder.join(AGENTS_FILE), folder.join(CLAUDE_FILE)])
        .filter(|file| {
            fs::read_to_string(file)
                .is_ok_and(|text| agents_file_state(&text) == AgentsFileState::Outdated)
        })
        .collect()
}

/// `start` and the folders above it, up to and including `top`.
fn folders_up_to(start: &Path, top: &Path) -> std::collections::BTreeSet<PathBuf> {
    start
        .ancestors()
        .take_while(|folder| folder.starts_with(top))
        .chain(std::iter::once(top))
        .map(Path::to_path_buf)
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum AgentsFileState {
    Current,
    /// Our block, from another version.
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

/// The file with our block brought up to date: replaced where it is, or
/// added at the end. None when nothing would change.
fn updated_agents_file(text: &str) -> Result<Option<String>> {
    let text = text.replace("\r\n", "\n");
    let block = agents_block();
    let updated = match block_bounds(&text) {
        Some(Ok(bounds)) => format!("{}{block}{}", &text[..bounds.start], &text[bounds.end..]),
        Some(Err(())) => anyhow::bail!(
            "it has a `{BLOCK_BEGIN}` line without `{BLOCK_END}`. Remove that line, or add the \
             end line after it, then run `baml skill add` again."
        ),
        None => {
            let gap = match text.as_str() {
                "" => "",
                text if text.ends_with("\n\n") => "",
                text if text.ends_with('\n') => "\n",
                _ => "\n\n",
            };
            format!("{text}{gap}{block}")
        }
    };
    Ok((updated != text).then_some(updated))
}

/// Tells whoever runs a command that the project's block is from another
/// version.
pub(crate) fn warn_if_agent_files_outdated(project_dir: Option<&Path>) {
    let outdated = outdated_agent_files(project_dir);
    if let Some(file) = outdated.first() {
        crate::reporter::print_note(format_args!(
            "BAML's block in {} is from another version. Run `baml skill add` to update it.",
            dunce::simplified(file).display()
        ));
    }
}

/// Whether every agent that works in `folder` is told about BAML. Only
/// `AGENTS.md` counts: Claude Code reads it, but other agents don't read
/// `CLAUDE.md`.
fn has_block(folder: &Path) -> bool {
    fs::read_to_string(folder.join(AGENTS_FILE))
        .is_ok_and(|text| agents_file_state(&text) != AgentsFileState::Missing)
}

/// The files at `root` that get our block: `AGENTS.md` always, `CLAUDE.md` if
/// there is one, unless it is `AGENTS.md` under another name or imports it.
fn agent_files(root: &Path) -> Vec<&'static str> {
    let claude_file = root.join(CLAUDE_FILE);
    let claude_file_needs_it = fs::read_to_string(&claude_file).is_ok_and(|text| {
        let is_agents_file =
            claude_file.canonicalize().ok() == root.join(AGENTS_FILE).canonicalize().ok();
        !is_agents_file && !imports_agents_file(&text)
    });
    let mut files = vec![AGENTS_FILE];
    if claude_file_needs_it {
        files.push(CLAUDE_FILE);
    }
    files
}

/// Whether a `CLAUDE.md` imports `AGENTS.md` the way Claude Code reads it:
/// `@AGENTS.md` as a word of its own, outside code.
fn imports_agents_file(text: &str) -> bool {
    let mut in_code_block = false;
    text.lines().any(|line| {
        let line_start = line.trim_start();
        if line_start.starts_with("```") || line_start.starts_with("~~~") {
            in_code_block = !in_code_block;
            return false;
        }
        !in_code_block
            && line
                .split('`')
                .step_by(2)
                .flat_map(str::split_whitespace)
                .any(|word| matches!(word, "@AGENTS.md" | "@./AGENTS.md"))
    })
}

/// Whether `path` is in the project at `root`, after following links. Only
/// files in the project are BAML's to change.
fn is_inside(root: &Path, path: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    // The file, and even its folders, may not exist yet: the nearest one that
    // does must be in the project, and nothing after it may step back out.
    let Some(existing) = path.ancestors().find(|folder| folder.exists()) else {
        return false;
    };
    let rest = path.strip_prefix(existing).unwrap_or(Path::new(""));
    let steps_out = rest
        .components()
        .any(|part| matches!(part, std::path::Component::ParentDir));
    !steps_out
        && existing
            .canonicalize()
            .is_ok_and(|existing| existing.starts_with(&root))
}

/// Tells the agents in the project at `root` about BAML.
fn install(root: PathBuf) -> Result<SkillAdded> {
    let mut moved = Vec::new();
    for skills_dir in SKILLS_DIRS.map(Path::new) {
        moved.extend(retire_old_skill(&root, skills_dir)?);
    }
    let mut changed = Vec::new();
    for name in agent_files(&root) {
        let path = root.join(name);
        let inside = write_target(&path).is_ok_and(|target| is_inside(&root, &target));
        if !inside {
            crate::reporter::print_note(format_args!(
                "{name} links outside {}, so BAML's block was not added to it",
                dunce::simplified(&root).display()
            ));
            continue;
        }
        if add_block(&path)? {
            changed.push(PathBuf::from(name));
        }
    }
    Ok(SkillAdded {
        root,
        changed,
        moved,
    })
}

/// Adds our block to the file, or brings it up to date. The rest of the file
/// is the user's.
fn add_block(path: &Path) -> Result<bool> {
    let context = || format!("failed to update {}", path.display());
    let current = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
        Err(error) => return Err(error).with_context(context),
    };
    let Some(updated) = updated_agents_file(&current).with_context(context)? else {
        return Ok(false);
    };
    write_atomic(path, &updated).with_context(context)?;
    Ok(true)
}

/// Moves the skill of an older toolchain out of the way of agents. Moved, not
/// deleted, since someone may have edited it.
fn retire_old_skill(root: &Path, skills_dir: &Path) -> Result<Option<MovedSkill>> {
    let from = skills_dir.join(RETIRED_SKILL_NAME);
    // A skill folder reached through a link outside the project is someone
    // else's.
    let is_ours = root.join(&from).is_dir()
        && root.join(&from).canonicalize().is_ok_and(|folder| {
            root.canonicalize()
                .is_ok_and(|root| folder.starts_with(root))
        });
    if !is_ours {
        return Ok(None);
    }
    // An earlier move is someone's too, so it is kept, and this one gets a
    // name of its own.
    let to = (1..)
        .map(|attempt| {
            let name = match attempt {
                1 => RETIRED_SKILL_NAME.to_owned(),
                _ => format!("{RETIRED_SKILL_NAME}-{attempt}"),
            };
            skills_dir.join(OLD_SKILLS_DIR).join(name)
        })
        .find(|to| fs::symlink_metadata(root.join(to)).is_err())
        .expect("a name that isn't taken");
    let target = root.join(&to);
    // Kept in the project, like the skill it was.
    if !is_inside(root, &target) {
        return Ok(None);
    }
    let context = || format!("failed to move the old skill to {}", target.display());
    fs::create_dir_all(root.join(skills_dir).join(OLD_SKILLS_DIR)).with_context(context)?;
    fs::rename(root.join(&from), &target).with_context(context)?;
    Ok(Some(MovedSkill { from, to }))
}

/// Creates or replaces `path`, so a reader never sees half of it. A link is
/// kept, and the file it points to is replaced. A replaced file keeps its
/// permissions.
fn write_atomic(path: &Path, content: &str) -> Result<()> {
    let context = || format!("failed to write {}", path.display());
    let target = write_target(path).with_context(context)?;
    let parent = target.parent().with_context(context)?;
    fs::create_dir_all(parent).with_context(context)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).with_context(context)?;
    file.write_all(content.as_bytes()).with_context(context)?;
    let permissions = match fs::metadata(&target) {
        Ok(existing) => Some(existing.permissions()),
        Err(_) => new_file_permissions(),
    };
    if let Some(permissions) = permissions {
        file.as_file()
            .set_permissions(permissions)
            .with_context(context)?;
    }
    file.persist(&target).with_context(context)?;
    Ok(())
}

/// The file a write to `path` should replace: the file a link points to, even
/// one that doesn't exist yet, so the link stays.
fn write_target(path: &Path) -> io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    // Links to links, but not forever: up to 40, like the system allows.
    for _ in 0..=40 {
        match fs::symlink_metadata(&target) {
            Ok(metadata) if metadata.is_symlink() => {
                let points_to = fs::read_link(&target)?;
                let folder = target.parent().unwrap_or(Path::new(""));
                target = folder.join(points_to);
            }
            Ok(_) => return Ok(target),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(target),
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("too many links"))
}

/// What a new file gets. A temporary file starts readable only by its owner.
#[cfg(unix)]
fn new_file_permissions() -> Option<fs::Permissions> {
    use std::os::unix::fs::PermissionsExt as _;
    Some(fs::Permissions::from_mode(0o644))
}

#[cfg(not(unix))]
fn new_file_permissions() -> Option<fs::Permissions> {
    None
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
    fn the_block_only_points_at_the_guide() {
        assert!(agents_block().contains(INTRO));
        assert!(INTRO.contains("`baml skill show`"));
        assert!(INTRO.len() < 1_000);
        assert!(!INTRO.contains(BLOCK_BEGIN) && !INTRO.contains(BLOCK_END));
    }

    #[test]
    fn the_block_is_added_replaced_and_kept() {
        let block = agents_block();
        let added = updated_agents_file("# Ours\n").unwrap().unwrap();
        assert_eq!(added, format!("# Ours\n\n{block}"));
        assert_eq!(updated_agents_file(&added).unwrap(), None);
        assert_eq!(agents_file_state(&added), AgentsFileState::Current);
        assert_eq!(updated_agents_file("").unwrap().unwrap(), block);

        // Another version's block is replaced, and only it.
        let old = format!("# Ours\n\n{BLOCK_BEGIN}\nold\n{BLOCK_END}\n\n# More of ours\n");
        assert_eq!(agents_file_state(&old), AgentsFileState::Outdated);
        assert_eq!(
            updated_agents_file(&old).unwrap().unwrap(),
            format!("# Ours\n\n{block}\n# More of ours\n")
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
    fn blocks_from_other_versions_are_outdated() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let package = root.join("app");
        fs::create_dir_all(&package).unwrap();
        let old = format!("{BLOCK_BEGIN}\nold\n{BLOCK_END}\n");
        fs::write(root.join(AGENTS_FILE), &old).unwrap();
        fs::write(root.join(CLAUDE_FILE), "# Only ours\n").unwrap();
        fs::write(package.join(AGENTS_FILE), agents_block()).unwrap();
        fs::write(package.join(CLAUDE_FILE), &old).unwrap();
        assert_eq!(
            outdated_agent_files_in(&package, &root),
            vec![root.join(AGENTS_FILE), package.join(CLAUDE_FILE)]
        );
    }

    #[test]
    fn claude_file_gets_the_block_only_if_there_is_one() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        let read = |name: &str| fs::read_to_string(root.join(name)).unwrap();

        let added = install(root.to_path_buf()).unwrap();
        assert_eq!(added.changed, [PathBuf::from(AGENTS_FILE)]);
        assert!(!root.join(CLAUDE_FILE).exists());

        fs::write(root.join(CLAUDE_FILE), "# Claude notes\n").unwrap();
        let added = install(root.to_path_buf()).unwrap();
        assert_eq!(added.changed, [PathBuf::from(CLAUDE_FILE)]);
        assert_eq!(
            read(CLAUDE_FILE),
            format!("# Claude notes\n\n{}", agents_block())
        );

        // One that already reads `AGENTS.md` doesn't need it twice.
        fs::write(root.join(CLAUDE_FILE), "@AGENTS.md\n").unwrap();
        assert!(install(root.to_path_buf()).unwrap().changed.is_empty());
        assert_eq!(read(CLAUDE_FILE), "@AGENTS.md\n");
    }

    #[cfg(unix)]
    #[test]
    fn a_claude_file_linked_to_the_agents_file_gets_one_block() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::write(root.join(AGENTS_FILE), "# Ours\n").unwrap();
        std::os::unix::fs::symlink(AGENTS_FILE, root.join(CLAUDE_FILE)).unwrap();
        install(root.to_path_buf()).unwrap();
        let text = fs::read_to_string(root.join(AGENTS_FILE)).unwrap();
        assert_eq!(text.matches(BLOCK_BEGIN).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_agents_file_linked_to_the_claude_file_stays_a_link() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::write(root.join(CLAUDE_FILE), "# Ours\n").unwrap();
        std::os::unix::fs::symlink(CLAUDE_FILE, root.join(AGENTS_FILE)).unwrap();
        install(root.to_path_buf()).unwrap();
        assert!(
            fs::symlink_metadata(root.join(AGENTS_FILE))
                .unwrap()
                .is_symlink()
        );
        let text = fs::read_to_string(root.join(CLAUDE_FILE)).unwrap();
        assert!(text.starts_with("# Ours\n"));
        assert_eq!(text.matches(BLOCK_BEGIN).count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_updated_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt as _;
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        fs::write(root.join(AGENTS_FILE), "# Private\n").unwrap();
        fs::set_permissions(root.join(AGENTS_FILE), fs::Permissions::from_mode(0o600)).unwrap();
        install(root.to_path_buf()).unwrap();
        let mode = |name| fs::metadata(root.join(name)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(AGENTS_FILE), 0o600);

        let fresh = tempfile::tempdir().unwrap();
        install(fresh.path().to_path_buf()).unwrap();
        assert_eq!(
            fs::metadata(fresh.path().join(AGENTS_FILE))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_missing_file_stays_a_link() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::os::unix::fs::symlink("docs/agents.md", root.join(AGENTS_FILE)).unwrap();
        install(root.to_path_buf()).unwrap();
        assert!(
            fs::symlink_metadata(root.join(AGENTS_FILE))
                .unwrap()
                .is_symlink()
        );
        let text = fs::read_to_string(root.join("docs/agents.md")).unwrap();
        assert_eq!(text.matches(BLOCK_BEGIN).count(), 1);
    }

    #[test]
    fn only_a_real_import_counts() {
        assert!(imports_agents_file("@AGENTS.md\n"));
        assert!(imports_agents_file("Read @AGENTS.md first.\n"));
        assert!(!imports_agents_file("We used to have `@AGENTS.md` here.\n"));
        assert!(!imports_agents_file("```\n@AGENTS.md\n```\n"));
        assert!(!imports_agents_file("~~~\n@AGENTS.md\n~~~\n"));
        assert!(!imports_agents_file("email@AGENTS.md\n"));
    }

    #[cfg(unix)]
    #[test]
    fn files_outside_the_project_are_left_alone() {
        let outside = tempfile::tempdir().unwrap();
        let shared = outside.path().join("shared.md");
        fs::write(&shared, "# Shared\n").unwrap();
        let old_skill = outside.path().join("baml-core");
        fs::create_dir(&old_skill).unwrap();

        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        std::os::unix::fs::symlink(&shared, root.join(AGENTS_FILE)).unwrap();
        fs::create_dir_all(root.join(".claude/skills")).unwrap();
        std::os::unix::fs::symlink(&old_skill, root.join(".claude/skills/baml-core")).unwrap();

        let added = install(root.to_path_buf()).unwrap();
        assert!(added.changed.is_empty() && added.moved.is_empty());
        assert_eq!(fs::read_to_string(&shared).unwrap(), "# Shared\n");
        assert!(old_skill.is_dir());
    }

    #[test]
    fn only_the_agents_file_tells_every_agent() {
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join(CLAUDE_FILE), agents_block()).unwrap();
        assert!(!has_block(project.path()));
        fs::write(project.path().join(AGENTS_FILE), agents_block()).unwrap();
        assert!(has_block(project.path()));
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
        assert!(!file(".agents/skills/baml").exists());
        assert!(!file(".claude/skills/baml").exists());
        let read = |path: &str| fs::read_to_string(file(path)).unwrap();
        assert_eq!(read(".agents/skills/other/SKILL.md"), "other");
        // An earlier move is kept.
        assert_eq!(
            read(".claude/skills/baml-old_skills/baml-core/SKILL.md"),
            "older"
        );
        assert_eq!(
            read(".claude/skills/baml-old_skills/baml-core-2/SKILL.md"),
            "edited"
        );
        assert!(!file(".claude/skills/baml-core").exists());
        assert_eq!(added.changed, [PathBuf::from(AGENTS_FILE)]);
        let agents_file = format!("# Ours\n\n{}", agents_block());
        assert_eq!(read("AGENTS.md"), agents_file);

        let again = install(project.path().to_path_buf()).unwrap();
        assert!(again.moved.is_empty() && again.changed.is_empty());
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
