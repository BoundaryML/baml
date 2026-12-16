//! Validation for missing or stale BAML agent skills.
//!
//! The active toolchain compares the installed skill's frontmatter version
//! with its own version. This keeps skill freshness local and gives each
//! toolchain version its matching instructions without separate version state.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::{agent_command::SKILL_NAME, output::AgentSkillCheckPolicy};

const SKILL_MISSING_WARNING: &str =
    "no baml skill is installed; set it up with `baml agent install`";
const SKILL_MISSING_ERROR: &str = "the BAML agent skill is required but is not installed; run `baml agent install`, restart the agent, then retry; pass --agent-skill-check off to bypass this check";

#[derive(Clone, Debug, Eq, PartialEq)]
enum SkillStatus {
    Missing,
    Current,
    /// `installed` is `None` when the skill's frontmatter has no readable
    /// toolchain version.
    Mismatched {
        installed: Option<String>,
    },
}

#[derive(Deserialize)]
struct SkillFrontmatter {
    metadata: SkillMetadata,
}

#[derive(Deserialize)]
struct SkillMetadata {
    #[serde(rename = "baml-toolchain-version")]
    toolchain_version: String,
}

pub(crate) fn check(project: Option<&Path>) -> anyhow::Result<()> {
    let policy = crate::output::agent_skill_check();
    if policy == AgentSkillCheckPolicy::Off {
        return Ok(());
    }

    let (status, dir) = project_skill_status(project)?;
    match (policy, status) {
        (_, SkillStatus::Current) => Ok(()),
        (AgentSkillCheckPolicy::Warn, status) => {
            if let Some(message) = skill_warning_message(&status, &dir) {
                crate::reporter::print_warning(format_args!("{message}"));
            }
            Ok(())
        }
        (AgentSkillCheckPolicy::Require, SkillStatus::Missing) => {
            anyhow::bail!(SKILL_MISSING_ERROR)
        }
        (AgentSkillCheckPolicy::Require, SkillStatus::Mismatched { installed }) => {
            anyhow::bail!(
                "the installed BAML agent skill does not match this toolchain ({}) and will produce incorrect BAML; stop, run `{}`, reload the skill, then retry; pass --agent-skill-check off to bypass this check",
                version_mismatch(installed.as_deref()),
                install_command(&dir)
            )
        }
        (AgentSkillCheckPolicy::Off, _) => Ok(()),
    }
}

/// The command that replaces the skill in `dir`. Without the folder it would
/// install another copy at the top of the project and leave this one in use.
fn install_command(dir: &Path) -> String {
    let dir = dir.display().to_string();
    let is_plain = |c: char| c.is_alphanumeric() || "/\\:._-+@~".contains(c);
    let dir = if dir.chars().all(is_plain) {
        dir
    } else if cfg!(windows) {
        format!("\"{dir}\"")
    } else {
        format!("'{}'", dir.replace('\'', r"'\''"))
    };
    format!("baml agent install --project-dir {dir}")
}

/// `dir` is the folder the skill was found in.
fn skill_warning_message(status: &SkillStatus, dir: &Path) -> Option<String> {
    match status {
        SkillStatus::Missing => Some(SKILL_MISSING_WARNING.to_string()),
        SkillStatus::Mismatched { installed } => Some(format!(
            "your BAML agent skill does not match this toolchain ({}); agents using it will write BAML that is wrong for this toolchain and may fail to compile or behave incorrectly; run `{}` and reload the skill before writing any more BAML",
            version_mismatch(installed.as_deref()),
            install_command(dir)
        )),
        SkillStatus::Current => None,
    }
}

fn version_mismatch(installed: Option<&str>) -> String {
    let toolchain = baml_version::CANONICAL_VERSION;
    match installed {
        Some(installed) => format!("skill {}, toolchain {toolchain}", installed.escape_debug()),
        None => format!("skill version unknown, toolchain {toolchain}"),
    }
}

/// The status of the closest installed skill, and the folder it is in.
fn project_skill_status(project: Option<&Path>) -> anyhow::Result<(SkillStatus, PathBuf)> {
    let mut dir = match project {
        Some(project) => crate::project_load::resolve_search_start(Some(project))?,
        None => match std::env::current_dir() {
            Ok(dir) => dir,
            Err(_) => return Ok((SkillStatus::Missing, PathBuf::new())),
        },
    };
    let home = baml_env::os_var("HOME").map(PathBuf::from);

    loop {
        let statuses = [".agents/skills", ".claude/skills"]
            .map(|relative| installed_skill_status(&dir.join(relative)));
        if let Some(outdated) = statuses
            .iter()
            .find(|status| matches!(status, SkillStatus::Mismatched { .. }))
        {
            return Ok((outdated.clone(), dir));
        }
        if statuses.contains(&SkillStatus::Current) {
            return Ok((SkillStatus::Current, dir));
        }
        if home.as_ref().is_some_and(|home| dir == *home) || !dir.pop() {
            break;
        }
    }

    Ok((SkillStatus::Missing, dir))
}

fn installed_skill_status(skills_dir: &Path) -> SkillStatus {
    let path = skills_dir.join(SKILL_NAME).join("SKILL.md");
    // TODO: This opens SKILL.md on every checked CLI invocation. Add caching
    // if it becomes measurable.
    match installed_toolchain_version(&path) {
        Ok(Some(version)) if version == baml_version::CANONICAL_VERSION => SkillStatus::Current,
        Ok(installed) => SkillStatus::Mismatched { installed },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => SkillStatus::Missing,
        Err(_) => SkillStatus::Mismatched { installed: None },
    }
}

fn installed_toolchain_version(path: &Path) -> std::io::Result<Option<String>> {
    let mut lines = BufReader::new(fs::File::open(path)?).lines();
    if !matches!(lines.next().transpose()?, Some(line) if line == "---") {
        return Ok(None);
    }

    let mut frontmatter = String::new();
    for line in lines {
        let line = line?;
        if line == "---" {
            return Ok(serde_yaml::from_str::<SkillFrontmatter>(&frontmatter)
                .ok()
                .map(|parsed| parsed.metadata.toolchain_version));
        }
        frontmatter.push_str(&line);
        frontmatter.push('\n');
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warning_tracks_local_skill_status() {
        let dir = Path::new("/my desk");
        assert_eq!(
            skill_warning_message(&SkillStatus::Missing, dir).as_deref(),
            Some(SKILL_MISSING_WARNING)
        );
        assert_eq!(skill_warning_message(&SkillStatus::Current, dir), None);

        let toolchain = baml_version::CANONICAL_VERSION;
        let known = skill_warning_message(
            &SkillStatus::Mismatched {
                installed: Some("0.1.0".into()),
            },
            dir,
        )
        .unwrap();
        assert!(
            known.contains(&format!("(skill 0.1.0, toolchain {toolchain})")),
            "{known}"
        );
        assert!(
            known.contains(if cfg!(windows) {
                "run `baml agent install --project-dir \"/my desk\"`"
            } else {
                "run `baml agent install --project-dir '/my desk'`"
            }),
            "{known}"
        );
        let hostile = skill_warning_message(
            &SkillStatus::Mismatched {
                installed: Some("0.1.0\x1b]52;c;cGF5bG9hZA==\x07".into()),
            },
            dir,
        )
        .unwrap();
        assert!(!hostile.contains('\x1b'), "{hostile}");
        assert!(!hostile.contains('\x07'), "{hostile}");
        let unknown =
            skill_warning_message(&SkillStatus::Mismatched { installed: None }, dir).unwrap();
        assert!(
            unknown.contains(&format!("(skill version unknown, toolchain {toolchain})")),
            "{unknown}"
        );
    }

    #[test]
    fn installed_skill_status_compares_toolchain_versions() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(installed_skill_status(tmp.path()), SkillStatus::Missing);

        let skill_dir = tmp.path().join(SKILL_NAME);
        fs::create_dir_all(&skill_dir).unwrap();
        fs::write(skill_dir.join("SKILL.md"), "old").unwrap();
        assert_eq!(
            installed_skill_status(tmp.path()),
            SkillStatus::Mismatched { installed: None }
        );

        fs::write(
            skill_dir.join("SKILL.md"),
            format!(
                "---\nname: baml-core\nmetadata:\n  baml-toolchain-version: {:?}\n---\nchanged body\n",
                baml_version::CANONICAL_VERSION
            ),
        )
        .unwrap();
        assert_eq!(installed_skill_status(tmp.path()), SkillStatus::Current);

        fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: baml-core\nmetadata:\n  baml-toolchain-version: old\n---\n",
        )
        .unwrap();
        assert_eq!(
            installed_skill_status(tmp.path()),
            SkillStatus::Mismatched {
                installed: Some("old".into())
            }
        );
    }
}
