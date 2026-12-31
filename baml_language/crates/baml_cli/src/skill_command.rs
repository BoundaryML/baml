use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process,
};

use anyhow::{Context, Result, ensure};
use clap::Args;
use serde::Serialize;

use crate::output::{Command, CommandContext, Outcome, Report, Style};

pub(crate) const SKILL_NAME: &str = "baml-core";
/// Codex and OpenCode read `.agents/skills`; Claude Code reads `.claude/skills`.
pub(crate) const SKILLS_DIRS: [&str; 2] = [".agents/skills", ".claude/skills"];
/// The copy that messages point at.
pub(crate) const SKILL_REL_PATH: &str = ".agents/skills/baml-core/SKILL.md";
pub(crate) const SKILL_TEMPLATE: &str = include_str!("../../../../skills/baml-core/SKILL.md");
const TOOLCHAIN_VERSION_PLACEHOLDER: &str = "{{BAML_TOOLCHAIN_VERSION}}";

#[derive(clap::Subcommand, Clone, Debug)]
pub(crate) enum SkillCommand {
    #[command(about = "Add or refresh the BAML agent skill bundled with this toolchain")]
    Add(SkillAddArgs),
}

/// Hidden backwards-compatible alias for `baml skill add`.
#[derive(clap::Subcommand, Clone, Debug)]
pub(crate) enum AgentCommand {
    #[command(about = "Deprecated alias for `baml skill add`")]
    Install(SkillAddArgs),
}

/// Add or refresh the BAML agent skill bundled with this toolchain.
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Add the bundled skill:
    baml skill add

  Add the bundled skill in a specific project:
    baml skill add --project-dir ./my-project")]
pub(crate) struct SkillAddArgs {}

/// Wrapper around [`SkillAddArgs`] for the deprecated `baml agent install` alias.
pub(crate) struct DeprecatedAgentInstall<'a>(pub(crate) &'a SkillAddArgs);

/// Where the skill was installed.
#[derive(Debug, Serialize)]
pub(crate) struct SkillAdded {
    pub root: PathBuf,
    /// Skill files written, relative to `root`.
    pub skills: Vec<PathBuf>,
}

impl Report for SkillAdded {
    fn text(&self, out: &mut dyn Write, _style: &Style) -> io::Result<()> {
        writeln!(out, "{}", success_message(&self.root))
    }
}

impl Command for SkillAddArgs {
    type Output = SkillAdded;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<SkillAdded>> {
        let root = match &cx.project_dir {
            Some(dir) => explicit_install_root(dir)?,
            None => detect_install_root()?,
        };
        install_skill(&root, &rendered_skill()?)?;
        crate::skill_check::clear_counter_for_dir(&root);
        let skills = SKILLS_DIRS
            .iter()
            .map(|dir| Path::new(dir).join(SKILL_NAME).join("SKILL.md"))
            .collect();
        Ok(Outcome::ok(SkillAdded { root, skills }))
    }
}

impl Command for DeprecatedAgentInstall<'_> {
    type Output = SkillAdded;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<SkillAdded>> {
        crate::reporter::print_warning(format_args!(
            "`baml agent install` has been renamed to `baml skill add`; use `baml skill add` instead"
        ));
        self.0.run(cx)
    }
}

pub(crate) fn rendered_skill() -> Result<String> {
    ensure!(
        SKILL_TEMPLATE
            .matches(TOOLCHAIN_VERSION_PLACEHOLDER)
            .count()
            == 1,
        "embedded BAML skill must contain exactly one toolchain version placeholder"
    );
    Ok(SKILL_TEMPLATE.replacen(
        TOOLCHAIN_VERSION_PLACEHOLDER,
        baml_version::CANONICAL_VERSION,
        1,
    ))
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

/// Canonicalized toplevel of the git repo containing `dir`, if any.
fn git_toplevel(dir: &Path) -> Option<PathBuf> {
    let output = process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let root = stdout.trim();
    if root.is_empty() {
        return None;
    }
    PathBuf::from(root).canonicalize().ok()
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

/// Where the skill is kept when a newer one replaces it: only the version before.
/// One level deeper than `<skills>/<name>/SKILL.md`, so that agents do not find it.
const OLD_SKILLS_DIR: &str = "baml-old_skills";

fn install_skill(root: &Path, content: &str) -> Result<()> {
    for dir in SKILLS_DIRS {
        let skills_dir = root.join(dir);
        fs::create_dir_all(&skills_dir)
            .with_context(|| format!("failed to create {}", skills_dir.display()))?;
        // A new folder, so nothing already in the project redirects the write.
        let staging = tempfile::Builder::new()
            .prefix(".baml-skill-add-")
            .tempdir_in(&skills_dir)
            .with_context(|| format!("failed to write to {}", skills_dir.display()))?;
        let next = staging.path().join(SKILL_NAME);
        write_skill(&next, content)?;
        replace_skill(&skills_dir, &next)?;
    }
    Ok(())
}

fn write_skill(dir: &Path, content: &str) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("failed to create {}", dir.display()))?;
    let file = dir.join("SKILL.md");
    fs::write(&file, content).with_context(|| format!("failed to write {}", file.display()))
}

/// Move the skill folder `next` into place, and the one there into the archive.
fn replace_skill(skills_dir: &Path, next: &Path) -> Result<()> {
    let current = skills_dir.join(SKILL_NAME);
    let archive_dir = skills_dir.join(OLD_SKILLS_DIR);
    let archived = archive_dir.join(SKILL_NAME);
    let replaces = current.exists();
    if replaces {
        if archived.exists() {
            fs::remove_dir_all(&archived).with_context(|| {
                format!("failed to clear old-skill slot {}", archived.display())
            })?;
        }
        fs::create_dir_all(&archive_dir)
            .with_context(|| format!("failed to create {}", archive_dir.display()))?;
        fs::rename(&current, &archived).with_context(|| {
            format!(
                "failed to archive existing {} into {}",
                current.display(),
                archived.display()
            )
        })?;
    }
    fs::rename(next, &current).map_err(|error| {
        let error = anyhow::Error::from(error).context(format!(
            "failed to install {SKILL_NAME} into {}",
            current.display()
        ));
        match replaces.then(|| fs::rename(&archived, &current)) {
            Some(Err(restore)) => error.context(format!(
                "failed to restore previous {SKILL_NAME} skill from {} to {}: {restore}",
                archived.display(),
                current.display()
            )),
            _ => error,
        }
    })
}

/// [`SKILL_REL_PATH`] in `root`, with the platform's separators.
pub(crate) fn skill_path(root: &Path) -> PathBuf {
    root.join(Path::new(SKILL_REL_PATH).components().collect::<PathBuf>())
}

fn success_message(root: &Path) -> String {
    let version = baml_version::CANONICAL_VERSION;
    let skill_path = skill_path(root);
    let skill_path = dunce::simplified(&skill_path);
    let root = dunce::simplified(root);
    format!(
        "Installed the BAML skill bundled with this toolchain ({version}) in {}:\n  .agents/skills/baml-core/SKILL.md\n  .claude/skills/baml-core/SKILL.md\n\nReplaced skills are kept in baml-old_skills/ next to the new one.\n\nNote for AI agents: already-running sessions do not auto-load newly added skills.\nRead {} now before writing or editing BAML code — this toolchain's syntax, stdlib, and semantics differ significantly from older BAML versions and model training data.",
        root.display(),
        skill_path.display()
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, OnceLock};

    use super::*;

    #[test]
    fn embedded_skill_name_matches_install_directory() {
        assert!(SKILL_TEMPLATE.starts_with("---\nname: baml-core\n"));
        assert_eq!(
            SKILL_TEMPLATE
                .matches(TOOLCHAIN_VERSION_PLACEHOLDER)
                .count(),
            1
        );
    }

    #[test]
    fn install_writes_embedded_skill_and_preserves_unrelated_skills() {
        let tmp = tempfile::tempdir().unwrap();
        let unrelated = tmp.path().join(".agents/skills/other/SKILL.md");
        fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        fs::write(&unrelated, "other").unwrap();

        let content = rendered_skill().unwrap();
        install_skill(tmp.path(), &content).unwrap();

        for skills_dir in [".agents/skills", ".claude/skills"] {
            assert_eq!(
                fs::read_to_string(
                    tmp.path()
                        .join(skills_dir)
                        .join(SKILL_NAME)
                        .join("SKILL.md")
                )
                .unwrap(),
                content
            );
        }
        assert_eq!(fs::read_to_string(unrelated).unwrap(), "other");
    }

    #[test]
    fn old_skill_archive_keeps_only_the_previous_version() {
        let tmp = tempfile::tempdir().unwrap();
        let install = |content| install_skill(tmp.path(), content).unwrap();

        install("v1");
        install("v2");
        install("v3");

        for skills_dir in [".agents/skills", ".claude/skills"] {
            let dir = tmp.path().join(skills_dir);
            assert_eq!(
                fs::read_to_string(dir.join(SKILL_NAME).join("SKILL.md")).unwrap(),
                "v3"
            );
            assert_eq!(
                fs::read_to_string(dir.join(OLD_SKILLS_DIR).join(SKILL_NAME).join("SKILL.md"))
                    .unwrap(),
                "v2"
            );
            let mut left: Vec<_> = fs::read_dir(&dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            left.sort();
            assert_eq!(left, [SKILL_NAME, OLD_SKILLS_DIR]);
        }
    }

    /// A copy that cannot be written leaves the installed skill as it was.
    #[test]
    fn a_failed_install_restores_the_previous_skill() {
        let tmp = tempfile::tempdir().unwrap();
        let skills_dir = tmp.path().join(".agents/skills");
        write_skill(&skills_dir.join(SKILL_NAME), "v1").unwrap();

        replace_skill(&skills_dir, &skills_dir.join("missing")).unwrap_err();

        assert_eq!(
            fs::read_to_string(skills_dir.join(SKILL_NAME).join("SKILL.md")).unwrap(),
            "v1"
        );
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

    #[test]
    fn success_message_names_embedded_skill_paths_and_instructs_agent_to_read() {
        let root = Path::new("/tmp/project");
        let message = success_message(root);
        let expected_skill_path = root
            .join(".agents")
            .join("skills")
            .join("baml-core")
            .join("SKILL.md");
        assert!(message.contains("bundled with this toolchain"), "{message}");
        assert!(
            message.contains(".agents/skills/baml-core/SKILL.md"),
            "{message}"
        );
        assert!(
            message.contains(".claude/skills/baml-core/SKILL.md"),
            "{message}"
        );
        assert!(
            message.contains(&format!("Read {} now", expected_skill_path.display())),
            "{message}"
        );
        assert!(message.contains("do not auto-load"), "{message}");
    }

    fn cwd_lock() -> &'static Mutex<()> {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        LOCK.get_or_init(|| Mutex::new(()))
    }
}
