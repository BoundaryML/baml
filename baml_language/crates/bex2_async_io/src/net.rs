#[cfg(unix)]
use std::os::fd::{BorrowedFd, RawFd};
use std::{
    future::Future,
    io,
    mem::MaybeUninit,
    net::{Shutdown, SocketAddr, ToSocketAddrs},
    pin::pin,
    ptr,
    sync::Arc,
    time::Duration,
};
#[cfg(feature = "hyper")]
use std::{
    pin::Pin,
    task::{Context, Poll, ready},
};

#[cfg(unix)]
use bex2_netpoll::Interest;
#[cfg(windows)]
use bex2_netpoll::RawFd;
use bex2_netpoll::{OwnedPollHandle, PollMode};
use futures::future::{Either, select};
#[cfg(feature = "hyper")]
use hyper::rt::{Read, ReadBufCursor, Write};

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

#[cfg(unix)]
mod sys_sock {
    use std::{
        mem::MaybeUninit,
        net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6},
        ptr,
    };

    use super::{Interest, OwnedPollHandle, RawFd, Shutdown, SocketAddr, io};

    #[cfg(target_os = "linux")]
    const SEND_FLAGS: libc::c_int = libc::MSG_NOSIGNAL;
    #[cfg(not(target_os = "linux"))]
    const SEND_FLAGS: libc::c_int = 0;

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

    fn byte_count(n: libc::ssize_t) -> io::Result<usize> {
        usize::try_from(n).map_err(|_| io::Error::last_os_error())
    }

    pub(super) fn recv(fd: RawFd, buf: &mut [MaybeUninit<u8>]) -> io::Result<usize> {
        // SAFETY: Valid `fd`; `buf` is writable memory.
        byte_count(unsafe { libc::recv(fd, buf.as_mut_ptr().cast(), buf.len(), 0) })
    }

    pub(super) fn send(fd: RawFd, buf: &[u8]) -> io::Result<usize> {
        // SAFETY: Valid `fd`; `buf` is readable memory.
        byte_count(unsafe { libc::send(fd, buf.as_ptr().cast(), buf.len(), SEND_FLAGS) })
    }

    pub(super) fn send_to(fd: RawFd, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        let (storage, len) = socket_addr_to_storage(target);
        // SAFETY: Valid `fd`, buffer and `sockaddr`.
        byte_count(unsafe {
            libc::sendto(
                fd,
                buf.as_ptr().cast(),
                buf.len(),
                SEND_FLAGS,
                (&raw const storage).cast(),
                len,
            )
        })
    }

    pub(super) fn recv_from(fd: RawFd, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        // SAFETY: Zeroed storage.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: Valid `fd`, writable buffer and storage.
        let n = byte_count(unsafe {
            libc::recvfrom(
                fd,
                buf.as_mut_ptr().cast(),
                buf.len(),
                0,
                (&raw mut storage).cast(),
                &raw mut len,
            )
        })?;
        Ok((n, storage_to_socket_addr(&storage, len)?))
    }

    pub(super) fn accept(fd: RawFd) -> io::Result<(RawFd, SocketAddr)> {
        // SAFETY: Zeroed storage.
        let mut storage: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of::<libc::sockaddr_storage>() as libc::socklen_t;
        // SAFETY: Valid listener `fd` and out storage.
        let peer_fd = unsafe { libc::accept(fd, (&raw mut storage).cast(), &raw mut len) };
        if peer_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let peer_addr = storage_to_socket_addr(&storage, len)
            .unwrap_or_else(|_| SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0));
        Ok((peer_fd, peer_addr))
    }

    /// Registers a socket that [`accept`] returned, or closes it on an error.
    pub(super) fn register_accepted(peer_fd: RawFd) -> io::Result<OwnedPollHandle> {
        let registered = configure_nonblocking_cloexec(peer_fd).and_then(|()| {
            let _ = set_tcp_nodelay(peer_fd, true);
            OwnedPollHandle::register(peer_fd, Interest::ReadWrite)
        });
        if registered.is_err() {
            // SAFETY: Closing unregistered `peer_fd`.
            unsafe { libc::close(peer_fd) };
        }
        registered
    }
}

/// `connect_addr` and `bind_addr` fail on Windows, so none of these has a socket
/// to work on.
#[cfg(windows)]
mod sys_sock {
    use std::mem::MaybeUninit;

    use bex2_netpoll::RawFd;

    use super::{OwnedPollHandle, Shutdown, SocketAddr, io};

    fn unsupported<T>() -> io::Result<T> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
    }

    pub(super) fn getsockname(_fd: RawFd) -> io::Result<SocketAddr> {
        unsupported()
    }

    pub(super) fn shutdown_fd(_fd: RawFd, _how: Shutdown) -> io::Result<()> {
        unsupported()
    }

    pub(super) fn recv(_fd: RawFd, _buf: &mut [MaybeUninit<u8>]) -> io::Result<usize> {
        unsupported()
    }

    pub(super) fn send(_fd: RawFd, _buf: &[u8]) -> io::Result<usize> {
        unsupported()
    }

    pub(super) fn send_to(_fd: RawFd, _buf: &[u8], _target: SocketAddr) -> io::Result<usize> {
        unsupported()
    }

    pub(super) fn recv_from(_fd: RawFd, _buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        unsupported()
    }

    pub(super) fn accept(_fd: RawFd) -> io::Result<(RawFd, SocketAddr)> {
        unsupported()
    }

    pub(super) fn register_accepted(_peer_fd: RawFd) -> io::Result<OwnedPollHandle> {
        unsupported()
    }
}

/// `buf` as the uninitialized memory that `recv` takes.
fn as_uninit(buf: &mut [u8]) -> &mut [MaybeUninit<u8>] {
    // SAFETY: Same layout, and `recv` writes only initialized bytes.
    unsafe { &mut *(ptr::from_mut(buf) as *mut [MaybeUninit<u8>]) }
}

pub struct AsyncTcpStream {
    handle: Arc<OwnedPollHandle>,
    #[cfg(feature = "hyper")]
    hyper_read_waker: u64,
    #[cfg(feature = "hyper")]
    hyper_write_waker: u64,
}

impl Clone for AsyncTcpStream {
    fn clone(&self) -> Self {
        Self {
            handle: Arc::clone(&self.handle),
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
                .handle
                .clear_waker(PollMode::Read, self.hyper_read_waker);
        }
        if self.hyper_write_waker != 0 {
            let _ = self
                .handle
                .clear_waker(PollMode::Write, self.hyper_write_waker);
        }
    }
}

/// How long the address family resolved first has to connect before the other
/// is tried too: the default of hyper-util's `HttpConnector`, and of reqwest.
const FALLBACK_DELAY: Duration = Duration::from_millis(300);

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
    fn from_handle(handle: OwnedPollHandle) -> Self {
        Self {
            handle: Arc::new(handle),
            #[cfg(feature = "hyper")]
            hyper_read_waker: 0,
            #[cfg(feature = "hyper")]
            hyper_write_waker: 0,
        }
    }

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

        let handle = match OwnedPollHandle::register(fd, Interest::ReadWrite) {
            Ok(handle) => handle,
            Err(e) => {
                // SAFETY: Not registered in poller; close owned `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };

        if in_progress {
            // Poll connect completion using `SO_ERROR` + `getpeername` + `EVFILT_WRITE`/`EPOLLOUT`
            // so edge-triggered wakeups never re-park once the TCP handshake completes.
            handle
                .io(PollMode::Write, |fd| {
                    if let Some(so_err) = sys_sock::take_so_error(fd)? {
                        return Err(so_err);
                    }
                    match sys_sock::getpeername(fd) {
                        Err(e) if e.raw_os_error() == Some(libc::ENOTCONN) => {
                            Err(io::ErrorKind::WouldBlock.into())
                        }
                        peer => peer.map(drop),
                    }
                })
                .await?;
        }
        Ok(Self::from_handle(handle))
    }

    #[cfg(windows)]
    pub async fn connect_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncTcpStream Windows backend not yet wired",
        ))
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        self.handle.readiness_gen(mode)
    }

    #[inline]
    pub fn close(&self) {
        self.handle.close();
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
        let guard = self.handle.try_acquire()?;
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

    #[cfg(unix)]
    pub fn keepalive(&self) -> io::Result<bool> {
        let guard = self.handle.try_acquire()?;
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

    #[cfg(unix)]
    pub fn set_recv_buffer_size(&self, size: usize) -> io::Result<()> {
        let guard = self.handle.try_acquire()?;
        sys_sock::set_sock_buf_size(guard.raw_fd() as RawFd, libc::SO_RCVBUF, size)
    }

    #[cfg(unix)]
    pub fn set_send_buffer_size(&self, size: usize) -> io::Result<()> {
        let guard = self.handle.try_acquire()?;
        sys_sock::set_sock_buf_size(guard.raw_fd() as RawFd, libc::SO_SNDBUF, size)
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        let guard = self.handle.try_acquire()?;
        sys_sock::shutdown_fd(guard.raw_fd() as RawFd, how)
    }

    pub fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.handle
            .try_io(PollMode::Read, |fd| sys_sock::recv(fd, as_uninit(buf)))
            .map_err(|(e, _)| e)
    }

    pub fn try_write(&self, buf: &[u8]) -> io::Result<usize> {
        self.handle
            .try_io(PollMode::Write, |fd| sys_sock::send(fd, buf))
            .map_err(|(e, _)| e)
    }

    pub async fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.handle
            .io(PollMode::Read, |fd| sys_sock::recv(fd, as_uninit(buf)))
            .await
    }

    pub async fn write(&self, buf: &[u8]) -> io::Result<usize> {
        self.handle
            .io(PollMode::Write, |fd| sys_sock::send(fd, buf))
            .await
    }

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

    /// Waits asynchronously until a readiness edge arrives after `observed_gen`
    /// (snapshotted via [`Self::readiness_gen`] BEFORE `try_read` returned `WouldBlock`).
    pub async fn readable_since(&self, observed_gen: u64) -> io::Result<()> {
        self.handle.ready_since(PollMode::Read, observed_gen).await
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
        if buf.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        // SAFETY: `recv` writes only initialized bytes.
        let unfilled = unsafe { buf.as_mut() };
        let n = ready!(this.handle.poll_io(
            PollMode::Read,
            &mut this.hyper_read_waker,
            cx,
            |fd| sys_sock::recv(fd, unfilled),
        ))?;
        // SAFETY: Kernel initialized the first `n` bytes.
        unsafe { buf.advance(n) };
        Poll::Ready(Ok(()))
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
        this.handle
            .poll_io(PollMode::Write, &mut this.hyper_write_waker, cx, |fd| {
                sys_sock::send(fd, buf)
            })
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Result<(), io::Error>> {
        Poll::Ready(self.shutdown(Shutdown::Write))
    }
}

pub struct AsyncTcpListener {
    handle: Arc<OwnedPollHandle>,
}

impl AsyncTcpListener {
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
        let handle = match OwnedPollHandle::register(fd, Interest::ReadOnly) {
            Ok(handle) => handle,
            Err(e) => {
                // SAFETY: Not registered; close `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };
        Ok(Self {
            handle: Arc::new(handle),
        })
    }

    #[cfg(windows)]
    pub fn bind_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncTcpListener Windows backend not yet wired",
        ))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.handle.try_acquire()?;
        sys_sock::getsockname(guard.raw_fd() as RawFd)
    }

    #[inline]
    pub fn close(&self) {
        self.handle.close();
    }

    pub async fn accept(&self) -> io::Result<(AsyncTcpStream, SocketAddr)> {
        let (peer_fd, peer_addr) = self.handle.io(PollMode::Read, sys_sock::accept).await?;
        let handle = sys_sock::register_accepted(peer_fd)?;
        Ok((AsyncTcpStream::from_handle(handle), peer_addr))
    }
}

#[derive(Clone)]
pub struct AsyncUdpSocket {
    handle: Arc<OwnedPollHandle>,
}

impl AsyncUdpSocket {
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
        let handle = match OwnedPollHandle::register(fd, Interest::ReadWrite) {
            Ok(handle) => handle,
            Err(e) => {
                // SAFETY: Close unregistered `fd`.
                unsafe { libc::close(fd) };
                return Err(e);
            }
        };
        Ok(Self {
            handle: Arc::new(handle),
        })
    }

    #[cfg(windows)]
    pub fn bind_addr(_addr: SocketAddr) -> io::Result<Self> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "AsyncUdpSocket Windows backend not yet wired",
        ))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        let guard = self.handle.try_acquire()?;
        sys_sock::getsockname(guard.raw_fd() as RawFd)
    }

    #[inline]
    pub fn close(&self) {
        self.handle.close();
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        self.handle.readiness_gen(mode)
    }

    pub fn try_recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.handle
            .try_io(PollMode::Read, |fd| sys_sock::recv_from(fd, buf))
            .map_err(|(e, _)| e)
    }

    pub async fn send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        self.handle
            .io(PollMode::Write, |fd| sys_sock::send_to(fd, buf, target))
            .await
    }

    pub async fn recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.handle
            .io(PollMode::Read, |fd| sys_sock::recv_from(fd, buf))
            .await
    }

    pub async fn readable_since(&self, observed_gen: u64) -> io::Result<()> {
        self.handle.ready_since(PollMode::Read, observed_gen).await
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{
        sync::Mutex,
        task::{Context, Poll, Waker},
    };

    use super::*;

    const V6: &str = "[::1]:1";
    const V4: &str = "127.0.0.1:1";

    fn now<F: Future>(fut: F) -> F::Output {
        match pin!(fut).poll(&mut Context::from_waker(Waker::noop())) {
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
