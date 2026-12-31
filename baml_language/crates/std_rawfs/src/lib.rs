//! Raw filesystem calls for `std_fs`, `std_glob`, and `std_archive`.
//!
//! Those crates hold every rule (when to create parent folders, what counts as
//! success, error prefixes, archive checks) once, written against [`Fs`]. This
//! crate only makes the calls, in one of two ways:
//!
//! - `os`: `std::fs`, on native targets. A whole operation runs on one
//!   blocking-pool thread, where each call completes immediately.
//! - `host`: `baml_host.fs_op` (see `baml_native_rt::host::fs_proto`), on
//!   wasm and in native programs whose embedder supplies the filesystem.

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

mod host;
#[cfg(not(target_family = "wasm"))]
mod os;

use std::{
    ffi::OsString,
    fmt::Display,
    future::Future,
    path::{Path, PathBuf},
};

use baml_native_rt::sysop;
pub use bex2_blocking::spawn_blocking;
use std_common_bindings::{OwnedPanic, OwnedThrow, errors::Io, panics::HostUnavailable};

/// Why a call failed, as far as the shared rules need to know.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    NotFound,
    NotADirectory,
    Other,
}

#[derive(Clone, Debug)]
pub enum Error {
    Io {
        kind: ErrorKind,
        message: String,
    },
    /// The filesystem, or this call, is missing. Becomes a `HostUnavailable`
    /// panic, never an `Io` error or a different answer.
    Unavailable(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn other(message: impl Into<String>) -> Self {
        Self::Io {
            kind: ErrorKind::Other,
            message: message.into(),
        }
    }

    pub fn is_not_found(&self) -> bool {
        matches!(
            self,
            Self::Io {
                kind: ErrorKind::NotFound,
                ..
            }
        )
    }

    /// Puts `what` before the message of an I/O error.
    #[must_use]
    pub fn context(self, what: impl Display) -> Self {
        match self {
            Self::Io { kind, message } => Self::Io {
                kind,
                message: format!("{what}: {message}"),
            },
            unavailable @ Self::Unavailable(_) => unavailable,
        }
    }

    /// Splits into the two BAML outcomes: a thrown `Io` or a panic.
    pub fn into_baml(self) -> std::result::Result<Io::Owned, HostUnavailable::Owned> {
        match self {
            Self::Io { message, .. } => Ok(Io::Owned { message }),
            Self::Unavailable(message) => Err(HostUnavailable::Owned {
                resource: "filesystem".to_owned(),
                message,
            }),
        }
    }
}

impl From<Error> for OwnedThrow<Io::Owned> {
    fn from(error: Error) -> Self {
        match error.into_baml() {
            Ok(io) => Self::Error(io),
            Err(unavailable) => Self::Panic(OwnedPanic::HostUnavailable(unavailable)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    File,
    Dir,
    Symlink,
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct Stat {
    pub kind: FileKind,
    pub size: u64,
    /// Permission bits (`0o7777`), or `None` if the filesystem has none.
    pub mode: Option<u32>,
    pub is_executable: bool,
    pub modified_ms: Option<i64>,
}

#[derive(Debug)]
pub struct DirEntry {
    pub name: OsString,
    pub kind: FileKind,
}

/// How to open a file. `create_new` never follows or replaces what is there.
#[derive(Clone, Copy, Debug, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Open {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub create: bool,
    pub truncate: bool,
    pub create_new: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum SeekTo {
    Start(u64),
    Current(i64),
    End(i64),
}

/// What [`File::set_attributes`] changes; `None` leaves a value alone.
#[derive(Clone, Copy, Debug, Default)]
pub struct Attributes {
    pub mode: Option<u32>,
    pub modified_ms: Option<i64>,
}

/// The filesystem this program uses.
#[derive(Clone)]
pub enum Fs {
    #[cfg(not(target_family = "wasm"))]
    Os(bex2_blocking::CancelFlag),
    Host,
}

/// Calls the same method of the backend, awaiting only the host's.
macro_rules! dispatch {
    ($fs:expr, $method:ident($($arg:expr),*)) => {
        match $fs {
            #[cfg(not(target_family = "wasm"))]
            Fs::Os(_) => os::$method($($arg),*),
            Fs::Host => host::$method($($arg),*).await,
        }
    };
}

impl Fs {
    /// Runs `op` (`what` in error messages) on the filesystem that the
    /// embedding's policy selects.
    pub async fn run<T, F>(what: &str, op: impl FnOnce(Self) -> F + Send + 'static) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>>,
    {
        let result = match sysop::policy(sysop::FILESYSTEM) {
            #[cfg(not(target_family = "wasm"))]
            sysop::Policy::Native => on_blocking_thread(op).await,
            #[cfg(target_family = "wasm")]
            sysop::Policy::Native => op(Self::Host).await,
            sysop::Policy::HostDelegated => op(Self::Host).await,
            // Not a panic: SDK callers catch it like any other failed call.
            sysop::Policy::Denied => Err(Error::other(
                "sysop 'filesystem' is disabled by host policy",
            )),
        };
        result.map_err(|e| match e {
            Error::Unavailable(detail) if detail.is_empty() => Error::Unavailable(format!(
                "{what} is not available without a host filesystem provider"
            )),
            e => e,
        })
    }

    /// Runs `op`, which computes for long, where it holds up no other task.
    pub async fn compute<T: Send + 'static>(&self, op: impl FnOnce() -> T + Send + 'static) -> T {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(_) => op(),
            Self::Host => spawn_blocking(op).await,
        }
    }

    pub async fn stat(&self, path: &Path, follow: bool) -> Result<Stat> {
        dispatch!(self, stat(path, follow))
    }

    /// Entries in no particular order.
    pub async fn read_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        dispatch!(self, read_dir(path))
    }

    pub async fn create_dir(&self, path: &Path, recursive: bool) -> Result<()> {
        dispatch!(self, create_dir(path, recursive))
    }

    pub async fn remove_file(&self, path: &Path) -> Result<()> {
        dispatch!(self, remove_file(path))
    }

    /// Removes a file that is no longer wanted, without waiting for the host or
    /// saying whether it worked. For destructors.
    pub fn discard_file(&self, path: &Path) {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(_) => os::discard_file(path),
            Self::Host => host::discard_file(path),
        }
    }

    /// Removes an empty folder, or with `recursive` a folder and its contents.
    pub async fn remove_dir(&self, path: &Path, recursive: bool) -> Result<()> {
        dispatch!(self, remove_dir(path, recursive))
    }

    pub async fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        dispatch!(self, rename(from, to))
    }

    pub async fn canonicalize(&self, path: &Path) -> Result<PathBuf> {
        dispatch!(self, canonicalize(path))
    }

    /// Creates a folder only the current user can access, with a random name.
    pub async fn make_temp_dir(&self, prefix: &str) -> Result<PathBuf> {
        dispatch!(self, make_temp_dir(prefix))
    }

    pub async fn set_mode(&self, path: &Path, mode: u32) -> Result<()> {
        dispatch!(self, set_mode(path, mode))
    }

    pub async fn symlink(&self, target: &str, path: &Path) -> Result<()> {
        dispatch!(self, symlink(target, path))
    }

    pub async fn read_file(&self, path: &Path) -> Result<Vec<u8>> {
        dispatch!(self, read_file(path))
    }

    pub async fn write_file(&self, path: &Path, data: &[u8]) -> Result<()> {
        dispatch!(self, write_file(path, data))
    }

    pub async fn open(&self, path: &Path, how: Open) -> Result<File> {
        Ok(match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(_) => File::Os(os::open(path, how)?),
            Self::Host => File::Host(host::open(path, how).await?),
        })
    }

    /// Takes the advisory lock on the file at `path`, creating the file.
    pub async fn lock(&self, path: &Path, timeout_ms: i64) -> Result<Lock> {
        Ok(match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(cancel) => Lock::Os(os::lock(path, timeout_ms, cancel)?),
            Self::Host => Lock::Host(host::lock(path, timeout_ms).await?),
        })
    }

    /// `path` without `.` components, repeated separators, or a trailing
    /// separator, which would make `lstat` follow a symlink. Keeps `..`.
    pub async fn clean(&self, path: &str) -> Result<PathBuf> {
        dispatch!(self, clean(path))
    }

    /// `path` made absolute against the working directory, as [`Self::clean`]
    /// writes it. Does not resolve symlinks or `..`.
    pub async fn absolute(&self, path: &str) -> Result<PathBuf> {
        dispatch!(self, absolute(path))
    }

    /// The path of a file called `name` in the folder of the file at `path`.
    pub async fn sibling(&self, path: &Path, name: &str) -> Result<PathBuf> {
        dispatch!(self, sibling(path, name))
    }

    /// True if paths use `\` and drive letters. `hint` is the text the answer
    /// matters for: without either in it there is nothing to ask the host.
    pub async fn is_windows(&self, hint: &str) -> Result<bool> {
        dispatch!(self, is_windows(hint))
    }

    /// Call this when creating `path` failed with `error`. If that was for want
    /// of a folder, creates the parent folders, after which it is worth trying
    /// again. Otherwise gives `error` back.
    pub async fn create_parents_after(&self, error: Error, path: &str) -> Result<()> {
        if !matches!(
            error,
            Error::Io {
                kind: ErrorKind::NotFound | ErrorKind::NotADirectory,
                ..
            }
        ) {
            return Err(error);
        }
        let cleaned = self.clean(path).await?;
        match cleaned.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => {
                self.create_dir(parent, true).await.map_err(|e| {
                    e.context(format_args!(
                        "Failed to create parent directories for '{path}'"
                    ))
                })
            }
            _ => Err(error),
        }
    }
}

/// An open file. Clones share the handle, which closes with the last of them.
#[derive(Clone)]
pub enum File {
    #[cfg(not(target_family = "wasm"))]
    Os(os::File),
    Host(host::File),
}

macro_rules! dispatch_file {
    ($file:expr, $method:ident($($arg:expr),*)) => {
        match $file {
            #[cfg(not(target_family = "wasm"))]
            File::Os(file) => file.$method($($arg),*),
            File::Host(file) => file.$method($($arg),*).await,
        }
    };
}

fn closed() -> Error {
    Error::other("File handle is closed")
}

impl File {
    /// Runs `op` where this file's calls may block.
    pub async fn run<T, F>(&self, op: impl FnOnce(Self) -> F + Send + 'static) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>>,
    {
        let file = self.clone();
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(_) => on_blocking_thread(move |_| op(file)).await,
            Self::Host(_) => op(file).await,
        }
    }

    pub fn is_closed(&self) -> bool {
        match self {
            #[cfg(not(target_family = "wasm"))]
            Self::Os(file) => file.is_closed(),
            Self::Host(file) => file.is_closed(),
        }
    }

    /// Reads up to `limit` bytes; empty at the end of the file.
    pub async fn read(&self, limit: usize) -> Result<Vec<u8>> {
        dispatch_file!(self, read(limit))
    }

    pub async fn read_to_end(&self) -> Result<Vec<u8>> {
        dispatch_file!(self, read_to_end())
    }

    /// Writes some of `data` and returns how much.
    pub async fn write(&self, data: &[u8]) -> Result<usize> {
        dispatch_file!(self, write(data))
    }

    pub async fn write_all(&self, mut data: &[u8]) -> Result<()> {
        while !data.is_empty() {
            match self.write(data).await? {
                0 => return Err(Error::other("failed to write whole buffer")),
                n => data = data.get(n..).unwrap_or_default(),
            }
        }
        Ok(())
    }

    pub async fn seek(&self, to: SeekTo) -> Result<u64> {
        dispatch_file!(self, seek(to))
    }

    /// Waits until the file's content is on disk, and its metadata too unless
    /// `data_only`.
    pub async fn sync(&self, data_only: bool) -> Result<()> {
        dispatch_file!(self, sync(data_only))
    }

    /// Cuts the file to `len` bytes, or pads it with zeros. Does not seek.
    pub async fn set_len(&self, len: u64) -> Result<()> {
        dispatch_file!(self, set_len(len))
    }

    pub async fn set_attributes(&self, attributes: Attributes) -> Result<()> {
        dispatch_file!(self, set_attributes(attributes))
    }

    /// Closes the handle for every clone. Closing again does nothing.
    pub async fn close(&self) -> Result<()> {
        dispatch_file!(self, close())
    }
}

/// A held advisory lock, released on drop.
pub enum Lock {
    #[cfg(not(target_family = "wasm"))]
    Os(#[allow(dead_code)] std::fs::File),
    Host(#[allow(dead_code)] host::Handle),
}

/// Runs `op` on the blocking pool. Its calls all complete immediately there,
/// so one poll finishes it.
#[cfg(not(target_family = "wasm"))]
async fn on_blocking_thread<T, F>(op: impl FnOnce(Fs) -> F + Send + 'static) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<T>>,
{
    use std::{
        pin::pin,
        task::{Context, Poll, Waker},
    };

    bex2_blocking::spawn_blocking_cancellable(move |cancel| {
        match pin!(op(Fs::Os(cancel))).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(result) => result,
            Poll::Pending => unreachable!("operating system calls complete immediately"),
        }
    })
    .await
}
