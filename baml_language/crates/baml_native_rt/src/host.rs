//! Host services for native functions: clocks, randomness, console output,
//! environment lookup, thin host-delegated filesystem (`fs_op` / `fs_cancel` /
//! `fs_close_handle`), and asynchronous host operations (pull-based HTTP,
//! timers, WebSocket connections).
//!
//! On `wasm32`:
//! - Every function wraps a thin import from the `baml_host` wasm module.
//! - Asynchronous operations complete through the exported `baml_wasm_complete`.
//! - Process-wide `OpTable` / foreign handler state is coordinated through
//!   `bex2_runtime`'s `baml_rt_host_ops_get_or_init` C-ABI slot so multiple
//!   staticlibs (`libbex2_wasm_runtime.a`, `libstd_*.a`, `libbaml_native_umbrella.a`)
//!   linked via `wasm-ld` share **one** op table.
//! - There is NO in-wasm VFS: `std_fs` / `std_glob` / `std_archive` call
//!   `fs_op` which delegates to `node:fs` in Node or an optional JS provider
//!   in browsers (returning `None` -> `HostUnavailable("filesystem")` when
//!   unavailable).
//!
//! On non-wasm targets the same API delegates to an in-process [`Host`]
//! (used for unit tests exercising the exact wasm host protocol).

use std::{
    collections::{BTreeMap, VecDeque},
    future::Future,
    pin::Pin,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};

/// Identifier of an asynchronous host operation.
pub type OpId = u32;

/// Operation ids at or above this value belong to the runtime, not to this
/// module; their completions go to the handler installed with
/// [`set_foreign_completion_handler`].
pub const FOREIGN_OP_BASE: OpId = 0x8000_0000;

/// Standard output, for [`write()`].
pub const FD_STDOUT: u32 = 1;
/// Standard error, for [`write()`].
pub const FD_STDERR: u32 = 2;

/// Kind of a completion message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Status {
    /// A non-final data message (e.g. HTTP response head or body chunk).
    Data = 0,
    /// The operation finished successfully. The payload, if any, is final data.
    End = 1,
    /// The operation failed. The payload is a UTF-8 error message (or structured error bytes for FS).
    Error = 2,
    /// The operation hit a time limit. The payload names the limit.
    Timeout = 3,
}

impl Status {
    /// Decodes a raw status code; `None` for an unknown code.
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match raw {
            0 => Some(Self::Data),
            1 => Some(Self::End),
            2 => Some(Self::Error),
            3 => Some(Self::Timeout),
            _ => None,
        }
    }

    /// Whether no message follows this one.
    pub const fn is_final(self) -> bool {
        !matches!(self, Self::Data)
    }
}

/// One completion message delivered by the host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub status: Status,
    pub data: Vec<u8>,
}

impl Message {
    /// The payload as text, replacing invalid UTF-8.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.data).into_owned()
    }
}

struct OpSlot {
    queue: VecDeque<Message>,
    /// The final message has been delivered (it may still be queued).
    finished: bool,
    /// Every waiter since the last message.
    wakers: Vec<Waker>,
}

type ForeignHandler = fn(OpId, u32, &[u8]);

struct HostState {
    ops: Mutex<OpTable>,
    foreign_handler: Mutex<Option<ForeignHandler>>,
}

struct OpTable {
    next: OpId,
    ops: BTreeMap<OpId, OpSlot>,
}

impl HostState {
    fn new() -> Self {
        Self {
            ops: Mutex::new(OpTable {
                next: 1,
                ops: BTreeMap::new(),
            }),
            foreign_handler: Mutex::new(None),
        }
    }
}

fn host_state() -> &'static HostState {
    imp::host_state()
}

/// Installs the handler for completions whose id is at or above [`FOREIGN_OP_BASE`].
pub fn set_foreign_completion_handler(handler: ForeignHandler) {
    *host_state()
        .foreign_handler
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(handler);
}

fn ops() -> std::sync::MutexGuard<'static, OpTable> {
    host_state()
        .ops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

/// Delivers a completion message for `op`. Returns `false` if the message was
/// discarded (unknown or already finished op).
pub fn complete(op: OpId, status: u32, data: Vec<u8>) -> bool {
    if op >= FOREIGN_OP_BASE {
        let handler = *host_state()
            .foreign_handler
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        return match handler {
            Some(handler) => {
                handler(op, status, &data);
                true
            }
            None => false,
        };
    }
    let message = match Status::from_raw(status) {
        Some(status) => Message { status, data },
        None => Message {
            status: Status::Error,
            data: format!("host sent unknown completion status {status}").into_bytes(),
        },
    };
    let wakers = {
        let mut table = ops();
        let Some(slot) = table.ops.get_mut(&op) else {
            return false;
        };
        if slot.finished {
            return false;
        }
        slot.finished = message.status.is_final();
        slot.queue.push_back(message);
        std::mem::take(&mut slot.wakers)
    };
    for waker in wakers {
        waker.wake();
    }
    true
}

/// Number of live operations. Exposed for tests and diagnostics.
pub fn live_op_count() -> usize {
    ops().ops.len()
}

/// Handle to a started host operation. Yields the operation's messages in
/// order; dropping it before the final message aborts the operation and wakes
/// any waiting tasks.
#[derive(Debug)]
pub struct HostOp {
    id: OpId,
    abort: fn(OpId),
    /// The final message has been returned to the caller.
    drained: bool,
}

impl HostOp {
    fn register(abort: fn(OpId)) -> Self {
        let mut table = ops();
        let mut id = table.next;
        loop {
            if id == 0 || id >= FOREIGN_OP_BASE {
                id = 1;
            }
            if !table.ops.contains_key(&id) {
                break;
            }
            id += 1;
        }
        table.next = id + 1;
        table.ops.insert(
            id,
            OpSlot {
                queue: VecDeque::new(),
                finished: false,
                wakers: Vec::new(),
            },
        );
        Self {
            id,
            abort,
            drained: false,
        }
    }

    /// The operation id passed to the host.
    pub const fn id(&self) -> OpId {
        self.id
    }

    /// Forgets an operation the host never started, without calling its abort function.
    fn discard(self) {
        if let Some(slot) = ops().ops.get_mut(&self.id) {
            slot.finished = true;
        }
    }

    /// Polls for the next message. Returns `Ready(None)` once the final message
    /// has been returned or the operation was dropped/aborted.
    pub fn poll_message(&mut self, cx: &mut Context<'_>) -> Poll<Option<Message>> {
        if self.drained {
            return Poll::Ready(None);
        }
        let mut table = ops();
        let Some(slot) = table.ops.get_mut(&self.id) else {
            self.drained = true;
            return Poll::Ready(None);
        };
        if let Some(message) = slot.queue.pop_front() {
            if message.status.is_final() {
                self.drained = true;
            }
            return Poll::Ready(Some(message));
        }
        if !slot.wakers.iter().any(|w| w.will_wake(cx.waker())) {
            slot.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }

    /// Waits for the next message; `None` after the final one.
    pub fn next_message(&mut self) -> NextMessage<'_> {
        NextMessage { op: self }
    }
}

impl Drop for HostOp {
    fn drop(&mut self) {
        let removed = ops().ops.remove(&self.id);
        if let Some(mut slot) = removed {
            let wakers = std::mem::take(&mut slot.wakers);
            let should_abort = !slot.finished;
            drop(slot);
            if should_abort {
                (self.abort)(self.id);
            }
            // Wake any shared readers (e.g. concurrent `SseStream` waiters) so
            // they observe closure instead of hanging forever.
            for waker in wakers {
                waker.wake();
            }
        }
    }
}

/// Future returned by [`HostOp::next_message`].
#[derive(Debug)]
pub struct NextMessage<'a> {
    op: &'a mut HostOp,
}

impl Future for NextMessage<'_> {
    type Output = Option<Message>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.op.poll_message(cx)
    }
}

/// Future that completes after a host timer fires. See [`sleep`].
#[derive(Debug)]
pub struct Sleep {
    op: HostOp,
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        match self.op.poll_message(cx) {
            Poll::Ready(_) => Poll::Ready(()),
            Poll::Pending => Poll::Pending,
        }
    }
}

// ── Public host functions ────────────────────────────────────────────────────

/// Monotonic clock in nanoseconds. Only differences are meaningful.
pub fn now_ns() -> i64 {
    imp::now_ns()
}

/// Wall-clock time in nanoseconds since the Unix epoch.
pub fn wall_time_ns() -> i64 {
    imp::wall_time_ns()
}

/// Fills `buf` with cryptographically secure random bytes.
pub fn random_fill(buf: &mut [u8]) {
    if !buf.is_empty() {
        imp::random_fill(buf);
    }
}

/// Writes `bytes` to standard output ([`FD_STDOUT`]) or standard error ([`FD_STDERR`]).
pub fn write(fd: u32, bytes: &[u8]) {
    imp::write(fd, bytes);
}

/// Largest environment variable value, in bytes, that [`env_get`] accepts.
pub const MAX_ENV_VALUE_LEN: usize = 1 << 20;

/// Looks up an environment variable in the host configuration.
pub fn env_get(key: &str) -> std::io::Result<Option<Vec<u8>>> {
    imp::env_get(key)
}

/// Starts an HTTP request. First [`Status::Data`] message is the response head;
/// subsequent body chunks are delivered on demand via [`http_pull`].
pub fn http_start(request: &[u8]) -> HostOp {
    let op = HostOp::register(imp::http_abort);
    imp::http_start(op.id(), request);
    op
}

/// Grants `credits` chunk-delivery credits to an active pull-based HTTP response
/// stream (pass `1` for SSE / streaming reads, or `u32::MAX` to stream to completion).
pub fn http_pull(op: OpId, credits: u32) {
    imp::http_pull(op, credits);
}

/// Completes after `delay` using a host timer (`setTimeout` on wasm).
pub fn sleep(delay: Duration) -> Sleep {
    let op = HostOp::register(imp::timer_cancel);
    imp::timer_start(op.id(), delay);
    Sleep { op }
}

/// Handle of a WebSocket the host opened (see [`ws_open`]). Never 0.
pub type WsSocket = u32;

/// Starts opening a WebSocket. Returns `None` if the host has no WebSocket client.
pub fn ws_open(request: &[u8]) -> Option<HostOp> {
    let op = HostOp::register(imp::ws_cancel);
    if imp::ws_open(op.id(), request) {
        Some(op)
    } else {
        op.discard();
        None
    }
}

/// Asks for the next event of `socket`.
pub fn ws_recv(socket: WsSocket) -> HostOp {
    let op = HostOp::register(imp::ws_cancel);
    imp::ws_recv(op.id(), socket);
    op
}

/// Queues a text (`binary == false`) or binary message on `socket`.
pub fn ws_send(socket: WsSocket, binary: bool, data: &[u8]) -> bool {
    imp::ws_send(socket, binary, data)
}

/// Starts the closing handshake of `socket` with `code` and `reason`.
pub fn ws_close(socket: WsSocket, code: u16, reason: &str) {
    imp::ws_close(socket, code, reason);
}

/// Releases `socket` when the program drops it.
pub fn ws_release(socket: WsSocket) {
    imp::ws_release(socket);
}

// ── Thin Host-Delegated Filesystem Protocol (No In-Wasm VFS) ────────────────

/// Filesystem operation codes for [`fs_op`].
pub mod fs_proto {
    pub const READ_FILE: u32 = 1;
    pub const WRITE_FILE: u32 = 2;
    pub const STAT: u32 = 3;
    pub const READ_DIR: u32 = 4;
    pub const MKDIR: u32 = 5;
    pub const REMOVE: u32 = 6;
    pub const RENAME: u32 = 7;
    pub const COPY: u32 = 8;
    pub const EXISTS: u32 = 9;
    pub const CANONICALIZE: u32 = 10;
    pub const CWD: u32 = 11;
    pub const MAKE_TEMP_DIR: u32 = 12;
    pub const OPEN: u32 = 13;
    pub const FILE_READ: u32 = 14;
    pub const FILE_WRITE: u32 = 15;
    pub const FILE_SEEK: u32 = 16;
    pub const FILE_FLUSH: u32 = 17;
    pub const CHMOD: u32 = 18;
    pub const SYMLINK: u32 = 19;
    pub const WRITE_ATOMIC: u32 = 20;
    pub const LOCK: u32 = 21;
    pub const FILE_CLOSE: u32 = 22;

    /// Flags for [`REMOVE`].
    pub const REMOVE_FILE: u8 = 0;
    pub const REMOVE_DIR: u8 = 1;
    pub const REMOVE_DIR_ALL: u8 = 2;

    /// Open flags bitmask for [`OPEN`].
    pub const OPEN_READ: u32 = 1 << 0;
    pub const OPEN_WRITE: u32 = 1 << 1;
    pub const OPEN_CREATE: u32 = 1 << 2;
    pub const OPEN_TRUNCATE: u32 = 1 << 3;
    pub const OPEN_APPEND: u32 = 1 << 4;
    /// Exclusive creation (`O_CREAT | O_EXCL`, plus `O_NOFOLLOW` where supported):
    /// fails with `ERR_ALREADY_EXISTS` if the target path already exists or is a symlink.
    pub const OPEN_CREATE_NEW: u32 = 1 << 5;

    /// Seek origin for [`FILE_SEEK`].
    pub const SEEK_START: u8 = 0;
    pub const SEEK_CURRENT: u8 = 1;
    pub const SEEK_END: u8 = 2;

    /// Structured error codes prefixed as byte 0 of `Status::Error` payload.
    pub const ERR_OTHER: u8 = 0;
    pub const ERR_NOT_FOUND: u8 = 1;
    pub const ERR_PERMISSION_DENIED: u8 = 2;
    pub const ERR_ALREADY_EXISTS: u8 = 3;
    pub const ERR_IS_A_DIRECTORY: u8 = 4;
    pub const ERR_NOT_A_DIRECTORY: u8 = 5;
    pub const ERR_INVALID_PATH: u8 = 6;
    pub const ERR_UNSUPPORTED: u8 = 7;

    /// Entry kinds returned by [`STAT`] and [`READ_DIR`].
    pub const KIND_FILE: u8 = 0;
    pub const KIND_DIR: u8 = 1;
    pub const KIND_SYMLINK: u8 = 2;
    pub const KIND_OTHER: u8 = 3;

    /// Appends a length-prefixed UTF-8 string to `buf`.
    pub fn push_str(buf: &mut Vec<u8>, s: &str) {
        let len = u32::try_from(s.len()).unwrap_or(u32::MAX);
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(&s.as_bytes()[..len as usize]);
    }

    /// Appends a length-prefixed byte slice to `buf`.
    pub fn push_bytes(buf: &mut Vec<u8>, b: &[u8]) {
        let len = u32::try_from(b.len()).unwrap_or(u32::MAX);
        buf.extend_from_slice(&len.to_le_bytes());
        buf.extend_from_slice(&b[..len as usize]);
    }

    /// Reads a little-endian `u32` from `cur`, advancing it.
    pub fn read_u32(cur: &mut &[u8]) -> Option<u32> {
        let (head, rest) = cur.split_at_checked(4)?;
        *cur = rest;
        Some(u32::from_le_bytes([head[0], head[1], head[2], head[3]]))
    }

    /// Reads a little-endian `u64` from `cur`, advancing it.
    pub fn read_u64(cur: &mut &[u8]) -> Option<u64> {
        let (head, rest) = cur.split_at_checked(8)?;
        *cur = rest;
        Some(u64::from_le_bytes([
            head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7],
        ]))
    }

    /// Reads a little-endian `i64` from `cur`, advancing it.
    pub fn read_i64(cur: &mut &[u8]) -> Option<i64> {
        read_u64(cur).map(u64::cast_signed)
    }

    /// Reads a single `u8` from `cur`, advancing it.
    pub fn read_u8(cur: &mut &[u8]) -> Option<u8> {
        let (&b, rest) = cur.split_first()?;
        *cur = rest;
        Some(b)
    }

    /// Reads a length-prefixed UTF-8 string from `cur`, advancing it.
    pub fn read_str(cur: &mut &[u8]) -> Option<String> {
        let len = read_u32(cur)? as usize;
        let (bytes, rest) = cur.split_at_checked(len)?;
        *cur = rest;
        Some(String::from_utf8_lossy(bytes).into_owned())
    }

    /// Decodes a `(code, message)` pair from an FS `Status::Error` payload.
    pub fn decode_error(data: &[u8]) -> (u8, String) {
        if let Some((&code, rest)) = data.split_first() {
            (code, String::from_utf8_lossy(rest).into_owned())
        } else {
            (ERR_OTHER, "filesystem error".to_owned())
        }
    }
}

/// Handle of an open file managed by the host filesystem provider. Never 0.
pub type FsHandle = u32;

/// Starts a host-delegated filesystem operation `kind` with binary payload `request`.
///
/// Returns `None` if the host has no filesystem provider (e.g. default browser
/// sandbox without a JS `fs` provider), so callers raise `HostUnavailable("filesystem")`.
pub fn fs_op(kind: u32, request: &[u8]) -> Option<HostOp> {
    let op = HostOp::register(imp::fs_cancel);
    if imp::fs_op(op.id(), kind, request) {
        Some(op)
    } else {
        op.discard();
        None
    }
}

/// Releases an open host file handle on `Drop`.
pub fn fs_close_handle(handle: FsHandle) {
    imp::fs_close_handle(handle);
}

// ── wasm32: imports from the `baml_host` module ─────────────────────────────

#[cfg(target_family = "wasm")]
mod imp {
    use std::{ffi::c_void, time::Duration};

    use super::{FsHandle, HostState, MAX_ENV_VALUE_LEN, OpId};

    const ENV_GET_ATTEMPTS: usize = 4;
    const WS_SEND_TEXT: u32 = 1;
    const WS_SEND_BINARY: u32 = 2;

    pub(super) fn host_state() -> &'static HostState {
        unsafe extern "C" {
            fn baml_rt_host_ops_get_or_init(
                init_fn: unsafe extern "C" fn() -> *mut c_void,
            ) -> *mut c_void;
        }

        unsafe extern "C" fn init_global() -> *mut c_void {
            Box::into_raw(Box::new(HostState::new())).cast::<c_void>()
        }

        // SAFETY: `init_global` leaks a `'static` `HostState` shared across all archives.
        let raw = unsafe { baml_rt_host_ops_get_or_init(init_global) };
        // SAFETY: Always initialized before returning.
        unsafe { &*raw.cast::<HostState>() }
    }

    fn read_host_env(
        key: &str,
        mut call: impl FnMut(&mut [u8]) -> i32,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let mut buf: Vec<u8> = vec![0; 256];
        for _ in 0..ENV_GET_ATTEMPTS {
            let Ok(len) = usize::try_from(call(&mut buf)) else {
                return Ok(None);
            };
            if len <= buf.len() {
                buf.truncate(len);
                return Ok(Some(buf));
            }
            if len > MAX_ENV_VALUE_LEN {
                return Err(std::io::Error::other(format!(
                    "environment variable '{key}' is longer than {MAX_ENV_VALUE_LEN} bytes"
                )));
            }
            buf.resize(len, 0);
        }
        Err(std::io::Error::other(format!(
            "environment variable '{key}' changed length on every read"
        )))
    }

    #[link(wasm_import_module = "baml_host")]
    unsafe extern "C" {
        #[link_name = "now_ns"]
        fn host_now_ns() -> i64;
        #[link_name = "wall_time_ns"]
        fn host_wall_time_ns() -> i64;
        #[link_name = "random_fill"]
        fn host_random_fill(ptr: *mut u8, len: usize);
        #[link_name = "write"]
        fn host_write(fd: u32, ptr: *const u8, len: usize);
        #[link_name = "env_get"]
        fn host_env_get(
            key_ptr: *const u8,
            key_len: usize,
            out_ptr: *mut u8,
            out_cap: usize,
        ) -> i32;
        #[link_name = "http_start"]
        fn host_http_start(op: u32, req_ptr: *const u8, req_len: usize);
        #[link_name = "http_pull"]
        fn host_http_pull(op: u32, credits: u32);
        #[link_name = "http_abort"]
        fn host_http_abort(op: u32);
        #[link_name = "timer_start"]
        fn host_timer_start(op: u32, delay_ms: f64);
        #[link_name = "timer_cancel"]
        fn host_timer_cancel(op: u32);
        #[link_name = "ws_open"]
        fn host_ws_open(op: u32, req_ptr: *const u8, req_len: usize) -> i32;
        #[link_name = "ws_cancel"]
        fn host_ws_cancel(op: u32);
        #[link_name = "ws_recv"]
        fn host_ws_recv(op: u32, socket: u32);
        #[link_name = "ws_send"]
        fn host_ws_send(socket: u32, kind: u32, ptr: *const u8, len: usize) -> i32;
        #[link_name = "ws_close"]
        fn host_ws_close(socket: u32, code: u32, reason_ptr: *const u8, reason_len: usize);
        #[link_name = "ws_release"]
        fn host_ws_release(socket: u32);
        #[link_name = "fs_op"]
        fn host_fs_op(op: u32, kind: u32, req_ptr: *const u8, req_len: usize) -> i32;
        #[link_name = "fs_cancel"]
        fn host_fs_cancel(op: u32);
        #[link_name = "fs_close_handle"]
        fn host_fs_close_handle(handle: u32);
    }

    pub(super) fn now_ns() -> i64 {
        unsafe { host_now_ns() }
    }

    pub(super) fn wall_time_ns() -> i64 {
        unsafe { host_wall_time_ns() }
    }

    pub(super) fn random_fill(buf: &mut [u8]) {
        unsafe { host_random_fill(buf.as_mut_ptr(), buf.len()) }
    }

    pub(super) fn write(fd: u32, bytes: &[u8]) {
        unsafe { host_write(fd, bytes.as_ptr(), bytes.len()) }
    }

    pub(super) fn env_get(key: &str) -> std::io::Result<Option<Vec<u8>>> {
        read_host_env(key, |buf| unsafe {
            host_env_get(key.as_ptr(), key.len(), buf.as_mut_ptr(), buf.len())
        })
    }

    pub(super) fn http_start(op: OpId, request: &[u8]) {
        unsafe { host_http_start(op, request.as_ptr(), request.len()) }
    }

    pub(super) fn http_pull(op: OpId, credits: u32) {
        unsafe { host_http_pull(op, credits) }
    }

    pub(super) fn http_abort(op: OpId) {
        unsafe { host_http_abort(op) }
    }

    pub(super) fn timer_start(op: OpId, delay: Duration) {
        unsafe { host_timer_start(op, delay.as_secs_f64() * 1000.0) }
    }

    pub(super) fn timer_cancel(op: OpId) {
        unsafe { host_timer_cancel(op) }
    }

    pub(super) fn ws_open(op: OpId, request: &[u8]) -> bool {
        unsafe { host_ws_open(op, request.as_ptr(), request.len()) == 0 }
    }

    pub(super) fn ws_cancel(op: OpId) {
        unsafe { host_ws_cancel(op) }
    }

    pub(super) fn ws_recv(op: OpId, socket: u32) {
        unsafe { host_ws_recv(op, socket) }
    }

    pub(super) fn ws_send(socket: u32, binary: bool, data: &[u8]) -> bool {
        let kind = if binary { WS_SEND_BINARY } else { WS_SEND_TEXT };
        unsafe { host_ws_send(socket, kind, data.as_ptr(), data.len()) == 0 }
    }

    pub(super) fn ws_close(socket: u32, code: u16, reason: &str) {
        unsafe { host_ws_close(socket, u32::from(code), reason.as_ptr(), reason.len()) }
    }

    pub(super) fn ws_release(socket: u32) {
        unsafe { host_ws_release(socket) }
    }

    pub(super) fn fs_op(op: OpId, kind: u32, request: &[u8]) -> bool {
        unsafe { host_fs_op(op, kind, request.as_ptr(), request.len()) == 0 }
    }

    pub(super) fn fs_cancel(op: OpId) {
        unsafe { host_fs_cancel(op) }
    }

    pub(super) fn fs_close_handle(handle: FsHandle) {
        unsafe { host_fs_close_handle(handle) }
    }
}

// ── Other targets: an in-process host for tests ──────────────────────────────

#[cfg(not(target_family = "wasm"))]
pub use imp::{Host, OsHost, set_host};

#[cfg(not(target_family = "wasm"))]
mod imp {
    use std::{
        hash::{BuildHasher as _, Hasher as _},
        io::Write as _,
        sync::{
            Arc, OnceLock, PoisonError, RwLock,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use super::{FsHandle, HostState, OpId, Status, complete};

    pub(super) fn host_state() -> &'static HostState {
        static STATE: OnceLock<HostState> = OnceLock::new();
        STATE.get_or_init(HostState::new)
    }

    /// In-process host used on non-wasm targets (mainly unit tests of wasm host protocols).
    pub trait Host: Send + Sync + 'static {
        fn now_ns(&self) -> i64 {
            os_now_ns()
        }

        fn wall_time_ns(&self) -> i64 {
            os_wall_time_ns()
        }

        fn random_fill(&self, buf: &mut [u8]) {
            os_random_fill(buf);
        }

        fn write(&self, fd: u32, bytes: &[u8]) {
            os_write(fd, bytes);
        }

        fn env_get(&self, key: &str) -> Option<Vec<u8>> {
            os_env_get(key)
        }

        fn http_start(&self, op: OpId, request: &[u8]) {
            let _ = request;
            complete(
                op,
                Status::Error as u32,
                b"no HTTP host is installed".to_vec(),
            );
        }

        fn http_pull(&self, op: OpId, credits: u32) {
            let _ = (op, credits);
        }

        fn http_abort(&self, op: OpId) {
            let _ = op;
        }

        fn timer_start(&self, op: OpId, delay: Duration) {
            os_timer_start(op, delay);
        }

        fn timer_cancel(&self, op: OpId) {
            let _ = op;
        }

        fn ws_open(&self, op: OpId, request: &[u8]) -> bool {
            let _ = (op, request);
            false
        }

        fn ws_cancel(&self, op: OpId) {
            let _ = op;
        }

        fn ws_recv(&self, op: OpId, socket: u32) {
            let _ = socket;
            complete(
                op,
                Status::Error as u32,
                b"no WebSocket host is installed".to_vec(),
            );
        }

        fn ws_send(&self, socket: u32, binary: bool, data: &[u8]) -> bool {
            let _ = (socket, binary, data);
            false
        }

        fn ws_close(&self, socket: u32, code: u16, reason: &str) {
            let _ = (socket, code, reason);
        }

        fn ws_release(&self, socket: u32) {
            let _ = socket;
        }

        fn fs_op(&self, op: OpId, kind: u32, request: &[u8]) -> bool {
            let _ = (op, kind, request);
            false
        }

        fn fs_cancel(&self, op: OpId) {
            let _ = op;
        }

        fn fs_close_handle(&self, handle: FsHandle) {
            let _ = handle;
        }
    }

    /// Installs the in-process host used by this module on non-wasm targets.
    ///
    /// # Panics
    /// Panics if host operations are still live on the previous host.
    pub fn set_host(host: Arc<dyn Host>) {
        let active = super::ops().ops.len();
        assert!(
            active == 0,
            "cannot replace host while {active} host operation(s) are still active"
        );
        *HOST.write().unwrap_or_else(PoisonError::into_inner) = Some(host);
    }

    /// The host that uses the operating system for everything.
    #[derive(Debug, Default)]
    pub struct OsHost;

    impl Host for OsHost {}

    pub(super) static HOST: RwLock<Option<Arc<dyn Host>>> = RwLock::new(None);

    pub(super) fn host() -> Arc<dyn Host> {
        let installed = HOST.read().unwrap_or_else(PoisonError::into_inner).clone();
        installed.unwrap_or_else(|| Arc::new(OsHost))
    }

    pub(super) fn os_now_ns() -> i64 {
        static START: OnceLock<Instant> = OnceLock::new();
        let start = *START.get_or_init(Instant::now);
        i64::try_from(start.elapsed().as_nanos()).unwrap_or(i64::MAX)
    }

    pub(super) fn os_wall_time_ns() -> i64 {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => i64::try_from(d.as_nanos()).unwrap_or(i64::MAX),
            Err(e) => i64::try_from(e.duration().as_nanos()).map_or(i64::MIN, |n| -n),
        }
    }

    pub(super) fn os_random_fill(buf: &mut [u8]) {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let state = std::collections::hash_map::RandomState::new();
        for chunk in buf.chunks_mut(8) {
            let mut hasher = state.build_hasher();
            hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
            hasher.write_i64(os_now_ns());
            let bytes = hasher.finish().to_le_bytes();
            chunk.copy_from_slice(&bytes[..chunk.len()]);
        }
    }

    pub(super) fn os_write(fd: u32, bytes: &[u8]) {
        if fd == super::FD_STDERR {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(bytes);
            let _ = err.flush();
        } else {
            let mut out = std::io::stdout().lock();
            let _ = out.write_all(bytes);
            let _ = out.flush();
        }
    }

    pub(super) fn os_env_get(key: &str) -> Option<Vec<u8>> {
        if key.is_empty() || key.contains(['=', '\0']) {
            return None;
        }
        std::env::var_os(key).map(std::ffi::OsString::into_encoded_bytes)
    }

    pub(super) fn os_timer_start(op: OpId, delay: Duration) {
        let spawned = std::thread::Builder::new()
            .name("baml-host-timer".to_owned())
            .spawn(move || {
                std::thread::sleep(delay);
                complete(op, Status::End as u32, Vec::new());
            });
        if spawned.is_err() {
            // Do not report immediate completion on thread-spawn failure: still
            // wait out the requested delay before delivering timer completion.
            std::thread::sleep(delay);
            complete(op, Status::End as u32, Vec::new());
        }
    }
    pub(super) fn now_ns() -> i64 {
        host().now_ns()
    }

    pub(super) fn wall_time_ns() -> i64 {
        host().wall_time_ns()
    }

    pub(super) fn random_fill(buf: &mut [u8]) {
        host().random_fill(buf);
    }

    pub(super) fn write(fd: u32, bytes: &[u8]) {
        host().write(fd, bytes);
    }

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn env_get(key: &str) -> std::io::Result<Option<Vec<u8>>> {
        Ok(host().env_get(key))
    }

    pub(super) fn http_start(op: OpId, request: &[u8]) {
        host().http_start(op, request);
    }

    pub(super) fn http_pull(op: OpId, credits: u32) {
        host().http_pull(op, credits);
    }

    pub(super) fn http_abort(op: OpId) {
        host().http_abort(op);
    }

    pub(super) fn timer_start(op: OpId, delay: Duration) {
        host().timer_start(op, delay);
    }

    pub(super) fn timer_cancel(op: OpId) {
        host().timer_cancel(op);
    }

    pub(super) fn ws_open(op: OpId, request: &[u8]) -> bool {
        host().ws_open(op, request)
    }

    pub(super) fn ws_cancel(op: OpId) {
        host().ws_cancel(op);
    }

    pub(super) fn ws_recv(op: OpId, socket: u32) {
        host().ws_recv(op, socket);
    }

    pub(super) fn ws_send(socket: u32, binary: bool, data: &[u8]) -> bool {
        host().ws_send(socket, binary, data)
    }

    pub(super) fn ws_close(socket: u32, code: u16, reason: &str) {
        host().ws_close(socket, code, reason);
    }

    pub(super) fn ws_release(socket: u32) {
        host().ws_release(socket);
    }

    pub(super) fn fs_op(op: OpId, kind: u32, request: &[u8]) -> bool {
        host().fs_op(op, kind, request)
    }

    pub(super) fn fs_cancel(op: OpId) {
        host().fs_cancel(op);
    }

    pub(super) fn fs_close_handle(handle: FsHandle) {
        host().fs_close_handle(handle);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };

    use super::*;

    struct WakerFlag(Arc<AtomicUsize>);
    impl std::task::Wake for WakerFlag {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn host_op_drop_wakes_registered_wakers_and_aborts() {
        static ABORTED: AtomicBool = AtomicBool::new(false);
        fn on_abort(_: OpId) {
            ABORTED.store(true, Ordering::SeqCst);
        }
        let mut op = HostOp::register(on_abort);
        let wakes = Arc::new(AtomicUsize::new(0));
        let waker = Waker::from(Arc::new(WakerFlag(Arc::clone(&wakes))));
        let mut cx = Context::from_waker(&waker);
        assert!(op.poll_message(&mut cx).is_pending());
        drop(op);
        assert!(ABORTED.load(Ordering::SeqCst));
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
    }
}
