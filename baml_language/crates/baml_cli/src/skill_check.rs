//! Validation for missing or stale BAML agent skills.
//!
//! The active toolchain compares the installed skill's frontmatter version
//! with its own version. This keeps skill freshness local and gives each
//! toolchain version its matching instructions without separate version state.
//!
//! Policy:
//! - In CI (`CI` truthy): completely silent, never errors, never writes state.
//! - In a detected coding agent: fails immediately when the matching skill is
//!   missing or mismatched.
//! - Otherwise: warns on the first 3 checked commands in a directory within a
//!   10-minute sliding window, and fails starting on the 4th command. Installing
//!   the matching skill (or waiting 10 minutes) resets the directory's count.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{output::AgentSkillCheckPolicy, skill_command::SKILL_NAME};

const WARN_LIMIT: usize = 3;
const WINDOW_SECS: u64 = 10 * 60;
const STATE_VERSION: u32 = 1;
const SKILL_REL_PATH: &str = ".agents/skills/baml-core/SKILL.md";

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

#[derive(Debug, Default, Deserialize, Serialize)]
struct CounterState {
    version: u32,
    timestamps: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HitOutcome {
    /// Command `attempt` of `WARN_LIMIT` (1..=3): warn and allow.
    Warn { attempt: usize },
    /// Exceeded `WARN_LIMIT` within the 10-minute window: error and block.
    Error,
}

pub(crate) fn check(project: Option<&Path>) -> anyhow::Result<()> {
    let policy = crate::output::agent_skill_check();
    if policy == AgentSkillCheckPolicy::Off {
        return Ok(());
    }

    let resolved_project = match project {
        Some(project) => crate::project_load::find_project_root_from(Some(project))?,
        None => None,
    };
    let search_target = resolved_project.as_deref().or(project);
    let (status, found_dir) = project_skill_status(project)?;
    let counter_dir = counter_dir_for(search_target);

    if status == SkillStatus::Current {
        if let Some(dir) = counter_dir.as_deref() {
            clear_counter_for_dir(dir);
        }
        return Ok(());
    }

    // For a mismatched skill, point `baml skill add --project-dir` at the exact
    // folder where that stale skill lives so it is replaced in place rather than
    // shadowed by a second copy. For a missing skill, target the resolved
    // project root when `--project-dir` was supplied.
    let guidance_project = match &status {
        SkillStatus::Mismatched { .. } if !found_dir.as_os_str().is_empty() => {
            Some(found_dir.as_path())
        }
        _ => search_target,
    };

    match policy {
        AgentSkillCheckPolicy::Off => Ok(()),
        AgentSkillCheckPolicy::Require => {
            anyhow::bail!("{}", skill_error_message(&status, guidance_project))
        }
        AgentSkillCheckPolicy::WarnThenRequire => {
            let outcome = match counter_dir.as_deref() {
                Some(dir) => record_missing_hit_in(&state_dir(), dir, now_unix_secs()),
                None => HitOutcome::Error,
            };
            match outcome {
                HitOutcome::Warn { attempt } => {
                    if let Some(message) = skill_warning_message(&status, attempt, guidance_project)
                    {
                        crate::reporter::print_warning(format_args!("{message}"));
                    }
                    Ok(())
                }
                HitOutcome::Error => {
                    anyhow::bail!("{}", skill_error_message(&status, guidance_project))
                }
            }
        }
    }
}

/// Remove any accumulated missing-skill warning count for `dir`.
pub(crate) fn clear_counter_for_dir(dir: &Path) {
    clear_counter_in(&state_dir(), dir);
}

fn clear_counter_in(state_dir: &Path, dir: &Path) {
    let path = state_file_path(state_dir, dir);
    if !path.exists() && !path.with_extension("lock").exists() {
        return;
    }
    let _lock = lock_counter_file(&path).ok();
    let _ = fs::remove_file(path);
}

fn lock_counter_file(state_path: &Path) -> std::io::Result<fs::File> {
    let parent = state_path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing skill_check state directory"))?;
    fs::create_dir_all(parent)?;
    let lock_path = state_path.with_extension("lock");
    let lock_file = fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(lock_path)?;
    lock_file.lock()?;
    Ok(lock_file)
}

pub(crate) fn state_dir() -> PathBuf {
    baml_release::baml_home().join("skill_check")
}

fn state_file_path(state_dir: &Path, dir: &Path) -> PathBuf {
    let canonical = dunce::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut hasher = Sha256::new();
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        hasher.update(canonical.as_os_str().as_bytes());
    }
    #[cfg(not(unix))]
    {
        hasher.update(canonical.to_string_lossy().as_bytes());
    }
    let hash = hex::encode(hasher.finalize());
    state_dir.join(format!("{hash}.json"))
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn read_timestamps(path: &Path) -> Vec<u64> {
    let Ok(bytes) = fs::read(path) else {
        return Vec::new();
    };
    match serde_json::from_slice::<CounterState>(&bytes) {
        Ok(state) if state.version == STATE_VERSION => state.timestamps,
        _ => Vec::new(),
    }
}

fn write_timestamps(path: &Path, timestamps: Vec<u64>) -> std::io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| std::io::Error::other("missing skill_check state directory"))?;
    fs::create_dir_all(parent)?;
    let state = CounterState {
        version: STATE_VERSION,
        timestamps,
    };
    let payload = serde_json::to_vec(&state).map_err(std::io::Error::other)?;
    let tmp = path.with_extension(format!("json.tmp.{}", std::process::id()));
    fs::write(&tmp, &payload)?;
    if let Err(rename_err) = fs::rename(&tmp, path) {
        let fallback = fs::write(path, &payload);
        let _ = fs::remove_file(&tmp);
        fallback.map_err(|_| rename_err)?;
    }
    Ok(())
}

/// Record one invocation with a missing/mismatched skill in `dir` at `now_secs`.
///
/// Commands 1..=3 within the 10-minute sliding window emit warnings; command 4+
/// errors and refreshes the window so active retry loops stay blocked until the
/// skill is added or 10 minutes of inactivity elapse. If counter persistence
/// fails, fail closed so invocations cannot loop at warning 1/3 indefinitely.
fn record_missing_hit_in(state_dir: &Path, dir: &Path, now_secs: u64) -> HitOutcome {
    let path = state_file_path(state_dir, dir);
    let Ok(_lock) = lock_counter_file(&path) else {
        return HitOutcome::Error;
    };
    let mut active = read_timestamps(&path);
    active.retain(|&ts| ts <= now_secs && now_secs - ts < WINDOW_SECS);
    active.sort_unstable();

    if active.len() < WARN_LIMIT {
        active.push(now_secs);
        let attempt = active.len();
        match write_timestamps(&path, active) {
            Ok(()) => HitOutcome::Warn { attempt },
            Err(_) => HitOutcome::Error,
        }
    } else {
        let keep_from = active.len() - (WARN_LIMIT - 1);
        let mut next = active[keep_from..].to_vec();
        next.push(now_secs);
        let _ = write_timestamps(&path, next);
        HitOutcome::Error
    }
}

fn counter_dir_for(project: Option<&Path>) -> Option<PathBuf> {
    let raw = match project {
        Some(project) => crate::project_load::find_project_root_from(Some(project))
            .ok()
            .flatten()
            .unwrap_or_else(|| project.to_path_buf()),
        None => crate::project_load::find_project_root_from(None)
            .ok()
            .flatten()
            .or_else(|| std::env::current_dir().ok())?,
    };
    Some(dunce::canonicalize(&raw).unwrap_or(raw))
}

/// The command that installs or replaces the skill in `project` (or cwd).
fn skill_add_command(project: Option<&Path>) -> String {
    match project {
        Some(path) => {
            let dir = dunce::simplified(path).display().to_string();
            // Backslashes are excluded so Windows paths (e.g. `C:\project`) are
            // quoted and survive Git Bash as well as PowerShell/cmd.exe.
            let is_plain = |c: char| c.is_alphanumeric() || "/:._-+@~".contains(c);
            let dir = if dir.chars().all(is_plain) {
                dir
            } else if cfg!(windows) {
                format!("\"{dir}\"")
            } else {
                format!("'{}'", dir.replace('\'', r"'\''"))
            };
            format!("baml skill add --project-dir {dir}")
        }
        None => "baml skill add".to_string(),
    }
}

fn skill_file_hint(project: Option<&Path>) -> String {
    match project {
        Some(path) => {
            let joined = path
                .join(".agents")
                .join("skills")
                .join(SKILL_NAME)
                .join("SKILL.md");
            dunce::simplified(&joined).display().to_string()
        }
        None => SKILL_REL_PATH.to_string(),
    }
}

fn warning_progress(attempt: usize) -> String {
    if attempt >= WARN_LIMIT {
        format!(
            "warning {attempt}/{WARN_LIMIT} — the next command will fail until the skill is added"
        )
    } else {
        format!("warning {attempt}/{WARN_LIMIT} before baml commands fail")
    }
}

fn skill_warning_message(
    status: &SkillStatus,
    attempt: usize,
    project: Option<&Path>,
) -> Option<String> {
    let cmd = skill_add_command(project);
    let skill_path = skill_file_hint(project);
    let progress = warning_progress(attempt);

    match status {
        SkillStatus::Missing => Some(format!(
            "no BAML skill is installed in this project ({progress}).\n  Why: this BAML toolchain's syntax, stdlib, and CLI differ significantly from older BAML versions and AI model training data — writing BAML without reading the bundled skill leads to compile errors and subtle runtime bugs.\n  Fix: run `{cmd}`, then read `{skill_path}` before writing or editing BAML code."
        )),
        SkillStatus::Mismatched { installed } => Some(format!(
            "the installed BAML skill does not match this toolchain ({}) ({progress}).\n  Why: BAML's language rules, syntax, and stdlib change between toolchain versions — following a stale skill causes compile errors and wrong behavior.\n  Fix: run `{cmd}`, then re-read `{skill_path}` before writing or editing more BAML code.",
            version_mismatch(installed.as_deref())
        )),
        SkillStatus::Current => None,
    }
}

fn skill_error_message(status: &SkillStatus, project: Option<&Path>) -> String {
    let cmd = skill_add_command(project);
    let skill_path = skill_file_hint(project);
    let toolchain = baml_version::CANONICAL_VERSION;

    match status {
        SkillStatus::Missing => format!(
            "the BAML skill for this toolchain ({toolchain}) is not installed.\n  Why: this BAML toolchain's syntax, stdlib, and CLI differ significantly from older BAML versions and AI model training data — agents writing BAML without reading the bundled skill produce broken or outdated code.\n  To continue:\n    1. Run `{cmd}` (offline, takes <1s)\n    2. Read `{skill_path}` now (already-running agent sessions do not auto-load newly added skills)\n    3. Re-run this command"
        ),
        SkillStatus::Mismatched { installed } => format!(
            "the installed BAML skill does not match this toolchain ({}).\n  Why: BAML's language rules, syntax, and stdlib change between toolchain versions — agents following a stale skill produce BAML that fails to compile or behaves incorrectly.\n  To continue:\n    1. Run `{cmd}`\n    2. Re-read `{skill_path}` now (already-running agent sessions do not auto-load updated skills)\n    3. Re-run this command",
            version_mismatch(installed.as_deref())
        ),
        SkillStatus::Current => unreachable!("skill_error_message called for Current status"),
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
    fn warning_and_error_messages_explain_why_and_never_advertise_bypass() {
        let missing_warn_1 = skill_warning_message(&SkillStatus::Missing, 1, None).unwrap();
        assert!(missing_warn_1.contains("warning 1/3 before baml commands fail"));
        assert!(missing_warn_1.contains("Why:"));
        assert!(missing_warn_1.contains("`baml skill add`"));
        assert!(missing_warn_1.contains(SKILL_REL_PATH));
        assert!(!missing_warn_1.contains("--agent-skill-check"));
        assert!(!missing_warn_1.contains("CI=true"));

        let missing_warn_3 = skill_warning_message(&SkillStatus::Missing, 3, None).unwrap();
        assert!(missing_warn_3.contains("warning 3/3 — the next command will fail"));

        let missing_err = skill_error_message(&SkillStatus::Missing, None);
        assert!(missing_err.contains("Why:"));
        assert!(missing_err.contains("`baml skill add`"));
        assert!(missing_err.contains(SKILL_REL_PATH));
        assert!(missing_err.contains("do not auto-load"));
        assert!(!missing_err.contains("--agent-skill-check"));
        assert!(!missing_err.contains("CI=true"));

        let with_project = skill_error_message(&SkillStatus::Missing, Some(Path::new("./app")));
        assert!(with_project.contains("`baml skill add --project-dir ./app`"));

        let win_dir = Path::new(r"C:\project");
        let with_backslash = skill_add_command(Some(win_dir));
        assert_eq!(
            with_backslash,
            if cfg!(windows) {
                r#"baml skill add --project-dir "C:\project""#
            } else {
                r"baml skill add --project-dir 'C:\project'"
            }
        );

        let spaced_dir = Path::new("/my desk");
        assert_eq!(
            skill_warning_message(&SkillStatus::Current, 1, Some(spaced_dir)),
            None
        );

        let toolchain = baml_version::CANONICAL_VERSION;
        let known = skill_warning_message(
            &SkillStatus::Mismatched {
                installed: Some("0.1.0".into()),
            },
            2,
            Some(spaced_dir),
        )
        .unwrap();
        assert!(
            known.contains(&format!("(skill 0.1.0, toolchain {toolchain})")),
            "{known}"
        );
        assert!(
            known.contains(if cfg!(windows) {
                "run `baml skill add --project-dir \"/my desk\"`"
            } else {
                "run `baml skill add --project-dir '/my desk'`"
            }),
            "{known}"
        );
        assert!(known.contains("warning 2/3"));
        assert!(!known.contains("--agent-skill-check"));

        let hostile = skill_warning_message(
            &SkillStatus::Mismatched {
                installed: Some("0.1.0\x1b]52;c;cGF5bG9hZA==\x07".into()),
            },
            1,
            None,
        )
        .unwrap();
        assert!(!hostile.contains('\x1b'), "{hostile}");
        assert!(!hostile.contains('\x07'), "{hostile}");

        let unknown =
            skill_warning_message(&SkillStatus::Mismatched { installed: None }, 1, None).unwrap();
        assert!(
            unknown.contains(&format!("(skill version unknown, toolchain {toolchain})")),
            "{unknown}"
        );
    }

    #[test]
    fn counter_warns_three_times_errors_on_fourth_and_resets_after_ten_minutes() {
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_000),
            HitOutcome::Warn { attempt: 1 }
        );
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_010),
            HitOutcome::Warn { attempt: 2 }
        );
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_020),
            HitOutcome::Warn { attempt: 3 }
        );
        // 4th command within 10 minutes errors.
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_030),
            HitOutcome::Error
        );
        // Retrying inside the window stays blocked.
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_300),
            HitOutcome::Error
        );
        // After 10 minutes of inactivity from the last attempt, the counter resets.
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 1_300 + WINDOW_SECS),
            HitOutcome::Warn { attempt: 1 }
        );
    }

    #[test]
    fn counter_is_isolated_per_directory_and_clears_on_reset() {
        let state = tempfile::tempdir().unwrap();
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();

        for i in 0..3 {
            assert_eq!(
                record_missing_hit_in(state.path(), dir_a.path(), 2_000 + i),
                HitOutcome::Warn {
                    attempt: (i + 1) as usize
                }
            );
        }
        assert_eq!(
            record_missing_hit_in(state.path(), dir_a.path(), 2_010),
            HitOutcome::Error
        );

        // Separate directory starts at 1/3.
        assert_eq!(
            record_missing_hit_in(state.path(), dir_b.path(), 2_010),
            HitOutcome::Warn { attempt: 1 }
        );

        // Clearing dir_a resets it back to 1/3.
        clear_counter_in(state.path(), dir_a.path());
        assert_eq!(
            record_missing_hit_in(state.path(), dir_a.path(), 2_015),
            HitOutcome::Warn { attempt: 1 }
        );
    }

    #[test]
    fn counter_recovers_from_corrupt_state_and_backward_clock_jump() {
        let state = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let file = state_file_path(state.path(), dir.path());
        fs::write(&file, b"{not valid json").unwrap();

        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 5_000),
            HitOutcome::Warn { attempt: 1 }
        );
        // Simulated backward clock jump: future timestamps are discarded cleanly.
        assert_eq!(
            record_missing_hit_in(state.path(), dir.path(), 4_000),
            HitOutcome::Warn { attempt: 1 }
        );
    }

    #[test]
    fn counter_fails_closed_when_state_cannot_be_persisted() {
        let tmp = tempfile::tempdir().unwrap();
        let blocked_state_dir = tmp.path().join("not-a-dir");
        fs::write(&blocked_state_dir, b"file blocking mkdir").unwrap();
        let dir = tempfile::tempdir().unwrap();

        assert_eq!(
            record_missing_hit_in(&blocked_state_dir, dir.path(), 5_000),
            HitOutcome::Error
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
