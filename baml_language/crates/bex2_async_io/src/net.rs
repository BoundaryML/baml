//! Zero-Tokio full-duplex async TCP and UDP sockets built directly on
//! [`bex2_netpoll::BexNetPoller`] and [`bex2_blocking::BlockingPool`].
//!
//! - Sets `O_NONBLOCK`, `FD_CLOEXEC`, `TCP_NODELAY = 1`, `SO_NOSIGPIPE = 1` (macOS/BSD)
//!   / `MSG_NOSIGNAL` (Linux), and `SO_REUSEADDR = 1` on listeners.
//! - True full-duplex concurrent `read` and `write` via independent `PollDescriptor`
//!   `read_waiter` and `write_waiter` words and lock-free `in_flight` refcounting
//!   (**zero `Mutex`**!).
//! - Implements [`hyper::rt::Read`] and [`hyper::rt::Write`] directly on
//!   [`AsyncTcpStream`] (zero extra buffering or copy).

#[cfg(unix)]
use std::os::fd::{BorrowedFd, RawFd};
use std::{
    future::Future,
    io,
    net::{
        IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, SocketAddrV4, SocketAddrV6, ToSocketAddrs,
    },
    pin::{Pin, pin},
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use bex2_netpoll::{Interest, OwnedPollHandle, PollDescriptor, PollMode};
use futures::future::{Either, select};
#[cfg(feature = "hyper")]
use hyper::rt::{Read, ReadBufCursor, Write};

/// Resolves a `"host:port"` string without touching `BlockingPool` when it is already
/// a literal `SocketAddr`; otherwise offloads `getaddrinfo` onto [`bex2_blocking`].
pub async fn resolve_socket_addrs(addr: &str) -> io::Result<Vec<SocketAddr>> {
    if let Ok(sock_addr) = addr.parse::<SocketAddr>() {
        return Ok(vec![sock_addr]);
    }
    let owned = addr.to_owned();
    bex2_blocking::spawn_blocking(move || {
        let addrs: Vec<SocketAddr> = owned.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("could not resolve address: {owned}"),
            ));
        }
        Ok(addrs)
    })
    .await
}

// ============================================================================
// Unix Socket Syscall Helpers
// ============================================================================

#[cfg(unix)]
mod sys_sock {
    use std::ptr;

    use super::{
        IpAddr, Ipv4Addr, Ipv6Addr, RawFd, Shutdown, SocketAddr, SocketAddrV4, SocketAddrV6, io,
    };

    #[cfg(target_os = "linux")]
    pub(super) const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
    #[cfg(not(target_os = "linux"))]
    pub(super) const SEND_FLAGS: libc::c_int = 0;

    pub(super) fn configure_nonblocking_cloexec(fd: RawFd) -> io::Result<()> {
        // SAFETY: Valid `fd`.
        let fl = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        if fl < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Valid `fd`.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Valid `fd`.
        let fd_fl = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if fd_fl >= 0 {
            // SAFETY: Valid `fd`.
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
        {
            let one: libc::c_int = 1;
            // SAFETY: Valid `fd` and `c_int` option value.
            let _ = unsafe {
                libc::setsockopt(
                    fd,
                    libc::SOL_SOCKET,
                    libc::SO_NOSIGPIPE,
                    (&raw const one).cast(),
                    size_of::<libc::c_int>() as libc::socklen_t,
                )
            };
        }
        Ok(())
    }

    pub(super) fn set_tcp_nodelay(fd: RawFd, nodelay: bool) -> io::Result<()> {
        let val: libc::c_int = i32::from(nodelay);
        // SAFETY: Valid `fd` and `c_int` option value.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::IPPROTO_TCP,
                libc::TCP_NODELAY,
                (&raw const val).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn set_reuse_addr(fd: RawFd) -> io::Result<()> {
        let one: libc::c_int = 1;
        // SAFETY: Valid `fd` and `c_int` option value.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&raw const one).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn set_sock_buf_size(fd: RawFd, opt: libc::c_int, size: usize) -> io::Result<()> {
        let val: libc::c_int = i32::try_from(size).unwrap_or(i32::MAX);
        // SAFETY: Valid `fd` and `c_int` option value.
        if unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                opt,
                (&raw const val).cast(),
                size_of::<libc::c_int>() as libc::socklen_t,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn take_so_error(fd: RawFd) -> io::Result<Option<io::Error>> {
        let mut err: libc::c_int = 0;
        let mut len = size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: Valid `fd` and initialized out-parameters.
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                (&raw mut err).cast(),
                &raw mut len,
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        if err == 0 {
            Ok(None)
        } else {
            Ok(Some(io::Error::from_raw_os_error(err)))
        }
    }

    pub(super) fn create_socket(addr: SocketAddr, sock_type: libc::c_int) -> io::Result<RawFd> {
        let domain = match addr {
            SocketAddr::V4(_) => libc::AF_INET,
            SocketAddr::V6(_) => libc::AF_INET6,
        };
        #[cfg(target_os = "linux")]
        let ty = sock_type | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC;
        #[cfg(not(target_os = "linux"))]
        let ty = sock_type;

        // SAFETY: Valid `socket()` arguments.
        let fd = unsafe { libc::socket(domain, ty, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        if let Err(e) = configure_nonblocking_cloexec(fd) {
            // SAFETY: Closing newly created `fd` on error.
            unsafe { libc::close(fd) };
            return Err(e);
        }
        Ok(fd)
    }

    pub(super) fn socket_addr_to_storage(
        addr: SocketAddr,
    ) -> (libc::sockaddr_storage, libc::socklen_t) {
        // SAFETY: Zeroed `sockaddr_storage` is valid for initializing IPv4/IPv6 fields.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        match addr {
            SocketAddr::V4(v4) => {
                let sa = libc::sockaddr_in {
                    #[cfg(any(
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                        target_os = "dragonfly"
                    ))]
                    sin_len: size_of::<libc::sockaddr_in>() as u8,
                    sin_family: libc::AF_INET as libc::sa_family_t,
                    sin_port: v4.port().to_be(),
                    sin_addr: libc::in_addr {
                        s_addr: u32::from_ne_bytes(v4.ip().octets()),
                    },
                    sin_zero: [0; 8],
                };
                // SAFETY: `sockaddr_in` fits inside `sockaddr_storage`.
                unsafe {
                    (&raw mut storage).cast::<libc::sockaddr_in>().write(sa);
                }
                (storage, size_of::<libc::sockaddr_in>() as libc::socklen_t)
            }
            SocketAddr::V6(v6) => {
                let sa = libc::sockaddr_in6 {
                    #[cfg(any(
                        target_os = "macos",
                        target_os = "ios",
                        target_os = "freebsd",
                        target_os = "netbsd",
                        target_os = "openbsd",
                        target_os = "dragonfly"
                    ))]
                    sin6_len: size_of::<libc::sockaddr_in6>() as u8,
                    sin6_family: libc::AF_INET6 as libc::sa_family_t,
                    sin6_port: v6.port().to_be(),
                    sin6_flowinfo: v6.flowinfo(),
                    sin6_addr: libc::in6_addr {
                        s6_addr: v6.ip().octets(),
                    },
                    sin6_scope_id: v6.scope_id(),
                };
                // SAFETY: `sockaddr_in6` fits inside `sockaddr_storage`.
                unsafe {
                    (&raw mut storage).cast::<libc::sockaddr_in6>().write(sa);
                }
                (storage, size_of::<libc::sockaddr_in6>() as libc::socklen_t)
            }
        }
    }

    pub(super) fn storage_to_socket_addr(
        storage: &libc::sockaddr_storage,
        len: libc::socklen_t,
    ) -> io::Result<SocketAddr> {
        match i32::from(storage.ss_family) {
            libc::AF_INET if (len as usize) >= size_of::<libc::sockaddr_in>() => {
                // SAFETY: Checked family and length.
                let sa = unsafe { *ptr::from_ref(storage).cast::<libc::sockaddr_in>() };
                let ip = Ipv4Addr::from(sa.sin_addr.s_addr.to_ne_bytes());
                let port = u16::from_be(sa.sin_port);
                Ok(SocketAddr::V4(SocketAddrV4::new(ip, port)))
            }
            libc::AF_INET6 if (len as usize) >= size_of::<libc::sockaddr_in6>() => {
                // SAFETY: Checked family and length.
                let sa = unsafe { *ptr::from_ref(storage).cast::<libc::sockaddr_in6>() };
                let ip = Ipv6Addr::from(sa.sin6_addr.s6_addr);
                let port = u16::from_be(sa.sin6_port);
                Ok(SocketAddr::V6(SocketAddrV6::new(
                    ip,
                    port,
                    sa.sin6_flowinfo,
                    sa.sin6_scope_id,
                )))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "unsupported socket address family",
            )),
        }
    }

    pub(super) fn getsockname(fd: RawFd) -> io::Result<SocketAddr> {
        // SAFETY: Zeroed storage.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: Valid `fd` and out storage.
        if unsafe { libc::getsockname(fd, (&raw mut storage).cast(), &raw mut len) } < 0 {
            return Err(io::Error::last_os_error());
        }
        storage_to_socket_addr(&storage, len)
    }

    pub(super) fn getpeername(fd: RawFd) -> io::Result<SocketAddr> {
        // SAFETY: Zeroed storage.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: Valid `fd` and out storage.
        if unsafe { libc::getpeername(fd, (&raw mut storage).cast(), &raw mut len) } < 0 {
            return Err(io::Error::last_os_error());
        }
        storage_to_socket_addr(&storage, len)
    }

    pub(super) fn shutdown_fd(fd: RawFd, how: Shutdown) -> io::Result<()> {
        let how_c = match how {
            Shutdown::Read => libc::SHUT_RD,
            Shutdown::Write => libc::SHUT_WR,
            Shutdown::Both => libc::SHUT_RDWR,
        };
        // SAFETY: Valid `fd` and `shutdown` constant.
        if unsafe { libc::shutdown(fd, how_c) } < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(libc::ENOTCONN) {
                return Err(err);
            }
        }
        Ok(())
    }

    pub(super) fn default_any_addr(v6: bool) -> SocketAddr {
        if v6 {
            SocketAddr::new(IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)
        } else {
            SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)
        }
    }
}

// ============================================================================
// Shared Generation-Checked SocketInner (True Full-Duplex, OwnedPollHandle)
// ============================================================================

struct SocketInner {
    handle: OwnedPollHandle,
}

impl SocketInner {
    #[cfg(unix)]
    fn register(fd: RawFd, interest: Interest) -> io::Result<Arc<Self>> {
        let handle = OwnedPollHandle::register(fd, interest)?;
        Ok(Arc::new(Self { handle }))
    }

    #[inline]
    fn close(&self) {
        self.handle.close();
    }
}

// ============================================================================
// AsyncTcpStream (True Full-Duplex, Zero Mutex, hyper::rt::Read + Write)
// ============================================================================

/// Zero-Tokio full-duplex asynchronous TCP stream over [`bex2_netpoll::BexNetPoller`].
pub struct AsyncTcpStream {
    inner: Arc<SocketInner>,
    #[cfg(feature = "hyper")]
    hyper_read_waker: u64,
    #[cfg(feature = "hyper")]
    hyper_write_waker: u64,
}

impl Clone for AsyncTcpStream {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
            #[cfg(feature = "hyper")]
            hyper_read_waker: 0,
            #[cfg(feature = "hyper")]
            hyper_write_waker: 0,
        }
    }
}

#[cfg(feature = "hyper")]
impl Drop for AsyncTcpStream {
    fn drop(&mut self) {
        if self.hyper_read_waker != 0 {
            let _ = self
                .inner
                .handle
                .clear_waker(PollMode::Read, self.hyper_read_waker);
        }
        if self.hyper_write_waker != 0 {
            let _ = self
                .inner
                .handle
                .clear_waker(PollMode::Write, self.hyper_write_waker);
        }
    }
}

/// Owned read half of an [`AsyncTcpStream`] (shares generation-checked `OwnedPollHandle`).
pub struct AsyncTcpReadHalf {
    inner: Arc<SocketInner>,
}

/// Owned write half of an [`AsyncTcpStream`] (shares generation-checked `OwnedPollHandle`).
pub struct AsyncTcpWriteHalf {
    inner: Arc<SocketInner>,
}

/// How long the address family resolved first has to connect before the other
/// is tried too: the default of hyper-util's `HttpConnector`, and of reqwest.
const FALLBACK_DELAY: Duration = Duration::from_millis(300);

/// Tries `addrs` one after another, each within an equal share of `limit`.
/// Returns the first error if none connects.
async fn connect_in_turn<T, F: Future<Output = io::Result<T>>>(
    addrs: Vec<SocketAddr>,
    limit: Option<Duration>,
    open: &impl Fn(SocketAddr) -> F,
) -> io::Result<T> {
    let share = limit.map(|limit| limit / u32::try_from(addrs.len()).unwrap_or(u32::MAX).max(1));
    let mut first_err = None;
    for addr in addrs {
        let result = match share {
            Some(share) => crate::timeout(share, open(addr))
                .await
                .unwrap_or_else(|elapsed| Err(io::Error::new(io::ErrorKind::TimedOut, elapsed))),
            None => open(addr).await,
        };
        match result {
            Ok(stream) => return Ok(stream),
            Err(e) => first_err = first_err.or(Some(e)),
        }
    }
    Err(first_err.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, "no socket addresses resolved")
    }))
}

impl AsyncTcpStream {
    #[inline]
    fn from_inner(inner: Arc<SocketInner>) -> Self {
        Self {
            inner,
            #[cfg(feature = "hyper")]
            hyper_read_waker: 0,
            #[cfg(feature = "hyper")]
            hyper_write_waker: 0,
        }
    }

    /// Connects asynchronously to `addr` (`"host:port"`), offloading DNS lookup via
    /// [`bex2_blocking`] only when `addr` is not already a literal IP:port.
    pub async fn connect(addr: &str) -> io::Result<Self> {
        Self::connect_with_limit(addr, None).await
    }

    /// [`Self::connect`], trying a host's addresses as hyper-util's
    /// `HttpConnector` does: the family resolved first, then, after
    /// 300ms or a failure, the other one alongside it. Each
    /// address of a family gets an equal share of `limit`, so one that never
    /// answers leaves time for the next. The caller bounds the whole connect.
    pub async fn connect_with_limit(addr: &str, limit: Option<Duration>) -> io::Result<Self> {
        Self::connect_any(resolve_socket_addrs(addr).await?, limit, Self::connect_addr).await
    }

    /// Connects to the first of `addrs` that answers, opening each with `open`.
    /// Public for this crate's tests, which have no unreachable address to use.
    #[doc(hidden)]
    pub async fn connect_any<T, F: Future<Output = io::Result<T>>>(
        addrs: Vec<SocketAddr>,
        limit: Option<Duration>,
        open: impl Fn(SocketAddr) -> F,
    ) -> io::Result<T> {
        let prefers_v6 = addrs.first().is_some_and(SocketAddr::is_ipv6);
        let (preferred, fallback): (Vec<_>, Vec<_>) = addrs
            .into_iter()
            .partition(|addr| addr.is_ipv6() == prefers_v6);
        if fallback.is_empty() {
            return connect_in_turn(preferred, limit, &open).await;
        }

        let preferred = pin!(connect_in_turn(preferred, limit, &open));
        let fallback = pin!(connect_in_turn(fallback, limit, &open));
        let (result, other) = match select(preferred, crate::sleep(FALLBACK_DELAY)).await {
            Either::Left((result, _)) => (result, Either::Right(fallback)),
            Either::Right(((), preferred)) => select(preferred, fallback).await.factor_first(),
        };
        match result {
            Ok(stream) => Ok(stream),
            Err(_) => other.await,
        }
    }

    /// Connects asynchronously to a literal [`SocketAddr`] (zero blocking-pool hops!).
    #[cfg(unix)]
    pub async fn connect_addr(addr: SocketAddr) -> io::Result<Self> {
        let fd = sys_sock::create_socket(addr, libc::SOCK_STREAM)?;
        let _ = sys_sock::set_tcp_nodelay(fd, true);

        let (storage, len) = sys_sock::socket_addr_to_storage(addr);
        // Issue non-blocking `connect()` BEFORE registering `fd` with `kqueue`/`epoll` so
        // macOS `kqueue` never fires a spurious pre-connect `EVFILT_WRITE` / `EV_EOF`.
        // SAFETY: Valid non-blocking `fd` and `sockaddr`.
        let rc = unsafe { libc::connect(fd, (&raw const storage).cast(), len) };

        let in_progress = if rc == 0 {
            false
        } else {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EINPROGRESS)
                || err.kind() == io::ErrorKind::WouldBlock
            {
                true
            } else {
                // SAFETY: Not registered in poller; close owned `fd`.
                unsafe { libc::close(fd) };
                return Err(err);
            }
        };

        let inner = match SocketInner::register(fd, Interest::ReadWrite) {
            Ok(inner) => inner,
            Err(e) => {
                // SAFETY: Not registered in poller; close owned `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };

        if in_progress {
            // Poll connect completion using `SO_ERROR` + `getpeername` + `EVFILT_WRITE`/`EPOLLOUT`
            // so edge-triggered wakeups never re-park once the TCP handshake completes.
            ConnectFuture {
                inner: &inner,
                registered_waker: 0,
            }
            .await?;
        }
        Ok(Self::from_inner(inner))
    }

    #[cfg(windows)]
    pub async fn connect_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncTcpStream Windows backend not yet wired",
        ))
    }

    /// Splits this stream into independent read and write halves sharing the same
    /// generation-checked [`OwnedPollHandle`].
    #[inline]
    pub fn split(&self) -> (AsyncTcpReadHalf, AsyncTcpWriteHalf) {
        (
            AsyncTcpReadHalf {
                inner: Arc::clone(&self.inner),
            },
            AsyncTcpWriteHalf {
                inner: Arc::clone(&self.inner),
            },
        )
    }

    /// Returns the underlying non-moving [`PollDescriptor`] pointer (for `std_net` `baml_rt_net_wait`).
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDescriptor {
        self.inner.handle.poll_desc()
    }

    /// Returns `true` if this stream's descriptor has been closed.
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    /// Returns the raw OS file descriptor (`-1` if closed).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        self.inner.handle.raw_fd()
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` for `mode`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        self.inner.handle.readiness_gen(mode)
    }

    /// Explicitly closes this socket immediately, waking any concurrent readers/writers.
    #[inline]
    pub fn close(&self) {
        self.inner.close();
    }

    /// Returns the local bound socket address.
    #[cfg(unix)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::getsockname(guard.raw_fd() as RawFd)
    }

    #[cfg(windows)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Returns the remote peer socket address.
    #[cfg(unix)]
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::getpeername(guard.raw_fd() as RawFd)
    }

    #[cfg(windows)]
    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Configures `TCP_NODELAY`.
    #[cfg(unix)]
    pub fn set_nodelay(&self, nodelay: bool) -> io::Result<()> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::set_tcp_nodelay(guard.raw_fd() as RawFd, nodelay)
    }

    #[cfg(windows)]
    pub fn set_nodelay(&self, _nodelay: bool) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Has the kernel probe the connection once it is idle for `time`, every
    /// `interval`, and fail it after `retries` unanswered probes. OpenBSD only
    /// has system-wide settings for these, so there it just turns probes on.
    #[cfg(unix)]
    #[cfg_attr(target_os = "openbsd", allow(unused_variables))]
    pub fn set_keepalive(
        &self,
        time: Duration,
        interval: Duration,
        retries: u32,
    ) -> io::Result<()> {
        let guard = self.inner.handle.try_acquire()?;
        // SAFETY: `guard` keeps the descriptor open while it is borrowed.
        let fd = unsafe { BorrowedFd::borrow_raw(guard.raw_fd() as RawFd) };
        let socket = socket2::SockRef::from(&fd);
        #[cfg(target_os = "openbsd")]
        return socket.set_keepalive(true);
        #[cfg(not(target_os = "openbsd"))]
        socket.set_tcp_keepalive(
            &socket2::TcpKeepalive::new()
                .with_time(time)
                .with_interval(interval)
                .with_retries(retries),
        )
    }

    /// Whether [`Self::set_keepalive`] is in effect.
    #[cfg(unix)]
    pub fn keepalive(&self) -> io::Result<bool> {
        let guard = self.inner.handle.try_acquire()?;
        // SAFETY: `guard` keeps the descriptor open while it is borrowed.
        let fd = unsafe { BorrowedFd::borrow_raw(guard.raw_fd() as RawFd) };
        socket2::SockRef::from(&fd).keepalive()
    }

    #[cfg(windows)]
    pub fn set_keepalive(
        &self,
        _time: Duration,
        _interval: Duration,
        _retries: u32,
    ) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Configures `SO_RCVBUF` (useful for backpressure testing).
    #[cfg(unix)]
    pub fn set_recv_buffer_size(&self, size: usize) -> io::Result<()> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::set_sock_buf_size(guard.raw_fd() as RawFd, libc::SO_RCVBUF, size)
    }

    #[cfg(windows)]
    pub fn set_recv_buffer_size(&self, _size: usize) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Configures `SO_SNDBUF` (useful for backpressure testing).
    #[cfg(unix)]
    pub fn set_send_buffer_size(&self, size: usize) -> io::Result<()> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::set_sock_buf_size(guard.raw_fd() as RawFd, libc::SO_SNDBUF, size)
    }

    #[cfg(windows)]
    pub fn set_send_buffer_size(&self, _size: usize) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Shuts down the read, write, or both halves of the TCP connection.
    #[cfg(unix)]
    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::shutdown_fd(guard.raw_fd() as RawFd, how)
    }

    #[cfg(windows)]
    pub fn shutdown(&self, _how: Shutdown) -> io::Result<()> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    #[cfg(unix)]
    fn try_read_with_gen(&self, buf: &mut [u8]) -> Result<usize, (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Read);
        let fd = guard.raw_fd() as RawFd;
        loop {
            // SAFETY: Holding generation-checked `in_flight` ref; `buf` is valid writable memory.
            let n = unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) };
            if n >= 0 {
                return Ok(n as usize);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Read, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    /// Optimistic non-blocking read (0 locks, 0 parks, 0 allocations when kernel buffer has data).
    #[cfg(unix)]
    pub fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.try_read_with_gen(buf).map_err(|(e, _)| e)
    }

    /// Optimistic non-blocking read directly into raw uninitialized buffer memory.
    #[cfg(all(unix, feature = "hyper"))]
    fn try_read_raw_with_gen(&self, dst: *mut u8, len: usize) -> Result<usize, (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Read);
        let fd = guard.raw_fd() as RawFd;
        loop {
            // SAFETY: Holding `in_flight` ref; caller guarantees `dst..dst+len` is writable.
            let n = unsafe { libc::recv(fd, dst.cast(), len, 0) };
            if n >= 0 {
                return Ok(n as usize);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Read, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    #[cfg(windows)]
    fn try_read_with_gen(&self, _buf: &mut [u8]) -> Result<usize, (io::Error, u64)> {
        Err((io::Error::new(io::ErrorKind::Unsupported, "unsupported"), 0))
    }

    #[cfg(windows)]
    pub fn try_read(&self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    #[cfg(unix)]
    fn try_write_with_gen(&self, buf: &[u8]) -> Result<usize, (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Write);
        let fd = guard.raw_fd() as RawFd;
        loop {
            // SAFETY: Holding generation-checked `in_flight` ref; `buf` is valid readable memory.
            let n = unsafe { libc::send(fd, buf.as_ptr().cast(), buf.len(), sys_sock::SEND_FLAGS) };
            if n >= 0 {
                return Ok(n as usize);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Write, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    /// Optimistic non-blocking write (0 locks, 0 parks, 0 allocations when send buffer has space).
    #[cfg(unix)]
    pub fn try_write(&self, buf: &[u8]) -> io::Result<usize> {
        self.try_write_with_gen(buf).map_err(|(e, _)| e)
    }

    #[cfg(windows)]
    fn try_write_with_gen(&self, _buf: &[u8]) -> Result<usize, (io::Error, u64)> {
        Err((io::Error::new(io::ErrorKind::Unsupported, "unsupported"), 0))
    }

    #[cfg(windows)]
    pub fn try_write(&self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Asynchronously reads up to `buf.len()` bytes (`0` = EOF). Safe to run concurrently
    /// with [`Self::write`] on the exact same [`AsyncTcpStream`]!
    pub async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        ReadSliceFuture {
            stream: self,
            buf,
            registered_waker: 0,
        }
        .await
    }

    /// Asynchronously writes some bytes from `buf`. Safe to run concurrently with
    /// [`Self::read`] on the exact same [`AsyncTcpStream`]!
    pub async fn write(&self, buf: &[u8]) -> io::Result<usize> {
        WriteSliceFuture {
            stream: self,
            buf,
            registered_waker: 0,
        }
        .await
    }

    /// Asynchronously writes every byte in `buf`.
    pub async fn write_all(&self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let n = self.write(buf).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write whole buffer",
                ));
            }
            buf = &buf[n..];
        }
        Ok(())
    }

    /// Asynchronously reads `buf.len()` exact bytes.
    pub async fn read_exact(&self, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let n = self.read(buf).await?;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "failed to fill whole buffer",
                ));
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    /// Waits asynchronously until this socket is readable (zero buffer held across `.await`).
    pub async fn readable(&self) -> io::Result<()> {
        ReadyFuture {
            inner: &self.inner,
            mode: PollMode::Read,
            observed_gen: None,
            registered_waker: 0,
        }
        .await
    }

    /// Waits asynchronously until a readiness edge arrives after `observed_gen`
    /// (snapshotted via [`Self::readiness_gen`] BEFORE `try_read` returned `WouldBlock`).
    pub async fn readable_since(&self, observed_gen: u64) -> io::Result<()> {
        ReadyFuture {
            inner: &self.inner,
            mode: PollMode::Read,
            observed_gen: Some(observed_gen),
            registered_waker: 0,
        }
        .await
    }

    /// Waits asynchronously until this socket is writable.
    pub async fn writable(&self) -> io::Result<()> {
        ReadyFuture {
            inner: &self.inner,
            mode: PollMode::Write,
            observed_gen: None,
            registered_waker: 0,
        }
        .await
    }
}

struct ReadyFuture<'a> {
    inner: &'a SocketInner,
    mode: PollMode,
    observed_gen: Option<u64>,
    registered_waker: u64,
}

impl Future for ReadyFuture<'_> {
    type Output = io::Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let (res, waiter_id) = if let Some(obs_gen) = self.observed_gen {
            self.inner
                .handle
                .poll_ready_since(self.mode, obs_gen, self.registered_waker, cx)
        } else {
            self.inner
                .handle
                .poll_ready(self.mode, self.registered_waker, cx)
        };
        self.registered_waker = waiter_id;
        res
    }
}

impl Drop for ReadyFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .inner
                .handle
                .clear_waker(self.mode, self.registered_waker);
        }
    }
}

impl AsyncTcpReadHalf {
    /// Reads up to `buf.len()` bytes asynchronously.
    pub async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        let stream = AsyncTcpStream::from_inner(Arc::clone(&self.inner));
        stream.read(buf).await
    }

    /// Reads `buf.len()` exact bytes asynchronously.
    pub async fn read_exact(&self, buf: &mut [u8]) -> io::Result<()> {
        let stream = AsyncTcpStream::from_inner(Arc::clone(&self.inner));
        stream.read_exact(buf).await
    }
}

impl AsyncTcpWriteHalf {
    /// Writes some bytes asynchronously.
    pub async fn write(&self, buf: &[u8]) -> io::Result<usize> {
        let stream = AsyncTcpStream::from_inner(Arc::clone(&self.inner));
        stream.write(buf).await
    }

    /// Writes all bytes in `buf` asynchronously.
    pub async fn write_all(&self, buf: &[u8]) -> io::Result<()> {
        let stream = AsyncTcpStream::from_inner(Arc::clone(&self.inner));
        stream.write_all(buf).await
    }

    /// Shuts down the write half of the TCP connection.
    pub fn shutdown(&self) -> io::Result<()> {
        let stream = AsyncTcpStream::from_inner(Arc::clone(&self.inner));
        stream.shutdown(Shutdown::Write)
    }
}

#[cfg(unix)]
struct ConnectFuture<'a> {
    inner: &'a SocketInner,
    registered_waker: u64,
}

#[cfg(unix)]
impl Future for ConnectFuture<'_> {
    type Output = io::Result<()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        loop {
            let (connected, obs_gen) = {
                let guard = match self.inner.handle.try_acquire() {
                    Ok(v) => v,
                    Err(e) => {
                        self.registered_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                };
                let obs_gen = guard.readiness_gen(PollMode::Write);
                let raw_fd = guard.raw_fd() as RawFd;
                if let Some(so_err) = match sys_sock::take_so_error(raw_fd) {
                    Ok(v) => v,
                    Err(e) => {
                        self.registered_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                } {
                    self.registered_waker = 0;
                    return Poll::Ready(Err(so_err));
                }
                let conn = match sys_sock::getpeername(raw_fd) {
                    Ok(_) => true,
                    Err(e) if e.raw_os_error() == Some(libc::ENOTCONN) => {
                        guard.clear_ready_if_gen(PollMode::Write, obs_gen);
                        false
                    }
                    Err(e) => {
                        self.registered_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                };
                (conn, obs_gen)
            };

            if connected {
                self.registered_waker = 0;
                return Poll::Ready(Ok(()));
            }

            let (res, waiter_id) = self.inner.handle.poll_ready_since(
                PollMode::Write,
                obs_gen,
                self.registered_waker,
                cx,
            );
            self.registered_waker = waiter_id;
            match res {
                Poll::Ready(Ok(())) => continue,
                Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

#[cfg(unix)]
impl Drop for ConnectFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .inner
                .handle
                .clear_waker(PollMode::Write, self.registered_waker);
        }
    }
}

struct ReadSliceFuture<'a> {
    stream: &'a AsyncTcpStream,
    buf: &'a mut [u8],
    registered_waker: u64,
}

impl Future for ReadSliceFuture<'_> {
    type Output = io::Result<usize>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.as_mut().get_mut();
        loop {
            match this.stream.try_read_with_gen(this.buf) {
                Ok(n) => {
                    this.registered_waker = 0;
                    return Poll::Ready(Ok(n));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = this.stream.inner.handle.poll_ready_since(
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

impl Drop for ReadSliceFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .stream
                .inner
                .handle
                .clear_waker(PollMode::Read, self.registered_waker);
        }
    }
}

struct WriteSliceFuture<'a> {
    stream: &'a AsyncTcpStream,
    buf: &'a [u8],
    registered_waker: u64,
}

impl Future for WriteSliceFuture<'_> {
    type Output = io::Result<usize>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.as_mut().get_mut();
        loop {
            match this.stream.try_write_with_gen(this.buf) {
                Ok(n) => {
                    this.registered_waker = 0;
                    return Poll::Ready(Ok(n));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = this.stream.inner.handle.poll_ready_since(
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

impl Drop for WriteSliceFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .stream
                .inner
                .handle
                .clear_waker(PollMode::Write, self.registered_waker);
        }
    }
}

#[cfg(feature = "hyper")]
impl Read for AsyncTcpStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut buf: ReadBufCursor<'_>,
    ) -> Poll<Result<(), io::Error>> {
        let this = self.get_mut();
        let cap = buf.remaining();
        if cap == 0 {
            return Poll::Ready(Ok(()));
        }
        #[cfg(unix)]
        {
            loop {
                // SAFETY: `recv` writes `n <= cap` initialized bytes into `unfilled`, and we
                // immediately call `buf.advance(n)` on success.
                let unfilled = unsafe { buf.as_mut() };
                let dst = unfilled.as_mut_ptr().cast::<u8>();
                match this.try_read_raw_with_gen(dst, unfilled.len()) {
                    Ok(n) => {
                        this.hyper_read_waker = 0;
                        // SAFETY: Kernel initialized the first `n` bytes.
                        unsafe { buf.advance(n) };
                        return Poll::Ready(Ok(()));
                    }
                    Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                        let (res, waiter_id) = this.inner.handle.poll_ready_since(
                            PollMode::Read,
                            obs_gen,
                            this.hyper_read_waker,
                            cx,
                        );
                        this.hyper_read_waker = waiter_id;
                        match res {
                            Poll::Ready(Ok(())) => continue,
                            Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                            Poll::Pending => return Poll::Pending,
                        }
                    }
                    Err((e, _)) => {
                        this.hyper_read_waker = 0;
                        return Poll::Ready(Err(e));
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            let _ = (this, cx);
            Poll::Ready(Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "unsupported",
            )))
        }
    }
}

#[cfg(feature = "hyper")]
impl Write for AsyncTcpStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, io::Error>> {
        let this = self.get_mut();
        loop {
            match this.try_write_with_gen(buf) {
                Ok(n) => {
                    this.hyper_write_waker = 0;
                    return Poll::Ready(Ok(n));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = this.inner.handle.poll_ready_since(
                        PollMode::Write,
                        obs_gen,
                        this.hyper_write_waker,
                        cx,
                    );
                    this.hyper_write_waker = waiter_id;
                    match res {
                        Poll::Ready(Ok(())) => continue,
                        Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                        Poll::Pending => return Poll::Pending,
                    }
                }
                Err((e, _)) => {
                    this.hyper_write_waker = 0;
                    return Poll::Ready(Err(e));
                }
            }
        }
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        Poll::Ready(self.shutdown(Shutdown::Write))
    }
}

// ============================================================================
// AsyncTcpListener
// ============================================================================

/// Zero-Tokio asynchronous TCP listener over [`bex2_netpoll::BexNetPoller`].
pub struct AsyncTcpListener {
    inner: Arc<SocketInner>,
}

impl AsyncTcpListener {
    /// Binds a non-blocking TCP listener (`SO_REUSEADDR = 1`, backlog 1024).
    pub async fn bind(addr: &str) -> io::Result<Self> {
        let addrs = resolve_socket_addrs(addr).await?;
        let mut last_err = None;
        for sock_addr in addrs {
            match Self::bind_addr(sock_addr) {
                Ok(listener) => return Ok(listener),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no socket addresses resolved")
        }))
    }

    /// Synchronously binds a non-blocking TCP listener to a literal [`SocketAddr`].
    #[cfg(unix)]
    pub fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let fd = sys_sock::create_socket(addr, libc::SOCK_STREAM)?;
        let _ = sys_sock::set_reuse_addr(fd);
        let (storage, len) = sys_sock::socket_addr_to_storage(addr);
        // SAFETY: Valid `fd` and `sockaddr`.
        if unsafe { libc::bind(fd, (&raw const storage).cast(), len) } < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Close owned `fd` on error.
            unsafe { libc::close(fd) };
            return Err(err);
        }
        // SAFETY: Valid bound `fd`.
        if unsafe { libc::listen(fd, 1024) } < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Close owned `fd` on error.
            unsafe { libc::close(fd) };
            return Err(err);
        }
        let inner = match SocketInner::register(fd, Interest::ReadOnly) {
            Ok(inner) => inner,
            Err(e) => {
                // SAFETY: Not registered; close `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };
        Ok(Self { inner })
    }

    #[cfg(windows)]
    pub fn bind_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncTcpListener Windows backend not yet wired",
        ))
    }

    /// Returns the local bound address (including ephemeral port when bound to `:0`).
    #[cfg(unix)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::getsockname(guard.raw_fd() as RawFd)
    }

    #[cfg(windows)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Returns the underlying non-moving [`PollDescriptor`] pointer.
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDescriptor {
        self.inner.handle.poll_desc()
    }

    /// Returns `true` if this listener's descriptor has been closed.
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    /// Returns the raw OS file descriptor (`-1` if closed).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        self.inner.handle.raw_fd()
    }

    /// Explicitly closes this listener immediately, waking any pending `accept()`.
    #[inline]
    pub fn close(&self) {
        self.inner.close();
    }

    #[cfg(unix)]
    fn try_accept_with_gen(&self) -> Result<(AsyncTcpStream, SocketAddr), (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Read);
        let fd = guard.raw_fd() as RawFd;
        loop {
            // SAFETY: Zeroed storage.
            let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
            let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            // SAFETY: Holding `in_flight` ref on listener `fd`.
            let peer_fd = unsafe { libc::accept(fd, (&raw mut storage).cast(), &raw mut len) };
            if peer_fd >= 0 {
                if let Err(e) = sys_sock::configure_nonblocking_cloexec(peer_fd) {
                    // SAFETY: Closing accepted `peer_fd` on setup error.
                    unsafe { libc::close(peer_fd) };
                    return Err((e, obs_gen));
                }
                let _ = sys_sock::set_tcp_nodelay(peer_fd, true);
                let peer_addr = sys_sock::storage_to_socket_addr(&storage, len)
                    .unwrap_or_else(|_| sys_sock::default_any_addr(false));
                let inner = match SocketInner::register(peer_fd, Interest::ReadWrite) {
                    Ok(inner) => inner,
                    Err(e) => {
                        // SAFETY: Closing unregistered `peer_fd`.
                        unsafe { libc::close(peer_fd) };
                        return Err((e, obs_gen));
                    }
                };
                return Ok((AsyncTcpStream::from_inner(inner), peer_addr));
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Read, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    /// Optimistic non-blocking accept.
    #[cfg(unix)]
    pub fn try_accept(&self) -> io::Result<(AsyncTcpStream, SocketAddr)> {
        self.try_accept_with_gen().map_err(|(e, _)| e)
    }

    #[cfg(windows)]
    fn try_accept_with_gen(&self) -> Result<(AsyncTcpStream, SocketAddr), (io::Error, u64)> {
        Err((io::Error::new(io::ErrorKind::Unsupported, "unsupported"), 0))
    }

    #[cfg(windows)]
    pub fn try_accept(&self) -> io::Result<(AsyncTcpStream, SocketAddr)> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Accepts the next incoming TCP connection asynchronously.
    pub async fn accept(&self) -> io::Result<(AsyncTcpStream, SocketAddr)> {
        AcceptFuture {
            listener: self,
            registered_waker: 0,
        }
        .await
    }
}

struct AcceptFuture<'a> {
    listener: &'a AsyncTcpListener,
    registered_waker: u64,
}

impl Future for AcceptFuture<'_> {
    type Output = io::Result<(AsyncTcpStream, SocketAddr)>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        loop {
            match self.listener.try_accept_with_gen() {
                Ok(pair) => {
                    self.registered_waker = 0;
                    return Poll::Ready(Ok(pair));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = self.listener.inner.handle.poll_ready_since(
                        PollMode::Read,
                        obs_gen,
                        self.registered_waker,
                        cx,
                    );
                    self.registered_waker = waiter_id;
                    match res {
                        Poll::Ready(Ok(())) => continue,
                        Poll::Ready(Err(err)) => return Poll::Ready(Err(err)),
                        Poll::Pending => return Poll::Pending,
                    }
                }
                Err((e, _)) => {
                    self.registered_waker = 0;
                    return Poll::Ready(Err(e));
                }
            }
        }
    }
}

impl Drop for AcceptFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .listener
                .inner
                .handle
                .clear_waker(PollMode::Read, self.registered_waker);
        }
    }
}

// ============================================================================
// AsyncUdpSocket
// ============================================================================

/// Zero-Tokio full-duplex asynchronous UDP socket over [`bex2_netpoll::BexNetPoller`].
#[derive(Clone)]
pub struct AsyncUdpSocket {
    inner: Arc<SocketInner>,
}

impl AsyncUdpSocket {
    /// Binds a non-blocking UDP socket to `addr`.
    pub async fn bind(addr: &str) -> io::Result<Self> {
        let addrs = resolve_socket_addrs(addr).await?;
        let mut last_err = None;
        for sock_addr in addrs {
            match Self::bind_addr(sock_addr) {
                Ok(sock) => return Ok(sock),
                Err(e) => last_err = Some(e),
            }
        }
        Err(last_err.unwrap_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "no socket addresses resolved")
        }))
    }

    /// Synchronously binds a non-blocking UDP socket to a literal [`SocketAddr`].
    #[cfg(unix)]
    pub fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let fd = sys_sock::create_socket(addr, libc::SOCK_DGRAM)?;
        let (storage, len) = sys_sock::socket_addr_to_storage(addr);
        // SAFETY: Valid `fd` and `sockaddr`.
        if unsafe { libc::bind(fd, (&raw const storage).cast(), len) } < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Close owned `fd` on error.
            unsafe { libc::close(fd) };
            return Err(err);
        }
        let inner = match SocketInner::register(fd, Interest::ReadWrite) {
            Ok(inner) => inner,
            Err(e) => {
                // SAFETY: Close unregistered `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };
        Ok(Self { inner })
    }

    #[cfg(windows)]
    pub fn bind_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncUdpSocket Windows backend not yet wired",
        ))
    }

    /// Returns the local bound socket address.
    #[cfg(unix)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.inner.handle.try_acquire()?;
        sys_sock::getsockname(guard.raw_fd() as RawFd)
    }

    #[cfg(windows)]
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Returns the underlying non-moving [`PollDescriptor`] pointer.
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDescriptor {
        self.inner.handle.poll_desc()
    }

    /// Returns `true` if this UDP socket's descriptor has been closed.
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.inner.handle.is_closed()
    }

    /// Returns the raw OS file descriptor (`-1` if closed).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        self.inner.handle.raw_fd()
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` for `mode`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        self.inner.handle.readiness_gen(mode)
    }

    /// Explicitly closes this UDP socket immediately.
    #[inline]
    pub fn close(&self) {
        self.inner.close();
    }

    #[cfg(unix)]
    fn try_send_to_with_gen(
        &self,
        buf: &[u8],
        target: SocketAddr,
    ) -> Result<usize, (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Write);
        let fd = guard.raw_fd() as RawFd;
        let (storage, len) = sys_sock::socket_addr_to_storage(target);
        loop {
            // SAFETY: Holding `in_flight` ref; valid buffer and `sockaddr`.
            let n = unsafe {
                libc::sendto(
                    fd,
                    buf.as_ptr().cast(),
                    buf.len(),
                    sys_sock::SEND_FLAGS,
                    (&raw const storage).cast(),
                    len,
                )
            };
            if n >= 0 {
                return Ok(n as usize);
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Write, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    /// Optimistic non-blocking `sendto`.
    #[cfg(unix)]
    pub fn try_send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        self.try_send_to_with_gen(buf, target).map_err(|(e, _)| e)
    }

    #[cfg(windows)]
    fn try_send_to_with_gen(
        &self,
        _buf: &[u8],
        _target: SocketAddr,
    ) -> Result<usize, (io::Error, u64)> {
        Err((io::Error::new(io::ErrorKind::Unsupported, "unsupported"), 0))
    }

    #[cfg(windows)]
    pub fn try_send_to(&self, _buf: &[u8], _target: SocketAddr) -> io::Result<usize> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    #[cfg(unix)]
    fn try_recv_from_with_gen(
        &self,
        buf: &mut [u8],
    ) -> Result<(usize, SocketAddr), (io::Error, u64)> {
        let guard = self.inner.handle.try_acquire().map_err(|e| (e, 0))?;
        let obs_gen = guard.readiness_gen(PollMode::Read);
        let fd = guard.raw_fd() as RawFd;
        loop {
            // SAFETY: Zeroed storage.
            let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
            let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
            // SAFETY: Holding `in_flight` ref; valid writable buffer and storage.
            let n = unsafe {
                libc::recvfrom(
                    fd,
                    buf.as_mut_ptr().cast(),
                    buf.len(),
                    0,
                    (&raw mut storage).cast(),
                    &raw mut len,
                )
            };
            if n >= 0 {
                let peer =
                    sys_sock::storage_to_socket_addr(&storage, len).map_err(|e| (e, obs_gen))?;
                return Ok((n as usize, peer));
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                if err.kind() == io::ErrorKind::WouldBlock {
                    guard.clear_ready_if_gen(PollMode::Read, obs_gen);
                }
                return Err((err, obs_gen));
            }
        }
    }

    /// Optimistic non-blocking `recvfrom`.
    #[cfg(unix)]
    pub fn try_recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.try_recv_from_with_gen(buf).map_err(|(e, _)| e)
    }

    #[cfg(windows)]
    fn try_recv_from_with_gen(
        &self,
        _buf: &mut [u8],
    ) -> Result<(usize, SocketAddr), (io::Error, u64)> {
        Err((io::Error::new(io::ErrorKind::Unsupported, "unsupported"), 0))
    }

    #[cfg(windows)]
    pub fn try_recv_from(&self, _buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    /// Sends a UDP datagram to `target` asynchronously.
    pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        UdpSendToFuture {
            socket: self,
            buf,
            target,
            registered_waker: 0,
        }
        .await
    }

    /// Receives a UDP datagram asynchronously.
    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        UdpRecvFromFuture {
            socket: self,
            buf,
            registered_waker: 0,
        }
        .await
    }

    /// Waits asynchronously until a UDP datagram is readable (zero buffer held across `.await`).
    pub async fn readable(&self) -> io::Result<()> {
        ReadyFuture {
            inner: &self.inner,
            mode: PollMode::Read,
            observed_gen: None,
            registered_waker: 0,
        }
        .await
    }

    /// Waits asynchronously until a UDP readiness edge arrives after `observed_gen`.
    pub async fn readable_since(&self, observed_gen: u64) -> io::Result<()> {
        ReadyFuture {
            inner: &self.inner,
            mode: PollMode::Read,
            observed_gen: Some(observed_gen),
            registered_waker: 0,
        }
        .await
    }
}

struct UdpSendToFuture<'a> {
    socket: &'a AsyncUdpSocket,
    buf: &'a [u8],
    target: SocketAddr,
    registered_waker: u64,
}

impl Future for UdpSendToFuture<'_> {
    type Output = io::Result<usize>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.as_mut().get_mut();
        loop {
            match this.socket.try_send_to_with_gen(this.buf, this.target) {
                Ok(n) => {
                    this.registered_waker = 0;
                    return Poll::Ready(Ok(n));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = this.socket.inner.handle.poll_ready_since(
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

impl Drop for UdpSendToFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .socket
                .inner
                .handle
                .clear_waker(PollMode::Write, self.registered_waker);
        }
    }
}

struct UdpRecvFromFuture<'a> {
    socket: &'a AsyncUdpSocket,
    buf: &'a mut [u8],
    registered_waker: u64,
}

impl Future for UdpRecvFromFuture<'_> {
    type Output = io::Result<(usize, SocketAddr)>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.as_mut().get_mut();
        loop {
            match this.socket.try_recv_from_with_gen(this.buf) {
                Ok(res) => {
                    this.registered_waker = 0;
                    return Poll::Ready(Ok(res));
                }
                Err((e, obs_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (res, waiter_id) = this.socket.inner.handle.poll_ready_since(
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

impl Drop for UdpRecvFromFuture<'_> {
    fn drop(&mut self) {
        if self.registered_waker != 0 {
            let _ = self
                .socket
                .inner
                .handle
                .clear_waker(PollMode::Read, self.registered_waker);
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;

    use super::*;

    const V6: &str = "[::1]:1";
    const V4: &str = "127.0.0.1:1";

    /// Polls `fut` on this thread; futures here never wait on the scheduler.
    fn now<F: Future>(fut: F) -> F::Output {
        match pin!(fut).poll(&mut Context::from_waker(std::task::Waker::noop())) {
            Poll::Ready(out) => out,
            Poll::Pending => panic!("the connect waited"),
        }
    }

    #[test]
    fn a_failed_family_falls_back_to_the_other_at_once() {
        let tried = Mutex::new(Vec::new());
        let addrs = [V6, "[::2]:1", V4].map(|a| a.parse().unwrap()).to_vec();
        let connected = now(AsyncTcpStream::connect_any(addrs, None, |addr| {
            tried.lock().unwrap().push(addr.to_string());
            std::future::ready(if addr.is_ipv4() {
                Ok(addr)
            } else {
                Err(io::ErrorKind::NetworkUnreachable.into())
            })
        }));
        assert_eq!(connected.unwrap().to_string(), V4);
        assert_eq!(*tried.lock().unwrap(), [V6, "[::2]:1", V4]);
    }

    #[test]
    fn the_first_error_is_reported() {
        let addrs = ["127.0.0.1:1", "127.0.0.2:1"].map(|a| a.parse().unwrap());
        let err = now(AsyncTcpStream::connect_any(addrs.to_vec(), None, |addr| {
            std::future::ready(Err::<(), _>(io::Error::other(addr.to_string())))
        }))
        .unwrap_err();
        assert_eq!(err.to_string(), "127.0.0.1:1");
    }
}
