//! Remembers which agents were shown the skill: one empty file each, in the
//! system's temp folder, since a sandboxed agent often can't write elsewhere.

use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use baml_env::caller::{Agent, AgentIdentity};
use sha2::{Digest as _, Sha256};

use super::{SHOW_SKILL, SkillStatus};

/// A project record stands for whoever works there, so it has to run out.
const PROJECT_RECORD_LASTS: Duration = Duration::from_secs(4 * 60 * 60);
/// When other records are deleted. A conversation this old reads it again.
const RECORDS_ARE_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Whom a record is for, from the surest to the least sure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordScope {
    /// One conversation.
    Thread(RecordKey),
    /// A conversation and its subagents, which can't be told apart.
    Session(RecordKey),
    /// The agent gives no ID, so any conversation in this folder.
    Project { key: RecordKey, folder: PathBuf },
}

/// A hash, so that no ID is ever written down.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RecordKey(String);

impl RecordKey {
    fn new(kind: &str, parts: &[&[u8]]) -> Self {
        let mut hash = Sha256::new();
        for part in [b"baml skill record", kind.as_bytes()].iter().chain(parts) {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part);
        }
        let mut key = String::new();
        for byte in &hash.finalize()[..16] {
            let _ = write!(key, "{byte:02x}");
        }
        Self(key)
    }
}

impl RecordScope {
    /// The narrowest scope the agent's IDs allow. When one agent runs another,
    /// the inner one inherits the outer one's variables, so all of them count:
    /// the inner agent's key then differs from the outer one's.
    fn of(agent: &Agent, project_dir: Option<&Path>) -> Self {
        let mut parts: Vec<&[u8]> = Vec::new();
        let mut has_id = false;
        let mut only_threads = true;
        for present in &agent.present {
            parts.push(present.agent.spec().label.as_bytes());
            let (kind, id): (&[u8], &[u8]) = match (&present.ids.thread, &present.ids.session) {
                (Some(thread), _) => (b"thread", thread.bytes_to_hash()),
                (None, Some(session)) => {
                    only_threads = false;
                    (b"session", session.bytes_to_hash())
                }
                (None, None) => {
                    only_threads = false;
                    parts.push(b"no id");
                    continue;
                }
            };
            has_id = true;
            parts.extend([kind, id]);
        }
        if has_id && only_threads {
            return Self::Thread(RecordKey::new("thread", &parts));
        }
        if has_id {
            return Self::Session(RecordKey::new("session", &parts));
        }
        if let AgentIdentity::SelfNamed(name) = &agent.identity {
            parts.push(name.as_bytes());
        }
        let folder = crate::skill_command::agent_folder(project_dir);
        parts.push(folder.as_os_str().as_encoded_bytes());
        Self::Project {
            key: RecordKey::new("project", &parts),
            folder,
        }
    }

    fn key(&self) -> &RecordKey {
        match self {
            Self::Thread(key) | Self::Session(key) | Self::Project { key, .. } => key,
        }
    }

    /// The command that saves a record the blocked command will find, even if
    /// the agent runs it from another folder.
    pub(super) fn show_command(&self) -> String {
        match self {
            Self::Thread(_) | Self::Session(_) => SHOW_SKILL.to_owned(),
            Self::Project { folder, .. } => {
                let folder = dunce::simplified(folder).display().to_string();
                format!("{SHOW_SKILL} --project-dir {}", quoted(&folder))
            }
        }
    }
}

/// `path` as one word in a shell.
fn quoted(path: &str) -> String {
    let is_plain = path
        .chars()
        .all(|c| c.is_alphanumeric() || "/._-+@:=,".contains(c) || (cfg!(windows) && c == '\\'));
    if is_plain {
        path.to_owned()
    } else if cfg!(windows) {
        format!("\"{path}\"")
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Where it is remembered that an agent was shown this version's skill.
#[derive(Clone, Debug)]
pub(crate) struct SkillRecord {
    pub scope: RecordScope,
    pub path: PathBuf,
}

impl SkillRecord {
    pub(crate) fn of(agent: &Agent, project_dir: Option<&Path>) -> Self {
        Self::in_folder(&records_folder(), RecordScope::of(agent, project_dir))
    }

    fn in_folder(folder: &Path, scope: RecordScope) -> Self {
        let name = format!("{}-{}", scope.key().0, baml_version::CANONICAL_VERSION);
        Self {
            path: folder.join(name),
            scope,
        }
    }

    pub(crate) fn status(&self) -> SkillStatus {
        if self.is_current(SystemTime::now()) {
            SkillStatus::Shown
        } else if self.can_save() {
            SkillStatus::NotShown
        } else {
            SkillStatus::CannotSave
        }
    }

    fn is_current(&self, now: SystemTime) -> bool {
        let Ok(metadata) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        let is_current = metadata.is_file()
            && match self.scope {
                RecordScope::Thread(_) | RecordScope::Session(_) => true,
                // A time in the future has no age, and doesn't count.
                RecordScope::Project { .. } => metadata
                    .modified()
                    .is_ok_and(|shown| is_younger(shown, now, PROJECT_RECORD_LASTS)),
            };
        is_current && self.path.parent().is_some_and(is_private)
    }

    /// Only asked when the command is about to be blocked.
    fn can_save(&self) -> bool {
        self.path.parent().is_some_and(|folder| {
            create_private(folder).is_ok() && tempfile::NamedTempFile::new_in(folder).is_ok()
        })
    }

    /// Remembers that the skill was shown just now.
    pub(crate) fn save(&self) -> io::Result<()> {
        let folder = self
            .path
            .parent()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        create_private(folder)?;
        let now = SystemTime::now();
        fs::File::create(&self.path)?.set_modified(now)?;
        delete_old_records(folder, now);
        Ok(())
    }
}

fn is_younger(time: SystemTime, now: SystemTime, age: Duration) -> bool {
    now.duration_since(time).is_ok_and(|elapsed| elapsed < age)
}

fn delete_old_records(folder: &Path, now: SystemTime) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let is_old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|time| !is_younger(time, now, RECORDS_ARE_KEPT) && time < now);
        if is_old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// `<temp>/.baml-<user>/skill`. Temp folders can be shared between users.
fn records_folder() -> PathBuf {
    std::env::temp_dir().join(user_folder_name()).join("skill")
}

#[cfg(unix)]
fn user_folder_name() -> String {
    format!(".baml-{}", user_id())
}

/// On Windows every user has a temp folder of their own.
#[cfg(not(unix))]
fn user_folder_name() -> String {
    ".baml".to_owned()
}

#[cfg(unix)]
#[expect(unsafe_code, reason = "the standard library can't tell the user's ID")]
fn user_id() -> u32 {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

fn create_private(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700);
    }
    builder.create(folder)?;
    if is_private(folder) {
        Ok(())
    } else {
        Err(io::Error::from(io::ErrorKind::PermissionDenied))
    }
}

/// Whether the folder and the one around it are this user's. Anyone can put a
/// folder or a link with our name in a shared temp folder.
#[cfg(unix)]
fn is_private(folder: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    [Some(folder), folder.parent()]
        .into_iter()
        .flatten()
        .all(|folder| {
            fs::symlink_metadata(folder)
                .is_ok_and(|metadata| metadata.is_dir() && metadata.uid() == user_id())
        })
}

#[cfg(not(unix))]
fn is_private(folder: &Path) -> bool {
    folder.is_dir()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use baml_env::caller::{Caller, KnownAgent};

    use super::*;

    fn scope(variables: &[(&str, &str)], project: &Path) -> RecordScope {
        let caller = Caller::detect_with(|name| {
            variables
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| OsString::from(value))
        })
        .unwrap();
        RecordScope::of(caller.agent().expect("an agent"), Some(project))
    }

    #[test]
    fn every_id_has_a_record_of_its_own() {
        let project = tempfile::tempdir().unwrap();
        for &agent in KnownAgent::ALL {
            let spec = agent.spec();
            let marker = (spec.detected_by[0], "1");
            for id in [spec.thread_id, spec.session_id].into_iter().flatten() {
                let first = scope(&[marker, (id, "one")], project.path());
                let again = scope(&[marker, (id, "one")], project.path());
                let other = scope(&[marker, (id, "two")], project.path());
                assert_eq!(first, again, "{id}");
                assert_ne!(first, other, "{id}");
                assert!(!matches!(first, RecordScope::Project { .. }), "{id}");
            }
        }
    }

    #[test]
    fn the_narrowest_id_is_used() {
        let project = tempfile::tempdir().unwrap();
        let codex = |thread, session| {
            scope(
                &[
                    ("CODEX_CI", "1"),
                    ("CODEX_THREAD_ID", thread),
                    ("CODEX_SESSION_ID", session),
                ],
                project.path(),
            )
        };
        assert!(matches!(codex("main", "all"), RecordScope::Thread(_)));
        assert_ne!(codex("main", "all"), codex("subagent", "all"));
        let claude = scope(
            &[("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "all")],
            project.path(),
        );
        assert!(matches!(claude, RecordScope::Session(_)));
    }

    #[test]
    fn an_agent_run_by_another_reads_the_skill_itself() {
        let project = tempfile::tempdir().unwrap();
        let claude = [("CLAUDECODE", "1"), ("CLAUDE_CODE_SESSION_ID", "outer")];
        let outer = scope(&claude, project.path());
        for inner in [("CODEX_THREAD_ID", "inner"), ("GEMINI_CLI", "1")] {
            let mut variables = claude.to_vec();
            variables.push(inner);
            assert_ne!(scope(&variables, project.path()), outer, "{inner:?}");
        }
    }

    #[test]
    fn agents_without_an_id_are_known_by_project() {
        let one = tempfile::tempdir().unwrap();
        let two = tempfile::tempdir().unwrap();
        let gemini = [("GEMINI_CLI", "1")];
        let first = scope(&gemini, one.path());
        assert!(matches!(first, RecordScope::Project { .. }));
        assert_ne!(first, scope(&gemini, two.path()));
        assert_ne!(first, scope(&[("AI_AGENT", "other")], one.path()));

        // Anywhere in the repo, and from the folder the message names.
        fs::create_dir_all(one.path().join(".git")).unwrap();
        fs::create_dir_all(one.path().join("apps/shop")).unwrap();
        assert_eq!(first, scope(&gemini, &one.path().join("apps/shop")));
        let RecordScope::Project { folder, .. } = &first else {
            unreachable!()
        };
        assert_eq!(first, scope(&gemini, folder));
        assert!(
            first
                .show_command()
                .starts_with("baml skill show --project-dir ")
        );
    }

    #[test]
    fn project_records_run_out_and_others_do_not() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("user/skill");
        let key = || RecordKey::new("test", &[]);
        let now = SystemTime::now();
        let thread = SkillRecord::in_folder(&folder, RecordScope::Thread(key()));
        assert_eq!(thread.status(), SkillStatus::NotShown);
        thread.save().unwrap();
        assert_eq!(thread.status(), SkillStatus::Shown);
        assert!(thread.is_current(now + 2 * PROJECT_RECORD_LASTS));

        let project = SkillRecord::in_folder(
            &folder,
            RecordScope::Project {
                key: key(),
                folder: PathBuf::new(),
            },
        );
        project.save().unwrap();
        assert!(project.is_current(SystemTime::now()));
        assert!(!project.is_current(now + 2 * PROJECT_RECORD_LASTS));
        assert!(!project.is_current(now - PROJECT_RECORD_LASTS));
    }

    #[test]
    fn saving_deletes_only_old_records() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("user/skill");
        let record = |name: &str| {
            SkillRecord::in_folder(&folder, RecordScope::Thread(RecordKey(name.into())))
        };
        for (name, age) in [
            ("old", 2 * RECORDS_ARE_KEPT),
            ("recent", RECORDS_ARE_KEPT / 2),
        ] {
            record(name).save().unwrap();
            fs::File::options()
                .write(true)
                .open(record(name).path)
                .unwrap()
                .set_modified(SystemTime::now() - age)
                .unwrap();
        }
        record("new").save().unwrap();
        assert!(!record("old").path.exists());
        assert!(record("recent").path.exists());
        assert!(record("new").path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_used_is_not_waited_for() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let temp = tempfile::tempdir().unwrap();
        let record = |folder: &Path| {
            SkillRecord::in_folder(folder, RecordScope::Thread(RecordKey::new("test", &[])))
        };

        // A link someone else could have made, to a folder with a record in it.
        let real = temp.path().join("real");
        record(&real.join("skill")).save().unwrap();
        symlink(&real, temp.path().join("link")).unwrap();
        let linked = record(&temp.path().join("link/skill"));
        assert_eq!(linked.status(), SkillStatus::CannotSave);
        assert!(linked.save().is_err());

        let locked = temp.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        // Root can write anywhere.
        if user_id() != 0 {
            assert_eq!(
                record(&locked.join("user/skill")).status(),
                SkillStatus::CannotSave
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn folders_are_quoted_for_the_shell() {
        assert_eq!(quoted("/code/shop"), "/code/shop");
        assert_eq!(quoted("/my code/$x"), "'/my code/$x'");
        assert_eq!(quoted("/it's"), r"'/it'\''s'");
    }
}
