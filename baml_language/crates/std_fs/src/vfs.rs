//! `baml.fs` on the in-memory virtual file system (`baml_native_rt::vfs`).
//!
//! Exported on wasm; compiled into native test builds, which test it
//! alongside the operating-system backend. Every
//! operation completes on its first poll except `lock`, which waits for the
//! holder to release the lock or for the timeout. Error messages have the same
//! shape as the operating-system backend's.

#![allow(clippy::unused_async_trait_impl)]

use std::{
    future::{Future as _, poll_fn},
    io::{ErrorKind, SeekFrom},
    pin::Pin,
    sync::PoisonError,
    task::Poll,
    time::Duration,
};

use baml_native_rt::{
    host,
    vfs::{self, FileId, FileType, LockId, OpenOptions},
};

use crate::{
    MAX_READ_LIMIT,
    bindings::{
        OwnedPanic, OwnedThrow,
        errors::{InvalidArgument, Io, ParseError},
        fs::{
            ChmodError, DirEntry, MakeTempDirError, Metadata, MkdirOptions, Mode, OpenError,
            ReadError, Whence,
        },
        panics::HostUnavailable,
    },
    io_owned,
};

/// The VFS backend's implementation of the `baml.fs` natives.
pub struct Natives;

pub mod fs {
    use std::sync::Mutex;

    use baml_native_rt::vfs::{FileId, LockId};

    /// File handle on the virtual file system. Dropping it closes the handle.
    pub struct File {
        pub(crate) id: Mutex<Option<FileId>>,
    }

    impl File {
        pub(crate) const fn new(id: FileId) -> Self {
            Self {
                id: Mutex::new(Some(id)),
            }
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            if let Some(id) = self.id.get_mut().ok().and_then(Option::take) {
                baml_native_rt::vfs::global().close(id);
            }
        }
    }

    /// Advisory lock on the virtual file system. Dropping it releases the lock.
    pub struct Lock {
        pub(crate) id: Mutex<Option<LockId>>,
    }

    impl Lock {
        pub(crate) const fn new(id: LockId) -> Self {
            Self {
                id: Mutex::new(Some(id)),
            }
        }
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            if let Some(id) = self.id.get_mut().ok().and_then(Option::take) {
                baml_native_rt::vfs::global().unlock(id);
            }
        }
    }
}

fn open_options(mode: Mode) -> OpenOptions {
    let o = OpenOptions::new();
    match mode {
        Mode::R => o.read(true),
        Mode::RPlus => o.read(true).write(true),
        Mode::W => o.write(true).create(true).truncate(true),
        Mode::WPlus => o.read(true).write(true).create(true).truncate(true),
        Mode::A => o.append(true).create(true),
        Mode::APlus => o.read(true).append(true).create(true),
    }
}

fn handle_closed() -> OwnedThrow<Io::Owned> {
    io_owned("File handle is closed".to_string())
}

fn file_id(file: &fs::File) -> Option<FileId> {
    *file.id.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Creates the lock file and its parent directories, as the operating-system
/// backend does before trying the lock. The parent is the lexical parent that
/// `std::path::Path::parent` gives the operating-system backend, which may
/// contain `..`; `create_dir_all` resolves it the same way.
fn prepare_lock_file(path: &str) -> Result<(), String> {
    let mut v = vfs::global();
    if let Some(parent) = std::path::Path::new(path)
        .parent()
        .and_then(std::path::Path::to_str)
        .filter(|parent| !parent.is_empty())
    {
        v.create_dir_all(parent)
            .map_err(|e| format!("Failed to create parent directories for '{path}': {e}"))?;
    }
    let id = v
        .open(path, OpenOptions::new().read(true).write(true).create(true))
        .map_err(|e| format!("Failed to open lock file '{path}': {e}"))?;
    v.close(id);
    Ok(())
}

/// Takes the lock on `path`, waiting up to `timeout` for another holder to
/// release it.
async fn acquire_lock(path: &str, timeout: Duration) -> Result<LockId, String> {
    prepare_lock_file(path)?;
    let mut timer = None;
    poll_fn(|cx| {
        let mut v = vfs::global();
        match v.try_lock(path) {
            Ok(id) => return Poll::Ready(Ok(id)),
            Err(e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => return Poll::Ready(Err(format!("Failed to acquire lock '{path}': {e}"))),
        }
        if timeout.is_zero() {
            return Poll::Ready(Err("Timed out waiting for filesystem lock".to_string()));
        }
        v.wait_for_unlock(cx.waker());
        drop(v);
        let timer = timer.get_or_insert_with(|| host::sleep(timeout));
        match Pin::new(timer).poll(cx) {
            Poll::Ready(()) => {
                Poll::Ready(Err("Timed out waiting for filesystem lock".to_string()))
            }
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

impl crate::bindings::fs::Rust for Natives {
    async fn open(path: String, mode: Mode) -> Result<crate::fs::File, OpenError> {
        vfs::global()
            .open(&path, open_options(mode))
            .map(|id| crate::exported(fs::File::new(id)))
            .map_err(|e| {
                OpenError::Io(Io::Owned {
                    message: format!("Failed to open '{path}': {e}"),
                })
            })
    }

    async fn exists(path: String) -> Result<bool, OwnedThrow<Io::Owned>> {
        vfs::global()
            .exists(&path)
            .map_err(|e| io_owned(format!("Failed to check '{path}': {e}")))
    }

    async fn remove(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        vfs::global()
            .remove_file(&path)
            .map_err(|e| io_owned(format!("Failed to remove '{path}': {e}")))
    }

    async fn size(path: String) -> Result<i64, OwnedThrow<Io::Owned>> {
        let meta = vfs::global()
            .metadata(&path)
            .map_err(|e| io_owned(format!("Failed to stat '{path}': {e}")))?;
        Ok(i64::try_from(meta.len).unwrap_or(i64::MAX))
    }

    async fn read(path: String) -> Result<String, ReadError> {
        let bytes = vfs::global().read(&path).map_err(|e| {
            ReadError::Io(Io::Owned {
                message: format!("Failed to read '{path}': {e}"),
            })
        })?;
        String::from_utf8(bytes).map_err(|e| {
            ReadError::ParseError(ParseError::Owned {
                message: format!("File '{path}' is not valid UTF-8: {e}"),
            })
        })
    }

    async fn write_bytes(path: String, content: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let n = i64::try_from(content.len()).unwrap_or(i64::MAX);
        vfs::global()
            .write(&path, &content)
            .map_err(|e| io_owned(format!("Failed to write '{path}': {e}")))?;
        Ok(n)
    }

    async fn read_dir(path: String) -> Result<Vec<DirEntry::Owned>, OwnedThrow<Io::Owned>> {
        let entries = vfs::global()
            .read_dir(&path)
            .map_err(|e| io_owned(format!("Failed to read directory '{path}': {e}")))?;
        Ok(entries
            .into_iter()
            .map(|e| DirEntry::Owned {
                name: e.name,
                is_dir: e.file_type == FileType::Dir,
                is_file: e.file_type == FileType::File,
                is_symlink: false,
            })
            .collect())
    }

    async fn mkdir(
        path: String,
        options: MkdirOptions::Owned,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut v = vfs::global();
        let res = if options.recursive {
            v.create_dir_all(&path)
        } else {
            v.create_dir(&path)
        };
        res.map_err(|e| io_owned(format!("Failed to create directory '{path}': {e}")))
    }

    async fn remove_dir(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        vfs::global()
            .remove_dir(&path)
            .map_err(|e| io_owned(format!("Failed to remove directory '{path}': {e}")))
    }

    async fn remove_dir_all(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        match vfs::global().remove_dir_all(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_owned(format!(
                "Failed to remove directory '{path}': {e}"
            ))),
        }
    }

    async fn chmod(path: String, mode: i64) -> Result<(), ChmodError> {
        if !(0..=0o7777).contains(&mode) {
            return Err(ChmodError::InvalidArgument(InvalidArgument::Owned {
                message: format!("baml.fs.chmod: mode {mode} out of range 0..=0o7777"),
            }));
        }
        let mode_u32 = u32::try_from(mode).unwrap_or(0);
        vfs::global().set_mode(&path, mode_u32).map_err(|e| {
            ChmodError::Io(Io::Owned {
                message: format!("Failed to chmod '{path}': {e}"),
            })
        })
    }

    async fn symlink(target: String, path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Err(OwnedThrow::Panic(OwnedPanic::HostUnavailable(
            HostUnavailable::Owned {
                resource: "filesystem".to_string(),
                message: format!(
                    "Failed to create symlink '{path}' -> '{target}': the virtual file system has no symbolic links"
                ),
            },
        )))
    }

    async fn metadata(path: String) -> Result<Metadata::Owned, OwnedThrow<Io::Owned>> {
        let meta = vfs::global()
            .metadata(&path)
            .map_err(|e| io_owned(format!("Failed to stat '{path}': {e}")))?;
        Ok(Metadata::Owned {
            is_file: meta.is_file(),
            is_dir: meta.is_dir(),
            is_executable: (meta.mode & 0o111) != 0,
            modified_ms: Some(meta.modified_ns.div_euclid(1_000_000)),
        })
    }

    async fn rename(source: String, destination: String) -> Result<(), OwnedThrow<Io::Owned>> {
        vfs::global().rename(&source, &destination).map_err(|e| {
            io_owned(format!(
                "Failed to rename '{source}' to '{destination}': {e}"
            ))
        })
    }

    async fn canonicalize(path: String) -> Result<String, OwnedThrow<Io::Owned>> {
        vfs::global()
            .canonicalize(&path)
            .map_err(|e| io_owned(format!("Failed to canonicalize '{path}': {e}")))
    }

    async fn write_atomic(path: String, content: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        vfs::global()
            .write_atomic(&path, &content)
            .map_err(|e| io_owned(format!("Failed to atomically write '{path}': {e}")))
    }

    async fn make_temp_dir(prefix: String) -> Result<String, MakeTempDirError> {
        if prefix.contains(std::path::is_separator) || prefix.contains('/') {
            return Err(MakeTempDirError::InvalidArgument(InvalidArgument::Owned {
                message: format!("Temporary directory prefix '{prefix}' contains a path separator"),
            }));
        }
        vfs::global().make_temp_dir(&prefix).map_err(|e| {
            MakeTempDirError::Io(Io::Owned {
                message: format!("Failed to create temporary directory: {e}"),
            })
        })
    }

    async fn lock(path: String, timeout_ms: i64) -> Result<crate::fs::Lock, OwnedThrow<Io::Owned>> {
        let timeout = Duration::from_millis(timeout_ms.max(0).cast_unsigned());
        acquire_lock(&path, timeout)
            .await
            .map(|id| crate::exported(fs::Lock::new(id)))
            .map_err(io_owned)
    }
}

impl crate::bindings::fs::File::Rust for fs::File {
    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        let Some(id) = file_id(self) else {
            return Err(handle_closed());
        };
        if limit <= 0 {
            return Ok(Some(Vec::new()));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(MAX_READ_LIMIT);
        let buf = vfs::global()
            .file_read(id, cap)
            .map_err(|e| io_owned(format!("Failed to read file: {e}")))?;
        Ok((!buf.is_empty()).then_some(buf))
    }

    async fn _bytes(&self) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        let Some(id) = file_id(self) else {
            return Err(handle_closed());
        };
        vfs::global()
            .file_read_to_end(id)
            .map_err(|e| io_owned(format!("Failed to read file: {e}")))
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let taken = self
            .id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(id) = taken {
            vfs::global().close(id);
        }
        Ok(())
    }

    async fn seek_from(
        &self,
        whence: Whence,
        offset: i64,
    ) -> Result<i64, crate::bindings::fs::File::SeekFromError> {
        use crate::bindings::fs::File::SeekFromError;

        let seek_pos = match whence {
            Whence::Start => {
                let Ok(pos) = u64::try_from(offset) else {
                    return Err(SeekFromError::InvalidArgument(InvalidArgument::Owned {
                        message:
                            "baml.fs.File.seek_from: offset cannot be negative for whence=\"start\""
                                .to_string(),
                    }));
                };
                SeekFrom::Start(pos)
            }
            Whence::Current => SeekFrom::Current(offset),
            Whence::End => SeekFrom::End(offset),
        };
        let Some(id) = file_id(self) else {
            return Err(SeekFromError::Io(Io::Owned {
                message: "File handle is closed".to_string(),
            }));
        };
        let pos = vfs::global().file_seek(id, seek_pos).map_err(|e| {
            SeekFromError::Io(Io::Owned {
                message: format!("Failed to seek file: {e}"),
            })
        })?;
        Ok(i64::try_from(pos).unwrap_or(i64::MAX))
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let Some(id) = file_id(self) else {
            return Err(handle_closed());
        };
        let n = vfs::global()
            .file_write(id, &data)
            .map_err(|e| io_owned(format!("Failed to write file: {e}")))?;
        Ok(i64::try_from(n).unwrap_or(i64::MAX))
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let Some(id) = file_id(self) else {
            return Err(handle_closed());
        };
        vfs::global()
            .file_flush(id)
            .map_err(|e| io_owned(format!("Failed to flush file: {e}")))
    }
}

impl crate::bindings::fs::Lock::Rust for fs::Lock {
    async fn close(&self) {
        let taken = self
            .id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(id) = taken {
            vfs::global().unlock(id);
        }
    }
}

#[cfg(test)]
#[path = "vfs_tests.rs"]
mod tests;
