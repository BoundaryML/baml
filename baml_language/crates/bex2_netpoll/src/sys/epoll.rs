//! Linux `epoll` backend (`epoll_create1(EPOLL_CLOEXEC)`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//! `eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC)` for lock-free coalesced `wake()`, and `pidfd_open`
//! for `std_process` child exit).

use std::{
    io,
    os::fd::RawFd,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{Interest, ProcRegOutcome, SysEvent};
use crate::poll_desc::WAKE_TOKEN;

pub(crate) struct SysPoller {
    epfd: RawFd,
    wake_fd: RawFd,
    wake_pending: AtomicBool,
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: Valid `epoll_create1` flag.
        let epfd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if epfd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: Valid `eventfd` flags.
        let wake_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
        if wake_fd < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Close owned `epfd` on init error.
            unsafe { libc::close(epfd) };
            return Err(err);
        }

        let mut ev = libc::epoll_event {
            events: (libc::EPOLLIN | libc::EPOLLET) as u32,
            u64: WAKE_TOKEN,
        };
        // SAFETY: Valid `epfd`, `wake_fd`, and `epoll_event`.
        let rc = unsafe { libc::epoll_ctl(epfd, libc::EPOLL_CTL_ADD, wake_fd, &raw mut ev) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Close owned FDs on init error.
            unsafe {
                libc::close(wake_fd);
                libc::close(epfd);
            }
            return Err(err);
        }

        Ok(Self {
            epfd,
            wake_fd,
            wake_pending: AtomicBool::new(false),
        })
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

    #[allow(dead_code, clippy::unused_self)]
    pub(crate) fn deregister_proc(&self, _pid: u32) {}

    #[inline]
    pub(crate) fn wake(&self) {
        if self.wake_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let one: u64 = 1;
        // SAFETY: Writing 8 bytes to non-blocking `eventfd`.
        let _ = unsafe { libc::write(self.wake_fd, (&raw const one).cast(), size_of::<u64>()) };
    }

    pub(crate) fn poll(&self, timeout_ns: u64, out: &mut [SysEvent]) -> io::Result<usize> {
        const MAX_BATCH: usize = 256;
        let cap = out.len().min(MAX_BATCH);
        let mut raw = [libc::epoll_event { events: 0, u64: 0 }; MAX_BATCH];

        let timeout_ms: libc::c_int = if timeout_ns == u64::MAX {
            -1
        } else if timeout_ns == 0 {
            0
        } else {
            // Round up sub-millisecond positive timeouts to 1 ms to avoid busy-spinning.
            let ms = timeout_ns.div_ceil(1_000_000);
            ms.min(libc::c_int::MAX as u64) as libc::c_int
        };

        // SAFETY: Valid `epfd` and `raw[..cap]`.
        let rc = unsafe {
            libc::epoll_wait(self.epfd, raw.as_mut_ptr(), cap as libc::c_int, timeout_ms)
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
            if token == WAKE_TOKEN {
                let mut sink: u64 = 0;
                // Drain eventfd counter BEFORE clearing `wake_pending` so no wake is lost.
                // SAFETY: Reading 8 bytes from non-blocking `eventfd`.
                let _ =
                    unsafe { libc::read(self.wake_fd, (&raw mut sink).cast(), size_of::<u64>()) };
                self.wake_pending.store(false, Ordering::SeqCst);
                continue;
            }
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
        // SAFETY: Owned FDs closed once on drop.
        unsafe {
            libc::close(self.wake_fd);
            libc::close(self.epfd);
        }
    }
}
