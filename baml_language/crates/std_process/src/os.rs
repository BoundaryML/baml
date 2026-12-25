//! `baml.sys` processes on the operating system.

use std::{
    future::{Future, poll_fn},
    io,
    pin::Pin,
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
    time::Duration,
};

use baml_native_rt::{Array, AsyncCx, AsyncGc, AsyncRoot, BigInt, Ref, Str, ValueKind};
use bex2_async_io::{spawn_native, timeout};
#[cfg(unix)]
use bex2_netpoll::{BexNetPoller, Interest};

use crate::bindings::{
    OwnedThrow,
    errors::{InvalidArgument, Io, Timeout},
    sys::{
        _ProcessOptions,
        _SubprocessState::{self as SubprocessStateBindings, WaitError},
        ProcessExit, ProcessOutput, ReadPipe as ReadPipeBindings, RunError, ShellError, Subprocess,
        SubprocessError, WritePipe as WritePipeBindings,
    },
    time::Duration as BamlDuration,
};

const MAX_READ_CHUNK: usize = 16 * 1024 * 1024;

pub struct Natives;

#[derive(Clone)]
struct ProcessExitData {
    exit_code: i64,
    signal: Option<i64>,
}

impl From<ProcessExitData> for ProcessExit::Owned {
    fn from(data: ProcessExitData) -> Self {
        Self {
            exit_code: data.exit_code,
            signal: data.signal,
        }
    }
}

// ============================================================================
// Non-Blocking OS Pipes Registered on `BexNetPoller` (Unix) + Blocking Fallback
// ============================================================================

#[cfg(unix)]
#[allow(unsafe_code)]
mod os_pipe {
    use std::{
        future::Future,
        io,
        os::fd::RawFd,
        pin::Pin,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        task::{Context, Poll},
    };

    use bex2_netpoll::{Interest, OwnedPollHandle, PollMode};

    fn configure_pipe_fd(fd: RawFd, is_write: bool) -> io::Result<()> {
        // SAFETY: Valid owned pipe `fd`.
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Valid owned pipe `fd`.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Valid owned pipe `fd`.
        let fd_fl = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if fd_fl >= 0 {
            // SAFETY: Valid owned pipe `fd`.
            let _ = unsafe { libc::fcntl(fd, libc::F_SETFD, fd_fl | libc::FD_CLOEXEC) };
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        ))]
        if is_write {
            // SAFETY: Valid write pipe `fd`; disables SIGPIPE on broken pipe writes.
            let _ = unsafe { libc::fcntl(fd, libc::F_SETNOSIGPIPE, 1) };
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "dragonfly"
        )))]
        let _ = is_write;
        Ok(())
    }

    pub(crate) struct AsyncPipeState {
        handle: OwnedPollHandle,
        closed: AtomicBool,
        pub(crate) label: String,
    }

    impl AsyncPipeState {
        pub(crate) fn from_into_fd<T: std::os::fd::IntoRawFd>(
            pipe: T,
            interest: Interest,
            label: String,
        ) -> io::Result<Arc<Self>> {
            let fd = pipe.into_raw_fd();
            let is_write = matches!(interest, Interest::WriteOnly | Interest::ReadWrite);
            if let Err(e) = configure_pipe_fd(fd, is_write) {
                // SAFETY: Not registered yet; close owned `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
            let handle = match OwnedPollHandle::register(fd, interest) {
                Ok(h) => h,
                Err(e) => {
                    // SAFETY: Registration failed; close owned `fd`.
                    unsafe { libc::close(fd) };
                    return Err(e);
                }
            };
            Ok(Arc::new(Self {
                handle,
                closed: AtomicBool::new(false),
                label,
            }))
        }

        #[inline]
        pub(crate) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire) || self.handle.is_closed()
        }

        pub(crate) fn close(&self) {
            if !self.closed.swap(true, Ordering::AcqRel) {
                self.handle.close();
            }
        }

        fn try_read_with_gen(&self, buf: &mut [u8]) -> Result<usize, (io::Error, u64)> {
            if self.is_closed() {
                return Err((
                    io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"),
                    0,
                ));
            }
            let guard = self.handle.try_acquire().map_err(|e| (e, 0))?;
            let obs_gen = guard.prepare_read();
            #[allow(clippy::cast_possible_truncation)]
            let fd = guard.raw_fd() as RawFd;
            loop {
                // SAFETY: Holding generation-checked `in_flight` ref; `buf` is valid writable memory.
                let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
                if n >= 0 {
                    #[allow(clippy::cast_sign_loss)]
                    return Ok(n as usize);
                }
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err((err, obs_gen));
                }
            }
        }

        fn try_write_with_gen(&self, buf: &[u8]) -> Result<usize, (io::Error, u64)> {
            if self.is_closed() {
                return Err((
                    io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"),
                    0,
                ));
            }
            let guard = self.handle.try_acquire().map_err(|e| (e, 0))?;
            let obs_gen = guard.prepare_write();
            #[allow(clippy::cast_possible_truncation)]
            let fd = guard.raw_fd() as RawFd;
            loop {
                // SAFETY: Holding generation-checked `in_flight` ref; `buf` is valid readable memory.
                let n = unsafe { libc::write(fd, buf.as_ptr().cast(), buf.len()) };
                if n >= 0 {
                    #[allow(clippy::cast_sign_loss)]
                    return Ok(n as usize);
                }
                let err = io::Error::last_os_error();
                if err.kind() != io::ErrorKind::Interrupted {
                    return Err((err, obs_gen));
                }
            }
        }

        pub(crate) async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            PipeReadFuture {
                pipe: self,
                buf,
                registered_waker: 0,
            }
            .await
        }

        pub(crate) async fn read_to_end(&self) -> io::Result<Vec<u8>> {
            let mut out = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = self.read(&mut chunk).await?;
                if n == 0 {
                    return Ok(out);
                }
                out.extend_from_slice(&chunk[..n]);
            }
        }

        pub(crate) async fn write(&self, buf: &[u8]) -> io::Result<usize> {
            PipeWriteFuture {
                pipe: self,
                buf,
                registered_waker: 0,
            }
            .await
        }

        pub(crate) async fn write_all(&self, mut buf: &[u8]) -> io::Result<()> {
            while !buf.is_empty() {
                let n = self.write(buf).await?;
                if n == 0 {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write whole pipe buffer",
                    ));
                }
                buf = &buf[n..];
            }
            Ok(())
        }
    }

    struct PipeReadFuture<'a> {
        pipe: &'a AsyncPipeState,
        buf: &'a mut [u8],
        registered_waker: u64,
    }

    impl Future for PipeReadFuture<'_> {
        type Output = io::Result<usize>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let this = self.as_mut().get_mut();
            loop {
                match this.pipe.try_read_with_gen(this.buf) {
                    Ok(n) => {
                        this.registered_waker = 0;
                        return Poll::Ready(Ok(n));
                    }
                    Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                        let (res, waiter_id) = this.pipe.handle.poll_ready_since(
                            PollMode::Read,
                            obs_gen,
                            this.registered_waker,
                            cx,
                        );
                        this.registered_waker = waiter_id;
                        match res {
                            Poll::Ready(Ok(())) => continue,
                            Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                    Err((e, _)) => {
                        this.registered_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                }
            }
        }
    }

    impl Drop for PipeReadFuture<'_> {
        fn drop(&mut self) {
            if self.registered_waker != 0 {
                let _ = self
                    .pipe
                    .handle
                    .clear_waker(PollMode::Read, self.registered_waker);
            }
        }
    }

    struct PipeWriteFuture<'a> {
        pipe: &'a AsyncPipeState,
        buf: &'a [u8],
        registered_waker: u64,
    }

    impl Future for PipeWriteFuture<'_> {
        type Output = io::Result<usize>;

        fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let this = self.as_mut().get_mut();
            loop {
                match this.pipe.try_write_with_gen(this.buf) {
                    Ok(n) => {
                        this.registered_waker = 0;
                        return Poll::Ready(Ok(n));
                    }
                    Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                        let (res, waiter_id) = this.pipe.handle.poll_ready_since(
                            PollMode::Write,
                            obs_gen,
                            this.registered_waker,
                            cx,
                        );
                        this.registered_waker = waiter_id;
                        match res {
                            Poll::Ready(Ok(())) => continue,
                            Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                    Err((e, _)) => {
                        this.registered_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                }
            }
        }
    }

    impl Drop for PipeWriteFuture<'_> {
        fn drop(&mut self) {
            if self.registered_waker != 0 {
                let _ = self
                    .pipe
                    .handle
                    .clear_waker(PollMode::Write, self.registered_waker);
            }
        }
    }
}

#[cfg(not(unix))]
mod os_pipe {
    use std::{
        io::{self, Read as _, Write as _},
        process::{ChildStderr, ChildStdin, ChildStdout},
        sync::{
            Arc, Mutex, PoisonError,
            atomic::{AtomicBool, Ordering},
        },
    };

    pub(crate) enum BlockingPipe {
        Stdout(ChildStdout),
        Stderr(ChildStderr),
        Stdin(ChildStdin),
    }

    pub(crate) struct AsyncPipeState {
        pipe: Mutex<Option<BlockingPipe>>,
        closed: AtomicBool,
        pub(crate) label: String,
    }

    impl AsyncPipeState {
        pub(crate) fn from_stdout(p: ChildStdout, label: String) -> Arc<Self> {
            Arc::new(Self {
                pipe: Mutex::new(Some(BlockingPipe::Stdout(p))),
                closed: AtomicBool::new(false),
                label,
            })
        }

        pub(crate) fn from_stderr(p: ChildStderr, label: String) -> Arc<Self> {
            Arc::new(Self {
                pipe: Mutex::new(Some(BlockingPipe::Stderr(p))),
                closed: AtomicBool::new(false),
                label,
            })
        }

        pub(crate) fn from_stdin(p: ChildStdin, label: String) -> Arc<Self> {
            Arc::new(Self {
                pipe: Mutex::new(Some(BlockingPipe::Stdin(p))),
                closed: AtomicBool::new(false),
                label,
            })
        }

        #[inline]
        pub(crate) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }

        pub(crate) fn close(&self) {
            self.closed.store(true, Ordering::Release);
            let _ = self
                .pipe
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }

        pub(crate) async fn read_vec(self: &Arc<Self>, cap: usize) -> io::Result<Option<Vec<u8>>> {
            let this = Arc::clone(self);
            bex2_blocking::spawn_blocking(move || {
                let mut guard = this.pipe.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(pipe) = guard.as_mut() else {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
                };
                let mut buf = vec![0u8; cap];
                let n = match pipe {
                    BlockingPipe::Stdout(s) => s.read(&mut buf)?,
                    BlockingPipe::Stderr(s) => s.read(&mut buf)?,
                    BlockingPipe::Stdin(_) => {
                        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not readable"));
                    }
                };
                if n == 0 {
                    Ok(None)
                } else {
                    buf.truncate(n);
                    Ok(Some(buf))
                }
            })
            .await
        }

        pub(crate) async fn read_to_end(self: &Arc<Self>) -> io::Result<Vec<u8>> {
            let this = Arc::clone(self);
            bex2_blocking::spawn_blocking(move || {
                let mut guard = this.pipe.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(pipe) = guard.as_mut() else {
                    return Ok(Vec::new());
                };
                let mut out = Vec::new();
                match pipe {
                    BlockingPipe::Stdout(s) => s.read_to_end(&mut out)?,
                    BlockingPipe::Stderr(s) => s.read_to_end(&mut out)?,
                    BlockingPipe::Stdin(_) => 0,
                };
                Ok(out)
            })
            .await
        }

        pub(crate) async fn write_owned(self: &Arc<Self>, data: Vec<u8>) -> io::Result<usize> {
            let this = Arc::clone(self);
            bex2_blocking::spawn_blocking(move || {
                let mut guard = this.pipe.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(BlockingPipe::Stdin(s)) = guard.as_mut() else {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
                };
                s.write(&data)
            })
            .await
        }

        pub(crate) async fn write_all(self: &Arc<Self>, data: &[u8]) -> io::Result<()> {
            let owned = data.to_vec();
            let this = Arc::clone(self);
            bex2_blocking::spawn_blocking(move || {
                let mut guard = this.pipe.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(BlockingPipe::Stdin(s)) = guard.as_mut() else {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe is closed"));
                };
                s.write_all(&owned)
            })
            .await
        }
    }
}

use os_pipe::AsyncPipeState;

struct ExitSlot {
    status: Option<Result<ProcessExitData, String>>,
    waiters: Vec<Option<Waker>>,
    free_slots: Vec<usize>,
}

impl ExitSlot {
    fn new() -> Self {
        Self {
            status: None,
            waiters: Vec::new(),
            free_slots: Vec::new(),
        }
    }

    fn register_waker(&mut self, waker: Waker) -> usize {
        if let Some(idx) = self.free_slots.pop() {
            self.waiters[idx] = Some(waker);
            idx
        } else {
            let idx = self.waiters.len();
            self.waiters.push(Some(waker));
            idx
        }
    }
}

struct WaitExitFuture<'a> {
    state: &'a LiveProcessState,
    slot_idx: Option<usize>,
}

impl Future for WaitExitFuture<'_> {
    type Output = Result<ProcessExitData, String>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut slot = self
            .state
            .exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(res) = slot.status.clone() {
            if let Some(idx) = self.slot_idx.take()
                && idx < slot.waiters.len()
                && slot.waiters[idx].take().is_some()
            {
                slot.free_slots.push(idx);
            }
            return Poll::Ready(res);
        }
        if let Some(idx) = self.slot_idx {
            if idx < slot.waiters.len() {
                slot.waiters[idx] = Some(cx.waker().clone());
            } else {
                let new_idx = slot.register_waker(cx.waker().clone());
                self.slot_idx = Some(new_idx);
            }
        } else {
            let idx = slot.register_waker(cx.waker().clone());
            self.slot_idx = Some(idx);
        }
        Poll::Pending
    }
}

impl Drop for WaitExitFuture<'_> {
    fn drop(&mut self) {
        if let Some(idx) = self.slot_idx.take() {
            let mut slot = self
                .state
                .exit
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if idx < slot.waiters.len() && slot.waiters[idx].take().is_some() {
                slot.free_slots.push(idx);
            }
        }
    }
}

pub(crate) struct LiveProcessState {
    child: Mutex<Option<Child>>,
    exit: Mutex<ExitSlot>,
    closed: AtomicBool,
    detached: bool,
    label: String,
}

impl LiveProcessState {
    fn set_exit(&self, result: Result<ProcessExitData, String>) {
        let waiters = {
            let mut slot = self.exit.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.status.is_some() {
                return;
            }
            slot.status = Some(result);
            slot.free_slots.clear();
            std::mem::take(&mut slot.waiters)
        };
        for w in waiters.into_iter().flatten() {
            w.wake();
        }
    }

    fn cached_exit(&self) -> Option<Result<ProcessExitData, String>> {
        self.exit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .status
            .clone()
    }

    async fn wait_exit(&self) -> Result<ProcessExitData, String> {
        WaitExitFuture {
            state: self,
            slot_idx: None,
        }
        .await
    }
}

pub mod sys {
    use std::sync::Arc;

    use super::{AsyncPipeState, LiveProcessState};

    pub struct _SubprocessState {
        pub(crate) inner: Arc<LiveProcessState>,
    }

    impl _SubprocessState {
        pub(crate) fn new(inner: Arc<LiveProcessState>) -> Self {
            Self { inner }
        }
    }

    pub struct ReadPipe {
        pub(crate) inner: Arc<AsyncPipeState>,
    }

    impl ReadPipe {
        pub(crate) fn new(inner: Arc<AsyncPipeState>) -> Self {
            Self { inner }
        }
    }

    pub struct WritePipe {
        pub(crate) inner: Arc<AsyncPipeState>,
    }

    impl WritePipe {
        pub(crate) fn new(inner: Arc<AsyncPipeState>) -> Self {
            Self { inner }
        }
    }
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

fn duration_to_owned(dur: Duration) -> BamlDuration::Owned {
    let mut bytes = dur.as_nanos().to_le_bytes().to_vec();
    if (bytes[15] & 0x80) != 0 {
        bytes.push(0);
    }
    BamlDuration::Owned {
        _nanoseconds: BigInt(bytes),
    }
}

fn parse_wait_timeout(nanos: Option<&BigInt>) -> Result<Option<Duration>, String> {
    let Some(nanos) = nanos else {
        return Ok(None);
    };
    let bytes = &nanos.0;
    if bytes.is_empty() {
        return Ok(Some(Duration::ZERO));
    }
    if (bytes[bytes.len() - 1] & 0x80) != 0 {
        return Err(
            "Process timeout must be a nonnegative duration representable in nanoseconds"
                .to_string(),
        );
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Err(
            "Process timeout must be a nonnegative duration representable in nanoseconds"
                .to_string(),
        );
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    Ok(Some(Duration::from_nanos(u64::from_le_bytes(buf))))
}

fn process_exit_from_status(status: ExitStatus) -> ProcessExitData {
    #[cfg(unix)]
    let (exit_code, signal) = {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(code) = status.code() {
            (i64::from(code), None)
        } else if let Some(sig) = status.signal() {
            (i64::from(128 + sig), Some(i64::from(sig)))
        } else {
            (-1, None)
        }
    };
    #[cfg(not(unix))]
    let (exit_code, signal) = (i64::from(status.code().unwrap_or(-1)), None);

    ProcessExitData { exit_code, signal }
}

struct ProcessOptionsOwned {
    cwd: Option<String>,
    env: Option<Vec<(String, Option<String>)>>,
    inherit_env: bool,
    timeout: Option<Duration>,
    input: Option<Vec<u8>>,
    stdin: String,
    stdout: String,
    stderr: String,
    detached: bool,
    forward_signals: bool,
}

fn extract_process_options(
    opts: Ref<'_, _ProcessOptions::Instance>,
) -> Result<ProcessOptionsOwned, String> {
    // `_ProcessOptions` field layout (from `sys/sys.baml`):
    // 0: cwd: string?
    // 1: env: map<string, string?>?
    // 2: inherit_env: bool
    // 3: timeout: Duration? (Duration slot 0 = _nanoseconds: bigint)
    // 4: input: (string | uint8array)?
    // 5: stdin: Stdio
    // 6: stdout: Stdio
    // 7: stderr: Stdio
    // 8: detached: bool
    // 9: forward_signals: bool
    let cwd_v = opts.instance_field(0);
    let cwd = if cwd_v.is_null() {
        None
    } else {
        Some(
            cwd_v
                .as_str()
                .ok_or_else(|| "ProcessOptions.cwd must be a string".to_owned())?
                .to_owned(),
        )
    };

    let env_v = opts.instance_field(1);
    let env = if env_v.is_null() {
        None
    } else {
        let map = env_v
            .as_map()
            .ok_or_else(|| "ProcessOptions.env must be a map".to_owned())?;
        let mut entries = Vec::with_capacity(map.len());
        for (k, v) in map.entries() {
            let key = k
                .as_str()
                .ok_or_else(|| "ProcessOptions.env keys must be strings".to_owned())?
                .to_owned();
            let val = if v.is_null() {
                None
            } else {
                Some(
                    v.as_str()
                        .ok_or_else(|| {
                            "ProcessOptions.env values must be string or null".to_owned()
                        })?
                        .to_owned(),
                )
            };
            entries.push((key, val));
        }
        Some(entries)
    };

    let inherit_env = opts.instance_field(2).as_bool().unwrap_or(true);

    let timeout_v = opts.instance_field(3);
    let timeout = if timeout_v.is_null() {
        None
    } else {
        let nanos_v = timeout_v.instance_field(0);
        let nanos = BigInt(
            nanos_v
                .as_bigint_le_bytes()
                .ok_or_else(|| "ProcessOptions.timeout must contain a bigint".to_owned())?,
        );
        parse_wait_timeout(Some(&nanos))?
    };

    let input_v = opts.instance_field(4);
    let input = match input_v.kind() {
        ValueKind::Null => None,
        ValueKind::Bytes(bytes) => Some(bytes.to_vec()),
        ValueKind::Str(s) => Some(s.as_bytes().to_vec()),
        _ => return Err("ProcessOptions.input must be string or uint8array".to_owned()),
    };

    let stdin = opts
        .instance_field(5)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();
    let stdout = opts
        .instance_field(6)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();
    let stderr = opts
        .instance_field(7)
        .as_str()
        .unwrap_or("inherit")
        .to_owned();

    let detached = opts.instance_field(8).as_bool().unwrap_or(false);
    let forward_signals = opts.instance_field(9).as_bool().unwrap_or(false);

    Ok(ProcessOptionsOwned {
        cwd,
        env,
        inherit_env,
        timeout,
        input,
        stdin,
        stdout,
        stderr,
        detached,
        forward_signals,
    })
}

fn parse_stdio(mode: &str) -> Result<Stdio, String> {
    match mode {
        "inherit" => Ok(Stdio::inherit()),
        "pipe" => Ok(Stdio::piped()),
        "ignore" => Ok(Stdio::null()),
        other => Err(format!("Invalid stdio mode `{other}`")),
    }
}

fn configure_command(cmd: &mut Command, opts: &ProcessOptionsOwned) -> Result<(), String> {
    if opts.forward_signals {
        return Err("forward_signals = true is not supported on the native backend yet".to_owned());
    }
    if let Some(cwd) = &opts.cwd {
        cmd.current_dir(cwd);
    }
    if !opts.inherit_env {
        cmd.env_clear();
    }
    if let Some(env_overrides) = &opts.env {
        for (k, v) in env_overrides {
            match v {
                Some(val) => {
                    cmd.env(k, val);
                }
                None => {
                    cmd.env_remove(k);
                }
            }
        }
    }
    let stdin_cfg = if opts.input.is_some() {
        Stdio::piped()
    } else {
        parse_stdio(&opts.stdin)?
    };
    cmd.stdin(stdin_cfg)
        .stdout(parse_stdio(&opts.stdout)?)
        .stderr(parse_stdio(&opts.stderr)?);
    if opts.detached {
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt as _;
            cmd.process_group(0);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt as _;
            cmd.creation_flags(0x0000_0008 | 0x0000_0200);
        }
    }
    Ok(())
}

/// Awaits child exit using `BexNetPoller::register_proc_exit` (`EVFILT_PROC`/`pidfd_open`)
/// on Unix, with clean `bex2_blocking` fallback if registration is unavailable or on Windows.
async fn await_child_exit(state: Arc<LiveProcessState>, pid: u32) {
    #[cfg(unix)]
    {
        if let Ok(proc_handle) = BexNetPoller::global().register_proc_exit(pid) {
            loop {
                // Reap check before parking on `ProcExitHandle`.
                let check = {
                    let mut guard = state.child.lock().unwrap_or_else(PoisonError::into_inner);
                    match guard.as_mut() {
                        Some(child) => match child.try_wait() {
                            Ok(Some(status)) => {
                                guard.take();
                                Some(Ok(process_exit_from_status(status)))
                            }
                            Ok(None) => None,
                            Err(e) => Some(Err(format!("Failed to wait on process: {e}"))),
                        },
                        None => return,
                    }
                };
                if let Some(res) = check {
                    state.set_exit(res);
                    return;
                }
                if proc_handle.already_exited() {
                    // Process exited just before `register_proc_exit`; reap via `wait()` on blocking pool.
                    break;
                }
                let ready = poll_fn(|cx| proc_handle.poll_exit(cx)).await;
                if ready.is_err() {
                    break;
                }
                // After kernel reports process exit, a brief reap loop handles any tiny kernel
                // race between `EVFILT_PROC` delivery and `waitpid(WNOHANG)` visibility.
                let mut reaped = None;
                for _ in 0..8 {
                    let check = {
                        let mut guard = state.child.lock().unwrap_or_else(PoisonError::into_inner);
                        match guard.as_mut() {
                            Some(child) => match child.try_wait() {
                                Ok(Some(status)) => {
                                    guard.take();
                                    Some(Ok(process_exit_from_status(status)))
                                }
                                Ok(None) => None,
                                Err(e) => Some(Err(format!("Failed to wait on process: {e}"))),
                            },
                            None => return,
                        }
                    };
                    if check.is_some() {
                        reaped = check;
                        break;
                    }
                    bex2_async_io::sleep(Duration::from_millis(1)).await;
                }
                if let Some(res) = reaped {
                    state.set_exit(res);
                    return;
                }
            }
        }
    }

    #[cfg(not(unix))]
    let _ = pid;

    // Fallback: non-blocking `try_wait()` polling with async timer sleep
    // (zero blocking-pool threads pinned).
    loop {
        let check = {
            let mut guard = state.child.lock().unwrap_or_else(PoisonError::into_inner);
            match guard.as_mut() {
                Some(child) => match child.try_wait() {
                    Ok(Some(status)) => {
                        guard.take();
                        Some(Ok(process_exit_from_status(status)))
                    }
                    Ok(None) => None,
                    Err(e) => Some(Err(format!("Failed to wait on process: {e}"))),
                },
                None => Some(Err("Process handle was dropped before exit".to_string())),
            }
        };
        if let Some(res) = check {
            state.set_exit(res);
            return;
        }
        bex2_async_io::sleep(Duration::from_millis(5)).await;
    }
}

/// RAII guard that kills and reaps a freshly spawned child if pipe setup fails
/// before `LiveProcessState` takes ownership.
struct SpawnSetupGuard {
    child: Option<Child>,
}

impl SpawnSetupGuard {
    fn new(child: Child) -> Self {
        Self { child: Some(child) }
    }

    fn child_mut(&mut self) -> &mut Child {
        self.child.as_mut().expect("SpawnSetupGuard already taken")
    }

    fn into_inner(mut self) -> Child {
        self.child.take().expect("SpawnSetupGuard already taken")
    }
}

impl Drop for SpawnSetupGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

enum RunOutcomeError {
    InvalidArgument(String),
    Io(String),
    Timeout { message: String, duration: Duration },
}

#[cfg(unix)]
fn wrap_stdout(p: std::process::ChildStdout, label: String) -> io::Result<Arc<AsyncPipeState>> {
    AsyncPipeState::from_into_fd(p, Interest::ReadOnly, label)
}

#[cfg(not(unix))]
fn wrap_stdout(p: std::process::ChildStdout, label: String) -> io::Result<Arc<AsyncPipeState>> {
    Ok(AsyncPipeState::from_stdout(p, label))
}

#[cfg(unix)]
fn wrap_stderr(p: std::process::ChildStderr, label: String) -> io::Result<Arc<AsyncPipeState>> {
    AsyncPipeState::from_into_fd(p, Interest::ReadOnly, label)
}

#[cfg(not(unix))]
fn wrap_stderr(p: std::process::ChildStderr, label: String) -> io::Result<Arc<AsyncPipeState>> {
    Ok(AsyncPipeState::from_stderr(p, label))
}

#[cfg(unix)]
fn wrap_stdin(p: std::process::ChildStdin, label: String) -> io::Result<Arc<AsyncPipeState>> {
    AsyncPipeState::from_into_fd(p, Interest::WriteOnly, label)
}

#[cfg(not(unix))]
fn wrap_stdin(p: std::process::ChildStdin, label: String) -> io::Result<Arc<AsyncPipeState>> {
    Ok(AsyncPipeState::from_stdin(p, label))
}

type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

async fn run_command_async(
    program: String,
    args: Vec<String>,
    opts: ProcessOptionsOwned,
) -> Result<ProcessOutput::Owned, RunOutcomeError> {
    let mut cmd = Command::new(&program);
    cmd.args(&args);
    configure_command(&mut cmd, &opts).map_err(RunOutcomeError::InvalidArgument)?;

    let mut child_guard = SpawnSetupGuard::new(
        cmd.spawn()
            .map_err(|e| RunOutcomeError::Io(format!("Failed to spawn '{program}': {e}")))?,
    );

    let pid = child_guard.child_mut().id();
    let stdin_pipe = child_guard
        .child_mut()
        .stdin
        .take()
        .map(|p| wrap_stdin(p, format!("{program} stdin")))
        .transpose()
        .map_err(|e| RunOutcomeError::Io(format!("Failed to configure stdin pipe: {e}")))?;
    let stdout_pipe = child_guard
        .child_mut()
        .stdout
        .take()
        .map(|p| wrap_stdout(p, format!("{program} stdout")))
        .transpose()
        .map_err(|e| RunOutcomeError::Io(format!("Failed to configure stdout pipe: {e}")))?;
    let stderr_pipe = child_guard
        .child_mut()
        .stderr
        .take()
        .map(|p| wrap_stderr(p, format!("{program} stderr")))
        .transpose()
        .map_err(|e| RunOutcomeError::Io(format!("Failed to configure stderr pipe: {e}")))?;
    let child = child_guard.into_inner();
    let input_bytes = opts.input;

    let state = Arc::new(LiveProcessState {
        child: Mutex::new(Some(child)),
        exit: Mutex::new(ExitSlot::new()),
        closed: AtomicBool::new(false),
        detached: opts.detached,
        label: program.clone(),
    });

    // Spawn native exit monitor task (`EVFILT_PROC` / `pidfd_open`) on `BexScheduler`.
    let monitor_state = Arc::clone(&state);
    let _monitor = spawn_native(async move {
        await_child_exit(monitor_state, pid).await;
    });

    let prog_for_io = program.clone();
    let state_for_wait = Arc::clone(&state);

    // Concurrently drive stdin write, stdout drain, stderr drain, and exit wait inside
    // one composite `poll_fn` (zero extra threads, zero deadlock on full pipe buffers!).
    let io_and_wait = async move {
        let mut stdin_fut: Option<BoxFuture<Result<(), String>>> = Some(Box::pin(async move {
            if let (Some(bytes), Some(stdin)) = (input_bytes, stdin_pipe) {
                if let Err(e) = stdin.write_all(&bytes).await
                    && !matches!(
                        e.kind(),
                        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
                    )
                {
                    stdin.close();
                    return Err(format!("Failed to write stdin: {e}"));
                }
                stdin.close();
            }
            Ok(())
        }));
        let mut stdout_fut: Option<BoxFuture<Result<Vec<u8>, String>>> =
            Some(Box::pin(async move {
                if let Some(stdout) = stdout_pipe {
                    stdout
                        .read_to_end()
                        .await
                        .map_err(|e| format!("Failed to read stdout: {e}"))
                } else {
                    Ok(Vec::new())
                }
            }));
        let mut stderr_fut: Option<BoxFuture<Result<Vec<u8>, String>>> =
            Some(Box::pin(async move {
                if let Some(stderr) = stderr_pipe {
                    stderr
                        .read_to_end()
                        .await
                        .map_err(|e| format!("Failed to read stderr: {e}"))
                } else {
                    Ok(Vec::new())
                }
            }));
        let mut exit_fut: Option<BoxFuture<Result<ProcessExitData, String>>> =
            Some(Box::pin(async move { state_for_wait.wait_exit().await }));

        let mut stdin_res: Option<Result<(), String>> = None;
        let mut stdout_res: Option<Result<Vec<u8>, String>> = None;
        let mut stderr_res: Option<Result<Vec<u8>, String>> = None;
        let mut exit_res: Option<Result<ProcessExitData, String>> = None;

        poll_fn(|cx: &mut Context<'_>| {
            if let Some(f) = stdin_fut.as_mut()
                && let Poll::Ready(r) = f.as_mut().poll(cx)
            {
                stdin_res = Some(r);
                stdin_fut = None;
            }
            if let Some(f) = stdout_fut.as_mut()
                && let Poll::Ready(r) = f.as_mut().poll(cx)
            {
                stdout_res = Some(r);
                stdout_fut = None;
            }
            if let Some(f) = stderr_fut.as_mut()
                && let Poll::Ready(r) = f.as_mut().poll(cx)
            {
                stderr_res = Some(r);
                stderr_fut = None;
            }
            if let Some(f) = exit_fut.as_mut()
                && let Poll::Ready(r) = f.as_mut().poll(cx)
            {
                exit_res = Some(r);
                exit_fut = None;
            }
            if stdin_res.is_some()
                && stdout_res.is_some()
                && stderr_res.is_some()
                && exit_res.is_some()
            {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        })
        .await;

        stdin_res
            .unwrap()
            .map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;
        let stdout_buf = stdout_res
            .unwrap()
            .map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;
        let stderr_buf = stderr_res
            .unwrap()
            .map_err(|e| RunOutcomeError::Io(format!("'{prog_for_io}': {e}")))?;
        let exit = exit_res
            .unwrap()
            .map_err(|e| RunOutcomeError::Io(format!("Process '{prog_for_io}' failed: {e}")))?;

        Ok::<(Vec<u8>, Vec<u8>, ProcessExitData), RunOutcomeError>((stdout_buf, stderr_buf, exit))
    };

    let (stdout, stderr, exit) = if let Some(limit) = opts.timeout {
        match timeout(limit, io_and_wait).await {
            Ok(res) => res?,
            Err(_) => {
                if let Some(child) = state
                    .child
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_mut()
                {
                    let _ = child.kill();
                }
                return Err(RunOutcomeError::Timeout {
                    message: format!(
                        "Process '{program}' timed out after {}ms",
                        limit.as_millis()
                    ),
                    duration: limit,
                });
            }
        }
    } else {
        io_and_wait.await?
    };

    Ok(ProcessOutput::Owned {
        stdout,
        stderr,
        exit_code: exit.exit_code,
        signal: exit.signal,
    })
}

struct SpawnedSubprocess {
    state: crate::sys::_SubprocessState,
    pid: i64,
    stdin: Option<crate::sys::WritePipe>,
    stdout: Option<crate::sys::ReadPipe>,
    stderr: Option<crate::sys::ReadPipe>,
}

enum SubprocessSpawnError {
    InvalidArgument(String),
    Io(String),
}

fn spawn_subprocess_native(
    program: String,
    args: &[String],
    opts: ProcessOptionsOwned,
) -> Result<SpawnedSubprocess, SubprocessSpawnError> {
    let expose_stdin = opts.stdin == "pipe";
    let mut cmd = Command::new(&program);
    cmd.args(args);
    configure_command(&mut cmd, &opts).map_err(SubprocessSpawnError::InvalidArgument)?;

    let mut child_guard = SpawnSetupGuard::new(
        cmd.spawn()
            .map_err(|e| SubprocessSpawnError::Io(format!("Failed to spawn '{program}': {e}")))?,
    );

    let pid_u32 = child_guard.child_mut().id();
    let pid = i64::from(pid_u32);

    let raw_stdin = child_guard
        .child_mut()
        .stdin
        .take()
        .map(|p| wrap_stdin(p, format!("{program} stdin")))
        .transpose()
        .map_err(|e| SubprocessSpawnError::Io(format!("Failed to configure stdin pipe: {e}")))?;
    let stdout = child_guard
        .child_mut()
        .stdout
        .take()
        .map(|p| wrap_stdout(p, format!("{program} stdout")))
        .transpose()
        .map_err(|e| SubprocessSpawnError::Io(format!("Failed to configure stdout pipe: {e}")))?
        .map(crate::sys::ReadPipe::new);
    let stderr = child_guard
        .child_mut()
        .stderr
        .take()
        .map(|p| wrap_stderr(p, format!("{program} stderr")))
        .transpose()
        .map_err(|e| SubprocessSpawnError::Io(format!("Failed to configure stderr pipe: {e}")))?
        .map(crate::sys::ReadPipe::new);
    let child = child_guard.into_inner();

    let stdin = match (raw_stdin, opts.input) {
        (Some(pipe), Some(data)) if expose_stdin => {
            let write_pipe = crate::sys::WritePipe::new(Arc::clone(&pipe));
            let _bg = spawn_native(async move {
                let _ = pipe.write_all(&data).await;
            });
            Some(write_pipe)
        }
        (Some(pipe), Some(data)) => {
            let _bg = spawn_native(async move {
                let _ = pipe.write_all(&data).await;
                pipe.close();
            });
            None
        }
        (Some(pipe), None) if expose_stdin => Some(crate::sys::WritePipe::new(pipe)),
        _ => None,
    };

    let live = Arc::new(LiveProcessState {
        child: Mutex::new(Some(child)),
        exit: Mutex::new(ExitSlot::new()),
        closed: AtomicBool::new(false),
        detached: opts.detached,
        label: program,
    });

    let monitor_live = Arc::clone(&live);
    let _monitor = spawn_native(async move {
        await_child_exit(monitor_live, pid_u32).await;
    });

    Ok(SpawnedSubprocess {
        state: crate::sys::_SubprocessState::new(live),
        pid,
        stdin,
        stdout,
        stderr,
    })
}

fn alloc_subprocess<'s>(
    gc: &mut AsyncGc<'s, '_>,
    spawned: SpawnedSubprocess,
) -> AsyncRoot<'s, Subprocess::Instance> {
    let r_state = SubprocessStateBindings::instance(gc, spawned.state);
    let r_stdin = spawned.stdin.map(|p| WritePipeBindings::instance(gc, p));
    let r_stdout = spawned.stdout.map(|p| ReadPipeBindings::instance(gc, p));
    let r_stderr = spawned.stderr.map(|p| ReadPipeBindings::instance(gc, p));
    let local = Subprocess::alloc(gc, r_state, spawned.pid, r_stdin, r_stdout, r_stderr);
    gc.promote(local)
}

fn extract_string_array(arr: Ref<'_, Array<Str>>) -> Vec<String> {
    let len = arr.len();
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if let Some(elem) = arr.get(i) {
            out.push(elem.as_str().to_owned());
        }
    }
    out
}

impl crate::bindings::sys::Rust for Natives {
    async fn _run<'s>(
        cx: &mut AsyncCx<'s>,
        program: AsyncRoot<'s, Str>,
        args: AsyncRoot<'s, Array<Str>>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, RunError<'s>> {
        if let Err(message) =
            baml_native_rt::sysop::require(baml_native_rt::sysop::PROCESS, "process")
        {
            return Err(RunError::Io(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            ));
        }
        let (program, args, opts) = cx.with_gc(|gc| {
            let program = gc.str(&program).to_owned();
            let args = extract_string_array(gc.borrow(&args));
            let opts = extract_process_options(gc.borrow(&options));
            (program, args, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(RunError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        let res = run_command_async(program, args, opts).await;
        cx.with_gc(|gc| match res {
            Ok(output) => Ok(gc.alloc_async(output)),
            Err(RunOutcomeError::InvalidArgument(message)) => Err(RunError::InvalidArgument(
                gc.alloc_async(InvalidArgument::Owned { message }),
            )),
            Err(RunOutcomeError::Io(message)) => {
                Err(RunError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(RunOutcomeError::Timeout { message, duration }) => {
                Err(RunError::Timeout(gc.alloc_async(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                })))
            }
        })
    }

    async fn _shell<'s>(
        cx: &mut AsyncCx<'s>,
        command: AsyncRoot<'s, Str>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, ProcessOutput::Instance>, ShellError<'s>> {
        if let Err(message) =
            baml_native_rt::sysop::require(baml_native_rt::sysop::PROCESS, "process")
        {
            return Err(ShellError::Io(
                cx.with_gc(|gc| gc.alloc_async(Io::Owned { message })),
            ));
        }
        let (command, opts) = cx.with_gc(|gc| {
            let command = gc.str(&command).to_owned();
            let opts = extract_process_options(gc.borrow(&options));
            (command, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(ShellError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        #[cfg(windows)]
        let (program, args) = ("cmd".to_string(), vec!["/C".to_string(), command]);
        #[cfg(not(windows))]
        let (program, args) = ("sh".to_string(), vec!["-c".to_string(), command]);

        let res = run_command_async(program, args, opts).await;
        cx.with_gc(|gc| match res {
            Ok(output) => Ok(gc.alloc_async(output)),
            Err(RunOutcomeError::InvalidArgument(message)) => Err(ShellError::InvalidArgument(
                gc.alloc_async(InvalidArgument::Owned { message }),
            )),
            Err(RunOutcomeError::Io(message)) => {
                Err(ShellError::Io(gc.alloc_async(Io::Owned { message })))
            }
            Err(RunOutcomeError::Timeout { message, duration }) => {
                Err(ShellError::Timeout(gc.alloc_async(Timeout::Owned {
                    message,
                    duration: Some(duration_to_owned(duration)),
                    timeout_type: "timeout".to_string(),
                })))
            }
        })
    }

    async fn _subprocess<'s>(
        cx: &mut AsyncCx<'s>,
        program: AsyncRoot<'s, Str>,
        args: AsyncRoot<'s, Array<Str>>,
        options: AsyncRoot<'s, _ProcessOptions::Instance>,
    ) -> Result<AsyncRoot<'s, Subprocess::Instance>, SubprocessError<'s>> {
        let (program, args, opts) = cx.with_gc(|gc| {
            let program = gc.str(&program).to_owned();
            let args = extract_string_array(gc.borrow(&args));
            let opts = extract_process_options(gc.borrow(&options));
            (program, args, opts)
        });
        let opts = match opts {
            Ok(opts) => opts,
            Err(message) => {
                return Err(SubprocessError::InvalidArgument(
                    cx.with_gc(|gc| gc.alloc_async(InvalidArgument::Owned { message })),
                ));
            }
        };

        let res = spawn_subprocess_native(program, &args, opts);
        cx.with_gc(|gc| match res {
            Ok(spawned) => Ok(alloc_subprocess(gc, spawned)),
            Err(SubprocessSpawnError::InvalidArgument(message)) => {
                Err(SubprocessError::InvalidArgument(
                    gc.alloc_async(InvalidArgument::Owned { message }),
                ))
            }
            Err(SubprocessSpawnError::Io(message)) => {
                Err(SubprocessError::Io(gc.alloc_async(Io::Owned { message })))
            }
        })
    }
}

impl crate::bindings::sys::ReadPipe::Rust for crate::sys::ReadPipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.inner.close();
        Ok(())
    }

    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        if limit <= 0 {
            return Ok(Some(Vec::new()));
        }
        if self.inner.is_closed() {
            return Err(io_owned(format!(
                "Read pipe for '{}' is closed",
                self.inner.label
            )));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(MAX_READ_CHUNK)
            .min(MAX_READ_CHUNK);

        #[cfg(unix)]
        {
            let mut buf = vec![0u8; cap];
            match self.inner.read(&mut buf).await {
                Ok(0) => Ok(None),
                Ok(n) => {
                    buf.truncate(n);
                    Ok(Some(buf))
                }
                Err(e) => {
                    if self.inner.is_closed() {
                        Err(io_owned(format!(
                            "Read pipe for '{}' is closed",
                            self.inner.label
                        )))
                    } else {
                        Err(io_owned(format!(
                            "Failed to read from '{}': {e}",
                            self.inner.label
                        )))
                    }
                }
            }
        }
        #[cfg(not(unix))]
        {
            self.inner.read_vec(cap).await.map_err(|e| {
                if self.inner.is_closed() {
                    io_owned(format!("Read pipe for '{}' is closed", self.inner.label))
                } else {
                    io_owned(format!("Failed to read from '{}': {e}", self.inner.label))
                }
            })
        }
    }
}

impl crate::bindings::sys::WritePipe::Rust for crate::sys::WritePipe {
    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        self.inner.close();
        Ok(())
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        if self.inner.is_closed() {
            return Err(io_owned(format!(
                "Write pipe for '{}' is closed",
                self.inner.label
            )));
        }
        #[cfg(unix)]
        let res = self.inner.write(&data).await;
        #[cfg(not(unix))]
        let res = self.inner.write_owned(data).await;

        match res {
            Ok(n) => Ok(i64::try_from(n).unwrap_or(i64::MAX)),
            Err(e) => {
                if self.inner.is_closed() {
                    Err(io_owned("Write pipe closed".to_string()))
                } else {
                    Err(io_owned(format!(
                        "Failed to write to '{}': {e}",
                        self.inner.label
                    )))
                }
            }
        }
    }

    async fn _flush(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        if self.inner.is_closed() {
            return Err(io_owned(format!(
                "Write pipe for '{}' is closed",
                self.inner.label
            )));
        }
        // OS pipes are unbuffered once bytes are written to the kernel pipe buffer.
        Ok(())
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
fn kill_process_group(child: &Child, detached: bool) -> Result<(), OwnedThrow<Io::Owned>> {
    let pid = libc::pid_t::try_from(child.id())
        .map_err(|e| io_owned(format!("Invalid process ID: {e}")))?;
    let pgid = unsafe { libc::getpgid(pid) };
    // The child can change its own group, so check both how it was launched and
    // that it still leads its group. A pgid of -1 means it has already exited.
    if pgid != -1 && (!detached || pgid != pid) {
        return Err(io_owned(
            "Cannot kill process group when subprocess isn't detached".to_string(),
        ));
    }
    let r = unsafe { libc::killpg(pid, libc::SIGKILL) };
    if r == -1
        && let e = io::Error::last_os_error()
        && e.raw_os_error() != Some(libc::ESRCH)
    {
        return Err(io_owned(format!("Failed to terminate process: {e}")));
    }
    Ok(())
}

#[cfg(not(unix))]
fn kill_process_group(_child: &Child, _detached: bool) -> Result<(), OwnedThrow<Io::Owned>> {
    Err(io_owned(
        "Group kill not yet supported on this OS".to_string(),
    ))
}

impl crate::bindings::sys::_SubprocessState::Rust for crate::sys::_SubprocessState {
    async fn wait(&self, timeout_nanos: Option<BigInt>) -> Result<ProcessExit::Owned, WaitError> {
        let limit_opt = parse_wait_timeout(timeout_nanos.as_ref())
            .map_err(|message| WaitError::InvalidArgument(InvalidArgument::Owned { message }))?;

        if let Some(result) = self.inner.cached_exit() {
            return result
                .map(ProcessExit::Owned::from)
                .map_err(|message| WaitError::Io(Io::Owned { message }));
        }

        let exit = if let Some(limit) = limit_opt {
            match timeout(limit, self.inner.wait_exit()).await {
                Ok(Ok(exit)) => exit,
                Ok(Err(message)) => return Err(WaitError::Io(Io::Owned { message })),
                Err(_) => {
                    return Err(WaitError::Timeout(Timeout::Owned {
                        message: format!(
                            "Command '{}' timed out after {}ms",
                            self.inner.label,
                            limit.as_millis()
                        ),
                        duration: Some(duration_to_owned(limit)),
                        timeout_type: "timeout".to_string(),
                    }));
                }
            }
        } else {
            self.inner
                .wait_exit()
                .await
                .map_err(|message| WaitError::Io(Io::Owned { message }))?
        };
        Ok(exit.into())
    }

    async fn kill(&self, group: bool) -> Result<(), OwnedThrow<Io::Owned>> {
        if self.inner.cached_exit().is_some() {
            return Ok(());
        }
        if self.inner.closed.load(Ordering::Acquire) {
            return Err(io_owned("Subprocess handle is closed".to_string()));
        }
        let mut guard = self
            .inner
            .child
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(child) = guard.as_mut() {
            if group {
                kill_process_group(child, self.inner.detached)?;
            } else if let Err(e) = child.kill()
                && e.kind() != io::ErrorKind::InvalidInput
            {
                return Err(io_owned(format!("Failed to terminate process: {e}")));
            }
        }
        Ok(())
    }

    async fn close(&self) {
        self.inner.closed.store(true, Ordering::Release);
    }
}

#[cfg(all(test, unix))]
#[allow(
    clippy::used_underscore_items,
    clippy::items_after_statements,
    unsafe_code
)]
mod tests {
    extern crate bex2_runtime;

    use std::{
        ptr,
        sync::{
            Condvar,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use bex2_abi::{OSWorker, Runtime};
    use bex2_heap::StackMaps;
    use bex2_heap_types::Value;
    use bex2_scheduler::{BexScheduler, task_sleep_ns};

    use super::*;
    use crate::bindings::sys::{
        _SubprocessState::Rust as _, ReadPipe::Rust as _, WritePipe::Rust as _,
    };

    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    fn run_on_bex_scheduler<F, T>(workers: usize, fut: F) -> T
    where
        F: Future<Output = T> + Send + 'static,
        T: Send + 'static,
    {
        let _guard = TEST_SCHED_LOCK.lock().unwrap();
        let _ = bex2_netpoll::BexNetPoller::global();

        let done = Arc::new((Mutex::new(None::<T>), Condvar::new()));
        let done_bg = Arc::clone(&done);
        let stop_root = Arc::new(AtomicBool::new(false));
        let stop_root_bg = Arc::clone(&stop_root);

        let rt = Runtime::new(1, StackMaps::empty(), ptr::null());
        let sched = BexScheduler::with_worker_count(Arc::clone(&rt), workers);
        let mut main_worker = OSWorker::new(Arc::clone(&rt));

        let _handle = sched.spawn_native_future(async move {
            let val = fut.await;
            {
                let (lock, cv) = &*done_bg;
                *lock.lock().unwrap() = Some(val);
                cv.notify_all();
            }
            stop_root_bg.store(true, Ordering::Release);
        });

        STOP_FLAG_PTR.store(Arc::as_ptr(&stop_root) as usize, Ordering::Release);

        unsafe extern "C" fn wait_root(
            mut worker: *mut OSWorker,
            _args: *const Value,
            _argc: usize,
            out: *mut Value,
        ) -> *mut OSWorker {
            let flag = unsafe { &*(STOP_FLAG_PTR.load(Ordering::Acquire) as *const AtomicBool) };
            while !flag.load(Ordering::Acquire) {
                worker = unsafe { task_sleep_ns(worker, 2_000_000, false) };
            }
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            worker
        }

        let _ = unsafe { sched.run_rust_root_task(&mut main_worker, wait_root, ptr::null(), 0) };

        let (lock, _) = &*done;
        lock.lock()
            .unwrap()
            .take()
            .expect("future completed before root exited")
    }

    fn default_opts() -> ProcessOptionsOwned {
        ProcessOptionsOwned {
            cwd: None,
            env: None,
            inherit_env: true,
            timeout: None,
            input: None,
            stdin: "inherit".to_string(),
            stdout: "pipe".to_string(),
            stderr: "pipe".to_string(),
            detached: false,
            forward_signals: false,
        }
    }

    #[test]
    fn run_command_captures_stdout_and_stdin() {
        run_on_bex_scheduler(2, async {
            let mut opts = default_opts();
            opts.input = Some(b"hello process".to_vec());
            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "more".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("cat".to_string(), Vec::new());

            let out = run_command_async(prog, args, opts).await;
            let Ok(out) = out else {
                panic!("run_command_async failed");
            };
            assert_eq!(out.exit_code, 0);
            assert_eq!(out.signal, None);
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hello process");
        });
    }

    #[test]
    fn subprocess_pipes_wait_and_kill() {
        run_on_bex_scheduler(2, async {
            let mut opts = default_opts();
            opts.stdin = "pipe".to_string();
            opts.stdout = "pipe".to_string();
            opts.stderr = "pipe".to_string();

            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "more".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("cat".to_string(), Vec::new());

            let Ok(child) = spawn_subprocess_native(prog, &args, opts) else {
                panic!("spawn_subprocess_native failed");
            };
            assert!(child.pid > 0);
            let stdin = child.stdin.expect("stdin piped");
            let stdout = child.stdout.expect("stdout piped");

            stdin
                ._write_some(b"pipe roundtrip\n".to_vec())
                .await
                .unwrap();
            stdin._flush().await.unwrap();
            stdin.close().await.unwrap();

            let mut collected = Vec::new();
            while let Some(chunk) = stdout._read(1024).await.unwrap() {
                collected.extend_from_slice(&chunk);
            }
            assert_eq!(String::from_utf8_lossy(&collected).trim(), "pipe roundtrip");
            stdout.close().await.unwrap();

            let exit = child.state.wait(None).await.unwrap();
            assert_eq!(exit.exit_code, 0);
            assert_eq!(exit.signal, None);

            // Repeated wait returns cached status immediately.
            let exit2 = child.state.wait(None).await.unwrap();
            assert_eq!(exit2.exit_code, 0);

            child.state.close().await;
        });
    }

    #[test]
    fn subprocess_wait_timeout_and_kill() {
        run_on_bex_scheduler(2, async {
            let opts = default_opts();
            #[cfg(windows)]
            let (prog, args) = (
                "cmd".to_string(),
                vec!["/C".to_string(), "ping -n 10 127.0.0.1 > nul".to_string()],
            );
            #[cfg(not(windows))]
            let (prog, args) = ("sleep".to_string(), vec!["10".to_string()]);

            let Ok(child) = spawn_subprocess_native(prog, &args, opts) else {
                panic!("spawn sleep failed");
            };

            let short = BigInt(20_000_000_i64.to_le_bytes().to_vec());
            let err = child.state.wait(Some(short)).await.unwrap_err();
            assert!(matches!(err, WaitError::Timeout(_)));

            let neg = BigInt((-1_i64).to_le_bytes().to_vec());
            let bad = child.state.wait(Some(neg)).await.unwrap_err();
            assert!(matches!(bad, WaitError::InvalidArgument(_)));

            child.state.kill(false).await.unwrap();
            let exit = child.state.wait(None).await.unwrap();
            assert_ne!(exit.exit_code, 0);
        });
    }

    #[test]
    fn kill_group_requires_detached() {
        run_on_bex_scheduler(2, async {
            let opts = default_opts();
            let Ok(child) = spawn_subprocess_native("sleep".to_string(), &["10".to_string()], opts)
            else {
                panic!("spawn sleep failed");
            };
            assert!(child.state.kill(true).await.is_err());
            child.state.kill(false).await.unwrap();
        });
    }

    #[test]
    fn kill_group_rejects_non_detached_group_leader() {
        use std::os::unix::process::CommandExt as _;

        // Stands in for a non-detached child that later made itself a group leader.
        let mut child = Command::new("sleep")
            .arg("10")
            .process_group(0)
            .spawn()
            .unwrap();
        let result = kill_process_group(&child, false);
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(result.is_err());
    }

    #[test]
    fn kill_group_terminates_grandchildren() {
        run_on_bex_scheduler(2, async {
            let mut opts = default_opts();
            opts.detached = true;
            let args = ["-c".to_string(), "sleep 30 & echo ready; wait".to_string()];
            let Ok(child) = spawn_subprocess_native("sh".to_string(), &args, opts) else {
                panic!("spawn sh failed");
            };
            let stdout = child.stdout.expect("stdout piped");

            // Wait until the grandchild has started.
            let ready = stdout._read(1024).await.unwrap().expect("ready line");
            assert_eq!(String::from_utf8_lossy(&ready).trim(), "ready");

            let start = std::time::Instant::now();
            child.state.kill(true).await.unwrap();
            // The grandchild holds this pipe open, so it only ends once both are dead.
            assert!(stdout._read(1024).await.unwrap().is_none());
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "grandchild survived"
            );
        });
    }
}
