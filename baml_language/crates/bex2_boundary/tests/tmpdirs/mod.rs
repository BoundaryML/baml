// Directories the tests write packed libraries into, one per test process:
// `<parent>/<prefix><pid>`. When the process exits with no failed test its
// directories are removed; a failed run keeps them, for reading the packed
// files afterwards. The first use in a process also removes the siblings
// whose process is gone (a crashed, killed or failed earlier run), and only
// those: two runs of these tests can share one machine, so a directory is
// never judged by its age.
#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

/// This process's directories, removed at exit when no test failed.
static DIRS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// A test panicked in this process.
static FAILED: AtomicBool = AtomicBool::new(false);
static INSTALL: std::sync::Once = std::sync::Once::new();

/// This process's directory `<parent>/<prefix><pid>`, made on first use,
/// after the sweep of `parent`'s dead siblings.
pub(crate) fn run_dir(parent: &Path, prefix: &str) -> PathBuf {
    INSTALL.call_once(install);
    let dir = parent.join(format!("{prefix}{}", std::process::id()));
    let mut dirs = DIRS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !dirs.contains(&dir) {
        sweep(parent, prefix);
        std::fs::create_dir_all(&dir).unwrap();
        dirs.push(dir.clone());
    }
    dir
}

/// A panic marks the run failed (no test catches one on purpose), and the
/// directories are removed at exit unless it did.
fn install() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        FAILED.store(true, Ordering::SeqCst);
        prev(info);
    }));
    #[cfg(unix)]
    // SAFETY: registers a plain `extern "C"` function with no arguments.
    unsafe {
        libc::atexit(remove_at_exit);
    }
}

#[cfg(unix)]
extern "C" fn remove_at_exit() {
    if FAILED.load(Ordering::SeqCst) {
        return;
    }
    let dirs = DIRS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for d in dirs.iter() {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// Removes the entries of `parent` named `<prefix><pid>` or
/// `<prefix><name>-<pid>` whose process is not running. The running
/// processes are listed once (`ps`); if they cannot be, nothing is removed.
fn sweep(parent: &Path, prefix: &str) {
    #[cfg(unix)]
    {
        let Ok(entries) = std::fs::read_dir(parent) else {
            return;
        };
        let Some(alive) = running_pids() else {
            return;
        };
        let me = std::process::id();
        for e in entries.flatten() {
            let name = e.file_name();
            let Some(rest) = name.to_str().and_then(|n| n.strip_prefix(prefix)) else {
                continue;
            };
            let pid_text = rest.rsplit('-').next().unwrap_or(rest);
            let Ok(pid) = pid_text.parse::<u32>() else {
                continue;
            };
            if pid == me || alive.contains(&pid) {
                continue;
            }
            let path = e.path();
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(&path)
            } else {
                std::fs::remove_file(&path)
            };
        }
    }
    #[cfg(not(unix))]
    let _ = (parent, prefix);
}

#[cfg(unix)]
fn running_pids() -> Option<std::collections::HashSet<u32>> {
    let out = std::process::Command::new("ps")
        .args(["-A", "-o", "pid="])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let pids: std::collections::HashSet<u32> = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .collect();
    (!pids.is_empty()).then_some(pids)
}
