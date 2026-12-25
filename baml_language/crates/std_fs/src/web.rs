//! `baml.fs` on wasm: thin async adapter over `baml_host.fs_op` / `fs_close_handle`.
//!
//! No in-wasm VFS lives here. In Node the host delegates directly to `node:fs`;
//! in browsers without an injected `fs` provider, every call returns
//! `HostUnavailable("filesystem")`.

use std::{
    future::poll_fn,
    task::{Context, Poll, Waker},
};

use baml_native_rt::host::{self, FsHandle, HostOp, Message, Status, fs_proto};

use crate::bindings::{
    OwnedPanic, OwnedThrow,
    errors::{InvalidArgument, Io, ParseError},
    fs::{
        ChmodError, DirEntry, MakeTempDirError, Metadata, MkdirOptions, Mode, OpenError, ReadError,
        Whence,
    },
    panics::HostUnavailable,
};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;

pub struct Natives;

pub mod fs {
    use std::{
        sync::{
            Arc, Mutex, PoisonError,
            atomic::{AtomicU32, Ordering},
        },
        task::Waker,
    };

    use baml_native_rt::host::{self, FsHandle};

    /// Read/write permissions granted when a file was opened.
    #[derive(Clone, Copy)]
    pub(crate) struct FileAccess {
        pub(crate) can_read: bool,
        pub(crate) can_write: bool,
    }

    #[derive(Clone)]
    pub(crate) enum CloseResult {
        Ok,
        Io(String),
        Unavailable(String),
    }

    pub(crate) struct CloseProgress {
        pub(crate) result: Option<CloseResult>,
        pub(crate) waiters: Vec<Waker>,
    }

    pub(crate) enum FileState {
        Open(FsHandle),
        Closing(Arc<Mutex<CloseProgress>>),
        Closed(CloseResult),
    }

    pub(crate) enum CloseTransition {
        Perform(FsHandle, Arc<Mutex<CloseProgress>>),
        Wait(Arc<Mutex<CloseProgress>>),
        AlreadyClosed(CloseResult),
    }

    /// Open file handle owned by the host filesystem provider.
    pub struct File {
        pub(crate) state: Mutex<FileState>,
        pub(crate) access: FileAccess,
    }

    impl File {
        pub(crate) fn new(handle: FsHandle, access: FileAccess) -> Self {
            Self {
                state: Mutex::new(FileState::Open(handle)),
                access,
            }
        }

        pub(crate) fn raw(&self) -> Option<FsHandle> {
            let guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match *guard {
                FileState::Open(h) => Some(h),
                FileState::Closing(_) | FileState::Closed(_) => None,
            }
        }

        pub(crate) fn begin_close(&self) -> CloseTransition {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &*guard {
                FileState::Open(h) => {
                    let handle = *h;
                    let progress = Arc::new(Mutex::new(CloseProgress {
                        result: None,
                        waiters: Vec::new(),
                    }));
                    *guard = FileState::Closing(Arc::clone(&progress));
                    CloseTransition::Perform(handle, progress)
                }
                FileState::Closing(progress) => CloseTransition::Wait(Arc::clone(progress)),
                FileState::Closed(outcome) => CloseTransition::AlreadyClosed(outcome.clone()),
            }
        }

        pub(crate) fn finish_close(&self, progress: &Mutex<CloseProgress>, outcome: CloseResult) {
            {
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                *state = FileState::Closed(outcome.clone());
            }
            let waiters = {
                let mut p = progress.lock().unwrap_or_else(PoisonError::into_inner);
                p.result = Some(outcome);
                std::mem::take(&mut p.waiters)
            };
            for w in waiters {
                w.wake();
            }
        }
    }

    impl Drop for File {
        fn drop(&mut self) {
            let state = self.state.get_mut().unwrap_or_else(PoisonError::into_inner);
            if let FileState::Open(h) = *state {
                *state = FileState::Closed(CloseResult::Ok);
                host::fs_close_handle(h);
            }
        }
    }

    /// Advisory filesystem lock handle owned by the host provider (`0` = closed).
    pub struct Lock {
        pub(crate) handle: AtomicU32,
    }

    impl Lock {
        pub(crate) const fn new(handle: FsHandle) -> Self {
            Self {
                handle: AtomicU32::new(handle),
            }
        }

        pub(crate) fn take(&self) -> Option<FsHandle> {
            let h = self.handle.swap(0, Ordering::AcqRel);
            (h != 0).then_some(h)
        }
    }

    impl Drop for Lock {
        fn drop(&mut self) {
            if let Some(h) = self.take() {
                host::fs_close_handle(h);
            }
        }
    }
}

enum FsErr {
    Unavailable(String),
    Io(String),
}

fn unavailable_panic(what: &str) -> OwnedPanic {
    OwnedPanic::HostUnavailable(HostUnavailable::Owned {
        resource: "filesystem".to_string(),
        message: format!("{what} is not available without a host filesystem provider"),
    })
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

impl From<FsErr> for OwnedThrow<Io::Owned> {
    fn from(err: FsErr) -> Self {
        match err {
            FsErr::Unavailable(what) => Self::Panic(unavailable_panic(&what)),
            FsErr::Io(message) => Self::Error(Io::Owned { message }),
        }
    }
}

/// RAII guard for host ops that allocate a host-owned `FsHandle` (`OPEN`, `LOCK`).
///
/// If the Rust future is dropped after the host has already queued `Status::End`
/// (with the allocated handle) into `HostOp` — before the future polls and
/// transfers ownership into `File` or `Lock` — `Drop` drains the queued message
/// and immediately releases the handle so neither open files nor advisory locks
/// can leak across cancelled tasks.
struct PendingFsHandle {
    op: Option<HostOp>,
}

impl Drop for PendingFsHandle {
    fn drop(&mut self) {
        let Some(mut op) = self.op.take() else {
            return;
        };
        if let Poll::Ready(Some(Message {
            status: Status::End,
            data,
        })) = op.poll_message(&mut Context::from_waker(Waker::noop()))
            && let Ok(handle) = decode_handle(&data, "drop")
        {
            host::fs_close_handle(handle);
        }
    }
}

async fn call_fs_handle(op_name: &str, kind: u32, req: &[u8]) -> Result<FsHandle, FsErr> {
    let Some(op) = host::fs_op(kind, req) else {
        return Err(FsErr::Unavailable(op_name.to_owned()));
    };
    let mut pending = PendingFsHandle { op: Some(op) };
    let msg = poll_fn(|cx| {
        let Some(op) = pending.op.as_mut() else {
            return Poll::Ready(None);
        };
        op.poll_message(cx)
    })
    .await;
    // Ownership of any handle in `msg` is now transferred to this stack frame;
    // disarm `pending` before inspecting `msg`.
    pending.op = None;
    let Some(msg) = msg else {
        return Err(FsErr::Io(format!("{op_name}: host closed operation")));
    };
    match msg.status {
        Status::End => decode_handle(&msg.data, op_name),
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                Err(FsErr::Unavailable(if detail.is_empty() {
                    op_name.to_owned()
                } else {
                    detail
                }))
            } else {
                Err(FsErr::Io(detail))
            }
        }
    }
}

async fn call_fs(op_name: &str, kind: u32, req: &[u8]) -> Result<Vec<u8>, FsErr> {
    let Some(mut op) = host::fs_op(kind, req) else {
        return Err(FsErr::Unavailable(op_name.to_owned()));
    };
    let Some(msg) = op.next_message().await else {
        return Err(FsErr::Io(format!("{op_name}: host closed operation")));
    };
    match msg.status {
        Status::End => Ok(msg.data),
        Status::Error | Status::Timeout | Status::Data => {
            let (code, detail) = fs_proto::decode_error(&msg.data);
            if code == fs_proto::ERR_UNSUPPORTED {
                Err(FsErr::Unavailable(if detail.is_empty() {
                    op_name.to_owned()
                } else {
                    detail
                }))
            } else {
                Err(FsErr::Io(detail))
            }
        }
    }
}

fn encode_path(path: &str) -> Vec<u8> {
    let mut buf = Vec::with_capacity(4 + path.len());
    fs_proto::push_str(&mut buf, path);
    buf
}

fn decode_stat(data: &[u8]) -> Result<(u8, u64, bool, Option<i64>), FsErr> {
    let mut cur = data;
    let kind = fs_proto::read_u8(&mut cur).ok_or_else(|| FsErr::Io("truncated stat".to_owned()))?;
    let size =
        fs_proto::read_u64(&mut cur).ok_or_else(|| FsErr::Io("truncated stat".to_owned()))?;
    let is_exec =
        fs_proto::read_u8(&mut cur).ok_or_else(|| FsErr::Io("truncated stat".to_owned()))? != 0;
    let has_mtime =
        fs_proto::read_u8(&mut cur).ok_or_else(|| FsErr::Io("truncated stat".to_owned()))? != 0;
    let mtime_ms =
        fs_proto::read_i64(&mut cur).ok_or_else(|| FsErr::Io("truncated stat".to_owned()))?;
    Ok((kind, size, is_exec, has_mtime.then_some(mtime_ms)))
}

fn decode_handle(data: &[u8], op_name: &str) -> Result<FsHandle, FsErr> {
    let mut cur = data;
    let h = fs_proto::read_u32(&mut cur)
        .filter(|&h| h != 0)
        .ok_or_else(|| FsErr::Io(format!("{op_name}: host returned invalid handle")))?;
    Ok(h)
}

impl Natives {
    pub(crate) async fn open(path: String, mode: Mode) -> Result<self::fs::File, OpenError> {
        let (flags, access) = match mode {
            Mode::R => (
                fs_proto::OPEN_READ,
                self::fs::FileAccess {
                    can_read: true,
                    can_write: false,
                },
            ),
            Mode::RPlus => (
                fs_proto::OPEN_READ | fs_proto::OPEN_WRITE,
                self::fs::FileAccess {
                    can_read: true,
                    can_write: true,
                },
            ),
            Mode::W => (
                fs_proto::OPEN_WRITE | fs_proto::OPEN_CREATE | fs_proto::OPEN_TRUNCATE,
                self::fs::FileAccess {
                    can_read: false,
                    can_write: true,
                },
            ),
            Mode::WPlus => (
                fs_proto::OPEN_READ
                    | fs_proto::OPEN_WRITE
                    | fs_proto::OPEN_CREATE
                    | fs_proto::OPEN_TRUNCATE,
                self::fs::FileAccess {
                    can_read: true,
                    can_write: true,
                },
            ),
            Mode::A => (
                fs_proto::OPEN_APPEND | fs_proto::OPEN_CREATE,
                self::fs::FileAccess {
                    can_read: false,
                    can_write: true,
                },
            ),
            Mode::APlus => (
                fs_proto::OPEN_READ | fs_proto::OPEN_APPEND | fs_proto::OPEN_CREATE,
                self::fs::FileAccess {
                    can_read: true,
                    can_write: true,
                },
            ),
            Mode::X => (
                fs_proto::OPEN_WRITE | fs_proto::OPEN_CREATE_NEW,
                self::fs::FileAccess {
                    can_read: false,
                    can_write: true,
                },
            ),
            Mode::XPlus => (
                fs_proto::OPEN_READ | fs_proto::OPEN_WRITE | fs_proto::OPEN_CREATE_NEW,
                self::fs::FileAccess {
                    can_read: true,
                    can_write: true,
                },
            ),
        };
        let mut req = encode_path(&path);
        req.extend_from_slice(&flags.to_le_bytes());
        let handle = call_fs_handle("baml.fs.open", fs_proto::OPEN, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => OpenError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => OpenError::Io(Io::Owned {
                    message: format!("Failed to open '{path}': {msg}"),
                }),
            })?;
        Ok(self::fs::File::new(handle, access))
    }

    pub(crate) async fn exists(path: String) -> Result<bool, OwnedThrow<Io::Owned>> {
        let req = encode_path(&path);
        let data = call_fs("baml.fs.exists", fs_proto::EXISTS, &req).await?;
        Ok(data.first().copied().unwrap_or(0) != 0)
    }

    pub(crate) async fn remove(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(fs_proto::REMOVE_FILE);
        call_fs("baml.fs.remove", fs_proto::REMOVE, &req).await?;
        Ok(())
    }

    pub(crate) async fn size(path: String) -> Result<i64, OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(1); // follow symlinks
        let data = call_fs("baml.fs.size", fs_proto::STAT, &req).await?;
        let (_, size, _, _) = decode_stat(&data)?;
        Ok(i64::try_from(size).unwrap_or(i64::MAX))
    }

    pub(crate) async fn read(path: String) -> Result<String, ReadError> {
        let req = encode_path(&path);
        let bytes = call_fs("baml.fs.read", fs_proto::READ_FILE, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => ReadError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => ReadError::Io(Io::Owned {
                    message: format!("Failed to read '{path}': {msg}"),
                }),
            })?;
        String::from_utf8(bytes).map_err(|e| {
            ReadError::ParseError(ParseError::Owned {
                message: format!("File '{path}' is not valid UTF-8: {e}"),
            })
        })
    }

    pub(crate) async fn write_bytes(
        path: String,
        content: Vec<u8>,
    ) -> Result<i64, OwnedThrow<Io::Owned>> {
        let n = i64::try_from(content.len()).unwrap_or(i64::MAX);
        let mut req = encode_path(&path);
        fs_proto::push_bytes(&mut req, &content);
        call_fs("baml.fs.write_bytes", fs_proto::WRITE_FILE, &req).await?;
        Ok(n)
    }

    pub(crate) async fn read_dir(
        path: String,
    ) -> Result<Vec<DirEntry::Owned>, OwnedThrow<Io::Owned>> {
        let req = encode_path(&path);
        let data = call_fs("baml.fs.read_dir", fs_proto::READ_DIR, &req).await?;
        let mut cur = data.as_slice();
        let count = fs_proto::read_u32(&mut cur)
            .ok_or_else(|| io_owned("truncated read_dir response".to_owned()))?
            as usize;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let name = fs_proto::read_str(&mut cur)
                .ok_or_else(|| io_owned("truncated read_dir entry name".to_owned()))?;
            let kind = fs_proto::read_u8(&mut cur)
                .ok_or_else(|| io_owned("truncated read_dir entry kind".to_owned()))?;
            entries.push(DirEntry::Owned {
                name,
                is_dir: kind == fs_proto::KIND_DIR,
                is_file: kind == fs_proto::KIND_FILE,
                is_symlink: kind == fs_proto::KIND_SYMLINK,
            });
        }
        Ok(entries)
    }

    pub(crate) async fn mkdir(
        path: String,
        options: MkdirOptions::Owned,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(u8::from(options.recursive));
        call_fs("baml.fs.mkdir", fs_proto::MKDIR, &req).await?;
        Ok(())
    }

    pub(crate) async fn remove_dir(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(fs_proto::REMOVE_DIR);
        call_fs("baml.fs.remove_dir", fs_proto::REMOVE, &req).await?;
        Ok(())
    }

    pub(crate) async fn remove_dir_all(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(fs_proto::REMOVE_DIR_ALL);
        call_fs("baml.fs.remove_dir_all", fs_proto::REMOVE, &req).await?;
        Ok(())
    }

    pub(crate) async fn chmod(path: String, mode: i64) -> Result<(), ChmodError> {
        if !(0..=0o7777).contains(&mode) {
            return Err(ChmodError::InvalidArgument(InvalidArgument::Owned {
                message: format!("baml.fs.chmod: mode {mode} out of range 0..=0o7777"),
            }));
        }
        let mut req = encode_path(&path);
        req.extend_from_slice(&u32::try_from(mode).unwrap_or(0).to_le_bytes());
        call_fs("baml.fs.chmod", fs_proto::CHMOD, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => ChmodError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => ChmodError::Io(Io::Owned {
                    message: format!("Failed to chmod '{path}': {msg}"),
                }),
            })?;
        Ok(())
    }

    pub(crate) async fn symlink(target: String, path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&target);
        fs_proto::push_str(&mut req, &path);
        call_fs("baml.fs.symlink", fs_proto::SYMLINK, &req).await?;
        Ok(())
    }

    pub(crate) async fn metadata(path: String) -> Result<Metadata::Owned, OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.push(1); // follow symlinks
        let data = call_fs("baml.fs.metadata", fs_proto::STAT, &req).await?;
        let (kind, _, is_executable, modified_ms) = decode_stat(&data)?;
        Ok(Metadata::Owned {
            is_file: kind == fs_proto::KIND_FILE,
            is_dir: kind == fs_proto::KIND_DIR,
            is_executable,
            modified_ms,
        })
    }

    pub(crate) async fn rename(
        source: String,
        destination: String,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&source);
        fs_proto::push_str(&mut req, &destination);
        call_fs("baml.fs.rename", fs_proto::RENAME, &req).await?;
        Ok(())
    }

    pub(crate) async fn canonicalize(path: String) -> Result<String, OwnedThrow<Io::Owned>> {
        let req = encode_path(&path);
        let data = call_fs("baml.fs.canonicalize", fs_proto::CANONICALIZE, &req).await?;
        Ok(String::from_utf8_lossy(&data).into_owned())
    }

    pub(crate) async fn write_atomic(
        path: String,
        content: Vec<u8>,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        fs_proto::push_bytes(&mut req, &content);
        call_fs("baml.fs.write_atomic", fs_proto::WRITE_ATOMIC, &req).await?;
        Ok(())
    }

    pub(crate) async fn make_temp_dir(prefix: String) -> Result<String, MakeTempDirError> {
        if prefix.contains(['/', '\\']) {
            return Err(MakeTempDirError::InvalidArgument(InvalidArgument::Owned {
                message: format!("Temporary directory prefix '{prefix}' contains a path separator"),
            }));
        }
        let req = encode_path(&prefix);
        let data = call_fs("baml.fs.make_temp_dir", fs_proto::MAKE_TEMP_DIR, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => MakeTempDirError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => MakeTempDirError::Io(Io::Owned {
                    message: format!("Failed to create temporary directory: {msg}"),
                }),
            })?;
        String::from_utf8(data).map_err(|e| {
            MakeTempDirError::Io(Io::Owned {
                message: format!("Non-UTF-8 path: {e}"),
            })
        })
    }

    pub(crate) async fn lock(
        path: String,
        timeout_ms: i64,
    ) -> Result<self::fs::Lock, OwnedThrow<Io::Owned>> {
        let mut req = encode_path(&path);
        req.extend_from_slice(&timeout_ms.to_le_bytes());
        let handle = call_fs_handle("baml.fs.lock", fs_proto::LOCK, &req).await?;
        Ok(self::fs::Lock::new(handle))
    }
}

impl self::fs::File {
    pub(crate) async fn read_chunk(
        &self,
        limit: i64,
    ) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        let Some(handle) = self.raw() else {
            return Err(io_owned("File handle is closed".to_string()));
        };
        if !self.access.can_read {
            return Err(io_owned(
                "File handle was not opened for reading".to_string(),
            ));
        }
        if limit <= 0 {
            return Ok(Some(Vec::new()));
        }
        let cap = u32::try_from(limit)
            .unwrap_or(u32::MAX)
            .min(u32::try_from(MAX_READ_LIMIT).unwrap_or(u32::MAX));
        let mut req = Vec::with_capacity(8);
        req.extend_from_slice(&handle.to_le_bytes());
        req.extend_from_slice(&cap.to_le_bytes());
        let data = call_fs("baml.fs.File.read", fs_proto::FILE_READ, &req).await?;
        if data.is_empty() {
            Ok(None)
        } else {
            Ok(Some(data))
        }
    }

    pub(crate) async fn read_all_bytes(&self) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        let Some(handle) = self.raw() else {
            return Err(io_owned("File handle is closed".to_string()));
        };
        if !self.access.can_read {
            return Err(io_owned(
                "File handle was not opened for reading".to_string(),
            ));
        }
        let mut req = Vec::with_capacity(8);
        req.extend_from_slice(&handle.to_le_bytes());
        req.extend_from_slice(&0u32.to_le_bytes()); // 0 = read to EOF
        let data = call_fs("baml.fs.File.bytes", fs_proto::FILE_READ, &req).await?;
        Ok(data)
    }

    pub(crate) async fn close_handle(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        use std::sync::{Arc, Mutex, PoisonError};

        use self::fs::{CloseProgress, CloseResult, CloseTransition};

        struct CloseGuard<'a> {
            file: &'a crate::web::fs::File,
            handle: Option<FsHandle>,
            progress: Arc<Mutex<CloseProgress>>,
            finished: bool,
        }
        impl Drop for CloseGuard<'_> {
            fn drop(&mut self) {
                if let Some(h) = self.handle.take() {
                    host::fs_close_handle(h);
                }
                if !self.finished {
                    self.file.finish_close(
                        &self.progress,
                        CloseResult::Io("file close was interrupted".to_string()),
                    );
                }
            }
        }

        let to_throw = |res: CloseResult| -> Result<(), OwnedThrow<Io::Owned>> {
            match res {
                CloseResult::Ok => Ok(()),
                CloseResult::Io(msg) => Err(io_owned(msg)),
                CloseResult::Unavailable(what) => Err(OwnedThrow::Panic(unavailable_panic(&what))),
            }
        };

        match self.begin_close() {
            CloseTransition::AlreadyClosed(outcome) => to_throw(outcome),
            CloseTransition::Wait(progress) => {
                let outcome = poll_fn(|cx| {
                    let mut p = progress.lock().unwrap_or_else(PoisonError::into_inner);
                    if let Some(res) = p.result.clone() {
                        Poll::Ready(res)
                    } else {
                        p.waiters.push(cx.waker().clone());
                        Poll::Pending
                    }
                })
                .await;
                to_throw(outcome)
            }
            CloseTransition::Perform(handle, progress) => {
                let mut guard = CloseGuard {
                    file: self,
                    handle: Some(handle),
                    progress: Arc::clone(&progress),
                    finished: false,
                };
                // Skip `FILE_FLUSH` on read-only handles: Windows `FlushFileBuffers`
                // (used by Node's `fh.sync()`) fails on handles opened without write access.
                let flush_res = if self.access.can_write {
                    call_fs(
                        "baml.fs.File.close",
                        fs_proto::FILE_FLUSH,
                        &handle.to_le_bytes(),
                    )
                    .await
                } else {
                    Ok(Vec::new())
                };
                let close_res = call_fs(
                    "baml.fs.File.close",
                    fs_proto::FILE_CLOSE,
                    &handle.to_le_bytes(),
                )
                .await;
                let final_outcome = match close_res {
                    Ok(_) => {
                        guard.handle = None;
                        match flush_res {
                            Ok(_) => CloseResult::Ok,
                            Err(FsErr::Io(m)) => CloseResult::Io(m),
                            Err(FsErr::Unavailable(w)) => CloseResult::Unavailable(w),
                        }
                    }
                    Err(FsErr::Unavailable(_)) => {
                        // Older/custom host without `FILE_CLOSE`: fall back to void close
                        // handle import and preserve `flush_res`.
                        if let Some(h) = guard.handle.take() {
                            host::fs_close_handle(h);
                        }
                        match flush_res {
                            Ok(_) => CloseResult::Ok,
                            Err(FsErr::Io(m)) => CloseResult::Io(m),
                            Err(FsErr::Unavailable(w)) => CloseResult::Unavailable(w),
                        }
                    }
                    Err(FsErr::Io(close_msg)) => {
                        guard.handle = None;
                        match flush_res {
                            Ok(_) => CloseResult::Io(close_msg),
                            Err(FsErr::Io(m)) => CloseResult::Io(m),
                            Err(FsErr::Unavailable(w)) => CloseResult::Unavailable(w),
                        }
                    }
                };
                guard.finished = true;
                self.finish_close(&progress, final_outcome.clone());
                to_throw(final_outcome)
            }
        }
    }

    pub(crate) async fn seek_from_pos(
        &self,
        whence: Whence,
        offset: i64,
    ) -> Result<i64, crate::bindings::fs::File::SeekFromError> {
        use crate::bindings::fs::File::SeekFromError;

        let whence_code = match whence {
            Whence::Start => {
                if offset < 0 {
                    return Err(SeekFromError::InvalidArgument(InvalidArgument::Owned {
                        message:
                            "baml.fs.File.seek_from: offset cannot be negative for whence=\"start\""
                                .to_string(),
                    }));
                }
                fs_proto::SEEK_START
            }
            Whence::Current => fs_proto::SEEK_CURRENT,
            Whence::End => fs_proto::SEEK_END,
        };
        let Some(handle) = self.raw() else {
            return Err(SeekFromError::Io(Io::Owned {
                message: "File handle is closed".to_string(),
            }));
        };
        let mut req = Vec::with_capacity(13);
        req.extend_from_slice(&handle.to_le_bytes());
        req.push(whence_code);
        req.extend_from_slice(&offset.to_le_bytes());
        let data = call_fs("baml.fs.File.seek_from", fs_proto::FILE_SEEK, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => SeekFromError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => SeekFromError::Io(Io::Owned {
                    message: format!("Failed to seek file: {msg}"),
                }),
            })?;
        let mut cur = data.as_slice();
        let pos = fs_proto::read_u64(&mut cur).ok_or_else(|| {
            SeekFromError::Io(Io::Owned {
                message: "truncated seek response".to_string(),
            })
        })?;
        Ok(i64::try_from(pos).unwrap_or(i64::MAX))
    }

    pub(crate) async fn write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        let Some(handle) = self.raw() else {
            return Err(io_owned("File handle is closed".to_string()));
        };
        if !self.access.can_write {
            return Err(io_owned(
                "File handle was not opened for writing".to_string(),
            ));
        }
        let mut req = Vec::with_capacity(8 + data.len());
        req.extend_from_slice(&handle.to_le_bytes());
        fs_proto::push_bytes(&mut req, &data);
        let resp = call_fs("baml.fs.File.write", fs_proto::FILE_WRITE, &req).await?;
        let mut cur = resp.as_slice();
        let n = fs_proto::read_u64(&mut cur)
            .ok_or_else(|| io_owned("truncated write response".to_owned()))?;
        Ok(i64::try_from(n).unwrap_or(i64::MAX))
    }

    pub(crate) async fn truncate_to(
        &self,
        len: u64,
    ) -> Result<(), crate::bindings::fs::File::TruncateError> {
        use crate::bindings::fs::File::TruncateError;

        let io = |message: String| TruncateError::Io(Io::Owned { message });
        let Some(handle) = self.raw() else {
            return Err(io("File handle is closed".to_string()));
        };
        if !self.access.can_write {
            return Err(io("File is not open for writing".to_string()));
        }
        let mut req = Vec::with_capacity(12);
        req.extend_from_slice(&handle.to_le_bytes());
        req.extend_from_slice(&len.to_le_bytes());
        call_fs("baml.fs.File.truncate", fs_proto::FILE_TRUNCATE, &req)
            .await
            .map_err(|e| match e {
                FsErr::Unavailable(what) => TruncateError::Panic(unavailable_panic(&what)),
                FsErr::Io(msg) => io(format!("Failed to truncate file: {msg}")),
            })?;
        Ok(())
    }

    /// Also backs `sync_data` and `sync_all`: hosts implement `FILE_FLUSH` as a full sync.
    pub(crate) async fn flush_handle(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        let Some(handle) = self.raw() else {
            return Err(io_owned("File handle is closed".to_string()));
        };
        if !self.access.can_write {
            return Ok(());
        }
        call_fs(
            "baml.fs.File.flush",
            fs_proto::FILE_FLUSH,
            &handle.to_le_bytes(),
        )
        .await?;
        Ok(())
    }
}

impl self::fs::Lock {
    pub(crate) fn close_lock(&self) {
        if let Some(handle) = self.take() {
            host::fs_close_handle(handle);
        }
    }
}

#[cfg(target_family = "wasm")]
impl crate::bindings::fs::Rust for Natives {
    async fn open(path: String, mode: Mode) -> Result<crate::fs::File, OpenError> {
        Self::open(path, mode).await
    }
    async fn exists(path: String) -> Result<bool, OwnedThrow<Io::Owned>> {
        Self::exists(path).await
    }
    async fn remove(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::remove(path).await
    }
    async fn size(path: String) -> Result<i64, OwnedThrow<Io::Owned>> {
        Self::size(path).await
    }
    async fn read(path: String) -> Result<String, ReadError> {
        Self::read(path).await
    }
    async fn write_bytes(path: String, content: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        Self::write_bytes(path, content).await
    }
    async fn read_dir(path: String) -> Result<Vec<DirEntry::Owned>, OwnedThrow<Io::Owned>> {
        Self::read_dir(path).await
    }
    async fn mkdir(
        path: String,
        options: MkdirOptions::Owned,
    ) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::mkdir(path, options).await
    }
    async fn remove_dir(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::remove_dir(path).await
    }
    async fn remove_dir_all(path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::remove_dir_all(path).await
    }
    async fn chmod(path: String, mode: i64) -> Result<(), ChmodError> {
        Self::chmod(path, mode).await
    }
    async fn symlink(target: String, path: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::symlink(target, path).await
    }
    async fn metadata(path: String) -> Result<Metadata::Owned, OwnedThrow<Io::Owned>> {
        Self::metadata(path).await
    }
    async fn rename(source: String, destination: String) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::rename(source, destination).await
    }
    async fn canonicalize(path: String) -> Result<String, OwnedThrow<Io::Owned>> {
        Self::canonicalize(path).await
    }
    async fn write_atomic(path: String, content: Vec<u8>) -> Result<(), OwnedThrow<Io::Owned>> {
        Self::write_atomic(path, content).await
    }
    async fn make_temp_dir(prefix: String) -> Result<String, MakeTempDirError> {
        Self::make_temp_dir(prefix).await
    }
    async fn lock(path: String, timeout_ms: i64) -> Result<crate::fs::Lock, OwnedThrow<Io::Owned>> {
        Self::lock(path, timeout_ms).await
    }
}

#[cfg(target_family = "wasm")]
impl crate::bindings::fs::File::Rust for crate::fs::File {
    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        self.read_chunk(limit).await
    }
    async fn _bytes(&self) -> Result<Vec<u8>, OwnedThrow<Io::Owned>> {
        self.read_all_bytes().await
    }
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.close_handle().await
    }
    async fn seek_from(
        &self,
        whence: Whence,
        offset: i64,
    ) -> Result<i64, crate::bindings::fs::File::SeekFromError> {
        self.seek_from_pos(whence, offset).await
    }
    async fn sync_data(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.flush_handle().await
    }
    async fn sync_all(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.flush_handle().await
    }
    async fn truncate(&self, len: i64) -> Result<(), crate::bindings::fs::File::TruncateError> {
        let Ok(len) = u64::try_from(len) else {
            return Err(crate::bindings::fs::File::TruncateError::InvalidArgument(
                InvalidArgument::Owned {
                    message: "baml.fs.File.truncate: len cannot be negative".to_string(),
                },
            ));
        };
        self.truncate_to(len).await
    }
    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        self.write_some(data).await
    }
    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.flush_handle().await
    }
}

#[cfg(target_family = "wasm")]
impl crate::bindings::fs::Lock::Rust for crate::fs::Lock {
    #[allow(clippy::unused_async_trait_impl)]
    async fn close(&self) {
        self.close_lock();
    }
}
