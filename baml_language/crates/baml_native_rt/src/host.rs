//! Host services for native functions: clocks, randomness, console output,
//! environment lookup, and asynchronous host operations (HTTP, timers,
//! WebSocket connections).
//!
//! On `wasm32` every function here is a thin wrapper over an import from the
//! `baml_host` wasm module, and asynchronous operations complete through the
//! exported `baml_wasm_complete`. `WASM_BACKEND.md` ("Host interface") specifies
//! the imports, exports, byte formats, and status codes.
//!
//! On other targets the same functions call an in-process [`Host`]. The default
//! host uses the operating system (clocks, stdout, environment, threads for
//! timers), fails HTTP requests, and has no WebSocket client; tests install
//! their own with [`set_host`] and deliver completions with [`complete`],
//! which exercises the same code paths the wasm build uses.
//!
//! # Completion protocol
//!
//! An asynchronous operation is identified by a [`OpId`] allocated here. The
//! host reports progress by delivering *messages*, each a [`Status`] and a byte
//! payload. [`Status::Data`] messages are non-final; [`Status::End`],
//! [`Status::Error`], and [`Status::Timeout`] are final. Delivering a message
//! wakes the future waiting on the operation. Dropping the [`HostOp`] before its
//! final message tells the host to abort the operation; messages that arrive
//! for an operation that no longer exists are discarded.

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
    /// A non-final data message. For HTTP the first one is the response head,
    /// later ones are body chunks.
    Data = 0,
    /// The operation finished successfully. The payload, if any, is final data.
    End = 1,
    /// The operation failed. The payload is a UTF-8 error message.
    Error = 2,
    /// The operation hit a time limit. The payload names the limit (for HTTP,
    /// `timeout` or `connect_timeout`).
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
    /// Every waiter since the last message: several tasks may read one
    /// operation (an SSE stream shared between tasks), and each must be woken.
    wakers: Vec<Waker>,
}

struct OpTable {
    next: OpId,
    ops: BTreeMap<OpId, OpSlot>,
}

static OPS: Mutex<OpTable> = Mutex::new(OpTable {
    next: 1,
    ops: BTreeMap::new(),
});

type ForeignHandler = fn(OpId, u32, &[u8]);

static FOREIGN_HANDLER: Mutex<Option<ForeignHandler>> = Mutex::new(None);

/// Installs the handler for completions whose id is at or above
/// [`FOREIGN_OP_BASE`]. The runtime module uses this for operations it
/// starts itself (for example module instantiation), so that one
/// `baml_wasm_complete` export serves every asynchronous host operation.
pub fn set_foreign_completion_handler(handler: ForeignHandler) {
    *FOREIGN_HANDLER
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(handler);
}

fn ops() -> std::sync::MutexGuard<'static, OpTable> {
    OPS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Delivers a completion message for `op`. Returns `false` if the message was
/// discarded: the operation is unknown (never started, already dropped) or
/// already finished. An unknown `status` code is delivered as
/// [`Status::Error`] with a message naming the code.
///
/// This is what the wasm export `baml_wasm_complete` calls. Native test hosts
/// call it directly.
pub fn complete(op: OpId, status: u32, data: Vec<u8>) -> bool {
    if op >= FOREIGN_OP_BASE {
        let handler = *FOREIGN_HANDLER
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
    // Wake outside the lock: the waker may poll or re-enter this module.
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
/// order; dropping it before the final message aborts the operation.
#[derive(Debug)]
pub struct HostOp {
    id: OpId,
    abort: fn(OpId),
    /// The final message has been returned to the caller.
    drained: bool,
}

impl HostOp {
    /// Allocates an operation id and its message queue. `abort` is called with
    /// the id if the handle is dropped before the host finished the operation.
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
        // May reach FOREIGN_OP_BASE; the loop above wraps it on the next call.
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

    /// Forgets an operation the host never started, without calling its
    /// abort function.
    fn discard(self) {
        if let Some(slot) = ops().ops.get_mut(&self.id) {
            slot.finished = true;
        }
    }

    /// Polls for the next message. Returns `Ready(None)` once the final
    /// message has been returned.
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
        if let Some(slot) = removed
            && !slot.finished
        {
            (self.abort)(self.id);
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

/// Fills `buf` with cryptographically secure random bytes (on wasm, from the
/// host's `crypto.getRandomValues`).
pub fn random_fill(buf: &mut [u8]) {
    if !buf.is_empty() {
        imp::random_fill(buf);
    }
}

/// Writes `bytes` to standard output ([`FD_STDOUT`]) or standard error
/// ([`FD_STDERR`]).
pub fn write(fd: u32, bytes: &[u8]) {
    imp::write(fd, bytes);
}

/// Largest environment variable value, in bytes, that [`env_get`] accepts
/// from the host. Linux limits one variable to 128 KiB.
pub const MAX_ENV_VALUE_LEN: usize = 1 << 20;

/// How many times [`env_get`] calls the host's `env_get` import before giving
/// up on a value whose length keeps growing between calls.
#[cfg(any(test, target_family = "wasm"))]
const ENV_GET_ATTEMPTS: usize = 4;

/// Looks up an environment variable in the host configuration. Returns the
/// raw bytes, which may not be UTF-8, or `None` if it is not set. Fails when
/// the host reports a value longer than [`MAX_ENV_VALUE_LEN`], or keeps
/// reporting a larger length than the buffer it was given.
pub fn env_get(key: &str) -> std::io::Result<Option<Vec<u8>>> {
    imp::env_get(key)
}

/// The runtime side of the `env_get` import protocol. `call(buf)` calls the
/// import with `buf` as the output buffer and returns its result: negative if
/// the variable is not set, otherwise the value's full length, of which
/// `min(length, buf.len())` bytes were copied.
#[cfg(any(test, target_family = "wasm"))]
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

/// Starts an HTTP request. `request` is the encoded request described in
/// `WASM_BACKEND.md` ("HTTP request encoding"). The response arrives as
/// messages on the returned operation: the first [`Status::Data`] message is
/// the response head, later ones are body chunks, and [`Status::End`] ends the
/// body. Dropping the operation early calls the host's `http_abort`.
pub fn http_start(request: &[u8]) -> HostOp {
    let op = HostOp::register(imp::http_abort);
    imp::http_start(op.id(), request);
    op
}

/// Completes after `delay` using a host timer (`setTimeout` on wasm).
/// Dropping the future cancels the timer.
pub fn sleep(delay: Duration) -> Sleep {
    let op = HostOp::register(imp::timer_cancel);
    imp::timer_start(op.id(), delay);
    Sleep { op }
}

/// Handle of a WebSocket the host opened (see [`ws_open`]). Never 0.
pub type WsSocket = u32;

/// Starts opening a WebSocket. `request` is the JSON object described in
/// `WASM_BACKEND.md` ("WebSocket"). The operation completes once, with
/// [`Status::End`] and the socket handle as a little-endian `u32`,
/// [`Status::Error`], or [`Status::Timeout`]. Dropping the operation first
/// calls the host's `ws_cancel`, which abandons the connection.
///
/// Returns `None`, without starting anything, if the host has no WebSocket
/// client.
pub fn ws_open(request: &[u8]) -> Option<HostOp> {
    let op = HostOp::register(imp::ws_cancel);
    if imp::ws_open(op.id(), request) {
        Some(op)
    } else {
        op.discard();
        None
    }
}

/// Asks for the next event of `socket`. The operation completes once with
/// [`Status::End`] and an encoded message or close event, or with
/// [`Status::Error`]. Only one receive may be outstanding per socket.
/// Dropping the operation before it completes calls `ws_cancel`; an event
/// the host has not delivered stays queued for the next receive.
pub fn ws_recv(socket: WsSocket) -> HostOp {
    let op = HostOp::register(imp::ws_cancel);
    imp::ws_recv(op.id(), socket);
    op
}

/// Queues a text (`binary == false`, `data` is UTF-8) or binary message on
/// `socket`. Returns `false` if the socket is closing or closed.
pub fn ws_send(socket: WsSocket, binary: bool, data: &[u8]) -> bool {
    imp::ws_send(socket, binary, data)
}

/// Starts the closing handshake of `socket` with `code` and `reason`.
pub fn ws_close(socket: WsSocket, code: u16, reason: &str) {
    imp::ws_close(socket, code, reason);
}

/// Releases `socket`: the program dropped it. The host closes it if it is
/// still open and forgets the handle.
pub fn ws_release(socket: WsSocket) {
    imp::ws_release(socket);
}

// ── wasm32: imports from the `baml_host` module ─────────────────────────────

#[cfg(target_family = "wasm")]
mod imp {
    use std::time::Duration;

    use super::OpId;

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
        super::read_host_env(key, |buf| unsafe {
            host_env_get(key.as_ptr(), key.len(), buf.as_mut_ptr(), buf.len())
        })
    }

    pub(super) fn http_start(op: OpId, request: &[u8]) {
        unsafe { host_http_start(op, request.as_ptr(), request.len()) }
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
        let kind = if binary {
            super::WS_SEND_BINARY
        } else {
            super::WS_SEND_TEXT
        };
        unsafe { host_ws_send(socket, kind, data.as_ptr(), data.len()) == 0 }
    }

    pub(super) fn ws_close(socket: u32, code: u16, reason: &str) {
        unsafe { host_ws_close(socket, u32::from(code), reason.as_ptr(), reason.len()) }
    }

    pub(super) fn ws_release(socket: u32) {
        unsafe { host_ws_release(socket) }
    }
}

/// `kind` argument of the `ws_send` import: a text message.
#[cfg(target_family = "wasm")]
const WS_SEND_TEXT: u32 = 1;
/// `kind` argument of the `ws_send` import: a binary message.
#[cfg(target_family = "wasm")]
const WS_SEND_BINARY: u32 = 2;

// ── Other targets: an in-process host ───────────────────────────────────────

/// In-process host used on non-wasm targets. Every method has a default that
/// uses the operating system, so a test host overrides only what it observes.
#[cfg(not(target_family = "wasm"))]
pub trait Host: Send + Sync + 'static {
    fn now_ns(&self) -> i64 {
        native::os_now_ns()
    }

    fn wall_time_ns(&self) -> i64 {
        native::os_wall_time_ns()
    }

    fn random_fill(&self, buf: &mut [u8]) {
        native::os_random_fill(buf);
    }

    fn write(&self, fd: u32, bytes: &[u8]) {
        native::os_write(fd, bytes);
    }

    fn env_get(&self, key: &str) -> Option<Vec<u8>> {
        native::os_env_get(key)
    }

    /// Starts an HTTP request. The default fails it immediately.
    fn http_start(&self, op: OpId, request: &[u8]) {
        let _ = request;
        complete(
            op,
            Status::Error as u32,
            b"no HTTP host is installed".to_vec(),
        );
    }

    fn http_abort(&self, op: OpId) {
        let _ = op;
    }

    /// Starts a timer. The default completes it from a helper thread.
    fn timer_start(&self, op: OpId, delay: Duration) {
        native::os_timer_start(op, delay);
    }

    fn timer_cancel(&self, op: OpId) {
        let _ = op;
    }

    /// Starts opening a WebSocket; returns `false` if the host has none. The
    /// default has none.
    fn ws_open(&self, op: OpId, request: &[u8]) -> bool {
        let _ = (op, request);
        false
    }

    /// Cancels a pending `ws_open` or `ws_recv` operation.
    fn ws_cancel(&self, op: OpId) {
        let _ = op;
    }

    /// Asks for the next event of `socket`. The default fails it.
    fn ws_recv(&self, op: OpId, socket: u32) {
        let _ = socket;
        complete(
            op,
            Status::Error as u32,
            b"no WebSocket host is installed".to_vec(),
        );
    }

    /// Queues a message; returns `false` if the socket is not open.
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
}

/// Installs the in-process host used by this module on non-wasm targets.
#[cfg(not(target_family = "wasm"))]
pub fn set_host(host: std::sync::Arc<dyn Host>) {
    *native::HOST.write().unwrap_or_else(PoisonError::into_inner) = Some(host);
}

/// The host that uses the operating system for everything.
#[cfg(not(target_family = "wasm"))]
#[derive(Debug, Default)]
pub struct OsHost;

#[cfg(not(target_family = "wasm"))]
impl Host for OsHost {}

#[cfg(not(target_family = "wasm"))]
mod native {
    use std::{
        hash::{BuildHasher as _, Hasher as _},
        io::Write as _,
        sync::{
            Arc, OnceLock, PoisonError, RwLock,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };

    use super::{Host, OpId, OsHost, Status, complete};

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

    /// Not cryptographically strong: mixes the per-process random hash keys
    /// with a counter. Native `std_random` uses `getrandom` instead; this only
    /// backs the host-path code when it runs in native tests.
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
            complete(
                op,
                Status::Error as u32,
                b"failed to start a timer thread".to_vec(),
            );
        }
    }
}

#[cfg(not(target_family = "wasm"))]
mod imp {
    use std::time::Duration;

    use super::{OpId, native::host};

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
}

// ── wasm32 exports: buffers and completions ─────────────────────────────────

/// Alignment of buffers handed to and from the host.
#[cfg(any(target_family = "wasm", test))]
const HOST_BUF_ALIGN: usize = 8;

/// Allocates a host buffer of `len` bytes (alignment 8). Returns null on
/// allocation failure and a dangling non-null pointer for `len == 0`.
#[cfg(any(target_family = "wasm", test))]
pub(crate) fn host_buffer_alloc(len: usize) -> *mut u8 {
    if len == 0 {
        return std::ptr::without_provenance_mut(HOST_BUF_ALIGN);
    }
    match std::alloc::Layout::from_size_align(len, HOST_BUF_ALIGN) {
        Ok(layout) => unsafe { std::alloc::alloc(layout) },
        Err(_) => std::ptr::null_mut(),
    }
}

/// Frees a buffer from [`host_buffer_alloc`]. `len` must be the length it
/// was allocated with. Null pointers and `len == 0` are ignored.
#[cfg(any(target_family = "wasm", test))]
pub(crate) unsafe fn host_buffer_free(ptr: *mut u8, len: usize) {
    if ptr.is_null() || len == 0 {
        return;
    }
    if let Ok(layout) = std::alloc::Layout::from_size_align(len, HOST_BUF_ALIGN) {
        unsafe { std::alloc::dealloc(ptr, layout) };
    }
}

/// Copies `bytes` into a new host buffer. Returns `(ptr, len)`, or `None` if
/// allocation failed.
#[cfg(any(target_family = "wasm", test))]
pub fn host_buffer_from(bytes: &[u8]) -> Option<(*mut u8, usize)> {
    let ptr = host_buffer_alloc(bytes.len());
    if ptr.is_null() {
        return None;
    }
    if !bytes.is_empty() {
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len()) };
    }
    Some((ptr, bytes.len()))
}

/// Reads a host-provided byte range. A null or zero-length range is empty.
#[cfg(any(target_family = "wasm", test))]
pub(crate) unsafe fn host_bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

#[cfg(target_family = "wasm")]
mod exports {
    use super::{complete, host_buffer_alloc, host_buffer_free, host_bytes};

    /// Allocates `len` bytes for the host (alignment 8).
    #[unsafe(no_mangle)]
    pub(crate) extern "C" fn baml_wasm_alloc(len: usize) -> *mut u8 {
        host_buffer_alloc(len)
    }

    /// Frees a buffer from `baml_wasm_alloc` or one returned by an export.
    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_free(ptr: *mut u8, len: usize) {
        unsafe { host_buffer_free(ptr, len) }
    }

    /// Delivers a completion message. Takes ownership of `ptr` (a buffer
    /// from `baml_wasm_alloc` of exactly `len` bytes, or null with `len == 0`)
    /// and frees it.
    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_complete(
        op: u32,
        ptr: *mut u8,
        len: usize,
        status: u32,
    ) {
        let data = unsafe { host_bytes(ptr, len) }.to_vec();
        unsafe { host_buffer_free(ptr, len) };
        let _ = complete(op, status, data);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        pin::pin,
        sync::{Arc, Mutex},
        task::{Wake, Waker},
    };

    use super::*;

    struct CountingWaker(Mutex<usize>);

    impl Wake for CountingWaker {
        fn wake(self: Arc<Self>) {
            *self.0.lock().unwrap() += 1;
        }
    }

    #[derive(Default)]
    struct RecordingHost {
        started: Mutex<Vec<(OpId, Vec<u8>)>>,
        aborted: Mutex<Vec<OpId>>,
    }

    impl Host for RecordingHost {
        fn http_start(&self, op: OpId, request: &[u8]) {
            self.started.lock().unwrap().push((op, request.to_vec()));
        }

        fn http_abort(&self, op: OpId) {
            self.aborted.lock().unwrap().push(op);
        }
    }

    #[test]
    fn messages_arrive_in_order_and_wake_the_waiter() {
        let host = Arc::new(RecordingHost::default());
        set_host(host.clone());
        let mut op = http_start(b"req");
        assert_eq!(host.started.lock().unwrap()[0], (op.id(), b"req".to_vec()));

        let counter = Arc::new(CountingWaker(Mutex::new(0)));
        let waker = Waker::from(counter.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(op.poll_message(&mut cx).is_pending());

        assert!(complete(op.id(), 0, b"head".to_vec()));
        assert_eq!(*counter.0.lock().unwrap(), 1);
        assert!(complete(op.id(), 0, b"chunk".to_vec()));
        assert!(complete(op.id(), 1, Vec::new()));
        // Nothing is accepted after the final message.
        assert!(!complete(op.id(), 0, b"late".to_vec()));

        let expect = |status, data: &[u8]| {
            Poll::Ready(Some(Message {
                status,
                data: data.to_vec(),
            }))
        };
        assert_eq!(op.poll_message(&mut cx), expect(Status::Data, b"head"));
        assert_eq!(op.poll_message(&mut cx), expect(Status::Data, b"chunk"));
        assert_eq!(op.poll_message(&mut cx), expect(Status::End, b""));
        assert_eq!(op.poll_message(&mut cx), Poll::Ready(None));

        drop(op);
        assert!(host.aborted.lock().unwrap().is_empty());
        assert_eq!(live_op_count(), 0);
    }

    #[test]
    fn dropping_an_unfinished_op_aborts_and_ignores_late_completions() {
        let host = Arc::new(RecordingHost::default());
        set_host(host.clone());
        let op = http_start(b"");
        let id = op.id();
        assert!(complete(id, 0, b"head".to_vec()));
        drop(op);
        assert_eq!(*host.aborted.lock().unwrap(), vec![id]);
        assert!(!complete(id, 1, Vec::new()));
        assert!(!complete(9999, 1, Vec::new()));
        assert_eq!(live_op_count(), 0);
    }

    #[test]
    fn unknown_status_becomes_an_error() {
        set_host(Arc::new(RecordingHost::default()));
        let mut op = http_start(b"");
        assert!(complete(op.id(), 42, Vec::new()));
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let Poll::Ready(Some(msg)) = op.poll_message(&mut cx) else {
            panic!("expected a message");
        };
        assert_eq!(msg.status, Status::Error);
        assert!(msg.text().contains("42"));
    }

    #[test]
    fn default_host_fails_http_and_runs_timers() {
        let mut op = http_start(b"");
        let waker = Waker::noop();
        let mut cx = Context::from_waker(waker);
        let Poll::Ready(Some(msg)) = op.poll_message(&mut cx) else {
            panic!("default host completes HTTP immediately");
        };
        assert_eq!(msg.status, Status::Error);

        let start = now_ns();
        let mut sleep = pin!(sleep(Duration::from_millis(20)));
        let counter = Arc::new(CountingWaker(Mutex::new(0)));
        let waker = Waker::from(counter.clone());
        let mut cx = Context::from_waker(&waker);
        while sleep.as_mut().poll(&mut cx).is_pending() {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(now_ns() - start >= 20_000_000);
        assert!(*counter.0.lock().unwrap() >= 1);
    }

    #[test]
    fn foreign_ids_go_to_the_installed_handler() {
        static SEEN: Mutex<Vec<(OpId, u32, Vec<u8>)>> = Mutex::new(Vec::new());
        assert!(!complete(FOREIGN_OP_BASE, 1, Vec::new()));
        set_foreign_completion_handler(|op, status, data| {
            SEEN.lock().unwrap().push((op, status, data.to_vec()));
        });
        assert!(complete(FOREIGN_OP_BASE + 7, 1, b"x".to_vec()));
        assert_eq!(
            *SEEN.lock().unwrap(),
            vec![(FOREIGN_OP_BASE + 7, 1, b"x".to_vec())]
        );
    }

    #[test]
    fn op_ids_are_unique_among_live_ops() {
        set_host(Arc::new(RecordingHost::default()));
        let a = http_start(b"");
        let b = http_start(b"");
        assert_ne!(a.id(), b.id());
        assert!(a.id() > 0 && a.id() < FOREIGN_OP_BASE);
    }

    #[test]
    fn host_buffers_round_trip() {
        let (ptr, len) = host_buffer_from(b"hello").unwrap();
        assert_eq!(unsafe { host_bytes(ptr, len) }, b"hello");
        assert_eq!(ptr.addr() % HOST_BUF_ALIGN, 0);
        unsafe { host_buffer_free(ptr, len) };
        let (empty, n) = host_buffer_from(b"").unwrap();
        assert!(!empty.is_null());
        assert_eq!(n, 0);
        unsafe { host_buffer_free(empty, 0) };
    }

    #[test]
    fn env_and_clocks_use_the_default_host() {
        assert!(env_get("PATH").unwrap().is_some());
        assert_eq!(env_get("").unwrap(), None);
        assert!(wall_time_ns() > 1_600_000_000_000_000_000);
        let mut a = [0u8; 13];
        let mut b = [0u8; 13];
        random_fill(&mut a);
        random_fill(&mut b);
        assert_ne!(a, b);
    }

    #[test]
    fn env_get_retries_a_bounded_number_of_times() {
        // Not set.
        assert_eq!(read_host_env("K", |_| -1).unwrap(), None);
        // Fits in the first buffer.
        let value = read_host_env("K", |buf| {
            buf[..3].copy_from_slice(b"abc");
            3
        });
        assert_eq!(value.unwrap(), Some(b"abc".to_vec()));
        // Longer than the first buffer: one retry with a buffer of that length.
        let long = vec![b'x'; 1000];
        let mut calls = 0;
        let value = read_host_env("K", |buf| {
            calls += 1;
            let n = buf.len().min(long.len());
            buf[..n].copy_from_slice(&long[..n]);
            1000
        });
        assert_eq!(value.unwrap(), Some(long));
        assert_eq!(calls, 2);
        // A host whose value grows on every call is given up on.
        let mut calls = 0;
        let err = read_host_env("GROWS", |buf| {
            calls += 1;
            i32::try_from(buf.len() + 1).unwrap()
        })
        .unwrap_err();
        assert_eq!(calls, ENV_GET_ATTEMPTS);
        assert!(err.to_string().contains("'GROWS'"), "{err}");
        // A length above the limit fails without allocating it.
        let err = read_host_env("HUGE", |_| i32::MAX).unwrap_err();
        assert!(err.to_string().contains("longer than"), "{err}");
    }
}
