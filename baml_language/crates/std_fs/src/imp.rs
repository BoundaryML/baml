//! `baml.fs`: every rule, once for all targets. `std_rawfs` makes the calls.

use std::{
    future::Future,
    path::Path,
    sync::{Mutex, PoisonError},
};

use std_rawfs::{Attributes, DirEntry as RawEntry, Error, ErrorKind, FileKind, Fs, Open, SeekTo};

use crate::bindings::{
    OwnedPanic, OwnedThrow,
    errors::{InvalidArgument, Io, ParseError},
    fs::{
        ChmodError, DirEntry,
        File::{SeekFromError, TruncateError},
        MakeTempDirError, Metadata, MkdirOptions, Mode, OpenError, ReadError, Whence,
    },
};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;

pub struct Natives;

pub mod fs {
    use std::sync::Mutex;

    /// An open file, and what its mode allows.
    pub struct File {
        pub(crate) raw: std_rawfs::File,
        pub(crate) can_read: bool,
        pub(crate) can_write: bool,
    }

    /// A held advisory lock, or `None` once closed.
    pub struct Lock(pub(crate) Mutex<Option<std_rawfs::Lock>>);
}

macro_rules! from_raw_error {
    ($($error:ty),*) => {$(
        impl From<Error> for $error {
            fn from(error: Error) -> Self {
                match error.into_baml() {
                    Ok(io) => Self::Io(io),
                    Err(unavailable) => Self::Panic(OwnedPanic::HostUnavailable(unavailable)),
                }
            }
        }
    )*};
}
from_raw_error!(
    OpenError,
    ReadError,
    ChmodError,
    MakeTempDirError,
    SeekFromError,
    TruncateError
);

type IoResult<T> = Result<T, OwnedThrow<Io::Owned>>;

fn invalid_argument(message: String) -> InvalidArgument::Owned {
    InvalidArgument::Owned { message }
}

/// Evaluates `$create`, which creates `$path`, and does so once more if it
/// failed for want of parent folders that could be created. `$what` goes before
/// the message of an error.
macro_rules! creating_parents {
    ($fs:expr, $path:expr, $what:literal, $create:expr) => {
        match $create {
            Err(error) => {
                let error = error.context(format_args!($what, path = $path));
                $fs.create_parents_after(error, $path).await?;
                $create.map_err(|e| e.context(format_args!($what, path = $path)))
            }
            created => created,
        }
    };
}

impl crate::bindings::fs::Rust for Natives {
    async fn open(path: String, mode: Mode) -> Result<crate::fs::File, OpenError> {
        let (read, write, append) = match mode {
            Mode::R => (true, false, false),
            Mode::RPlus => (true, true, false),
            Mode::W => (false, true, false),
            Mode::WPlus => (true, true, false),
            Mode::A => (false, false, true),
            Mode::APlus => (true, false, true),
            Mode::X => (false, true, false),
            Mode::XPlus => (true, true, false),
        };
        let truncate = matches!(mode, Mode::W | Mode::WPlus);
        let how = Open {
            read,
            write,
            append,
            truncate,
            create: truncate || append,
            create_new: matches!(mode, Mode::X | Mode::XPlus),
        };
        let raw = Fs::run("baml.fs.open", move |fs| async move {
            let file = Path::new(&path);
            if how.create || how.create_new {
                creating_parents!(
                    fs,
                    &path,
                    "Failed to open '{path}'",
                    fs.open(file, how).await
                )
            } else {
                fs.open(file, how)
                    .await
                    .map_err(|e| e.context(format_args!("Failed to open '{path}'")))
            }
        })
        .await?;
        Ok(crate::fs::File {
            raw,
            can_read: read,
            can_write: write || append,
        })
    }

    async fn exists(path: String) -> IoResult<bool> {
        Ok(Fs::run("baml.fs.exists", move |fs| async move {
            match fs.stat(Path::new(&path), true).await {
                Ok(_) => Ok(true),
                Err(e) if e.is_not_found() => Ok(false),
                Err(e) => Err(e.context(format_args!("Failed to check '{path}'"))),
            }
        })
        .await?)
    }

    async fn remove(path: String) -> IoResult<()> {
        Ok(Fs::run("baml.fs.remove", move |fs| async move {
            let file = Path::new(&path);
            let Err(error) = fs.remove_file(file).await else {
                return Ok(());
            };
            let is_dir = matches!(fs.stat(file, true).await, Ok(stat) if stat.kind == FileKind::Dir);
            Err(if is_dir {
                Error::other(format!(
                    "Failed to remove '{path}': it is a directory; use baml.fs.remove_dir or baml.fs.remove_dir_all to delete directories"
                ))
            } else {
                error.context(format_args!("Failed to remove '{path}'"))
            })
        })
        .await?)
    }

    async fn size(path: String) -> IoResult<i64> {
        let stat = stat("baml.fs.size", path).await?;
        Ok(i64::try_from(stat.size).unwrap_or(i64::MAX))
    }

    async fn read(path: String) -> Result<String, ReadError> {
        let (path, bytes) = Fs::run("baml.fs.read", move |fs| async move {
            match fs.read_file(Path::new(&path)).await {
                Ok(bytes) => Ok((path, bytes)),
                Err(e) => Err(e.context(format_args!("Failed to read '{path}'"))),
            }
        })
        .await?;
        String::from_utf8(bytes).map_err(|e| {
            ReadError::ParseError(ParseError::Owned {
                message: format!("File '{path}' is not valid UTF-8: {e}"),
            })
        })
    }

    async fn write_bytes(path: String, content: Vec<u8>) -> IoResult<i64> {
        let written = i64::try_from(content.len()).unwrap_or(i64::MAX);
        Fs::run("baml.fs.write_bytes", move |fs| async move {
            creating_parents!(
                fs,
                &path,
                "Failed to write '{path}'",
                fs.write_file(Path::new(&path), &content).await
            )
        })
        .await?;
        Ok(written)
    }

    async fn read_dir(path: String) -> IoResult<Vec<DirEntry::Owned>> {
        let mut entries = Fs::run("baml.fs.read_dir", move |fs| async move {
            fs.read_dir(Path::new(&path))
                .await
                .map_err(|e| e.context(format_args!("Failed to read directory '{path}'")))
        })
        .await?;
        // The order the filesystem lists them in is arbitrary.
        entries.sort_unstable_by(|a, b| a.name.cmp(&b.name));
        Ok(entries
            .into_iter()
            .map(|RawEntry { name, kind }| DirEntry::Owned {
                name: name.to_string_lossy().into_owned(),
                is_dir: kind == FileKind::Dir,
                is_file: kind == FileKind::File,
                is_symlink: kind == FileKind::Symlink,
            })
            .collect())
    }

    async fn mkdir(path: String, options: MkdirOptions::Owned) -> IoResult<()> {
        Ok(Fs::run("baml.fs.mkdir", move |fs| async move {
            fs.create_dir(Path::new(&path), options.recursive)
                .await
                .map_err(|e| e.context(format_args!("Failed to create directory '{path}'")))
        })
        .await?)
    }

    async fn remove_dir(path: String) -> IoResult<()> {
        Ok(Fs::run("baml.fs.remove_dir", move |fs| async move {
            fs.remove_dir(Path::new(&path), false)
                .await
                .map_err(|e| e.context(format_args!("Failed to remove directory '{path}'")))
        })
        .await?)
    }

    async fn remove_dir_all(path: String) -> IoResult<()> {
        Ok(Fs::run("baml.fs.remove_dir_all", move |fs| async move {
            let dir = Path::new(&path);
            // Removing a symlink removes the link, not what it points to.
            let result = match fs.stat(dir, false).await {
                Ok(stat) if matches!(stat.kind, FileKind::Dir | FileKind::Symlink) => {
                    fs.remove_dir(dir, true).await
                }
                Ok(_) => Err(Error::other("Not a directory")),
                Err(e) => Err(e),
            };
            match result {
                Err(e) if !e.is_not_found() => {
                    Err(e.context(format_args!("Failed to remove directory '{path}'")))
                }
                _ => Ok(()),
            }
        })
        .await?)
    }

    async fn chmod(path: String, mode: i64) -> Result<(), ChmodError> {
        let Some(bits) = u32::try_from(mode).ok().filter(|bits| *bits <= 0o7777) else {
            return Err(ChmodError::InvalidArgument(invalid_argument(format!(
                "baml.fs.chmod: mode {mode} out of range 0..=0o7777"
            ))));
        };
        Ok(Fs::run("baml.fs.chmod", move |fs| async move {
            fs.set_mode(Path::new(&path), bits)
                .await
                .map_err(|e| e.context(format_args!("Failed to chmod '{path}'")))
        })
        .await?)
    }

    async fn symlink(target: String, path: String) -> IoResult<()> {
        Ok(Fs::run("baml.fs.symlink", move |fs| async move {
            fs.symlink(&target, Path::new(&path)).await.map_err(|e| {
                e.context(format_args!(
                    "Failed to create symlink '{path}' -> '{target}'"
                ))
            })
        })
        .await?)
    }

    async fn metadata(path: String) -> IoResult<Metadata::Owned> {
        let stat = stat("baml.fs.metadata", path).await?;
        Ok(Metadata::Owned {
            is_file: stat.kind == FileKind::File,
            is_dir: stat.kind == FileKind::Dir,
            is_executable: stat.is_executable,
            modified_ms: stat.modified_ms,
        })
    }

    async fn rename(source: String, destination: String) -> IoResult<()> {
        Ok(Fs::run("baml.fs.rename", move |fs| async move {
            fs.rename(Path::new(&source), Path::new(&destination))
                .await
                .map_err(|e| {
                    e.context(format_args!(
                        "Failed to rename '{source}' to '{destination}'"
                    ))
                })
        })
        .await?)
    }

    async fn canonicalize(path: String) -> IoResult<String> {
        let canonical = Fs::run("baml.fs.canonicalize", move |fs| async move {
            fs.canonicalize(Path::new(&path))
                .await
                .map_err(|e| e.context(format_args!("Failed to canonicalize '{path}'")))
        })
        .await?;
        Ok(canonical.to_string_lossy().into_owned())
    }

    async fn write_atomic(path: String, content: Vec<u8>) -> IoResult<()> {
        Ok(Fs::run("baml.fs.write_atomic", move |fs| async move {
            creating_parents!(
                fs,
                &path,
                "Failed to atomically write '{path}'",
                write_atomic(&fs, &path, &content).await
            )
        })
        .await?)
    }

    async fn make_temp_dir(prefix: String) -> Result<String, MakeTempDirError> {
        let what = "baml.fs.make_temp_dir";
        let (prefix, separator) = Fs::run(what, move |fs| async move {
            let separator =
                prefix.contains('/') || (prefix.contains('\\') && fs.is_windows(&prefix).await?);
            Ok((prefix, separator))
        })
        .await?;
        if separator {
            return Err(MakeTempDirError::InvalidArgument(invalid_argument(
                format!("Temporary directory prefix '{prefix}' contains a path separator"),
            )));
        }
        Ok(Fs::run(what, move |fs| async move {
            fs.make_temp_dir(&prefix)
                .await
                .and_then(|dir| {
                    dir.into_os_string().into_string().map_err(|dir| {
                        Error::other(format!("Non-UTF-8 path: {}", dir.to_string_lossy()))
                    })
                })
                .map_err(|e| e.context("Failed to create temporary directory"))
        })
        .await?)
    }

    async fn lock(path: String, timeout_ms: i64) -> IoResult<crate::fs::Lock> {
        let lock = Fs::run("baml.fs.lock", move |fs| async move {
            let result = match fs.lock(Path::new(&path), timeout_ms).await {
                Err(e) => match fs.create_parents_after(e, &path).await {
                    Ok(()) => fs.lock(Path::new(&path), timeout_ms).await,
                    Err(e) => Err(e),
                },
                ok => ok,
            };
            result.map_err(|e| match e {
                // Callers compare the message of a timeout, so it stays as it is.
                Error::Io {
                    kind: ErrorKind::Other,
                    ..
                } => e,
                e => e.context(format_args!("Failed to open lock file '{path}'")),
            })
        })
        .await?;
        Ok(crate::fs::Lock(Mutex::new(Some(lock))))
    }
}

async fn stat(what: &str, path: String) -> std_rawfs::Result<std_rawfs::Stat> {
    Fs::run(what, move |fs| async move {
        fs.stat(Path::new(&path), true)
            .await
            .map_err(|e| e.context(format_args!("Failed to stat '{path}'")))
    })
    .await
}

/// Removes the file if the write fails or is cancelled.
struct Temporary<'a>(&'a Fs, Option<&'a Path>);
impl Drop for Temporary<'_> {
    fn drop(&mut self) {
        if let Some(path) = self.1 {
            self.0.discard_file(path);
        }
    }
}

/// Writes a new file beside `path` and renames it over `path`, so that readers
/// see the old content or the new. Keeps the permissions of the old file.
async fn write_atomic(fs: &Fs, path: &str, content: &[u8]) -> std_rawfs::Result<()> {
    // `clean` would drop the separator, and with it that this names a folder.
    if path.ends_with('/') || path.ends_with('\\') && fs.is_windows(path).await? {
        return Err(Error::other(format!("'{path}' names a folder, not a file")));
    }
    let destination = fs.clean(path).await?;
    let mode = match fs.stat(&destination, true).await {
        Ok(stat) if stat.mode.is_none() && stat.is_executable && stat.kind == FileKind::File => {
            return Err(Error::Unavailable(
                "baml.fs.write_atomic: the host filesystem provider does not report permission bits, so it cannot keep this executable file's"
                    .to_owned(),
            ));
        }
        Ok(stat) => stat.mode,
        Err(_) => None,
    };
    let mut random = [0; 8];
    baml_native_rt::host::random_fill(&mut random);
    let name = format!(".baml_tmp_{:016x}", u64::from_ne_bytes(random));
    let temporary = fs.sibling(&destination, &name).await?;
    let mut unfinished = Temporary(fs, None);
    let file = fs
        .open(
            &temporary,
            Open {
                write: true,
                create_new: true,
                ..Open::default()
            },
        )
        .await?;
    unfinished.1 = Some(&temporary);
    let result = async {
        // Before the content, which the old file may have kept private.
        if mode.is_some() {
            let attributes = Attributes {
                mode,
                ..Attributes::default()
            };
            file.set_attributes(attributes).await?;
        }
        file.write_all(content).await?;
        file.close().await?;
        fs.rename(&temporary, &destination).await
    }
    .await;
    if result.is_err() {
        drop(file.close().await);
        drop(fs.remove_file(&temporary).await);
    }
    unfinished.1 = None;
    result
}

impl crate::fs::File {
    fn check(&self, allowed: bool, what: &str) -> std_rawfs::Result<()> {
        if allowed || self.raw.is_closed() {
            // A closed file fails in the call itself.
            return Ok(());
        }
        Err(Error::other(format!(
            "File handle was not opened for {what}"
        )))
    }
}

impl crate::bindings::fs::File::Rust for crate::fs::File {
    async fn _read(&self, limit: i64) -> IoResult<Option<Vec<u8>>> {
        self.check(self.can_read, "reading")?;
        let limit = usize::try_from(limit.max(0))
            .unwrap_or(usize::MAX)
            .min(MAX_READ_LIMIT);
        if limit == 0 && !self.raw.is_closed() {
            return Ok(Some(Vec::new()));
        }
        let read = self.raw.run(move |file| async move {
            file.read(limit)
                .await
                .map_err(|e| e.context("Failed to read file"))
        });
        Ok(Some(read.await?).filter(|bytes| !bytes.is_empty()))
    }

    async fn _bytes(&self) -> IoResult<Vec<u8>> {
        self.check(self.can_read, "reading")?;
        let read = self.raw.run(|file| async move {
            file.read_to_end()
                .await
                .map_err(|e| e.context("Failed to read file"))
        });
        Ok(read.await?)
    }

    async fn close(&self) -> IoResult<()> {
        let close = self.raw.run(|file| async move {
            file.close()
                .await
                .map_err(|e| e.context("Failed to close file"))
        });
        Ok(close.await?)
    }

    async fn seek_from(&self, whence: Whence, offset: i64) -> Result<i64, SeekFromError> {
        let to = match whence {
            Whence::Start => SeekTo::Start(u64::try_from(offset).map_err(|_| {
                SeekFromError::InvalidArgument(invalid_argument(
                    "baml.fs.File.seek_from: offset cannot be negative for whence=\"start\""
                        .to_string(),
                ))
            })?),
            Whence::Current => SeekTo::Current(offset),
            Whence::End => SeekTo::End(offset),
        };
        let seek = self.raw.run(move |file| async move {
            file.seek(to)
                .await
                .map_err(|e| e.context("Failed to seek file"))
        });
        Ok(i64::try_from(seek.await?).unwrap_or(i64::MAX))
    }

    async fn sync_data(&self) -> IoResult<()> {
        let sync = self.raw.run(|file| async move {
            file.sync(true)
                .await
                .map_err(|e| e.context("Failed to sync file data"))
        });
        Ok(sync.await?)
    }

    async fn sync_all(&self) -> IoResult<()> {
        let sync = self.raw.run(|file| async move {
            file.sync(false)
                .await
                .map_err(|e| e.context("Failed to sync file"))
        });
        Ok(sync.await?)
    }

    async fn truncate(&self, len: i64) -> Result<(), TruncateError> {
        let len = u64::try_from(len).map_err(|_| {
            TruncateError::InvalidArgument(invalid_argument(
                "baml.fs.File.truncate: len cannot be negative".to_string(),
            ))
        })?;
        self.check(self.can_write, "writing")?;
        let truncate = self.raw.run(move |file| async move {
            file.set_len(len)
                .await
                .map_err(|e| e.context("Failed to truncate file"))
        });
        Ok(truncate.await?)
    }

    async fn _write_some(&self, data: Vec<u8>) -> IoResult<i64> {
        self.check(self.can_write, "writing")?;
        let write = self.raw.run(move |file| async move {
            file.write(&data)
                .await
                .map_err(|e| e.context("Failed to write"))
        });
        Ok(i64::try_from(write.await?).unwrap_or(i64::MAX))
    }

    /// Writes reach the operating system before they return, so there is
    /// nothing left to do.
    fn _flush(&self) -> impl Future<Output = IoResult<()>> {
        std::future::ready(if self.raw.is_closed() {
            Err(Error::other("File handle is closed").into())
        } else {
            Ok(())
        })
    }
}

impl crate::bindings::fs::Lock::Rust for crate::fs::Lock {
    async fn close(&self) {
        drop(self.0.lock().unwrap_or_else(PoisonError::into_inner).take());
    }
}

#[cfg(test)]
#[allow(clippy::used_underscore_items)]
mod tests {
    use std::{
        future::Future,
        path::PathBuf,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread::Thread,
    };

    use super::*;
    use crate::bindings::fs::{File::Rust as _, Lock::Rust as _, Rust as _};

    struct ThreadWaker(Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(fut: F) -> F::Output {
        let mut fut = pin!(fut);
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(val) => return val,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    fn unique_temp_dir(label: &str) -> PathBuf {
        let name = format!("baml_std_fs_test_{label}_");
        let dir = block_on(Natives::make_temp_dir(name)).expect("create temp test dir");
        PathBuf::from(dir)
    }

    #[test]
    fn fs_roundtrip_read_write_metadata_and_atomic() {
        let dir = unique_temp_dir("roundtrip");
        let file_path = dir.join("hello.txt");
        let atomic_path = dir.join("atomic.txt");
        let sub_dir = dir.join("nested/child");

        block_on(async {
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

            let auto_parent_write = dir.join("auto_parent/deep/file.txt");
            let auto_parent_write_s = auto_parent_write.to_string_lossy().into_owned();
            assert_eq!(
                Natives::write_bytes(auto_parent_write_s.clone(), b"nested".to_vec())
                    .await
                    .unwrap(),
                6
            );
            assert_eq!(Natives::read(auto_parent_write_s).await.unwrap(), "nested");

            let auto_parent_atomic = dir.join("auto_atomic/deep/file.txt");
            let auto_parent_atomic_s = auto_parent_atomic.to_string_lossy().into_owned();
            Natives::write_atomic(auto_parent_atomic_s.clone(), b"atomic nested".to_vec())
                .await
                .unwrap();
            assert_eq!(
                Natives::read(auto_parent_atomic_s).await.unwrap(),
                "atomic nested"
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
            Natives::remove_dir_all(dir.to_string_lossy().into_owned())
                .await
                .unwrap();
        });
    }

    #[test]
    fn file_handle_read_write_seek_and_close() {
        let dir = unique_temp_dir("file_handle");
        let file_path = dir.join("stream.bin");

        block_on(async {
            let handle = Natives::open(file_path.to_string_lossy().into_owned(), Mode::WPlus)
                .await
                .unwrap();

            assert_eq!(handle._write_some(b"abcdef".to_vec()).await.unwrap(), 6);
            handle._flush().await.unwrap();
            assert_eq!(handle.seek_from(Whence::Start, 2).await.unwrap(), 2);
            assert_eq!(handle._read(2).await.unwrap(), Some(b"cd".to_vec()));
            assert_eq!(handle._bytes().await.unwrap(), b"ef".to_vec());
            assert_eq!(handle._read(4).await.unwrap(), None);
            assert!(handle.seek_from(Whence::Start, -1).await.is_err());

            handle.close().await.unwrap();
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

        block_on(async {
            let lock_handle = Natives::lock(path_s.clone(), 100).await.unwrap();

            let contended = Natives::lock(path_s.clone(), 30).await;
            assert!(contended.is_err());

            lock_handle.close().await;
            let reacquired = Natives::lock(path_s.clone(), 100).await;
            assert!(reacquired.is_ok());
        });

        let _ = std::fs::remove_dir_all(&dir);
    }
}
