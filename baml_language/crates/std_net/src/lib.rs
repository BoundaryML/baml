#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

pub mod bindings;
#[cfg(not(test))]
mod glue;

#[cfg(test)]
mod test_backing {
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpStream {
        type Marker = crate::bindings::net::TcpStream::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::TcpListener {
        type Marker = crate::bindings::net::TcpListener::Instance;
    }
    impl ::baml_native_rt::RustClassBacking for crate::net::UdpSocket {
        type Marker = crate::bindings::net::UdpSocket::Instance;
    }
}

#[cfg(not(test))]
use std::ffi::c_void;
use std::{cell::Cell, io, net::Shutdown, sync::atomic::Ordering, time::Duration};

use baml_native_rt::BigInt;
#[cfg(not(test))]
use baml_native_rt::{
    __glue::{self, __ToRawVal as _, RawVal},
    BamlCtx,
};
use bex2_async_io::{
    AsyncTcpListener, AsyncTcpStream, AsyncUdpSocket, PollMode, resolve_socket_addrs, timeout,
};

use crate::bindings::{
    OwnedThrow,
    errors::{Io, Timeout},
    net::{
        Datagram,
        TcpStream::ConnectError,
        UdpSocket::{RecvFromError, SendToError},
    },
    time::Duration as BamlDuration,
};

const MAX_READ_LIMIT: usize = 16 * 1024 * 1024;
const READ_SCRATCH_LEN: usize = 16 * 1024;
const MAX_UDP_DATAGRAM_BYTES: usize = 65_535;

thread_local! {
    /// Reusable per-thread 16 KiB TCP read scratch buffer (never zero-filled per read;
    /// taken out of the `Cell` during each call for re-entrancy safety).
    static TCP_READ_SCRATCH: Cell<Option<Box<[u8; READ_SCRATCH_LEN]>>> = const { Cell::new(None) };
    /// Reusable per-thread 64 KiB UDP receive scratch buffer.
    static UDP_RECV_SCRATCH: Cell<Option<Box<[u8; MAX_UDP_DATAGRAM_BYTES]>>> = const { Cell::new(None) };
}

fn with_tcp_read_scratch<R>(cap: usize, f: impl FnOnce(&mut [u8]) -> R) -> R {
    if cap <= READ_SCRATCH_LEN {
        let mut buf = TCP_READ_SCRATCH.with(|cell| {
            cell.take()
                .unwrap_or_else(|| Box::new([0u8; READ_SCRATCH_LEN]))
        });
        let res = f(&mut buf[..cap]);
        TCP_READ_SCRATCH.with(|cell| {
            cell.set(Some(buf));
        });
        res
    } else {
        let mut buf = vec![0u8; cap];
        f(&mut buf)
    }
}

fn with_udp_recv_scratch<R>(f: impl FnOnce(&mut [u8]) -> R) -> R {
    let mut buf = UDP_RECV_SCRATCH.with(|cell| {
        cell.take()
            .unwrap_or_else(|| Box::new([0u8; MAX_UDP_DATAGRAM_BYTES]))
    });
    let res = f(&mut buf[..]);
    UDP_RECV_SCRATCH.with(|cell| {
        cell.set(Some(buf));
    });
    res
}

pub mod net {
    use std::sync::atomic::{AtomicBool, Ordering};

    use bex2_async_io::{AsyncTcpListener, AsyncTcpStream, AsyncUdpSocket};

    /// Full-duplex zero-Tokio TCP stream (zero `Mutex` — concurrent reads and writes
    /// synchronize independently through `PollDescriptor.{read_waiter, write_waiter}`).
    pub struct TcpStream {
        pub(crate) stream: AsyncTcpStream,
        pub(crate) closed: AtomicBool,
    }

    impl TcpStream {
        pub(crate) fn new(stream: AsyncTcpStream) -> Self {
            Self {
                stream,
                closed: AtomicBool::new(false),
            }
        }

        #[inline]
        pub(crate) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }

    /// Zero-Tokio TCP listener backed by `bex2_netpoll`.
    pub struct TcpListener {
        pub(crate) listener: AsyncTcpListener,
        pub(crate) closed: AtomicBool,
    }

    impl TcpListener {
        pub(crate) fn new(listener: AsyncTcpListener) -> Self {
            Self {
                listener,
                closed: AtomicBool::new(false),
            }
        }

        #[inline]
        pub(crate) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }

    /// Full-duplex zero-Tokio UDP socket backed by `bex2_netpoll`.
    pub struct UdpSocket {
        pub(crate) socket: AsyncUdpSocket,
        pub(crate) closed: AtomicBool,
    }

    impl UdpSocket {
        pub(crate) fn new(socket: AsyncUdpSocket) -> Self {
            Self {
                socket,
                closed: AtomicBool::new(false),
            }
        }

        #[inline]
        pub(crate) fn is_closed(&self) -> bool {
            self.closed.load(Ordering::Acquire)
        }
    }
}

fn io_owned(message: String) -> OwnedThrow<Io::Owned> {
    OwnedThrow::Error(Io::Owned { message })
}

/// Converts signed little-endian two's-complement nanosecond bytes into a
/// timeout duration. Non-positive values mean "no timeout" (`None`).
fn optional_timeout_from_nanos(nanos: &BigInt) -> Option<Duration> {
    let bytes = &nanos.0;
    let &last = bytes.last()?;
    if (last & 0x80) != 0 {
        return None;
    }
    if bytes.len() > 8 && bytes[8..].iter().any(|&b| b != 0) {
        return Some(Duration::from_nanos(u64::MAX));
    }
    let mut buf = [0u8; 8];
    let copy_len = bytes.len().min(8);
    buf[..copy_len].copy_from_slice(&bytes[..copy_len]);
    let val = u64::from_le_bytes(buf);
    (val > 0).then(|| Duration::from_nanos(val))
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

// ============================================================================
// Optimistic Immediate-Completion Fast-Path Shims for TcpStream Data Plane
// ============================================================================

/// Optimistic non-blocking `TcpStream._read(limit)` C-ABI shim:
/// - On immediate data / EOF (`try_read` succeeds): allocates the exact `n`-byte
///   `BytesObject` directly on the worker TLAB (0 `Vec`, 0 16 KiB zero-fill,
///   0 `Box<Future>`, 0 `NativeAsyncOp`, 0 `SwitchFrame`), stores it in
///   `worker.ext.async_fast_result`, and returns null (`op_ptr == null`).
/// - On `WouldBlock` or active cancellation: delegates seamlessly to the standard
///   generated async shim (`glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread`).
///
/// # Safety
/// `ctx` must be a valid active BAML worker context and `argv` must point to two valid
/// `RawVal` arguments (`self: TcpStream`, `limit: int`) rooted for the duration of the call.
#[cfg(not(test))]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_std_net_tcp_read_fast(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut c_void {
    unsafe {
        if __glue::task_is_cancelled(ctx) {
            return crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread(ctx, argv);
        }
        let stream: &crate::net::TcpStream = __glue::borrow_rust_class(__glue::arg(argv, 0));
        if stream.is_closed() {
            let err_raw = Io::Owned {
                message: "TCP stream is closed".to_string(),
            }
            .to_raw(ctx);
            return __glue::set_exception_raw(ctx, err_raw, false);
        }
        let limit = __glue::arg(argv, 1).as_int().unwrap_or(0);
        if limit <= 0 {
            let empty = __glue::alloc_bytes_raw(ctx, &[]);
            return __glue::set_async_fast_result(ctx, empty);
        }
        let cap = usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(MAX_READ_LIMIT);
        if cap > READ_SCRATCH_LEN {
            return crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread(ctx, argv);
        }

        let mut scratch = TCP_READ_SCRATCH.with(|cell| {
            cell.take()
                .unwrap_or_else(|| Box::new([0u8; READ_SCRATCH_LEN]))
        });
        let try_res = stream.stream.try_read(&mut scratch[..cap]);
        // Note: `stream` and `argv` are NOT accessed after this point, so GC allocation
        // in `alloc_bytes_raw` / `Io::Owned::to_raw` is completely safe!
        match try_res {
            Ok(0) => {
                TCP_READ_SCRATCH.with(|cell| cell.set(Some(scratch)));
                __glue::set_async_fast_result(ctx, RawVal::NULL)
            }
            Ok(n) => {
                let bytes_val = __glue::alloc_bytes_raw(ctx, &scratch[..n]);
                TCP_READ_SCRATCH.with(|cell| cell.set(Some(scratch)));
                __glue::set_async_fast_result(ctx, bytes_val)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                TCP_READ_SCRATCH.with(|cell| cell.set(Some(scratch)));
                crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_6__uread(ctx, argv)
            }
            Err(e) => {
                TCP_READ_SCRATCH.with(|cell| cell.set(Some(scratch)));
                let err_raw = Io::Owned {
                    message: format!("TCP read failed: {e}"),
                }
                .to_raw(ctx);
                __glue::set_exception_raw(ctx, err_raw, false)
            }
        }
    }
}

/// Optimistic non-blocking `TcpStream._write_some(bytes)` C-ABI shim:
/// - Borrows `&[u8]` directly from BAML `BytesObject` (`0` `Vec<u8>` copy!).
/// - On immediate write (`try_write` succeeds): stores `n` in `worker.ext.async_fast_result`
///   and returns null (`0` `Box<Future>`, `0` `NativeAsyncOp`, `0` `SwitchFrame`, `0` park!).
/// - On `WouldBlock` or active cancellation: delegates seamlessly to the standard
///   generated async shim (`glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome`).
///
/// # Safety
/// `ctx` must be a valid active BAML worker context and `argv` must point to two valid
/// `RawVal` arguments (`self: TcpStream`, `data: uint8array`) rooted for the duration of the call.
#[cfg(not(test))]
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_std_net_tcp_write_some_fast(
    ctx: *mut BamlCtx,
    argv: *const RawVal,
) -> *mut c_void {
    unsafe {
        if __glue::task_is_cancelled(ctx) {
            return crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome(
                ctx, argv,
            );
        }
        let stream: &crate::net::TcpStream = __glue::borrow_rust_class(__glue::arg(argv, 0));
        if stream.is_closed() {
            let err_raw = Io::Owned {
                message: "TCP stream is closed".to_string(),
            }
            .to_raw(ctx);
            return __glue::set_exception_raw(ctx, err_raw, false);
        }
        let data = __glue::borrow_bytes(__glue::arg(argv, 1));
        match stream.stream.try_write(&data) {
            Ok(n) => {
                let val = RawVal::int(i64::try_from(n).unwrap_or(i64::MAX));
                __glue::set_async_fast_result(ctx, val)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                crate::glue::__baml_rust_M_4_baml_1_3_net_9_TcpStream_13__uwrite_usome(ctx, argv)
            }
            Err(e) => {
                let err_raw = Io::Owned {
                    message: format!("TCP write failed: {e}"),
                }
                .to_raw(ctx);
                __glue::set_exception_raw(ctx, err_raw, false)
            }
        }
    }
}

// ============================================================================
// BEP-092 Trait Implementations (Zero Tokio, Zero Mutex, Direct BexNetPoller)
// ============================================================================

impl crate::bindings::net::TcpListener::Rust for crate::net::TcpListener {
    async fn bind(addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        let listener = AsyncTcpListener::bind(&addr)
            .await
            .map_err(|e| io_owned(format!("Failed to bind TCP listener '{addr}': {e}")))?;
        Ok(Self::new(listener))
    }

    async fn accept(&self) -> Result<crate::net::TcpStream, OwnedThrow<Io::Owned>> {
        if self.is_closed() {
            return Err(io_owned("TCP listener is closed".to_string()));
        }
        let (stream, _) = self.listener.accept().await.map_err(|e| {
            if self.is_closed() {
                io_owned("TCP listener is closed".to_string())
            } else {
                io_owned(format!("TCP accept failed: {e}"))
            }
        })?;
        Ok(crate::net::TcpStream::new(stream))
    }

    async fn local_addr(&self) -> Result<String, OwnedThrow<Io::Owned>> {
        if self.is_closed() {
            return Err(io_owned("TCP listener is closed".to_string()));
        }
        self.listener
            .local_addr()
            .map(|addr| addr.to_string())
            .map_err(|e| io_owned(format!("Failed to read the listener's address: {e}")))
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.listener.close();
        }
        Ok(())
    }
}

impl crate::bindings::net::TcpStream::Rust for crate::net::TcpStream {
    async fn _connect(addr: String, timeout_nanos: BigInt) -> Result<Self, ConnectError> {
        let limit_opt = optional_timeout_from_nanos(&timeout_nanos);
        let stream = if let Some(limit) = limit_opt {
            match timeout(limit, AsyncTcpStream::connect(&addr)).await {
                Ok(Ok(s)) => s,
                Ok(Err(e)) => {
                    return Err(ConnectError::Io(Io::Owned {
                        message: format!("Failed to connect to '{addr}': {e}"),
                    }));
                }
                Err(_) => {
                    return Err(ConnectError::Timeout(Timeout::Owned {
                        message: format!("TCP connect to '{addr}' timed out"),
                        duration: Some(duration_to_owned(limit)),
                        timeout_type: "timeout".to_string(),
                    }));
                }
            }
        } else {
            AsyncTcpStream::connect(&addr).await.map_err(|e| {
                ConnectError::Io(Io::Owned {
                    message: format!("Failed to connect to '{addr}': {e}"),
                })
            })?
        };
        Ok(Self::new(stream))
    }

    async fn _read(&self, limit: i64) -> Result<Option<Vec<u8>>, OwnedThrow<Io::Owned>> {
        if self.is_closed() {
            return Err(io_owned("TCP stream is closed".to_string()));
        }
        if limit <= 0 {
            return Ok(Some(Vec::new()));
        }
        let cap = usize::try_from(limit)
            .unwrap_or(usize::MAX)
            .min(MAX_READ_LIMIT);

        // Zero-buffer-across-await loop: wait for readiness without holding a 16 KiB
        // heap buffer while parked, then read into the thread-local scratch buffer and
        // allocate only the exact `n` received bytes!
        loop {
            // `NB-09`/`NB-10`: Check closed state BEFORE `try_read`, and snapshot
            // `readiness_gen` before the syscall so concurrent readers never miss an edge.
            if self.is_closed() || self.stream.is_closed() {
                return Err(io_owned("TCP stream is closed".to_string()));
            }
            let obs_gen = self.stream.readiness_gen(PollMode::Read);
            let attempt = with_tcp_read_scratch(cap, |buf| match self.stream.try_read(buf) {
                Ok(0) => Ok(None),
                Ok(n) => Ok(Some(buf[..n].to_vec())),
                Err(e) => Err(e),
            });
            match attempt {
                Ok(res) => return Ok(res),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if self.is_closed() || self.stream.is_closed() {
                        return Err(io_owned("TCP stream is closed".to_string()));
                    }
                    self.stream.readable_since(obs_gen).await.map_err(|err| {
                        if self.is_closed() {
                            io_owned("TCP stream is closed".to_string())
                        } else {
                            io_owned(format!("TCP read failed: {err}"))
                        }
                    })?;
                }
                Err(e) => {
                    return Err(if self.is_closed() {
                        io_owned("TCP stream is closed".to_string())
                    } else {
                        io_owned(format!("TCP read failed: {e}"))
                    });
                }
            }
        }
    }

    async fn _write_some(&self, data: Vec<u8>) -> Result<i64, OwnedThrow<Io::Owned>> {
        if self.is_closed() {
            return Err(io_owned("TCP stream is closed".to_string()));
        }
        let n = self.stream.write(&data).await.map_err(|e| {
            if self.is_closed() {
                io_owned("TCP stream is closed".to_string())
            } else {
                io_owned(format!("TCP write failed: {e}"))
            }
        })?;
        Ok(i64::try_from(n).unwrap_or(i64::MAX))
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        if !self.closed.swap(true, Ordering::AcqRel) {
            let _ = self.stream.shutdown(Shutdown::Both);
            self.stream.close();
        }
        Ok(())
    }
}

impl crate::bindings::net::UdpSocket::Rust for crate::net::UdpSocket {
    async fn bind(addr: String) -> Result<Self, OwnedThrow<Io::Owned>> {
        let sock = AsyncUdpSocket::bind(&addr)
            .await
            .map_err(|e| io_owned(format!("Failed to bind UDP socket '{addr}': {e}")))?;
        Ok(Self::new(sock))
    }

    async fn local_addr(&self) -> Result<String, OwnedThrow<Io::Owned>> {
        if self.is_closed() {
            return Err(io_owned("UDP socket is closed".to_string()));
        }
        self.socket
            .local_addr()
            .map(|addr| addr.to_string())
            .map_err(|e| io_owned(format!("Failed to read the socket's address: {e}")))
    }

    async fn _send_to(
        &self,
        data: Vec<u8>,
        addr: String,
        timeout_nanos: BigInt,
    ) -> Result<i64, SendToError> {
        if self.is_closed() {
            return Err(SendToError::Io(Io::Owned {
                message: "UDP socket is closed".to_string(),
            }));
        }
        let limit_opt = optional_timeout_from_nanos(&timeout_nanos);
        let send_fut = async {
            let addrs = resolve_socket_addrs(&addr).await?;
            let target = *addrs.first().ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidInput, "no socket addresses resolved")
            })?;
            self.socket.send_to(&data, target).await
        };
        let sent = if let Some(limit) = limit_opt {
            match timeout(limit, send_fut).await {
                Ok(Ok(n)) => n,
                Ok(Err(e)) => {
                    return Err(SendToError::Io(Io::Owned {
                        message: format!("UDP send_to '{addr}' failed: {e}"),
                    }));
                }
                Err(_) => {
                    return Err(SendToError::Timeout(Timeout::Owned {
                        message: format!("UDP send_to '{addr}' timed out"),
                        duration: Some(duration_to_owned(limit)),
                        timeout_type: "timeout".to_string(),
                    }));
                }
            }
        } else {
            send_fut.await.map_err(|e| {
                SendToError::Io(Io::Owned {
                    message: format!("UDP send_to '{addr}' failed: {e}"),
                })
            })?
        };
        Ok(i64::try_from(sent).unwrap_or(i64::MAX))
    }

    async fn _recv_from(&self, timeout_nanos: BigInt) -> Result<Datagram::Owned, RecvFromError> {
        if self.is_closed() {
            return Err(RecvFromError::Io(Io::Owned {
                message: "UDP socket is closed".to_string(),
            }));
        }
        let limit_opt = optional_timeout_from_nanos(&timeout_nanos);
        let recv_fut = async {
            loop {
                if self.is_closed() || self.socket.is_closed() {
                    return Err(io::Error::new(
                        io::ErrorKind::BrokenPipe,
                        "UDP socket is closed",
                    ));
                }
                let obs_gen = self.socket.readiness_gen(PollMode::Read);
                let attempt = with_udp_recv_scratch(|buf| match self.socket.try_recv_from(buf) {
                    Ok((n, peer)) => Ok((buf[..n].to_vec(), peer)),
                    Err(e) => Err(e),
                });
                match attempt {
                    Ok(pair) => return Ok(pair),
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                        if self.is_closed() || self.socket.is_closed() {
                            return Err(io::Error::new(
                                io::ErrorKind::BrokenPipe,
                                "UDP socket is closed",
                            ));
                        }
                        self.socket.readable_since(obs_gen).await?;
                    }
                    Err(e) => return Err(e),
                }
            }
        };

        let (data, peer) = if let Some(limit) = limit_opt {
            match timeout(limit, recv_fut).await {
                Ok(Ok(res)) => res,
                Ok(Err(e)) => {
                    return Err(RecvFromError::Io(Io::Owned {
                        message: format!("UDP recv_from failed: {e}"),
                    }));
                }
                Err(_) => {
                    return Err(RecvFromError::Timeout(Timeout::Owned {
                        message: "UDP recv_from timed out".to_string(),
                        duration: Some(duration_to_owned(limit)),
                        timeout_type: "timeout".to_string(),
                    }));
                }
            }
        } else {
            recv_fut.await.map_err(|e| {
                RecvFromError::Io(Io::Owned {
                    message: format!("UDP recv_from failed: {e}"),
                })
            })?
        };

        Ok(Datagram::Owned {
            data,
            addr: peer.to_string(),
        })
    }

    async fn close(&self) -> Result<(), OwnedThrow<Io::Owned>> {
        if !self.closed.swap(true, Ordering::AcqRel) {
            self.socket.close();
        }
        Ok(())
    }
}

#[cfg(test)]
#[allow(
    clippy::used_underscore_items,
    clippy::items_after_statements,
    unsafe_code
)]
mod tests {
    #[cfg(unix)]
    extern crate bex2_runtime;

    #[cfg(unix)]
    use std::{
        future::Future,
        ptr,
        sync::{
            Arc, Condvar, Mutex,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    #[cfg(unix)]
    use bex2_abi::{OSWorker, Runtime};
    #[cfg(unix)]
    use bex2_async_io::spawn_native;
    #[cfg(unix)]
    use bex2_heap::StackMaps;
    #[cfg(unix)]
    use bex2_heap_types::Value;
    #[cfg(unix)]
    use bex2_scheduler::{BexScheduler, task_sleep_ns};

    use super::*;
    #[cfg(unix)]
    use crate::bindings::net::{
        TcpListener::Rust as _, TcpStream::Rust as _, UdpSocket::Rust as _,
    };

    #[cfg(unix)]
    static TEST_SCHED_LOCK: Mutex<()> = Mutex::new(());
    #[cfg(unix)]
    static STOP_FLAG_PTR: AtomicUsize = AtomicUsize::new(0);

    #[cfg(unix)]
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

    fn bigint_i64(n: i64) -> BigInt {
        BigInt(n.to_le_bytes().to_vec())
    }

    #[test]
    fn timeout_nanos_parsing() {
        assert_eq!(optional_timeout_from_nanos(&BigInt(vec![])), None);
        assert_eq!(optional_timeout_from_nanos(&bigint_i64(0)), None);
        assert_eq!(optional_timeout_from_nanos(&bigint_i64(-100)), None);
        assert_eq!(
            optional_timeout_from_nanos(&bigint_i64(5_000_000)),
            Some(Duration::from_millis(5))
        );
    }

    #[cfg(unix)]
    #[test]
    fn tcp_loopback_echo() {
        run_on_bex_scheduler(2, async {
            let listener = crate::net::TcpListener::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            let addr = listener.listener.local_addr().unwrap().to_string();

            let server_done = Arc::new(AtomicBool::new(false));
            let server_done_bg = Arc::clone(&server_done);
            let _server = spawn_native(async move {
                let peer = listener.accept().await.unwrap();
                let data = peer._read(64).await.unwrap().unwrap();
                assert_eq!(data, b"ping");
                peer._write_some(b"pong".to_vec()).await.unwrap();
                peer.close().await.unwrap();
                listener.close().await.unwrap();
                server_done_bg.store(true, Ordering::Release);
            });

            let client = crate::net::TcpStream::_connect(addr, bigint_i64(2_000_000_000))
                .await
                .unwrap();
            assert_eq!(client._write_some(b"ping".to_vec()).await.unwrap(), 4);
            assert_eq!(client._read(64).await.unwrap(), Some(b"pong".to_vec()));
            assert_eq!(client._read(64).await.unwrap(), None);
            client.close().await.unwrap();

            while !server_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn tcp_listener_bind_and_close() {
        run_on_bex_scheduler(2, async {
            let listener = crate::net::TcpListener::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            let addr = listener.local_addr().await.unwrap();
            assert!(
                addr.starts_with("127.0.0.1:") && !addr.ends_with(":0"),
                "{addr}"
            );
            listener.close().await.unwrap();
            listener.close().await.unwrap();
            assert!(listener.local_addr().await.is_err());
        });
    }

    #[cfg(unix)]
    #[test]
    fn tcp_full_duplex_backpressure_zero_deadlock() {
        run_on_bex_scheduler(4, async {
            let listener = crate::net::TcpListener::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            let addr = listener.listener.local_addr().unwrap().to_string();

            const TOTAL_BYTES: usize = 512 * 1024;
            let client_to_server: Vec<u8> = (0..TOTAL_BYTES)
                .map(|i| u8::try_from((i * 31 + 7) & 0xFF).unwrap())
                .collect();
            let server_to_client: Vec<u8> = (0..TOTAL_BYTES)
                .map(|i| u8::try_from((i * 17 + 13) & 0xFF).unwrap())
                .collect();
            let expected_c2s = client_to_server.clone();
            let expected_s2c = server_to_client.clone();

            let server_ok = Arc::new(AtomicBool::new(false));
            let server_ok_bg = Arc::clone(&server_ok);
            let _server = spawn_native(async move {
                let peer = Arc::new(listener.accept().await.unwrap());
                // Shrink socket buffers to force kernel backpressure in both directions!
                let _ = peer.stream.set_send_buffer_size(8 * 1024);
                let _ = peer.stream.set_recv_buffer_size(8 * 1024);

                let writer_peer = Arc::clone(&peer);
                let write_done = Arc::new(AtomicBool::new(false));
                let write_done_bg = Arc::clone(&write_done);
                let _w = spawn_native(async move {
                    let mut off = 0;
                    while off < server_to_client.len() {
                        let end = (off + 4096).min(server_to_client.len());
                        let n = writer_peer
                            ._write_some(server_to_client[off..end].to_vec())
                            .await
                            .unwrap();
                        assert!(n > 0);
                        off += usize::try_from(n).unwrap();
                    }
                    write_done_bg.store(true, Ordering::Release);
                });

                // Concurrently read on the EXACT same `std_net::net::TcpStream`!
                let mut got = Vec::with_capacity(TOTAL_BYTES);
                while got.len() < TOTAL_BYTES {
                    let chunk = peer._read(4096).await.unwrap().expect("unexpected EOF");
                    got.extend_from_slice(&chunk);
                }
                assert_eq!(got, expected_c2s);

                while !write_done.load(Ordering::Acquire) {
                    bex2_async_io::sleep(Duration::from_millis(1)).await;
                }
                peer.close().await.unwrap();
                listener.close().await.unwrap();
                server_ok_bg.store(true, Ordering::Release);
            });

            let client = Arc::new(
                crate::net::TcpStream::_connect(addr, bigint_i64(5_000_000_000))
                    .await
                    .unwrap(),
            );
            let _ = client.stream.set_send_buffer_size(8 * 1024);
            let _ = client.stream.set_recv_buffer_size(8 * 1024);

            let writer_client = Arc::clone(&client);
            let client_write_done = Arc::new(AtomicBool::new(false));
            let client_write_done_bg = Arc::clone(&client_write_done);
            let _cw = spawn_native(async move {
                let mut off = 0;
                while off < client_to_server.len() {
                    let end = (off + 4096).min(client_to_server.len());
                    let n = writer_client
                        ._write_some(client_to_server[off..end].to_vec())
                        .await
                        .unwrap();
                    assert!(n > 0);
                    off += usize::try_from(n).unwrap();
                }
                client_write_done_bg.store(true, Ordering::Release);
            });

            // Simultaneously read on the SAME `std_net::net::TcpStream` while writer hammers it!
            let mut got = Vec::with_capacity(TOTAL_BYTES);
            while got.len() < TOTAL_BYTES {
                let chunk = client._read(4096).await.unwrap().expect("unexpected EOF");
                got.extend_from_slice(&chunk);
            }
            assert_eq!(got, expected_s2c);

            while !client_write_done.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
            client.close().await.unwrap();
            while !server_ok.load(Ordering::Acquire) {
                bex2_async_io::sleep(Duration::from_millis(1)).await;
            }
        });
    }

    #[cfg(unix)]
    #[test]
    fn udp_loopback_send_recv_and_timeout() {
        run_on_bex_scheduler(2, async {
            let recv_sock = crate::net::UdpSocket::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();
            let recv_addr = recv_sock.socket.local_addr().unwrap().to_string();
            let send_sock = crate::net::UdpSocket::bind("127.0.0.1:0".to_string())
                .await
                .unwrap();

            let sent = send_sock
                ._send_to(b"hello udp".to_vec(), recv_addr, bigint_i64(0))
                .await
                .unwrap();
            assert_eq!(sent, 9);

            let dg = recv_sock
                ._recv_from(bigint_i64(1_000_000_000))
                .await
                .unwrap();
            assert_eq!(dg.data, b"hello udp");
            assert!(dg.addr.starts_with("127.0.0.1:"));

            // Recv with short timeout on quiet socket times out cleanly.
            let err = recv_sock
                ._recv_from(bigint_i64(20_000_000))
                .await
                .unwrap_err();
            assert!(matches!(err, RecvFromError::Timeout(_)));

            send_sock.close().await.unwrap();
            recv_sock.close().await.unwrap();
        });
    }
}
