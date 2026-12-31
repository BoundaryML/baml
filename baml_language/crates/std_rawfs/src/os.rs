//! The operating system's filesystem.

// The signatures match those in `host`, where every call can fail.
#![allow(clippy::unnecessary_wraps)]

use std::{
    io::{Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use bex2_blocking::CancelFlag;

use crate::{Attributes, DirEntry, Error, ErrorKind, FileKind, Open, Result, SeekTo, Stat, closed};

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io {
            kind: match e.kind() {
                std::io::ErrorKind::NotFound => ErrorKind::NotFound,
                std::io::ErrorKind::NotADirectory => ErrorKind::NotADirectory,
                _ => ErrorKind::Other,
            },
            message: e.to_string(),
        }
    }
}

fn kind(ft: std::fs::FileType) -> FileKind {
    if ft.is_file() {
        FileKind::File
    } else if ft.is_dir() {
        FileKind::Dir
    } else if ft.is_symlink() {
        FileKind::Symlink
    } else {
        FileKind::Other
    }
}

#[cfg(unix)]
fn mode_of(permissions: &std::fs::Permissions) -> u32 {
    use std::os::unix::fs::PermissionsExt as _;
    permissions.mode() & 0o7777
}

/// Windows files are only writable or read-only.
#[cfg(not(unix))]
fn mode_of(permissions: &std::fs::Permissions) -> u32 {
    if permissions.readonly() { 0o444 } else { 0o666 }
}

#[cfg(unix)]
fn permissions(
    mode: u32,
    _: impl FnOnce() -> std::io::Result<std::fs::Metadata>,
) -> std::io::Result<std::fs::Permissions> {
    use std::os::unix::fs::PermissionsExt as _;
    Ok(std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn permissions(
    mode: u32,
    current: impl FnOnce() -> std::io::Result<std::fs::Metadata>,
) -> std::io::Result<std::fs::Permissions> {
    let mut permissions = current()?.permissions();
    permissions.set_readonly(mode & 0o200 == 0);
    Ok(permissions)
}

pub(crate) fn stat(path: &Path, follow: bool) -> Result<Stat> {
    let meta = if follow {
        std::fs::metadata(path)?
    } else {
        std::fs::symlink_metadata(path)?
    };
    let mode = mode_of(&meta.permissions());
    Ok(Stat {
        kind: kind(meta.file_type()),
        size: meta.len(),
        mode: Some(mode),
        is_executable: if cfg!(unix) {
            mode & 0o111 != 0
        } else {
            meta.is_file()
        },
        modified_ms: meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_millis()).ok()),
    })
}

pub(crate) fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
    std::fs::read_dir(path)?
        .map(|entry| {
            let entry = entry?;
            Ok(DirEntry {
                kind: kind(entry.file_type()?),
                name: entry.file_name(),
            })
        })
        .collect()
}

pub(crate) fn create_dir(path: &Path, recursive: bool) -> Result<()> {
    if recursive {
        std::fs::create_dir_all(path)?;
    } else {
        std::fs::create_dir(path)?;
    }
    Ok(())
}

pub(crate) fn remove_file(path: &Path) -> Result<()> {
    Ok(std::fs::remove_file(path)?)
}

pub(crate) fn discard_file(path: &Path) {
    drop(std::fs::remove_file(path));
}

pub(crate) fn remove_dir(path: &Path, recursive: bool) -> Result<()> {
    if recursive {
        std::fs::remove_dir_all(path)?;
    } else {
        std::fs::remove_dir(path)?;
    }
    Ok(())
}

pub(crate) fn rename(from: &Path, to: &Path) -> Result<()> {
    Ok(std::fs::rename(from, to)?)
}

pub(crate) fn canonicalize(path: &Path) -> Result<PathBuf> {
    Ok(std::fs::canonicalize(path)?)
}

pub(crate) fn make_temp_dir(prefix: &str) -> Result<PathBuf> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir()?.keep())
}

pub(crate) fn set_mode(path: &Path, mode: u32) -> Result<()> {
    let permissions = permissions(mode, || std::fs::metadata(path))?;
    Ok(std::fs::set_permissions(path, permissions)?)
}

pub(crate) fn symlink(target: &str, path: &Path) -> Result<()> {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, path)?;
    #[cfg(windows)]
    {
        let resolved = path
            .parent()
            .map_or_else(|| PathBuf::from(target), |p| p.join(target));
        if std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir()) {
            std::os::windows::fs::symlink_dir(target, path)?;
        } else {
            std::os::windows::fs::symlink_file(target, path)?;
        }
    }
    Ok(())
}

pub(crate) fn read_file(path: &Path) -> Result<Vec<u8>> {
    Ok(std::fs::read(path)?)
}

pub(crate) fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    Ok(std::fs::write(path, data)?)
}

pub(crate) fn open(path: &Path, how: Open) -> Result<File> {
    let file = std::fs::OpenOptions::new()
        .read(how.read)
        .write(how.write)
        .append(how.append)
        .create(how.create)
        .truncate(how.truncate)
        .create_new(how.create_new)
        .open(path)?;
    Ok(File(Arc::new(Shared {
        file: Mutex::new(Some(file)),
        closed: AtomicBool::new(false),
    })))
}

pub(crate) fn lock(path: &Path, timeout_ms: i64, cancel: &CancelFlag) -> Result<std::fs::File> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    let timeout = Duration::from_millis(timeout_ms.max(0).cast_unsigned());
    let started = Instant::now();
    while !cancel.is_cancelled() {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(Error::other("Timed out waiting for filesystem lock"));
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
    Err(Error::other("Filesystem lock acquisition cancelled"))
}

pub(crate) fn clean(path: &str) -> Result<PathBuf> {
    Ok(Path::new(path).components().collect())
}

pub(crate) fn absolute(path: &str) -> Result<PathBuf> {
    let path = if path.is_empty() { "." } else { path };
    Ok(std::path::absolute(path)?.components().collect())
}

#[allow(clippy::unnecessary_wraps)]
pub(crate) fn sibling(path: &Path, name: &str) -> Result<PathBuf> {
    Ok(path.with_file_name(name))
}

pub(crate) fn is_windows(_hint: &str) -> Result<bool> {
    Ok(cfg!(windows))
}

#[derive(Clone)]
pub struct File(Arc<Shared>);

struct Shared {
    /// Locked for as long as a call takes.
    file: Mutex<Option<std::fs::File>>,
    /// Also readable during a call.
    closed: AtomicBool,
}

impl File {
    fn guard(&self) -> MutexGuard<'_, Option<std::fs::File>> {
        self.0.file.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn with<T>(&self, op: impl FnOnce(&mut std::fs::File) -> std::io::Result<T>) -> Result<T> {
        Ok(op(self.guard().as_mut().ok_or_else(closed)?)?)
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.0.closed.load(Ordering::Acquire)
    }

    pub(crate) fn read(&self, limit: usize) -> Result<Vec<u8>> {
        self.with(|file| {
            let mut buf = vec![0; limit];
            let n = file.read(&mut buf)?;
            buf.truncate(n);
            Ok(buf)
        })
    }

    pub(crate) fn read_to_end(&self) -> Result<Vec<u8>> {
        self.with(|file| {
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)?;
            Ok(buf)
        })
    }

    pub(crate) fn write(&self, data: &[u8]) -> Result<usize> {
        self.with(|file| {
            loop {
                match file.write(data) {
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    result => return result,
                }
            }
        })
    }

    pub(crate) fn seek(&self, to: SeekTo) -> Result<u64> {
        self.with(|file| {
            file.seek(match to {
                SeekTo::Start(n) => SeekFrom::Start(n),
                SeekTo::Current(n) => SeekFrom::Current(n),
                SeekTo::End(n) => SeekFrom::End(n),
            })
        })
    }

    pub(crate) fn sync(&self, data_only: bool) -> Result<()> {
        self.with(|file| {
            if data_only {
                file.sync_data()
            } else {
                file.sync_all()
            }
        })
    }

    pub(crate) fn set_len(&self, len: u64) -> Result<()> {
        self.with(|file| file.set_len(len))
    }

    pub(crate) fn set_attributes(&self, attributes: Attributes) -> Result<()> {
        self.with(|file| {
            // Times first: a read-only file may refuse them on Windows.
            if let Some(ms) = attributes.modified_ms {
                let time = u64::try_from(ms)
                    .ok()
                    .and_then(|ms| UNIX_EPOCH.checked_add(Duration::from_millis(ms)))
                    .ok_or_else(|| std::io::Error::other("modification time out of range"))?;
                file.set_times(
                    std::fs::FileTimes::new()
                        .set_accessed(time)
                        .set_modified(time),
                )?;
            }
            if let Some(mode) = attributes.mode {
                file.set_permissions(permissions(mode, || file.metadata())?)?;
            }
            Ok(())
        })
    }

    pub(crate) fn close(&self) -> Result<()> {
        let mut file = self.guard();
        self.0.closed.store(true, Ordering::Release);
        drop(file.take());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A call can hold the file for as long as a pipe stays empty.
    #[test]
    fn a_busy_file_can_be_asked_whether_it_is_closed() {
        let how = Open {
            read: true,
            ..Open::default()
        };
        let file = open(&std::env::current_exe().unwrap(), how).unwrap();
        let call = file.guard();
        assert!(!file.is_closed());
        drop(call);
        file.close().unwrap();
        assert!(file.is_closed());
    }
}
