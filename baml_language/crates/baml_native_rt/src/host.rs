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
    ffi::c_void,
    future::Future,
    pin::Pin,
    sync::{Mutex, PoisonError},
    task::{Context, Poll, Waker},
    time::Duration,
};
#[cfg(not(target_family = "wasm"))]
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, RwLock},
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

#[cfg(not(target_family = "wasm"))]
type EnvOverrides = HashMap<String, Vec<u8>>;

struct HostState {
    ops: Mutex<OpTable>,
    foreign_handler: Mutex<Option<ForeignHandler>>,
    #[cfg(not(target_family = "wasm"))]
    host: RwLock<Option<Arc<dyn imp::Host>>>,
    #[cfg(not(target_family = "wasm"))]
    env_overrides: RwLock<Option<Arc<EnvOverrides>>>,
    #[cfg(not(target_family = "wasm"))]
    op_hosts: Mutex<HashMap<OpId, Arc<dyn imp::Host>>>,
    #[cfg(not(target_family = "wasm"))]
    ws_hosts: Mutex<HashMap<u32, Arc<dyn imp::Host>>>,
    #[cfg(not(target_family = "wasm"))]
    fs_hosts: Mutex<HashMap<FsHandle, Arc<dyn imp::Host>>>,
    #[cfg(not(target_family = "wasm"))]
    ws_open_ops: Mutex<HashSet<OpId>>,
    #[cfg(not(target_family = "wasm"))]
    fs_open_ops: Mutex<HashSet<OpId>>,
    #[cfg(not(target_family = "wasm"))]
    fs_close_ops: Mutex<HashMap<OpId, FsHandle>>,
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
            #[cfg(not(target_family = "wasm"))]
            host: RwLock::new(None),
            #[cfg(not(target_family = "wasm"))]
            env_overrides: RwLock::new(None),
            #[cfg(not(target_family = "wasm"))]
            op_hosts: Mutex::new(HashMap::new()),
            #[cfg(not(target_family = "wasm"))]
            ws_hosts: Mutex::new(HashMap::new()),
            #[cfg(not(target_family = "wasm"))]
            fs_hosts: Mutex::new(HashMap::new()),
            #[cfg(not(target_family = "wasm"))]
            ws_open_ops: Mutex::new(HashSet::new()),
            #[cfg(not(target_family = "wasm"))]
            fs_open_ops: Mutex::new(HashSet::new()),
            #[cfg(not(target_family = "wasm"))]
            fs_close_ops: Mutex::new(HashMap::new()),
        }
    }
}

fn host_state() -> &'static HostState {
    unsafe extern "C" {
        fn baml_rt_host_ops_get_or_init(
            init_fn: unsafe extern "C" fn() -> *mut c_void,
        ) -> *mut c_void;
    }

    unsafe extern "C" fn init_global() -> *mut c_void {
        Box::into_raw(Box::new(HostState::new())).cast::<c_void>()
    }

    // SAFETY: `bex2_runtime` coordinates one process-wide `HostState` pointer
    // across `libbex2_runtime.a`, `libbex2_boundary.a`, and every `libstd_*.a`.
    let raw = unsafe { baml_rt_host_ops_get_or_init(init_global) };
    // SAFETY: Always initialized before returning.
    unsafe { &*raw.cast::<HostState>() }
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
    #[cfg(not(target_family = "wasm"))]
    imp::record_handle_on_complete(op, message.status, &message.data);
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
            #[cfg(not(target_family = "wasm"))]
            imp::forget_op_host(self.id);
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

/// Whether the program's heap can hold a string or byte string of `len` more
/// bytes. Call it from a native async future before returning data a peer
/// chose the size of: on wasm, whose heap is capped, allocating more than fits
/// ends the program, where this lets the function raise an error instead.
pub fn payload_fits(len: usize) -> bool {
    unsafe extern "C" {
        fn baml_rt_payload_fits(len: usize) -> bool;
    }
    // SAFETY: defined by `bex2_runtime`, which every program links.
    unsafe { baml_rt_payload_fits(len) }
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

/// Looks up a variable of the process's own environment: the operating system's
/// on native targets, whatever the embedder supplied on wasm.
///
/// Unlike [`env_get`] this never consults an installed native [`Host`], so it is
/// what `SysopPolicy::Native` lookups use.
pub fn process_env(key: &str) -> std::io::Result<Option<Vec<u8>>> {
    if key.is_empty() || key.contains(['=', '\0']) {
        return Ok(None);
    }
    imp::process_env(key)
}

/// The user's home directory: `HOME`, or `USERPROFILE` when that is unset.
pub fn home_dir() -> std::io::Result<Option<String>> {
    let home = match process_env("HOME")? {
        Some(home) => Some(home),
        None => process_env("USERPROFILE")?,
    };
    home.map(path_from_bytes).transpose()
}

/// The working directory. Fails with [`std::io::ErrorKind::Unsupported`] when
/// the host has no filesystem and therefore no working directory.
pub async fn current_dir() -> std::io::Result<String> {
    path_from_bytes(imp::current_dir().await?)
}

fn path_from_bytes(bytes: Vec<u8>) -> std::io::Result<String> {
    String::from_utf8(bytes).map_err(|_| std::io::Error::other("Path is not valid UTF-8"))
}

/// Facts about the process that a wasm host may or may not be able to supply.
#[cfg(target_family = "wasm")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum HostFact {
    /// IANA name, or a path ending in `zoneinfo/<name>`, of the system timezone.
    Timezone = 1,
    /// Decimal process id.
    Pid = 2,
    /// `1` when standard error is a terminal, otherwise `0`.
    StderrIsTerminal = 3,
}

/// Asks the wasm host for `fact`; `None` when the host does not know.
#[cfg(target_family = "wasm")]
pub fn host_fact(fact: HostFact) -> Option<String> {
    imp::host_fact(fact)
}

/// Reads one line of standard input. The final message is [`Status::End`] with
/// the raw bytes, line terminator included (empty at end of input).
///
/// Returns `None` if the host has no standard input.
#[cfg(target_family = "wasm")]
pub fn stdin_read_line() -> Option<HostOp> {
    let op = HostOp::register(imp::stdin_cancel);
    if imp::stdin_read_line(op.id()) {
        Some(op)
    } else {
        op.discard();
        None
    }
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
///
/// `request` is JSON: `url`, `headers`, `timeout_ms`, and `max_message_bytes`,
/// over which the host should drop a message instead of handing it over: it
/// closes the connection and completes [`ws_recv`] with the byte 4 and the
/// message's size (`u32` LE).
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

/// Starts the closing handshake of `socket` with `code` and `reason`. Returns
/// false, leaving the socket open, if the host cannot send that code.
pub fn ws_close(socket: WsSocket, code: u16, reason: &str) -> bool {
    imp::ws_close(socket, code, reason)
}

/// Normalizes `input` with the host's WHATWG `URL`, relative to `base` if given.
/// `None` if it is not a URL. Native code has the `url` crate, which would add
/// 230 KiB to a wasm program.
#[cfg(target_family = "wasm")]
pub fn url_parse(input: &str, base: Option<&str>) -> Option<String> {
    imp::url_parse(input, base.unwrap_or_default())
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
    /// The reply is `kind: u8`, `size: u64`, `is_executable: u8`,
    /// `has_mtime: u8`, `mtime_ms: i64`, and, if the host knows it, the
    /// permission bits as `mode: u32`.
    pub const STAT: u32 = 3;
    pub const READ_DIR: u32 = 4;
    pub const MKDIR: u32 = 5;
    pub const REMOVE: u32 = 6;
    pub const RENAME: u32 = 7;
    // 8, 9, 17, and 20 were COPY, EXISTS, FILE_FLUSH, and WRITE_ATOMIC.
    pub const CANONICALIZE: u32 = 10;
    pub const CWD: u32 = 11;
    pub const MAKE_TEMP_DIR: u32 = 12;
    pub const OPEN: u32 = 13;
    pub const FILE_READ: u32 = 14;
    pub const FILE_WRITE: u32 = 15;
    pub const FILE_SEEK: u32 = 16;
    pub const CHMOD: u32 = 18;
    pub const SYMLINK: u32 = 19;
    pub const LOCK: u32 = 21;
    pub const FILE_CLOSE: u32 = 22;
    /// Changes the permissions and modification time of an open file. The
    /// request is a handle, then `has_mode: u8`, `mode: u32`, `has_mtime: u8`,
    /// and `mtime_ms: i64`.
    pub const FILE_SET_ATTRIBUTES: u32 = 23;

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
    use std::time::Duration;

    use super::{FsHandle, HostFact, MAX_ENV_VALUE_LEN, OpId, Status, fs_proto};

    const ENV_GET_ATTEMPTS: usize = 4;
    const WS_SEND_TEXT: u32 = 1;
    const WS_SEND_BINARY: u32 = 2;

    fn read_host_env(
        key: &str,
        mut call: impl FnMut(&mut [u8]) -> i32,
    ) -> std::io::Result<Option<Vec<u8>>> {
        let mut buf: Vec<u8> = vec![0; 256];
        for _ in 0..ENV_GET_ATTEMPTS {
            let len = match call(&mut buf) {
                -1 => return Ok(None),
                // `-2 - len`: the lookup failed, and `buf` holds the reason.
                failed if failed < 0 => {
                    buf.truncate(usize::try_from(-2 - failed).unwrap_or(0));
                    return Err(std::io::Error::other(format!(
                        "the host could not look up environment variable '{key}': {}",
                        String::from_utf8_lossy(&buf)
                    )));
                }
                len => usize::try_from(len).unwrap_or(usize::MAX),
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
        #[link_name = "host_fact"]
        fn host_host_fact(fact: u32, out_ptr: *mut u8, out_cap: usize) -> i32;
        #[link_name = "stdin_read_line"]
        fn host_stdin_read_line(op: u32) -> i32;
        #[link_name = "stdin_cancel"]
        fn host_stdin_cancel(op: u32);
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
        fn host_ws_close(socket: u32, code: u32, reason_ptr: *const u8, reason_len: usize) -> i32;
        #[link_name = "url_parse"]
        fn host_url_parse(
            ptr: *const u8,
            len: usize,
            base_ptr: *const u8,
            base_len: usize,
            out_ptr: *mut u8,
            out_cap: usize,
        ) -> i32;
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

    pub(super) fn process_env(key: &str) -> std::io::Result<Option<Vec<u8>>> {
        env_get(key)
    }

    pub(super) async fn current_dir() -> std::io::Result<Vec<u8>> {
        let Some(mut op) = super::fs_op(fs_proto::CWD, &[]) else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "the working directory is not available without a host filesystem provider",
            ));
        };
        match op.next_message().await {
            Some(msg) if msg.status == Status::End => Ok(msg.data),
            Some(msg) => Err(std::io::Error::other(fs_proto::decode_error(&msg.data).1)),
            None => Err(std::io::Error::other("host closed operation")),
        }
    }

    pub(super) fn host_fact(fact: HostFact) -> Option<String> {
        // Longer than any timezone name, zoneinfo path, or process id.
        let mut buf = vec![0u8; 1024];
        let len = unsafe { host_host_fact(fact as u32, buf.as_mut_ptr(), buf.len()) };
        buf.truncate(usize::try_from(len).ok().filter(|len| *len <= buf.len())?);
        String::from_utf8(buf).ok()
    }

    pub(super) fn stdin_read_line(op: OpId) -> bool {
        unsafe { host_stdin_read_line(op) == 0 }
    }

    pub(super) fn stdin_cancel(op: OpId) {
        unsafe { host_stdin_cancel(op) }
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

    pub(super) fn ws_close(socket: u32, code: u16, reason: &str) -> bool {
        unsafe { host_ws_close(socket, u32::from(code), reason.as_ptr(), reason.len()) == 0 }
    }

    pub(super) fn url_parse(input: &str, base: &str) -> Option<String> {
        let mut out: Vec<u8> = vec![0; input.len() + base.len() + 64];
        loop {
            let len = unsafe {
                host_url_parse(
                    input.as_ptr(),
                    input.len(),
                    base.as_ptr(),
                    base.len(),
                    out.as_mut_ptr(),
                    out.len(),
                )
            };
            let len = usize::try_from(len).ok()?;
            let fits = len <= out.len();
            out.resize(len, 0);
            if fits {
                return String::from_utf8(out).ok();
            }
        }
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
pub use imp::{Host, OsHost, env_get_async, replace_host, set_env_overrides, set_host};

#[cfg(not(target_family = "wasm"))]
mod imp {
    use std::{
        collections::HashMap,
        hash::{BuildHasher as _, Hasher as _},
        io::Write as _,
        sync::{
            Arc, OnceLock, PoisonError,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use super::{FsHandle, OpId, Status, complete, host_state};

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

        /// Optional asynchronous env lookup hook. Hosts that complete lookups
        /// via [`complete`] (with [`Status::Data`] for a present value,
        /// [`Status::End`] for unset, or [`Status::Error`] / [`Status::Timeout`]
        /// for failures) can return `true` so [`env_get_async`] awaits a
        /// [`HostOp`](super::HostOp) without blocking a worker thread in
        /// [`Self::env_get`].
        fn env_start(&self, op: OpId, key: &str) -> bool {
            let _ = (op, key);
            false
        }

        /// Cancels an in-flight asynchronous env lookup started via
        /// [`Self::env_start`].
        fn env_cancel(&self, op: OpId) {
            let _ = op;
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

        /// Returns false, leaving the socket open, if it cannot send `code`.
        fn ws_close(&self, socket: u32, code: u16, reason: &str) -> bool {
            let _ = (socket, code, reason);
            true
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
        *host_state()
            .host
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Some(host);
    }

    /// Replaces (or clears) the process-wide host without panicking when called
    /// during embedding lifecycle transitions (init / shutdown).
    pub fn replace_host(host: Option<Arc<dyn Host>>) {
        *host_state()
            .host
            .write()
            .unwrap_or_else(PoisonError::into_inner) = host;
    }

    /// Installs (or clears) a static Rust-side environment override snapshot.
    /// When installed, `env_get` / `env_get_async` read directly from this map
    /// in ~20 ns with zero cross-boundary FFI hops.
    pub fn set_env_overrides(overrides: Option<Arc<HashMap<String, Vec<u8>>>>) {
        *host_state()
            .env_overrides
            .write()
            .unwrap_or_else(PoisonError::into_inner) = overrides;
    }

    /// Async environment lookup for `HostDelegated` `baml.env.get`:
    /// checks the fast static `env_overrides` snapshot inline first, then
    /// attempts non-blocking [`Host::env_start`] (releasing immediately on
    /// cancellation and preserving host error/timeout payloads), falling back
    /// to `bex2_blocking` + [`Host::env_get`] for synchronous hosts.
    ///
    /// Rejects the read with `Unsupported` if neither an override map nor an
    /// explicit `Host` provider is installed (never falls back to process env).
    pub async fn env_get_async(key: String) -> std::io::Result<Option<Vec<u8>>> {
        if let Some(map) = host_state()
            .env_overrides
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Ok(map.get(&key).cloned());
        }
        let Some(installed) = installed_host() else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "host-delegated env provider is not installed",
            ));
        };
        let mut op = super::HostOp::register(env_cancel);
        bind_op_host(op.id(), &installed);
        if installed.env_start(op.id(), &key) {
            let msg = op.next_message().await;
            return match msg {
                Some(m) => match m.status {
                    Status::Data => {
                        op.discard();
                        Ok(Some(m.data))
                    }
                    Status::End => Ok(None),
                    Status::Error => Err(std::io::Error::other(m.text())),
                    Status::Timeout => {
                        Err(std::io::Error::new(std::io::ErrorKind::TimedOut, m.text()))
                    }
                },
                None => Err(std::io::Error::other(
                    "host environment lookup was cancelled before completing",
                )),
            };
        }
        op.discard();
        bex2_blocking::spawn_blocking(move || Ok(installed.env_get(&key))).await
    }

    pub(super) fn env_cancel(op: OpId) {
        op_host(op).env_cancel(op);
    }

    /// The host that uses the operating system for everything.
    #[derive(Debug, Default)]
    pub struct OsHost;

    impl Host for OsHost {}

    fn installed_host() -> Option<Arc<dyn Host>> {
        host_state()
            .host
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn host() -> Arc<dyn Host> {
        installed_host().unwrap_or_else(|| Arc::new(OsHost))
    }

    fn bind_op_host(op: OpId, h: &Arc<dyn Host>) {
        host_state()
            .op_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(op, Arc::clone(h));
    }

    fn op_host(op: OpId) -> Arc<dyn Host> {
        host_state()
            .op_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&op)
            .cloned()
            .unwrap_or_else(host)
    }

    fn ws_host(socket: u32) -> Arc<dyn Host> {
        host_state()
            .ws_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&socket)
            .cloned()
            .unwrap_or_else(host)
    }

    fn fs_host(handle: FsHandle) -> Arc<dyn Host> {
        host_state()
            .fs_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&handle)
            .cloned()
            .unwrap_or_else(host)
    }

    pub(super) fn record_handle_on_complete(op: OpId, status: Status, data: &[u8]) {
        let is_ws = host_state()
            .ws_open_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        if is_ws
            && status == Status::End
            && let Some(bytes) = data.get(..4)
        {
            let socket = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let h = op_host(op);
            host_state()
                .ws_hosts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(socket, h);
        }
        let is_fs = host_state()
            .fs_open_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        if is_fs
            && status == Status::End
            && let Some(bytes) = data.get(..4)
        {
            let handle = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let h = op_host(op);
            host_state()
                .fs_hosts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(handle, h);
        }
        let closed_handle = host_state()
            .fs_close_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        if let Some(handle) = closed_handle
            && status == Status::End
        {
            host_state()
                .fs_hosts
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&handle);
        }
    }

    pub(super) fn forget_op_host(op: OpId) {
        host_state()
            .op_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        host_state()
            .ws_open_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        host_state()
            .fs_open_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
        host_state()
            .fs_close_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&op);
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

    #[allow(clippy::unnecessary_wraps)]
    pub(super) fn process_env(key: &str) -> std::io::Result<Option<Vec<u8>>> {
        Ok(os_env_get(key))
    }

    #[allow(clippy::unused_async)]
    pub(super) async fn current_dir() -> std::io::Result<Vec<u8>> {
        Ok(std::env::current_dir()?
            .into_os_string()
            .into_encoded_bytes())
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

    pub(super) fn env_get(key: &str) -> std::io::Result<Option<Vec<u8>>> {
        if let Some(map) = host_state()
            .env_overrides
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        {
            return Ok(map.get(key).cloned());
        }
        if let Some(installed) = installed_host() {
            return Ok(installed.env_get(key));
        }
        if crate::sysop::policy(crate::sysop::ENV) == crate::sysop::Policy::HostDelegated {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "host-delegated env provider is not installed",
            ));
        }
        Ok(OsHost.env_get(key))
    }

    pub(super) fn http_start(op: OpId, request: &[u8]) {
        let h = host();
        bind_op_host(op, &h);
        h.http_start(op, request);
    }

    pub(super) fn http_pull(op: OpId, credits: u32) {
        op_host(op).http_pull(op, credits);
    }

    pub(super) fn http_abort(op: OpId) {
        op_host(op).http_abort(op);
    }

    pub(super) fn timer_start(op: OpId, delay: Duration) {
        let h = host();
        bind_op_host(op, &h);
        h.timer_start(op, delay);
    }

    pub(super) fn timer_cancel(op: OpId) {
        op_host(op).timer_cancel(op);
    }

    pub(super) fn ws_open(op: OpId, request: &[u8]) -> bool {
        let h = host();
        bind_op_host(op, &h);
        host_state()
            .ws_open_ops
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(op);
        let ok = h.ws_open(op, request);
        if !ok {
            forget_op_host(op);
        }
        ok
    }

    pub(super) fn ws_cancel(op: OpId) {
        op_host(op).ws_cancel(op);
    }

    pub(super) fn ws_recv(op: OpId, socket: u32) {
        let h = ws_host(socket);
        bind_op_host(op, &h);
        h.ws_recv(op, socket);
    }

    pub(super) fn ws_send(socket: u32, binary: bool, data: &[u8]) -> bool {
        ws_host(socket).ws_send(socket, binary, data)
    }

    pub(super) fn ws_close(socket: u32, code: u16, reason: &str) -> bool {
        ws_host(socket).ws_close(socket, code, reason)
    }

    pub(super) fn ws_release(socket: u32) {
        let h = host_state()
            .ws_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&socket)
            .unwrap_or_else(host);
        h.ws_release(socket);
    }

    pub(super) fn fs_op(op: OpId, kind: u32, request: &[u8]) -> bool {
        let h = match kind {
            super::fs_proto::FILE_READ
            | super::fs_proto::FILE_WRITE
            | super::fs_proto::FILE_SEEK
            | super::fs_proto::FILE_CLOSE
            | super::fs_proto::FILE_SET_ATTRIBUTES => request
                .get(..4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .map_or_else(host, fs_host),
            _ => host(),
        };
        bind_op_host(op, &h);
        if kind == super::fs_proto::OPEN {
            host_state()
                .fs_open_ops
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(op);
        } else if kind == super::fs_proto::FILE_CLOSE
            && let Some(bytes) = request.get(..4)
        {
            let handle = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            host_state()
                .fs_close_ops
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(op, handle);
        }
        let ok = h.fs_op(op, kind, request);
        if !ok {
            forget_op_host(op);
        }
        ok
    }

    pub(super) fn fs_cancel(op: OpId) {
        op_host(op).fs_cancel(op);
    }

    pub(super) fn fs_close_handle(handle: FsHandle) {
        let h = host_state()
            .fs_hosts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&handle)
            .unwrap_or_else(host);
        h.fs_close_handle(handle);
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

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn env_get_async_uses_host_op_and_preserves_errors_and_cancellation() {
        struct AsyncEnvHost {
            cancelled: Arc<Mutex<Vec<OpId>>>,
        }

        impl Host for AsyncEnvHost {
            fn env_start(&self, op: OpId, key: &str) -> bool {
                match key {
                    "FOUND" => {
                        complete(op, Status::Data as u32, b"val".to_vec());
                    }
                    "EMPTY" => {
                        complete(op, Status::Data as u32, Vec::new());
                    }
                    "MISSING" => {
                        complete(op, Status::End as u32, Vec::new());
                    }
                    "ERR" => {
                        complete(op, Status::Error as u32, b"vault denied".to_vec());
                    }
                    "TIMEOUT" => {
                        complete(
                            op,
                            Status::Timeout as u32,
                            b"secret store timed out".to_vec(),
                        );
                    }
                    "HANG" => {
                        // Leave pending to test cancellation on future drop.
                    }
                    _ => return false,
                }
                true
            }

            fn env_cancel(&self, op: OpId) {
                self.cancelled.lock().unwrap().push(op);
            }
        }

        let cancelled = Arc::new(Mutex::new(Vec::new()));
        replace_host(Some(Arc::new(AsyncEnvHost {
            cancelled: Arc::clone(&cancelled),
        })));
        set_env_overrides(None);

        let waker = Waker::from(Arc::new(WakerFlag(Arc::new(AtomicUsize::new(0)))));
        let mut cx = Context::from_waker(&waker);

        let mut poll_ready = |key: &str| {
            let mut fut = Box::pin(env_get_async(key.to_owned()));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(res) => res,
                Poll::Pending => panic!("expected immediate completion for {key}"),
            }
        };

        assert_eq!(poll_ready("FOUND").unwrap(), Some(b"val".to_vec()));
        assert_eq!(poll_ready("EMPTY").unwrap(), Some(Vec::new()));
        assert_eq!(poll_ready("MISSING").unwrap(), None);

        let err = poll_ready("ERR").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::Other);
        assert_eq!(err.to_string(), "vault denied");

        let timeout = poll_ready("TIMEOUT").unwrap_err();
        assert_eq!(timeout.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(timeout.to_string(), "secret store timed out");

        assert!(
            cancelled.lock().unwrap().is_empty(),
            "completed ops must not trigger env_cancel"
        );

        // Dropping a pending env_get_async future must immediately invoke env_cancel.
        let mut hang = Box::pin(env_get_async("HANG".to_owned()));
        assert!(hang.as_mut().poll(&mut cx).is_pending());
        drop(hang);
        assert_eq!(cancelled.lock().unwrap().len(), 1);

        replace_host(None);
    }
}
