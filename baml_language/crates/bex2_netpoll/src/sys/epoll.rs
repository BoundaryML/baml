//! Linux `epoll` backend (`epoll_create1(EPOLL_CLOEXEC)`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//! `eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC)` for lock-free coalesced `wake()`, and `pidfd_open`
//! for `std_process` child exit).
//!
//! Every call is a raw syscall through `rustix`'s `linux_raw` backend; libc is not on the path.

use std::{
    io,
    mem::MaybeUninit,
    os::fd::{AsRawFd, BorrowedFd, IntoRawFd, OwnedFd, RawFd},
    sync::atomic::{AtomicBool, Ordering},
};

use rustix::{
    event::{
        EventfdFlags, Timespec,
        epoll::{self, CreateFlags, EventData, EventFlags},
        eventfd,
    },
    io::Errno,
    process::{Pid, PidfdFlags, pidfd_open},
};

use super::{Interest, ProcRegOutcome, SysEvent};
use crate::poll_desc::WAKE_TOKEN;

pub(crate) struct SysPoller {
    epfd: OwnedFd,
    wake_fd: OwnedFd,
    wake_pending: AtomicBool,
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        let epfd = epoll::create(CreateFlags::CLOEXEC)?;
        let wake_fd = eventfd(0, EventfdFlags::NONBLOCK | EventfdFlags::CLOEXEC)?;
        epoll::add(
            &epfd,
            &wake_fd,
            EventData::new_u64(WAKE_TOKEN),
            EventFlags::IN | EventFlags::ET,
        )?;
        Ok(Self {
            epfd,
            wake_fd,
            wake_pending: AtomicBool::new(false),
        })
    }

    pub(crate) fn register_fd(&self, fd: RawFd, token: u64, interest: Interest) -> io::Result<()> {
        let mut flags = EventFlags::ET | EventFlags::RDHUP;
        match interest {
            Interest::ReadOnly => flags |= EventFlags::IN,
            Interest::WriteOnly => flags |= EventFlags::OUT,
            Interest::ReadWrite => flags |= EventFlags::IN | EventFlags::OUT,
        }
        // SAFETY: the caller keeps `fd` open for the duration of this call.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        epoll::add(&self.epfd, fd, EventData::new_u64(token), flags)?;
        Ok(())
    }

    pub(crate) fn deregister_fd(&self, fd: RawFd) {
        // SAFETY: the caller keeps `fd` open for the duration of this call.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        // Best-effort removal (`close(fd)` also removes from epoll).
        let _ = epoll::delete(&self.epfd, fd);
    }

    pub(crate) fn register_proc_exit(&self, pid: u32, token: u64) -> io::Result<ProcRegOutcome> {
        let pid = i32::try_from(pid)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
        let pidfd = match pidfd_open(pid, PidfdFlags::empty()) {
            Ok(fd) => fd,
            Err(Errno::SRCH) => return Ok(ProcRegOutcome::AlreadyExited),
            Err(err) => return Err(err.into()),
        };
        // On failure `pidfd` drops and closes.
        self.register_fd(pidfd.as_raw_fd(), token, Interest::ReadOnly)?;
        // Ownership moves to the caller, which closes it on deregistration.
        Ok(ProcRegOutcome::PidFd(i64::from(pidfd.into_raw_fd())))
    }

    #[allow(dead_code, clippy::unused_self)]
    pub(crate) fn deregister_proc(&self, _pid: u32) {}

    #[inline]
    pub(crate) fn wake(&self) {
        if self.wake_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let _ = rustix::io::write(&self.wake_fd, &1u64.to_ne_bytes());
    }

    pub(crate) fn poll(&self, timeout_ns: u64, out: &mut [SysEvent]) -> io::Result<usize> {
        const MAX_BATCH: usize = 256;
        let cap = out.len().min(MAX_BATCH);
        let mut raw = [MaybeUninit::<epoll::Event>::uninit(); MAX_BATCH];

        let timeout = if timeout_ns == u64::MAX {
            None
        } else {
            // Round up sub-millisecond positive timeouts to 1 ms to avoid busy-spinning,
            // and stay within `epoll_pwait`'s `c_int` millisecond range.
            let ms = timeout_ns.div_ceil(1_000_000).min(i32::MAX as u64);
            Some(Timespec {
                tv_sec: (ms / 1_000) as i64,
                tv_nsec: ((ms % 1_000) * 1_000_000) as i64,
            })
        };

        let (events, _) = match epoll::wait(&self.epfd, &mut raw[..cap], timeout.as_ref()) {
            Ok(got) => got,
            Err(Errno::INTR) => return Ok(0),
            Err(err) => return Err(err.into()),
        };

        let mut written = 0usize;
        for ev in events.iter() {
            let token = ev.data.u64();
            if token == WAKE_TOKEN {
                let mut sink = [0u8; 8];
                // Drain eventfd counter BEFORE clearing `wake_pending` so no wake is lost.
                let _ = rustix::io::read(&self.wake_fd, &mut sink);
                self.wake_pending.store(false, Ordering::SeqCst);
                continue;
            }
            let flags = ev.flags;
            let is_err = flags.contains(EventFlags::ERR);
            let is_hup = flags.contains(EventFlags::HUP);
            let is_rdhup = flags.contains(EventFlags::RDHUP);
            out[written] = SysEvent {
                token,
                readable: flags.contains(EventFlags::IN) || is_rdhup || is_err || is_hup,
                writable: flags.contains(EventFlags::OUT) || is_err || is_hup,
                error: is_err,
                read_eof: is_rdhup || is_hup,
                write_eof: is_hup,
            };
            written += 1;
        }
        Ok(written)
    }
}
