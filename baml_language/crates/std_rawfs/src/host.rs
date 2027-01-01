//! The host's filesystem, through `baml_host.fs_op`.

use std::{
    future::poll_fn,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU32, Ordering},
    },
    task::{Context, Poll, Waker},
};

use baml_native_rt::host::{self, FsHandle, HostOp, Message, Status, fs_proto};

use crate::{Attributes, DirEntry, Error, ErrorKind, FileKind, Open, Result, SeekTo, Stat, closed};

/// Builds a request from its fields, in the order `fs_proto` lists them.
struct Request(Vec<u8>);

impl Request {
    fn path(path: &Path) -> Result<Self> {
        Self(Vec::new()).and_path(path)
    }

    fn handle(handle: FsHandle) -> Self {
        Self(handle.to_le_bytes().to_vec())
    }

    fn and_path(self, path: &Path) -> Result<Self> {
        let path = path
            .to_str()
            .ok_or_else(|| Error::other("Path is not valid UTF-8"))?;
        Ok(self.and_str(path))
    }

    fn and_str(mut self, text: &str) -> Self {
        fs_proto::push_str(&mut self.0, text);
        self
    }

    fn and_data(mut self, data: &[u8]) -> Self {
        self.0.reserve(4 + data.len());
        fs_proto::push_bytes(&mut self.0, data);
        self
    }

    fn and(mut self, raw: &[u8]) -> Self {
        self.0.extend_from_slice(raw);
        self
    }
}

fn start(kind: u32, request: &Request) -> Result<HostOp> {
    // `Fs::run` fills in the empty message.
    host::fs_op(kind, &request.0).ok_or_else(|| Error::Unavailable(String::new()))
}

fn finish(message: Option<Message>) -> Result<Vec<u8>> {
    let Some(message) = message else {
        return Err(Error::other("host closed operation"));
    };
    if message.status == Status::End {
        return Ok(message.data);
    }
    let (code, message) = fs_proto::decode_error(&message.data);
    let kind = match code {
        fs_proto::ERR_UNSUPPORTED => return Err(Error::Unavailable(message)),
        fs_proto::ERR_NOT_FOUND => ErrorKind::NotFound,
        fs_proto::ERR_NOT_A_DIRECTORY => ErrorKind::NotADirectory,
        _ => ErrorKind::Other,
    };
    Err(Error::Io { kind, message })
}

async fn call(kind: u32, request: Request) -> Result<Vec<u8>> {
    let mut op = start(kind, &request)?;
    drop(request);
    finish(op.next_message().await)
}

/// Reads a field of a reply.
fn field<T>(value: Option<T>) -> Result<T> {
    value.ok_or_else(|| Error::other("the host returned a truncated filesystem reply"))
}

fn decode_handle(mut reply: &[u8]) -> Result<Handle> {
    match fs_proto::read_u32(&mut reply) {
        Some(handle) if handle != 0 => Ok(Handle(AtomicU32::new(handle))),
        _ => Err(Error::other("the host returned an invalid file handle")),
    }
}

/// Runs a call whose reply is a handle. If the caller is cancelled after the
/// host replied and before it saw the reply, the handle is still released.
async fn call_for_handle(kind: u32, request: Request) -> Result<Handle> {
    struct Pending(HostOp);
    impl Drop for Pending {
        fn drop(&mut self) {
            // Nothing is left to poll once the reply was delivered.
            if let Poll::Ready(message) =
                self.0.poll_message(&mut Context::from_waker(Waker::noop()))
            {
                drop(finish(message).and_then(|reply| decode_handle(&reply)));
            }
        }
    }
    let mut pending = Pending(start(kind, &request)?);
    drop(request);
    let message = poll_fn(|cx| pending.0.poll_message(cx)).await;
    decode_handle(&finish(message)?)
}

fn kind(code: u8) -> FileKind {
    match code {
        fs_proto::KIND_FILE => FileKind::File,
        fs_proto::KIND_DIR => FileKind::Dir,
        fs_proto::KIND_SYMLINK => FileKind::Symlink,
        _ => FileKind::Other,
    }
}

pub(crate) async fn stat(path: &Path, follow: bool) -> Result<Stat> {
    let reply = call(
        fs_proto::STAT,
        Request::path(path)?.and(&[u8::from(follow)]),
    )
    .await?;
    let mut cur = reply.as_slice();
    let kind = kind(field(fs_proto::read_u8(&mut cur))?);
    let size = field(fs_proto::read_u64(&mut cur))?;
    let is_executable = field(fs_proto::read_u8(&mut cur))? != 0;
    let has_mtime = field(fs_proto::read_u8(&mut cur))? != 0;
    let mtime = field(fs_proto::read_i64(&mut cur))?;
    Ok(Stat {
        kind,
        size,
        // Hosts without permission bits stop here.
        mode: fs_proto::read_u32(&mut cur).map(|mode| mode & 0o7777),
        is_executable,
        modified_ms: (has_mtime && mtime >= 0).then_some(mtime),
    })
}

pub(crate) async fn read_dir(path: &Path) -> Result<Vec<DirEntry>> {
    let reply = call(fs_proto::READ_DIR, Request::path(path)?).await?;
    let mut cur = reply.as_slice();
    let count = field(fs_proto::read_u32(&mut cur))?;
    (0..count)
        .map(|_| {
            Ok(DirEntry {
                name: field(fs_proto::read_str(&mut cur))?.into(),
                kind: kind(field(fs_proto::read_u8(&mut cur))?),
            })
        })
        .collect()
}

pub(crate) async fn create_dir(path: &Path, recursive: bool) -> Result<()> {
    let request = Request::path(path)?.and(&[u8::from(recursive)]);
    call(fs_proto::MKDIR, request).await.map(drop)
}

async fn remove(path: &Path, what: u8) -> Result<()> {
    let request = Request::path(path)?.and(&[what]);
    call(fs_proto::REMOVE, request).await.map(drop)
}

pub(crate) async fn remove_file(path: &Path) -> Result<()> {
    remove(path, fs_proto::REMOVE_FILE).await
}

/// Starts removing a file, for a caller that cannot wait. The host begins at
/// once, so dropping the operation only gives up its answer.
pub(crate) fn discard_file(path: &Path) {
    drop(
        Request::path(path)
            .and_then(|request| start(fs_proto::REMOVE, &request.and(&[fs_proto::REMOVE_FILE]))),
    );
}

pub(crate) async fn remove_dir(path: &Path, recursive: bool) -> Result<()> {
    let what = if recursive {
        fs_proto::REMOVE_DIR_ALL
    } else {
        fs_proto::REMOVE_DIR
    };
    remove(path, what).await
}

pub(crate) async fn rename(from: &Path, to: &Path) -> Result<()> {
    let request = Request::path(from)?.and_path(to)?;
    call(fs_proto::RENAME, request).await.map(drop)
}

fn path_reply(reply: Vec<u8>) -> Result<PathBuf> {
    String::from_utf8(reply)
        .map(PathBuf::from)
        .map_err(|_| Error::other("Path is not valid UTF-8"))
}

pub(crate) async fn canonicalize(path: &Path) -> Result<PathBuf> {
    path_reply(call(fs_proto::CANONICALIZE, Request::path(path)?).await?)
}

pub(crate) async fn make_temp_dir(prefix: &str) -> Result<PathBuf> {
    let request = Request(Vec::new()).and_str(prefix);
    path_reply(call(fs_proto::MAKE_TEMP_DIR, request).await?)
}

pub(crate) async fn set_mode(path: &Path, mode: u32) -> Result<()> {
    let request = Request::path(path)?.and(&mode.to_le_bytes());
    call(fs_proto::CHMOD, request).await.map(drop)
}

pub(crate) async fn symlink(target: &str, path: &Path) -> Result<()> {
    let request = Request(Vec::new()).and_str(target).and_path(path)?;
    call(fs_proto::SYMLINK, request).await.map(drop)
}

pub(crate) async fn read_file(path: &Path) -> Result<Vec<u8>> {
    call(fs_proto::READ_FILE, Request::path(path)?).await
}

pub(crate) async fn write_file(path: &Path, data: &[u8]) -> Result<()> {
    let request = Request::path(path)?.and_data(data);
    call(fs_proto::WRITE_FILE, request).await.map(drop)
}

pub(crate) async fn open(path: &Path, how: Open) -> Result<File> {
    let flags = [
        (how.read, fs_proto::OPEN_READ),
        (how.write, fs_proto::OPEN_WRITE),
        (how.append, fs_proto::OPEN_APPEND),
        (how.create, fs_proto::OPEN_CREATE),
        (how.truncate, fs_proto::OPEN_TRUNCATE),
        (how.create_new, fs_proto::OPEN_CREATE_NEW),
    ]
    .into_iter()
    .filter_map(|(on, flag)| on.then_some(flag))
    .sum::<u32>();
    let request = Request::path(path)?.and(&flags.to_le_bytes());
    let handle = call_for_handle(fs_proto::OPEN, request).await?;
    Ok(File(Arc::new(OpenFile {
        handle,
        closing: Mutex::default(),
    })))
}

pub(crate) async fn lock(path: &Path, timeout_ms: i64) -> Result<Handle> {
    let request = Request::path(path)?.and(&timeout_ms.to_le_bytes());
    call_for_handle(fs_proto::LOCK, request).await
}

async fn cwd() -> Result<String> {
    let reply = call(fs_proto::CWD, Request(Vec::new())).await?;
    String::from_utf8(reply).map_err(|_| Error::other("Path is not valid UTF-8"))
}

/// True if `path` starts with a drive letter or a UNC `\\`.
fn has_windows_root(path: &str) -> bool {
    let b = path.as_bytes();
    path.starts_with("\\\\") || (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':')
}

/// `a\b` and `C:x` are ordinary names on a POSIX host, and `//a` is `/a`, so
/// what they mean depends on the host's own working directory.
pub(crate) async fn is_windows(hint: &str) -> Result<bool> {
    let depends = hint.contains('\\') || hint.starts_with("//") || has_windows_root(hint);
    Ok(depends && has_windows_root(&cwd().await?))
}

pub(crate) async fn clean(path: &str) -> Result<PathBuf> {
    Ok(if is_windows(path).await? {
        clean_windows(path).into()
    } else {
        Path::new(path).components().collect()
    })
}

/// `std::path` only knows the rules of the target it was built for, so a wasm
/// program on a Windows host needs its own. Windows accepts `/` everywhere.
fn clean_windows(path: &str) -> String {
    let path = path.replace('\\', "/");
    let names = path
        .split('/')
        .filter(|name| !name.is_empty() && *name != ".")
        .collect::<Vec<_>>()
        .join("/");
    let root = match path.len() - path.trim_start_matches('/').len() {
        0 if names.is_empty() => ".",
        0 => "",
        1 => "/",
        _ => "//",
    };
    // `C:` alone is the working directory of drive C, not its root.
    let drive_root = names.len() == 2 && has_windows_root(&names) && path.len() > 2;
    format!("{root}{names}{}", if drive_root { "/" } else { "" })
}

pub(crate) async fn sibling(path: &Path, name: &str) -> Result<PathBuf> {
    // `std::path` takes `C:x`, a file in the working directory of drive C, for
    // a name.
    if let Some(text) = path.to_str()
        && has_windows_root(text)
        && !text.contains('/')
        && is_windows(text).await?
    {
        return Ok(format!("{}{name}", &text[..2]).into());
    }
    Ok(path.with_file_name(name))
}

pub(crate) async fn absolute(path: &str) -> Result<PathBuf> {
    let cwd = cwd().await?;
    Ok(if has_windows_root(&cwd) {
        absolute_windows(path, &cwd).into()
    } else {
        Path::new(&cwd).join(path).components().collect()
    })
}

fn absolute_windows(path: &str, cwd: &str) -> String {
    let path = clean_windows(path);
    let cwd = clean_windows(cwd);
    if path.starts_with("//") {
        return path;
    }
    if path.starts_with('/') {
        // Relative to the root of the current drive or share.
        let root = if has_windows_root(&cwd) {
            cwd[..2].to_owned()
        } else {
            let share: Vec<_> = cwd.splitn(5, '/').take(4).collect();
            share.join("/")
        };
        return clean_windows(&format!("{root}{path}"));
    }
    let relative = if has_windows_root(&path) {
        // Only the host knows the working directory of another drive.
        if path.as_bytes().get(2) == Some(&b'/') || !path[..1].eq_ignore_ascii_case(&cwd[..1]) {
            return path;
        }
        &path[2..]
    } else {
        &path
    };
    clean_windows(&format!("{cwd}/{relative}"))
}

/// A handle of the host's, released on drop. Zero once closed.
pub struct Handle(AtomicU32);

impl Handle {
    fn take(&self) -> Option<FsHandle> {
        let handle = self.0.swap(0, Ordering::AcqRel);
        (handle != 0).then_some(handle)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if let Some(handle) = self.take() {
            host::fs_close_handle(handle);
        }
    }
}

#[derive(Clone)]
pub struct File(Arc<OpenFile>);

struct OpenFile {
    handle: Handle,
    closing: Mutex<Closing>,
}

/// How far `File::close` is.
#[derive(Default)]
enum Closing {
    #[default]
    NotStarted,
    /// The host has not answered. Other calls to `close` wait for it too.
    Pending(Vec<Waker>),
    Done,
    /// The host's error, for the calls that waited.
    Failed(Error),
}

impl OpenFile {
    fn closing(&self) -> MutexGuard<'_, Closing> {
        self.closing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn finish_closing(&self, how: Closing) {
        if let Closing::Pending(waiting) = std::mem::replace(&mut *self.closing(), how) {
            waiting.into_iter().for_each(Waker::wake);
        }
    }

    /// Waits for a call to `close` that is still running.
    async fn closed(&self) -> Result<()> {
        let mut waited = false;
        poll_fn(|cx| match &mut *self.closing() {
            Closing::Pending(waiting) => {
                waited = true;
                if !waiting.iter().any(|w| w.will_wake(cx.waker())) {
                    waiting.push(cx.waker().clone());
                }
                Poll::Pending
            }
            Closing::Failed(e) if waited => Poll::Ready(Err(e.clone())),
            _ => Poll::Ready(Ok(())),
        })
        .await
    }
}

impl File {
    pub(crate) fn is_closed(&self) -> bool {
        self.0.handle.0.load(Ordering::Acquire) == 0
    }

    fn request(&self) -> Result<Request> {
        match self.0.handle.0.load(Ordering::Acquire) {
            0 => Err(closed()),
            handle => Ok(Request::handle(handle)),
        }
    }

    pub(crate) async fn read(&self, limit: usize) -> Result<Vec<u8>> {
        let limit = u32::try_from(limit).unwrap_or(u32::MAX);
        call(
            fs_proto::FILE_READ,
            self.request()?.and(&limit.to_le_bytes()),
        )
        .await
    }

    pub(crate) async fn read_to_end(&self) -> Result<Vec<u8>> {
        self.read(0).await
    }

    pub(crate) async fn write(&self, data: &[u8]) -> Result<usize> {
        let reply = call(fs_proto::FILE_WRITE, self.request()?.and_data(data)).await?;
        let written = field(fs_proto::read_u64(&mut reply.as_slice()))?;
        usize::try_from(written)
            .ok()
            .filter(|&n| n <= data.len())
            .ok_or_else(|| Error::other("the host reported writing more than it was given"))
    }

    pub(crate) async fn seek(&self, to: SeekTo) -> Result<u64> {
        let (whence, offset) = match to {
            SeekTo::Start(n) => (
                fs_proto::SEEK_START,
                i64::try_from(n).map_err(|_| Error::other("offset out of range"))?,
            ),
            SeekTo::Current(n) => (fs_proto::SEEK_CURRENT, n),
            SeekTo::End(n) => (fs_proto::SEEK_END, n),
        };
        let request = self.request()?.and(&[whence]).and(&offset.to_le_bytes());
        let reply = call(fs_proto::FILE_SEEK, request).await?;
        field(fs_proto::read_u64(&mut reply.as_slice()))
    }

    pub(crate) async fn sync(&self, data_only: bool) -> Result<()> {
        let request = self.request()?.and(&[u8::from(data_only)]);
        call(fs_proto::FILE_SYNC, request).await.map(drop)
    }

    pub(crate) async fn set_len(&self, len: u64) -> Result<()> {
        let request = self.request()?.and(&len.to_le_bytes());
        call(fs_proto::FILE_TRUNCATE, request).await.map(drop)
    }

    pub(crate) async fn set_attributes(&self, attributes: Attributes) -> Result<()> {
        let Attributes { mode, modified_ms } = attributes;
        let request = self
            .request()?
            .and(&[u8::from(mode.is_some())])
            .and(&mode.unwrap_or(0).to_le_bytes())
            .and(&[u8::from(modified_ms.is_some())])
            .and(&modified_ms.unwrap_or(0).to_le_bytes());
        call(fs_proto::FILE_SET_ATTRIBUTES, request).await.map(drop)
    }

    pub(crate) async fn close(&self) -> Result<()> {
        /// Also ends the wait of the other calls if this one is cancelled.
        struct Finish<'a>(&'a OpenFile, Closing);
        impl Drop for Finish<'_> {
            fn drop(&mut self) {
                self.0.finish_closing(std::mem::take(&mut self.1));
            }
        }

        let handle = {
            let mut closing = self.0.closing();
            let handle = self.0.handle.take();
            if handle.is_some() {
                *closing = Closing::Pending(Vec::new());
            }
            handle
        };
        let Some(handle) = handle else {
            return self.0.closed().await;
        };
        let mut finish = Finish(&self.0, Closing::Done);
        // Releases the handle if the host has no `FILE_CLOSE`, or if this is
        // cancelled. Releasing a handle twice does nothing.
        let release = Handle(AtomicU32::new(handle));
        match call(fs_proto::FILE_CLOSE, Request::handle(handle)).await {
            Err(Error::Unavailable(_)) => Ok(()),
            result => {
                release.take();
                if let Err(e) = &result {
                    finish.1 = Closing::Failed(e.clone());
                }
                result.map(drop)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_host_paths() {
        for (path, clean) in [
            (r"C:\a\.\b\", "C:/a/b"),
            (r"C:\", "C:/"),
            ("C:", "C:"),
            ("C:x", "C:x"),
            (r"\\srv\share\d\", "//srv/share/d"),
            (r"\x\\y", "/x/y"),
            (r".\x", "x"),
            (".", "."),
        ] {
            assert_eq!(clean_windows(path), clean, "{path}");
        }
        for (path, cwd, absolute) in [
            (".", r"C:\w", "C:/w"),
            ("", r"C:\w", "C:/w"),
            (r"a\b", r"C:\", "C:/a/b"),
            (r"\a", r"C:\w", "C:/a"),
            ("/a", r"\\srv\share\w", "//srv/share/a"),
            (r"D:\a", r"C:\w", "D:/a"),
            ("c:a", r"C:\w", "C:/w/a"),
            ("D:a", r"C:\w", "D:a"),
            ("a", r"\\srv\share", "//srv/share/a"),
        ] {
            assert_eq!(absolute_windows(path, cwd), absolute, "{path} in {cwd}");
        }
    }
}
