//! Linux `epoll` backend (`epoll_create1(EPOLL_CLOEXEC)`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//! one `eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC)` per [`SysWaker`], and `pidfd_open` for
//! `std_process` child exit).

use std::{
    io,
    os::fd::RawFd,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{Interest, ProcRegOutcome, SysEvent};

pub(crate) struct SysPoller {
    epfd: RawFd,
}

/// One blocking poller's private wake source: an `eventfd` that is not in the shared
/// `epoll` set, so no other thread can consume its wakes.
pub(crate) struct SysWaker {
    fd: RawFd,
    pending: AtomicBool,
}

impl SysWaker {
    pub(crate) fn new(_poller: &SysPoller) -> io::Result<Self> {
        // SAFETY: Valid `eventfd` flags.
        let fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            fd,
            pending: AtomicBool::new(false),
        })
    }

    #[inline]
    pub(crate) fn wake(&self) {
        if self.pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let one: u64 = 1;
        // SAFETY: Writing 8 bytes to non-blocking `eventfd`.
        let _ = unsafe { libc::write(self.fd, (&raw const one).cast(), size_of::<u64>()) };
    }

    fn drain(&self) {
        let mut sink: u64 = 0;
        // Drain the counter BEFORE clearing `pending`: in the other order a wake in between
        // would leave `pending` set with an empty counter, and silence every later wake.
        // SAFETY: Reading 8 bytes from non-blocking `eventfd`.
        let _ = unsafe { libc::read(self.fd, (&raw mut sink).cast(), size_of::<u64>()) };
        self.pending.store(false, Ordering::SeqCst);
    }
}

impl Drop for SysWaker {
    fn drop(&mut self) {
        // SAFETY: Owned FD closed once on drop.
        unsafe { libc::close(self.fd) };
    }
}

/// Converts a nanosecond timeout (`u64::MAX` = indefinite) to `epoll_wait` / `poll`
/// milliseconds, rounding up to avoid busy-spinning on sub-millisecond timeouts.
fn timeout_ms(timeout_ns: u64) -> libc::c_int {
    if timeout_ns == u64::MAX {
        -1
    } else {
        timeout_ns.div_ceil(1_000_000).min(libc::c_int::MAX as u64) as libc::c_int
    }
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: Valid `epoll_create1` flag.
        let epfd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if epfd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self { epfd })
    }

    pub(crate) fn register_fd(&self, fd: RawFd, token: u64, interest: Interest) -> io::Result<()> {
        let mut mask = libc::EPOLLET | libc::EPOLLRDHUP;
        match interest {
            Interest::ReadOnly => mask |= libc::EPOLLIN,
            Interest::WriteOnly => mask |= libc::EPOLLOUT,
            Interest::ReadWrite => mask |= libc::EPOLLIN | libc::EPOLLOUT,
        }
        let mut ev = libc::epoll_event {
            events: mask as u32,
            u64: token,
        };
        // SAFETY: Valid `epfd`, `fd`, and `epoll_event`.
        let rc = unsafe { libc::epoll_ctl(self.epfd, libc::EPOLL_CTL_ADD, fd, &raw mut ev) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(crate) fn deregister_fd(&self, fd: RawFd) {
        // SAFETY: Best-effort removal (`close(fd)` also removes from epoll).
        let _ =
            unsafe { libc::epoll_ctl(self.epfd, libc::EPOLL_CTL_DEL, fd, std::ptr::null_mut()) };
    }

    pub(crate) fn register_proc_exit(&self, pid: u32, token: u64) -> io::Result<ProcRegOutcome> {
        // SAFETY: `SYS_pidfd_open(pid, 0)` returns a pollable FD or -1 (ESRCH if exited).
        let raw_fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0u32) };
        if raw_fd < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(ProcRegOutcome::AlreadyExited);
            }
            return Err(err);
        }
        #[allow(clippy::cast_possible_truncation)]
        let pidfd = raw_fd as RawFd;
        if let Err(err) = self.register_fd(pidfd, token, Interest::ReadOnly) {
            // SAFETY: Close `pidfd` on registration failure.
            unsafe { libc::close(pidfd) };
            return Err(err);
        }
        Ok(ProcRegOutcome::PidFd(i64::from(pidfd)))
    }

    /// Blocks until an FD event, `waker.wake()` or the timeout, then collects FD events.
    ///
    /// A wake sent before this call is kept in `waker` and makes it return immediately.
    pub(crate) fn poll_blocking(
        &self,
        waker: &SysWaker,
        timeout_ns: u64,
        out: &mut [SysEvent],
    ) -> io::Result<usize> {
        let mut fds = [self.epfd, waker.fd].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        // SAFETY: Valid array of two `pollfd`s with live descriptors.
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout_ms(timeout_ns)) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(err);
        }
        if fds[1].revents != 0 {
            waker.drain();
        }
        if fds[0].revents == 0 {
            return Ok(0);
        }
        self.poll(0, out)
    }

    pub(crate) fn poll(&self, timeout_ns: u64, out: &mut [SysEvent]) -> io::Result<usize> {
        const MAX_BATCH: usize = 256;
        let cap = out.len().min(MAX_BATCH);
        let mut raw = [libc::epoll_event { events: 0, u64: 0 }; MAX_BATCH];

        // SAFETY: Valid `epfd` and `raw[..cap]`.
        let rc = unsafe {
            libc::epoll_wait(
                self.epfd,
                raw.as_mut_ptr(),
                cap as libc::c_int,
                timeout_ms(timeout_ns),
            )
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(err);
        }

        let n = rc as usize;
        let mut written = 0usize;
        for ev in raw.iter().take(n) {
            let token = ev.u64;
            let flags = ev.events as libc::c_int;
            let is_err = (flags & libc::EPOLLERR) != 0;
            let is_hup = (flags & libc::EPOLLHUP) != 0;
            let is_rdhup = (flags & libc::EPOLLRDHUP) != 0;
            out[written] = SysEvent {
                token,
                readable: (flags & libc::EPOLLIN) != 0 || is_rdhup || is_err || is_hup,
                writable: (flags & libc::EPOLLOUT) != 0 || is_err || is_hup,
                error: is_err,
                read_eof: is_rdhup || is_hup,
                write_eof: is_hup,
            };
            written += 1;
        }
        Ok(written)
    }
}

impl Drop for SysPoller {
    fn drop(&mut self) {
        // SAFETY: Owned FD closed once on drop.
        unsafe { libc::close(self.epfd) };
    }
}
