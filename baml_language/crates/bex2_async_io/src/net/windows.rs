//! The socket calls of [`super`] for Windows, through `socket2`.

use std::{
    io,
    mem::MaybeUninit,
    net::{Shutdown, SocketAddr},
    os::windows::io::{BorrowedSocket, FromRawSocket, IntoRawSocket, RawSocket},
    sync::Arc,
    time::Duration,
};

use bex2_netpoll::{Interest, OwnedPollHandle, PollMode};
use socket2::{Domain, SockRef, Socket, Type};

use super::{
    AsyncTcpListener, AsyncTcpStream, AsyncUdpSocket, ConnectFuture, ReadyFuture, SocketInner,
};

pub(super) type RawFd = RawSocket;

/// What the shared code needs under the names of the Unix version.
pub(super) mod sys_sock {
    use super::{RawFd, Socket, SocketAddr, io, ip_addr, on_socket};

    pub(in super::super) fn take_so_error(fd: RawFd) -> io::Result<Option<io::Error>> {
        on_socket(fd, Socket::take_error)
    }

    /// Unlike the system's version, this fails while the socket is still connecting.
    pub(in super::super) fn getpeername(fd: RawFd) -> io::Result<SocketAddr> {
        on_socket(fd, |socket| {
            // Sends nothing, and fails unless the socket is connected.
            socket.send(&[])?;
            ip_addr(&socket.peer_addr()?)
        })
    }
}

/// Calls `run` with the socket `fd`, which must stay open meanwhile.
fn on_socket<T>(fd: RawFd, run: impl FnOnce(&Socket) -> T) -> T {
    // SAFETY: callers hold an `InFlightGuard`, which keeps the socket open.
    let socket = unsafe { BorrowedSocket::borrow_raw(fd) };
    run(&SockRef::from(&socket))
}

fn ip_addr(addr: &socket2::SockAddr) -> io::Result<SocketAddr> {
    addr.as_socket().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "unsupported socket address family",
        )
    })
}

fn new_socket(addr: SocketAddr, kind: Type) -> io::Result<Socket> {
    let socket = Socket::new(Domain::for_address(addr), kind, None)?;
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// The bytes of `buf`, for `socket2`, which only ever writes initialized ones.
fn as_uninit(buf: &mut [u8]) -> &mut [MaybeUninit<u8>] {
    // SAFETY: the layout is the same, and nothing here makes a byte uninitialized.
    unsafe { &mut *(std::ptr::from_mut(buf) as *mut [MaybeUninit<u8>]) }
}

impl SocketInner {
    fn register(socket: Socket, interest: Interest) -> io::Result<Arc<Self>> {
        let fd = socket.into_raw_socket();
        match OwnedPollHandle::register(fd as i64, interest) {
            Ok(handle) => Ok(Arc::new(Self { handle })),
            Err(e) => {
                // SAFETY: the poller did not take the socket. This closes it.
                drop(unsafe { Socket::from_raw_socket(fd) });
                Err(e)
            }
        }
    }

    /// Calls `run` with the open socket.
    fn with<T>(&self, run: impl FnOnce(&Socket) -> io::Result<T>) -> io::Result<T> {
        let guard = self.handle.try_acquire()?;
        on_socket(guard.raw_fd() as RawFd, run)
    }

    /// Tries `run` once. An error comes with the readiness generation from before, which
    /// is what to wait on after `WouldBlock`.
    fn attempt<T>(
        &self,
        mode: PollMode,
        mut run: impl FnMut(&Socket) -> io::Result<T>,
    ) -> Result<T, (io::Error, u64)> {
        let guard = self.handle.try_acquire().map_err(|e| (e, 0))?;
        let seen = guard.readiness_gen(mode);
        let fd = guard.raw_fd() as RawFd;
        loop {
            match on_socket(fd, &mut run) {
                Ok(done) => return Ok(done),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    if e.kind() == io::ErrorKind::WouldBlock {
                        guard.clear_ready_if_gen(mode, seen);
                    }
                    return Err((e, seen));
                }
            }
        }
    }

    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.with(|socket| ip_addr(&socket.local_addr()?))
    }
}

impl AsyncTcpStream {
    pub async fn connect_addr(addr: SocketAddr) -> io::Result<Self> {
        let socket = new_socket(addr, Type::STREAM)?;
        let _ = socket.set_tcp_nodelay(true);
        let in_progress = match socket.connect(&addr.into()) {
            Ok(()) => false,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => true,
            Err(e) => return Err(e),
        };
        let inner = SocketInner::register(socket, Interest::ReadWrite)?;
        if in_progress {
            // Until the connect is over, asking the socket for its error or its peer blocks
            // the thread, often for a whole tick of the system clock.
            ReadyFuture {
                inner: &inner,
                mode: PollMode::Write,
                observed_gen: None,
                registered_waker: 0,
            }
            .await?;
            ConnectFuture {
                inner: &inner,
                registered_waker: 0,
            }
            .await?;
        }
        Ok(Self::from_inner(inner))
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub fn peer_addr(&self) -> io::Result<SocketAddr> {
        self.inner.with(|socket| ip_addr(&socket.peer_addr()?))
    }

    pub fn set_nodelay(&self, nodelay: bool) -> io::Result<()> {
        self.inner.with(|socket| socket.set_tcp_nodelay(nodelay))
    }

    /// Has the system probe the connection once it is idle for `time`, every
    /// `interval`, and fail it after `retries` unanswered probes.
    pub fn set_keepalive(
        &self,
        time: Duration,
        interval: Duration,
        retries: u32,
    ) -> io::Result<()> {
        let keepalive = socket2::TcpKeepalive::new()
            .with_time(time)
            .with_interval(interval)
            .with_retries(retries);
        self.inner
            .with(|socket| socket.set_tcp_keepalive(&keepalive))
    }

    pub fn keepalive(&self) -> io::Result<bool> {
        self.inner.with(Socket::keepalive)
    }

    pub fn set_recv_buffer_size(&self, size: usize) -> io::Result<()> {
        self.inner.with(|socket| socket.set_recv_buffer_size(size))
    }

    pub fn set_send_buffer_size(&self, size: usize) -> io::Result<()> {
        self.inner.with(|socket| socket.set_send_buffer_size(size))
    }

    pub fn shutdown(&self, how: Shutdown) -> io::Result<()> {
        match self.inner.with(|socket| socket.shutdown(how)) {
            Err(e) if e.kind() == io::ErrorKind::NotConnected => Ok(()),
            result => result,
        }
    }

    pub(super) fn try_read_with_gen(&self, buf: &mut [u8]) -> Result<usize, (io::Error, u64)> {
        let buf = as_uninit(buf);
        self.inner
            .attempt(PollMode::Read, |socket| socket.recv(buf))
    }

    pub fn try_read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.try_read_with_gen(buf).map_err(|(e, _)| e)
    }

    #[cfg(feature = "hyper")]
    pub(super) fn try_read_raw_with_gen(
        &self,
        dst: *mut u8,
        len: usize,
    ) -> Result<usize, (io::Error, u64)> {
        // SAFETY: the caller guarantees that `dst..dst+len` is writable.
        let buf = unsafe { std::slice::from_raw_parts_mut(dst.cast::<MaybeUninit<u8>>(), len) };
        self.inner
            .attempt(PollMode::Read, |socket| socket.recv(buf))
    }

    pub(super) fn try_write_with_gen(&self, buf: &[u8]) -> Result<usize, (io::Error, u64)> {
        self.inner
            .attempt(PollMode::Write, |socket| socket.send(buf))
    }

    pub fn try_write(&self, buf: &[u8]) -> io::Result<usize> {
        self.try_write_with_gen(buf).map_err(|(e, _)| e)
    }
}

impl AsyncTcpListener {
    /// Unlike on Unix this does not set `SO_REUSEADDR`. Windows can always bind to the port
    /// of closed connections, and there the option lets other programs take the port over.
    pub fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let socket = new_socket(addr, Type::STREAM)?;
        socket.bind(&addr.into())?;
        socket.listen(1024)?;
        let inner = SocketInner::register(socket, Interest::ReadOnly)?;
        Ok(Self { inner })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub(super) fn try_accept_with_gen(
        &self,
    ) -> Result<(AsyncTcpStream, SocketAddr), (io::Error, u64)> {
        self.inner.attempt(PollMode::Read, |socket| {
            let (peer, addr) = socket.accept()?;
            peer.set_nonblocking(true)?;
            let _ = peer.set_tcp_nodelay(true);
            let inner = SocketInner::register(peer, Interest::ReadWrite)?;
            Ok((AsyncTcpStream::from_inner(inner), ip_addr(&addr)?))
        })
    }

    pub fn try_accept(&self) -> io::Result<(AsyncTcpStream, SocketAddr)> {
        self.try_accept_with_gen().map_err(|(e, _)| e)
    }
}

impl AsyncUdpSocket {
    pub fn bind_addr(addr: SocketAddr) -> io::Result<Self> {
        let socket = new_socket(addr, Type::DGRAM)?;
        socket.bind(&addr.into())?;
        let inner = SocketInner::register(socket, Interest::ReadWrite)?;
        Ok(Self { inner })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    pub(super) fn try_send_to_with_gen(
        &self,
        buf: &[u8],
        target: SocketAddr,
    ) -> Result<usize, (io::Error, u64)> {
        let target = target.into();
        self.inner
            .attempt(PollMode::Write, |socket| socket.send_to(buf, &target))
    }

    pub fn try_send_to(&self, buf: &[u8], target: SocketAddr) -> io::Result<usize> {
        self.try_send_to_with_gen(buf, target).map_err(|(e, _)| e)
    }

    pub(super) fn try_recv_from_with_gen(
        &self,
        buf: &mut [u8],
    ) -> Result<(usize, SocketAddr), (io::Error, u64)> {
        let buf = as_uninit(buf);
        self.inner.attempt(PollMode::Read, |socket| {
            loop {
                match socket.recv_from(buf) {
                    Ok((len, peer)) => return Ok((len, ip_addr(&peer)?)),
                    // An earlier datagram reached a closed port. Unix does not report this
                    // on a socket that is not connected.
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
                    Err(e) => return Err(e),
                }
            }
        })
    }

    pub fn try_recv_from(&self, buf: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
        self.try_recv_from_with_gen(buf).map_err(|(e, _)| e)
    }
}
