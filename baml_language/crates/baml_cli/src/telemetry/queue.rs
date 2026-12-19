use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

pub(super) const ROTATE_INTERVAL: Duration = Duration::from_secs(10 * 60);

const ORPHAN_AGE: Duration = Duration::from_secs(30 * 60);

const STALE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

pub(super) fn queue_dir() -> PathBuf {
    baml_release::baml_home().join("telemetry")
}

pub(super) fn new_live_path_in(dir: &Path) -> PathBuf {
    let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
    dir.join(format!("live_{}_{suffix}.jsonl", std::process::id()))
}

pub(super) fn append_line(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)?;
    file.write_all(format!("{line}\n").as_bytes())
}

pub(super) fn seal(live: &Path) -> Option<PathBuf> {
    let len = fs::metadata(live).ok()?.len();
    if len == 0 {
        let _ = fs::remove_file(live);
        return None;
    }
    let name = live.file_name()?.to_str()?;
    let sealed_name = name
        .strip_prefix("live_")
        .map(|rest| format!("sealed_{rest}"))?;
    let sealed = live.with_file_name(sealed_name);
    fs::rename(live, &sealed).ok()?;
    Some(sealed)
}

pub(super) fn has_sealed_work_in(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with("sealed_"))
}

pub(super) fn spawn_flush_child() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };

    let mut cmd = std::process::Command::new(exe);
    cmd.arg("__flush-telemetry")
        .env("BAML_CLI_ALLOW_DIRECT", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }

    let _ = cmd.spawn();
}

pub(super) fn drain(dir: &Path, disabled: bool) {
    if disabled {
        purge_all_in(dir);
        return;
    }

    purge_stale_in(dir);
    seal_orphans_in(dir);

    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let sealed: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().starts_with("sealed_"))
                .unwrap_or(false)
        })
        .collect();

    for path in sealed {
        let Some(claimed) = claim(&path) else {
            continue;
        };
        if disabled {
            let _ = fs::remove_file(&claimed);
            continue;
        }
        if send_file(&claimed) {
            let _ = fs::remove_file(&claimed);
        } else {
            let _ = unclaim(&claimed);
        }
    }
}

fn claim(sealed: &Path) -> Option<PathBuf> {
    let name = sealed.file_name()?.to_str()?;
    let claimed = sealed.with_file_name(format!("sending_{}_{name}", std::process::id()));
    fs::rename(sealed, &claimed).ok()?;
    Some(claimed)
}

fn unclaim(claimed: &Path) -> Option<()> {
    let name = claimed.file_name()?.to_str()?;
    let rest = name.strip_prefix("sending_")?;
    let sealed_name = rest.split_once('_').map(|(_pid, rest)| rest)?;
    let sealed = claimed.with_file_name(sealed_name);
    fs::rename(claimed, sealed).ok()
}

fn send_file(path: &Path) -> bool {
    let Ok(contents) = fs::read_to_string(path) else {
        return true;
    };
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(body) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        if !super::post::send_body(&body) {
            return false;
        }
    }
    true
}

fn seal_orphans_in(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("live_") {
            continue;
        }
        if older_than(&path, ORPHAN_AGE) {
            let _ = seal(&path);
        }
    }
}

fn purge_stale_in(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if older_than(&path, STALE_AGE) {
            let _ = fs::remove_file(&path);
        }
    }
}

fn purge_all_in(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("live_") || name.starts_with("sealed_") || name.starts_with("sending_")
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn older_than(path: &Path, age: Duration) -> bool {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|mtime| mtime.elapsed().ok())
        .map(|elapsed| elapsed > age)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_then_seal_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let live = new_live_path_in(dir.path());

        append_line(&live, r#"{"event":"a"}"#).unwrap();
        append_line(&live, r#"{"event":"b"}"#).unwrap();

        let sealed = seal(&live).expect("non-empty file should seal");
        assert!(!live.exists());
        assert!(sealed.exists());
        assert!(
            sealed
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("sealed_")
        );

        let contents = fs::read_to_string(&sealed).unwrap();
        assert_eq!(contents.lines().count(), 2);
    }

    #[test]
    fn seal_skips_missing_and_empty() {
        let dir = tempfile::tempdir().unwrap();
        let live = new_live_path_in(dir.path());
        assert!(seal(&live).is_none(), "missing file");

        fs::write(&live, "").unwrap();
        assert!(seal(&live).is_none(), "empty file");
        assert!(!live.exists(), "empty leftover should be removed");
    }

    #[test]
    fn claim_and_unclaim_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let live = new_live_path_in(dir.path());
        append_line(&live, r#"{"event":"a"}"#).unwrap();
        let sealed = seal(&live).unwrap();
        let original_name = sealed.file_name().unwrap().to_os_string();

        let claimed = claim(&sealed).expect("first claim wins");
        assert!(!sealed.exists());
        assert!(claimed.exists());
        assert!(claim(&sealed).is_none());

        unclaim(&claimed).expect("unclaim restores the sealed name");
        assert!(!claimed.exists());
        let restored = dir.path().join(&original_name);
        assert!(restored.exists(), "restored to original sealed name");
    }

    #[test]
    fn live_paths_are_unique_per_mint() {
        let dir = tempfile::tempdir().unwrap();
        let a = new_live_path_in(dir.path());
        let b = new_live_path_in(dir.path());
        assert_ne!(a, b);
    }

    #[test]
    fn drain_disabled_purges_all_states() {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        fs::write(d.join("live_1_aaaa.jsonl"), r#"{"event":"a"}"#).unwrap();
        fs::write(d.join("sealed_2_bbbb.jsonl"), r#"{"event":"b"}"#).unwrap();
        fs::write(d.join("sending_3_sealed_4_cccc.jsonl"), r#"{"event":"c"}"#).unwrap();

        drain(d, true);

        let remaining = fs::read_dir(d).unwrap().flatten().count();
        assert_eq!(remaining, 0, "disabled drain must purge the whole queue");
    }

    #[test]
    fn sweeps_leave_fresh_files_alone() {
        let dir = tempfile::tempdir().unwrap();
        let live = new_live_path_in(dir.path());
        append_line(&live, r#"{"event":"a"}"#).unwrap();

        seal_orphans_in(dir.path());
        purge_stale_in(dir.path());

        assert!(live.exists(), "fresh live file must not be swept");
    }
}
