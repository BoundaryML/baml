#![allow(non_snake_case, non_camel_case_types)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::fs::File {
        type Marker = crate::bindings::fs::File::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::fs::Lock {
        type Marker = crate::bindings::fs::Lock::Instance;
    }
}

use std::{
    io::SeekFrom,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _, AsyncWriteExt as _};

use crate::bindings::{
    OwnedThrow,
    errors::{InvalidArgument, Io, ParseError},
    fs::{
        ChmodError, DirEntry, MakeTempDirError, Metadata, MkdirOptions, Mode, OpenError, ReadError,
        Whence,
    },
};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;
static ATOMIC_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct Natives;

pub mod fs {
    use std::sync::{Arc, Mutex};

    pub struct File {
        pub(crate) file: Arc<tokio::sync::Mutex<Option<tokio::fs::File>>>,
    }

    impl File {
        pub(crate) fn new(file: tokio::fs::File) -> Self {
            Self {
                file: Arc::new(tokio::sync::Mutex::new(Some(file))),
            }
        }
    }

    pub struct Lock {
        pub(crate) file: Arc<Mutex<Option<std::fs::File>>>,
    }

    impl Lock {
        pub(crate) fn new(file: std::fs::File) -> Self {
            Self {
                file: Arc::new(Mutex::new(Some(file))),
            }
        }
    }
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl crate::bindings::fs::Rust for Natives {
    async fn open(path: String, mode: Mode) -> Result<crate::fs::File, OpenError> {
        let mut opts = tokio::fs::OpenOptions::new();
        match mode {
            Mode::R => {
                opts.read(true);
            }
            Mode::RPlus => {
                opts.read(true).write(true);
            }
            Mode::W => {
                opts.write(true).create(true).truncate(true);
            }
            Mode::WPlus => {
                opts.read(true).write(true).create(true).truncate(true);
            }
            Mode::A => {
                opts.append(true).create(true);
            }
            Mode::APlus => {
                opts.read(true).append(true).create(true);
            }
        }

        let res = bex2_io_core::spawn(async move {
            opts.open(&path)
                .await
                .map_err(|e| format!("Failed to open '{path}': {e}"))
        })
        .await;

        match res {
            Ok(file) => Ok(crate::fs::File::new(file)),
            Err(message) => Err(OpenError::Io(Io::Owned { message })),
        }
    }

    async fn exists(path: String) -> Result<bool, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            tokio::fs::try_exists(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to check '{path}': {e}")))
        })
        .await
    }

    async fn remove(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            tokio::fs::remove_file(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to remove '{path}': {e}")))
        })
        .await
    }

    async fn size(path: String) -> Result<i64, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to stat '{path}': {e}")))?;
            Ok(i64::try_from(meta.len()).unwrap_or(i64::MAX))
        })
        .await
    }

    async fn read(path: String) -> Result<String, ReadError> {
        bex2_io_core::spawn(async move {
            let bytes = tokio::fs::read(&path).await.map_err(|e| {
                ReadError::Io(Io::Owned {
                    message: format!("Failed to read '{path}': {e}"),
                })
            })?;
            String::from_utf8(bytes).map_err(|e| {
                ReadError::ParseError(ParseError::Owned {
                    message: format!("File '{path}' is not valid UTF-8: {e}"),
                })
            })
        })
        .await
    }

    async fn write_bytes(path: String, content: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let n = i64::try_from(content.len()).unwrap_or(i64::MAX);
            tokio::fs::write(&path, &content)
                .await
                .map_err(|e| io_owned(format!("Failed to write '{path}': {e}")))?;
            Ok(n)
        })
        .await
    }

    async fn read_dir(path: String) -> Result<Vec<DirEntry::Owned>, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let mut dir = tokio::fs::read_dir(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to read directory '{path}': {e}")))?;
            let mut entries = Vec::new();
            while let Some(entry) = dir
                .next_entry()
                .await
                .map_err(|e| io_owned(format!("Failed to read directory '{path}': {e}")))?
            {
                let name = entry.file_name().to_string_lossy().into_owned();
                let ft = entry
                    .file_type()
                    .await
                    .map_err(|e| io_owned(format!("Failed to inspect '{name}': {e}")))?;
                entries.push(DirEntry::Owned {
                    name,
                    is_dir: ft.is_dir(),
                    is_file: ft.is_file(),
                    is_symlink: ft.is_symlink(),
                });
            }
            Ok(entries)
        })
        .await
    }

    async fn mkdir(
        path: String,
        options: MkdirOptions::Owned,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let res = if options.recursive {
                tokio::fs::create_dir_all(&path).await
            } else {
                tokio::fs::create_dir(&path).await
            };
            res.map_err(|e| io_owned(format!("Failed to create directory '{path}': {e}")))
        })
        .await
    }

    async fn remove_dir(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            tokio::fs::remove_dir(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to remove directory '{path}': {e}")))
        })
        .await
    }

    async fn remove_dir_all(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            match tokio::fs::remove_dir_all(&path).await {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(io_owned(format!(
                    "Failed to remove directory '{path}': {e}"
                ))),
            }
        })
        .await
    }

    async fn chmod(path: String, mode: i64) -> Result<(), ChmodError> {
        if !(0..=0o7777).contains(&mode) {
            return Err(ChmodError::InvalidArgument(InvalidArgument::Owned {
                message: format!("baml.fs.chmod: mode {mode} out of range 0..=0o7777"),
            }));
        }

        bex2_io_core::spawn(async move {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let mode_u32 = u32::try_from(mode).unwrap_or(0);
                let perms = std::fs::Permissions::from_mode(mode_u32);
                tokio::fs::set_permissions(&path, perms)
                    .await
                    .map_err(|e| {
                        ChmodError::Io(Io::Owned {
                            message: format!("Failed to chmod '{path}': {e}"),
                        })
                    })?;
            }
            #[cfg(not(unix))]
            {
                let meta = tokio::fs::metadata(&path).await.map_err(|e| {
                    ChmodError::Io(Io::Owned {
                        message: format!("Failed to stat '{path}': {e}"),
                    })
                })?;
                let mut perms = meta.permissions();
                perms.set_readonly((mode & 0o200) == 0);
                tokio::fs::set_permissions(&path, perms)
                    .await
                    .map_err(|e| {
                        ChmodError::Io(Io::Owned {
                            message: format!("Failed to chmod '{path}': {e}"),
                        })
                    })?;
            }
            Ok(())
        })
        .await
    }

    async fn symlink(target: String, path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            #[cfg(unix)]
            {
                tokio::fs::symlink(&target, &path).await.map_err(|e| {
                    io_owned(format!(
                        "Failed to create symlink '{path}' -> '{target}': {e}"
                    ))
                })?;
            }
            #[cfg(windows)]
            {
                let resolved = PathBuf::from(&path)
                    .parent()
                    .map_or_else(|| PathBuf::from(&target), |p| p.join(&target));
                let is_dir = tokio::fs::metadata(&resolved)
                    .await
                    .is_ok_and(|m| m.is_dir());
                let res = if is_dir {
                    tokio::fs::symlink_dir(&target, &path).await
                } else {
                    tokio::fs::symlink_file(&target, &path).await
                };
                res.map_err(|e| {
                    io_owned(format!(
                        "Failed to create symlink '{path}' -> '{target}': {e}"
                    ))
                })?;
            }
            Ok(())
        })
        .await
    }

    async fn metadata(path: String) -> Result<Metadata::Owned, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to stat '{path}': {e}")))?;
            let is_file = meta.is_file();
            let is_dir = meta.is_dir();
            #[cfg(unix)]
            let is_executable = {
                use std::os::unix::fs::PermissionsExt as _;
                (meta.permissions().mode() & 0o111) != 0
            };
            #[cfg(not(unix))]
            let is_executable = is_file;
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| i64::try_from(d.as_millis()).ok());
            Ok(Metadata::Owned {
                is_file,
                is_dir,
                is_executable,
                modified_ms,
            })
        })
        .await
    }

    async fn rename(source: String, destination: String) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            tokio::fs::rename(&source, &destination).await.map_err(|e| {
                io_owned(format!(
                    "Failed to rename '{source}' to '{destination}': {e}"
                ))
            })
        })
        .await
    }

    async fn canonicalize(path: String) -> Result<String, OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let canon = tokio::fs::canonicalize(&path)
                .await
                .map_err(|e| io_owned(format!("Failed to canonicalize '{path}': {e}")))?;
            Ok(canon.to_string_lossy().into_owned())
        })
        .await
    }

    async fn write_atomic(path: String, content: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        bex2_io_core::spawn(async move {
            let dest = PathBuf::from(&path);
            let parent = dest
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(".baml_tmp_{}_{seq}", std::process::id());
            let tmp_path = parent.join(tmp_name);

            let write_res: std::io::Result<()> = async {
                let mut f = tokio::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&tmp_path)
                    .await?;
                f.write_all(&content).await?;
                f.flush().await?;
                drop(f);
                tokio::fs::rename(&tmp_path, &dest).await?;
                Ok(())
            }
            .await;

            if let Err(e) = write_res {
                let _ = tokio::fs::remove_file(&tmp_path).await;
                return Err(io_owned(format!(
                    "Failed to atomically write '{path}': {e}"
                )));
            }
            Ok(())
        })
        .await
    }

    async fn make_temp_dir(prefix: String) -> Result<String, MakeTempDirError> {
        if prefix.contains(std::path::is_separator) {
            return Err(MakeTempDirError::InvalidArgument(InvalidArgument::Owned {
                message: format!("Temporary directory prefix '{prefix}' contains a path separator"),
            }));
        }
        bex2_io_core::spawn_blocking(move || {
            let mut builder = tempfile::Builder::new();
            builder.prefix(&prefix);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                builder.permissions(std::fs::Permissions::from_mode(0o700));
            }
            let dir = builder
                .tempdir()
                .map_err(|e| {
                    MakeTempDirError::Io(Io::Owned {
                        message: format!("Failed to create temporary directory: {e}"),
                    })
                })?
                .keep();
            dir.into_os_string().into_string().map_err(|p| {
                MakeTempDirError::Io(Io::Owned {
                    message: format!("Non-UTF-8 path: {}", p.to_string_lossy()),
                })
            })
        })
        .await
    }

    async fn lock(path: String, timeout_ms: i64) -> Result<crate::fs::Lock, OwnedThrow<Io::Owned>> {
        let res = bex2_io_core::spawn_blocking(move || acquire_lock(&path, timeout_ms)).await;
        match res {
            Ok(file) => Ok(crate::fs::Lock::new(file)),
            Err(message) => Err(io_owned(message)),
        }
    }
}

fn acquire_lock(path: &str, timeout_ms: i64) -> Result<std::fs::File, String> {
    let lock_path = PathBuf::from(path);
    if let Some(parent) = lock_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create parent directories for '{path}': {e}"))?;
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("Failed to open lock file '{path}': {e}"))?;

    let timeout = Duration::from_millis(timeout_ms.max(0).cast_unsigned());
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) => {
                if started.elapsed() >= timeout {
                    return Err("Timed out waiting for filesystem lock".to_string());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(std::fs::TryLockError::Error(e)) => {
                return Err(format!("Failed to acquire lock '{path}': {e}"));
            }
        }
    }
}

impl crate::bindings::fs::File::Rust for crate::fs::File {
    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            let Some(file) = guard.as_mut() else {
                return Err(io_owned("File handle is closed".to_string()));
            };
            if limit <= 0 {
                return Ok(Some(Vec::new()));
            }
            let cap = usize::try_from(limit)
                .unwrap_or(usize::MAX)
                .min(MAX_READ_LIMIT);
            let mut buf = vec![0u8; cap];
            let n = file
                .read(&mut buf)
                .await
                .map_err(|e| io_owned(format!("Failed to read file: {e}")))?;
            if n == 0 {
                Ok(None)
            } else {
                buf.truncate(n);
                Ok(Some(buf))
            }
        })
        .await
    }

    async fn _bytes(&self) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            let Some(file) = guard.as_mut() else {
                return Err(io_owned("File handle is closed".to_string()));
            };
            let mut buf = Vec::new();
            file.read_to_end(&mut buf)
                .await
                .map_err(|e| io_owned(format!("Failed to read file: {e}")))?;
            Ok(buf)
        })
        .await
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            if let Some(mut file) = guard.take() {
                file.flush()
                    .await
                    .map_err(|e| io_owned(format!("Failed to flush file on close: {e}")))?;
            }
            Ok(())
        })
        .await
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

        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            let Some(file) = guard.as_mut() else {
                return Err(SeekFromError::Io(Io::Owned {
                    message: "File handle is closed".to_string(),
                }));
            };
            let pos = file.seek(seek_pos).await.map_err(|e| {
                SeekFromError::Io(Io::Owned {
                    message: format!("Failed to seek file: {e}"),
                })
            })?;
            Ok(i64::try_from(pos).unwrap_or(i64::MAX))
        })
        .await
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            let Some(file) = guard.as_mut() else {
                return Err(io_owned("File handle is closed".to_string()));
            };
            let n = file
                .write(&data)
                .await
                .map_err(|e| io_owned(format!("Failed to write file: {e}")))?;
            Ok(i64::try_from(n).unwrap_or(i64::MAX))
        })
        .await
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn(async move {
            let mut guard = file_arc.lock().await;
            let Some(file) = guard.as_mut() else {
                return Err(io_owned("File handle is closed".to_string()));
            };
            file.flush()
                .await
                .map_err(|e| io_owned(format!("Failed to flush file: {e}")))
        })
        .await
    }
}

impl crate::bindings::fs::Lock::Rust for crate::fs::Lock {
    async fn close(&self) {
        let file_arc = Arc::clone(&self.file);
        bex2_io_core::spawn_blocking(move || {
            let _ = file_arc
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
        })
        .await;
    }
}

#[cfg(test)]
#[allow(clippy::used_underscore_items)]
mod tests {
    extern crate bex2_runtime;

    use super::*;
    use crate::bindings::fs::{File::Rust as _, Lock::Rust as _, Rust as _};

    fn unique_temp_dir(label: &str) -> PathBuf {
        let seq = ATOMIC_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "baml_std_fs_test_{label}_{}_{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).expect("create temp test dir");
        dir
    }

    #[test]
    fn fs_roundtrip_read_write_metadata_and_atomic() {
        let dir = unique_temp_dir("roundtrip");
        let file_path = dir.join("hello.txt");
        let atomic_path = dir.join("atomic.txt");
        let sub_dir = dir.join("nested/child");

        bex2_io_core::runtime_handle().block_on(async {
            let path_s = file_path.to_string_lossy().into_owned();
            assert!(!Natives::exists(path_s.clone()).await.unwrap());

            let written = Natives::write_bytes(path_s.clone(), b"hello world".to_vec())
                .await
                .unwrap();
            assert_eq!(written, 11);
            assert!(Natives::exists(path_s.clone()).await.unwrap());
            assert_eq!(Natives::size(path_s.clone()).await.unwrap(), 11);
            assert_eq!(Natives::read(path_s.clone()).await.unwrap(), "hello world");

            let meta = Natives::metadata(path_s.clone()).await.unwrap();
            assert!(meta.is_file);
            assert!(!meta.is_dir);

            let atomic_s = atomic_path.to_string_lossy().into_owned();
            Natives::write_atomic(atomic_s.clone(), b"atomic payload".to_vec())
                .await
                .unwrap();
            assert_eq!(
                Natives::read(atomic_s.clone()).await.unwrap(),
                "atomic payload"
            );

            let sub_s = sub_dir.to_string_lossy().into_owned();
            Natives::mkdir(sub_s.clone(), MkdirOptions::Owned { recursive: true })
                .await
                .unwrap();
            assert!(Natives::metadata(sub_s.clone()).await.unwrap().is_dir);

            let entries = Natives::read_dir(dir.to_string_lossy().into_owned())
                .await
                .unwrap();
            assert!(entries.iter().any(|e| e.name == "hello.txt" && e.is_file));
            assert!(entries.iter().any(|e| e.name == "nested" && e.is_dir));

            let canon = Natives::canonicalize(path_s.clone()).await.unwrap();
            assert!(canon.ends_with("hello.txt"));

            Natives::remove(path_s.clone()).await.unwrap();
            assert!(!Natives::exists(path_s).await.unwrap());
            Natives::remove_dir_all(dir.to_string_lossy().into_owned())
                .await
                .unwrap();
            // Idempotent remove_dir_all on missing path succeeds.
            Natives::remove_dir_all(dir.to_string_lossy().into_owned())
                .await
                .unwrap();
        });
    }

    #[test]
    fn file_handle_read_write_seek_and_close() {
        let dir = unique_temp_dir("file_handle");
        let file_path = dir.join("stream.bin");

        bex2_io_core::runtime_handle().block_on(async {
            let raw_file = tokio::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(true)
                .open(&file_path)
                .await
                .unwrap();
            let handle = crate::fs::File::new(raw_file);

            assert_eq!(handle._write_some(b"abcdef".to_vec()).await.unwrap(), 6);
            handle._flush().await.unwrap();
            assert_eq!(handle.seek_from(Whence::Start, 2).await.unwrap(), 2);
            assert_eq!(handle._read(2).await.unwrap(), Some(b"cd".to_vec()));
            assert_eq!(handle._bytes().await.unwrap(), b"ef".to_vec());
            assert_eq!(handle._read(4).await.unwrap(), None);
            assert!(handle.seek_from(Whence::Start, -1).await.is_err());

            handle.close().await.unwrap();
            // Idempotent close succeeds; reads after close fail with Io.
            handle.close().await.unwrap();
            assert!(handle._read(4).await.is_err());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_acquire_contend_and_release() {
        let dir = unique_temp_dir("lock");
        let lock_path = dir.join("sub/app.lock");
        let path_s = lock_path.to_string_lossy().into_owned();

        bex2_io_core::runtime_handle().block_on(async {
            let held = acquire_lock(&path_s, 100).unwrap();
            let lock_handle = crate::fs::Lock::new(held);

            let contended = acquire_lock(&path_s, 30);
            assert!(contended.is_err());

            lock_handle.close().await;
            let reacquired = acquire_lock(&path_s, 100);
            assert!(reacquired.is_ok());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
