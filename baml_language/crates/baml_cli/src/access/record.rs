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

use super::{
    SHOW_SKILL, SkillStatus,
    process::{self, ProcessStamp},
};

/// A project record stands for whoever works there, so it has to run out.
const PROJECT_RECORD_LASTS: Duration = Duration::from_secs(4 * 60 * 60);
/// When other records are deleted. A conversation this old reads it again.
const RECORDS_ARE_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Whom a record is for, from the surest to the least sure.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RecordScope {
    /// One piece of work: a conversation and the subagents it starts. Most
    /// agents give one key for it. An agent known by its process also gives
    /// the ID its commands inherit, which a command detached from the process
    /// still has. Any key counts, and the guide saves them all.
    Work(Vec<RecordKey>),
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
    fn of(agent: &Agent, project_dir: Option<&Path>) -> Self {
        Self::of_with(agent, project_dir, process::nearest_ancestor)
    }

    /// When one agent runs another, the inner one inherits the outer one's
    /// variables, so all of them count: the inner agent's key then differs
    /// from the outer one's.
    fn of_with(
        agent: &Agent,
        project_dir: Option<&Path>,
        mut nearest_ancestor: impl FnMut(&str) -> Option<ProcessStamp>,
    ) -> Self {
        // For each agent, its IDs from the surest to the least sure.
        let ids: Vec<(&[u8], Vec<Vec<u8>>)> = agent
            .present
            .iter()
            .map(|present| {
                let spec = present.agent.spec();
                let process = spec
                    .process_name
                    .and_then(&mut nearest_ancestor)
                    .map(|stamp| [b"process".as_slice(), &stamp.bytes_to_hash()].concat());
                let work = present
                    .ids
                    .work
                    .as_ref()
                    .map(|work| [b"work".as_slice(), work.bytes_to_hash()].concat());
                (
                    spec.label.as_bytes(),
                    process.into_iter().chain(work).collect(),
                )
            })
            .collect();
        let key_count = ids.iter().map(|(_, ids)| ids.len()).max().unwrap_or(0);
        if key_count > 0 {
            let keys = (0..key_count)
                .map(|index| {
                    let mut parts: Vec<&[u8]> = Vec::new();
                    for (label, ids) in &ids {
                        parts.push(label);
                        parts.push(match ids.get(index).or(ids.last()) {
                            Some(id) => id,
                            None => b"no id",
                        });
                    }
                    RecordKey::new("work", &parts)
                })
                .collect();
            return Self::Work(keys);
        }

        let mut parts: Vec<&[u8]> = ids.iter().map(|(label, _)| *label).collect();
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

    fn keys(&self) -> &[RecordKey] {
        match self {
            Self::Work(keys) => keys,
            Self::Project { key, .. } => std::slice::from_ref(key),
        }
    }

    /// The command that saves a record the blocked command will find, even if
    /// the agent runs it from another folder.
    pub(super) fn show_command(&self) -> String {
        match self {
            Self::Work(_) => SHOW_SKILL.to_owned(),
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
        // PowerShell expands `$` in double quotes, never in single quotes.
        format!("'{}'", path.replace('\'', "''"))
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Where it is remembered that an agent was shown this version's skill.
#[derive(Clone, Debug)]
pub(crate) struct SkillRecord {
    pub scope: RecordScope,
    /// One file for each of the scope's keys. The first is the surest.
    pub paths: Vec<PathBuf>,
}

impl SkillRecord {
    pub(crate) fn of(agent: &Agent, project_dir: Option<&Path>) -> Self {
        Self::in_folder(&records_folder(), RecordScope::of(agent, project_dir))
    }

    fn in_folder(folder: &Path, scope: RecordScope) -> Self {
        let paths = scope
            .keys()
            .iter()
            .map(|key| folder.join(format!("{}-{}", key.0, baml_version::CANONICAL_VERSION)))
            .collect();
        Self { paths, scope }
    }

    /// Where the surest record is, or would be.
    pub(crate) fn path(&self) -> &Path {
        &self.paths[0]
    }

    fn folder(&self) -> Option<&Path> {
        self.path().parent()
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
        let any_current = self.paths.iter().any(|path| {
            fs::symlink_metadata(path).is_ok_and(|metadata| {
                metadata.is_file()
                    && match self.scope {
                        RecordScope::Work(_) => true,
                        // A time in the future has no age, and doesn't count.
                        RecordScope::Project { .. } => metadata
                            .modified()
                            .is_ok_and(|shown| is_younger(shown, now, PROJECT_RECORD_LASTS)),
                    }
            })
        });
        any_current && self.folder().is_some_and(is_private)
    }

    /// Whether `save` would work: the folder is ours and every record file
    /// can be written. Only asked when the command is about to be blocked,
    /// so anything in the way leads to reminders, never to a block.
    fn can_save(&self) -> bool {
        self.folder().is_some_and(|folder| {
            create_private(folder).is_ok()
                && tempfile::NamedTempFile::new_in(folder).is_ok()
                && self
                    .paths
                    .iter()
                    .all(|path| match fs::symlink_metadata(path) {
                        Ok(_) => open_record(path, RecordOpen::Check).is_ok(),
                        Err(error) => error.kind() == io::ErrorKind::NotFound,
                    })
        })
    }

    /// Remembers that the skill was shown just now.
    pub(crate) fn save(&self) -> io::Result<()> {
        let folder = self
            .folder()
            .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
        create_private(folder)?;
        let now = SystemTime::now();
        for path in &self.paths {
            open_record(path, RecordOpen::Save)?.set_modified(now)?;
        }
        delete_old_records(folder, now, &self.paths);
        Ok(())
    }
}

/// Why a record is opened.
#[derive(Clone, Copy)]
enum RecordOpen {
    /// Only to see that it can be written. Changes nothing, not even the
    /// time it was last written, which is when the guide was shown.
    Check,
    Save,
}

/// Opens a record for writing, never through a link.
fn open_record(path: &Path, purpose: RecordOpen) -> io::Result<fs::File> {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    if let RecordOpen::Save = purpose {
        options.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

fn is_younger(time: SystemTime, now: SystemTime, age: Duration) -> bool {
    now.duration_since(time).is_ok_and(|elapsed| elapsed < age)
}

/// Deletes records older than [`RECORDS_ARE_KEPT`], but never the ones just
/// saved, even if their time says otherwise.
fn delete_old_records(folder: &Path, now: SystemTime, just_saved: &[PathBuf]) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let is_old = entry
            .metadata()
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|time| !is_younger(time, now, RECORDS_ARE_KEPT) && time < now);
        if is_old && !just_saved.contains(&entry.path()) {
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

/// Whether the folder and the one around it are this user's, and only this
/// user can change them. Anyone can put a folder or a link with our name in a
/// shared temp folder.
#[cfg(unix)]
fn is_private(folder: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    const WRITABLE_BY_OTHERS: u32 = 0o022;
    [Some(folder), folder.parent()]
        .into_iter()
        .flatten()
        .all(|folder| {
            fs::symlink_metadata(folder).is_ok_and(|metadata| {
                metadata.is_dir()
                    && metadata.uid() == user_id()
                    && metadata.mode() & WRITABLE_BY_OTHERS == 0
            })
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
        // Tests don't run inside an agent's process.
        RecordScope::of_with(caller.agent().expect("an agent"), Some(project), |_| None)
    }

    fn scope_in_process(
        variables: &[(&str, &str)],
        project: &Path,
        process: Option<u32>,
    ) -> RecordScope {
        let caller = Caller::detect_with(|name| {
            variables
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| OsString::from(value))
        })
        .unwrap();
        RecordScope::of_with(caller.agent().unwrap(), Some(project), |_| {
            process.map(|id| ProcessStamp { id, started: 7 })
        })
    }

    #[test]
    fn every_id_has_a_record_of_its_own() {
        let project = tempfile::tempdir().unwrap();
        for &agent in KnownAgent::ALL {
            let spec = agent.spec();
            let marker = (spec.detected_by[0], "1");
            if let Some(id) = spec.work_id {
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
    fn subagents_share_their_parents_record() {
        let project = tempfile::tempdir().unwrap();
        // What Codex sets: a thread for each subagent, the parent's session.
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
        assert_eq!(codex("parent", "work"), codex("subagent", "work"));
        assert_ne!(codex("parent", "work"), codex("parent", "other work"));
    }

    #[test]
    fn opencode_is_known_by_its_process_then_by_its_session() {
        let project = tempfile::tempdir().unwrap();
        let opencode = |session, process| {
            scope_in_process(
                &[("OPENCODE", "1"), ("OPENCODE_SESSION_ID", session)],
                project.path(),
                process,
            )
        };
        let parent = opencode("parent", Some(85));
        let RecordScope::Work(keys) = &parent else {
            panic!("{parent:?}")
        };
        assert_eq!(keys.len(), 2);
        // A subagent: a session of its own, the same process.
        let RecordScope::Work(subagent) = opencode("subagent", Some(85)) else {
            unreachable!()
        };
        assert_eq!(subagent[0], keys[0]);
        // Detached from the process, with the session it inherited.
        assert_eq!(
            opencode("parent", None),
            RecordScope::Work(vec![keys[1].clone()])
        );
        // Another opencode.
        let RecordScope::Work(other) = opencode("other", Some(99)) else {
            unreachable!()
        };
        assert!(other.iter().all(|key| !keys.contains(key)));
    }

    #[test]
    fn any_saved_key_counts() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("user/skill");
        let process = RecordKey::new("test", &[b"process"]);
        let session = RecordKey::new("test", &[b"session"]);
        let parent = SkillRecord::in_folder(
            &folder,
            RecordScope::Work(vec![process.clone(), session.clone()]),
        );
        parent.save().unwrap();
        for keys in [vec![process], vec![session]] {
            let record = SkillRecord::in_folder(&folder, RecordScope::Work(keys));
            assert_eq!(record.status(), SkillStatus::Shown);
        }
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
        let thread = SkillRecord::in_folder(&folder, RecordScope::Work(vec![key()]));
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
            SkillRecord::in_folder(&folder, RecordScope::Work(vec![RecordKey(name.into())]))
        };
        for (name, age) in [
            ("old", 2 * RECORDS_ARE_KEPT),
            ("recent", RECORDS_ARE_KEPT / 2),
        ] {
            record(name).save().unwrap();
            fs::File::options()
                .write(true)
                .open(record(name).path())
                .unwrap()
                .set_modified(SystemTime::now() - age)
                .unwrap();
        }
        record("new").save().unwrap();
        assert!(!record("old").path().exists());
        assert!(record("recent").path().exists());
        assert!(record("new").path().exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cannot_be_used_is_not_waited_for() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let temp = tempfile::tempdir().unwrap();
        let record = |folder: &Path| {
            SkillRecord::in_folder(folder, RecordScope::Work(vec![RecordKey::new("test", &[])]))
        };

        // A link someone else could have made, to a folder with a record in it.
        let real = temp.path().join("real");
        record(&real.join("skill")).save().unwrap();
        symlink(&real, temp.path().join("link")).unwrap();
        let linked = record(&temp.path().join("link/skill"));
        assert_eq!(linked.status(), SkillStatus::CannotSave);
        assert!(linked.save().is_err());

        // A folder other users can change, where they could swap a record
        // for a link.
        let shared = temp.path().join("shared/skill");
        fs::create_dir_all(&shared).unwrap();
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(record(&shared).status(), SkillStatus::CannotSave);
        assert!(record(&shared).save().is_err());

        // A record that is a link is never written through.
        let linked_record = record(&temp.path().join("own/skill"));
        fs::create_dir_all(linked_record.folder().unwrap()).unwrap();
        fs::set_permissions(
            linked_record.folder().unwrap(),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let elsewhere = temp.path().join("elsewhere");
        fs::write(&elsewhere, "keep").unwrap();
        symlink(&elsewhere, linked_record.path()).unwrap();
        assert!(linked_record.save().is_err());
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "keep");

        let locked = temp.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        // Root can write anywhere.
        if user_id() != 0 {
            assert_eq!(
                record(&locked.join("user/skill")).status(),
                SkillStatus::CannotSave
            );

            // Checking a record doesn't renew it.
            let expired = record(&temp.path().join("expired/skill"));
            expired.save().unwrap();
            let long_ago = SystemTime::now() - Duration::from_secs(5 * 60 * 60);
            fs::File::options()
                .write(true)
                .open(expired.path())
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
            assert!(expired.can_save());
            assert_eq!(
                fs::metadata(expired.path()).unwrap().modified().unwrap(),
                long_ago
            );

            // A record that is there but can't be written.
            let read_only = record(&temp.path().join("read_only/skill"));
            read_only.save().unwrap();
            fs::set_permissions(read_only.path(), fs::Permissions::from_mode(0o400)).unwrap();
            assert!(!read_only.can_save());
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
