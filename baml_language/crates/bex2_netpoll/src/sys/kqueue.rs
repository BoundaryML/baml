//! macOS / BSD `kqueue` backend (`EVFILT_READ` + `EVFILT_WRITE` registered once with
//! `EV_ADD | EV_CLEAR`, lock-free coalesced `EVFILT_USER` + `NOTE_TRIGGER` `wake()`,
//! and `EVFILT_PROC` + `NOTE_EXIT` for `std_process` child exit).

use std::{
    io,
    os::fd::RawFd,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

use super::{Interest, ProcRegOutcome, SysEvent};
use crate::poll_desc::WAKE_TOKEN;

const WAKE_IDENT: usize = 1;

pub(crate) struct SysPoller {
    kq: RawFd,
    wake_pending: AtomicBool,
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: `kqueue()` takes no arguments and returns a new FD or -1.
        let kq = unsafe { libc::kqueue() };
        if kq < 0 {
            return Err(io::Error::last_os_error());
        }
        // Set FD_CLOEXEC so child processes do not inherit the poller FD.
        // SAFETY: Valid `kq` descriptor.
        let flags = unsafe { libc::fcntl(kq, libc::F_GETFD) };
        if flags >= 0 {
            // SAFETY: Valid `kq` descriptor.
            let _ = unsafe { libc::fcntl(kq, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        }

        // Register persistent edge-triggered `EVFILT_USER` wake source once.
        let ev = libc::kevent {
            ident: WAKE_IDENT,
            filter: libc::EVFILT_USER,
            flags: libc::EV_ADD | libc::EV_CLEAR,
            fflags: 0,
            data: 0,
            udata: ptr::without_provenance_mut(WAKE_TOKEN as usize),
        };
        // SAFETY: Valid `kq` and initialized single `kevent`.
        let rc = unsafe { libc::kevent(kq, &raw const ev, 1, ptr::null_mut(), 0, ptr::null()) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            // SAFETY: Closing owned `kq` on init error.
            unsafe { libc::close(kq) };
            return Err(err);
        }

        Ok(Self {
            kq,
            wake_pending: AtomicBool::new(false),
        })
    }

    pub(crate) fn register_fd(&self, fd: RawFd, token: u64, interest: Interest) -> io::Result<()> {
        let udata = ptr::without_provenance_mut(token as usize);
        let mut changes = [libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        }; 2];
        let mut n = 0usize;

        if matches!(interest, Interest::ReadOnly | Interest::ReadWrite) {
            changes[n] = libc::kevent {
                ident: fd as usize,
                filter: libc::EVFILT_READ,
                flags: libc::EV_ADD | libc::EV_CLEAR | libc::EV_RECEIPT,
                fflags: 0,
                data: 0,
                udata,
            };
            n += 1;
        }
        if matches!(interest, Interest::WriteOnly | Interest::ReadWrite) {
            changes[n] = libc::kevent {
                ident: fd as usize,
                filter: libc::EVFILT_WRITE,
                flags: libc::EV_ADD | libc::EV_CLEAR | libc::EV_RECEIPT,
                fflags: 0,
                data: 0,
                udata,
            };
            n += 1;
        }

        let mut receipts = changes;
        // SAFETY: Valid `kq`, `changes[..n]`, and `receipts[..n]`.
        let rc = unsafe {
            libc::kevent(
                self.kq,
                changes.as_ptr(),
                n as libc::c_int,
                receipts.as_mut_ptr(),
                n as libc::c_int,
                ptr::null(),
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }

        // With `EV_RECEIPT`, each change produces a receipt whose `data` is 0 on success or an
        // errno on failure. For `ReadWrite` on a one-way pipe (e.g., read-only pipe end),
        // accept if at least one filter succeeded; fail only if ALL requested filters failed.
        let mut successes = 0usize;
        let mut first_err: Option<i32> = None;
        for r in receipts.iter().take(rc as usize) {
            if (r.flags & libc::EV_ERROR) != 0 && r.data != 0 {
                #[allow(clippy::cast_possible_truncation)]
                let code = r.data as i32;
                if first_err.is_none() {
                    first_err = Some(code);
                }
            } else {
                successes += 1;
            }
        }
        if successes == 0
            && let Some(code) = first_err
        {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(())
    }

    pub(crate) fn deregister_fd(&self, fd: RawFd) {
        let changes = [
            libc::kevent {
                ident: fd as usize,
                filter: libc::EVFILT_READ,
                flags: libc::EV_DELETE,
                fflags: 0,
                data: 0,
                udata: ptr::null_mut(),
            },
            libc::kevent {
                ident: fd as usize,
                filter: libc::EVFILT_WRITE,
                flags: libc::EV_DELETE,
                fflags: 0,
                data: 0,
                udata: ptr::null_mut(),
            },
        ];
        // Best-effort: `libc::close(fd)` also removes all filters automatically.
        // SAFETY: Valid `kq` and initialized change list.
        let _ = unsafe {
            libc::kevent(
                self.kq,
                changes.as_ptr(),
                2,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        };
    }

    pub(crate) fn register_proc_exit(&self, pid: u32, token: u64) -> io::Result<ProcRegOutcome> {
        let ev = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_ADD | libc::EV_ONESHOT | libc::EV_RECEIPT,
            fflags: libc::NOTE_EXIT,
            data: 0,
            udata: ptr::without_provenance_mut(token as usize),
        };
        let mut receipt = ev;
        // SAFETY: Valid `kq`, `ev`, and `receipt`.
        let rc =
            unsafe { libc::kevent(self.kq, &raw const ev, 1, &raw mut receipt, 1, ptr::null()) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::ESRCH) {
                return Ok(ProcRegOutcome::AlreadyExited);
            }
            return Err(err);
        }
        if rc > 0 && (receipt.flags & libc::EV_ERROR) != 0 && receipt.data != 0 {
            #[allow(clippy::cast_possible_truncation)]
            let code = receipt.data as i32;
            if code == libc::ESRCH {
                return Ok(ProcRegOutcome::AlreadyExited);
            }
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok(ProcRegOutcome::Registered)
    }

    pub(crate) fn deregister_proc(&self, pid: u32) {
        let ev = libc::kevent {
            ident: pid as usize,
            filter: libc::EVFILT_PROC,
            flags: libc::EV_DELETE,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        };
        // SAFETY: Best-effort cleanup of one-shot `EVFILT_PROC`.
        let _ = unsafe { libc::kevent(self.kq, &raw const ev, 1, ptr::null_mut(), 0, ptr::null()) };
    }

    #[inline]
    pub(crate) fn wake(&self) {
        // Lock-free coalescing: emit `NOTE_TRIGGER` only on `false -> true`.
        if self.wake_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let ev = libc::kevent {
            ident: WAKE_IDENT,
            filter: libc::EVFILT_USER,
            flags: 0,
            fflags: libc::NOTE_TRIGGER,
            data: 0,
            udata: ptr::without_provenance_mut(WAKE_TOKEN as usize),
        };
        // SAFETY: Valid `kq` and `EVFILT_USER` trigger event.
        let _ = unsafe { libc::kevent(self.kq, &raw const ev, 1, ptr::null_mut(), 0, ptr::null()) };
    }

    pub(crate) fn poll(&self, timeout_ns: u64, out: &mut [SysEvent]) -> io::Result<usize> {
        const MAX_BATCH: usize = 256;
        let cap = out.len().min(MAX_BATCH);
        let mut raw = [libc::kevent {
            ident: 0,
            filter: 0,
            flags: 0,
            fflags: 0,
            data: 0,
            udata: ptr::null_mut(),
        }; MAX_BATCH];

        let ts_storage;
        let ts_ptr = if timeout_ns == u64::MAX {
            ptr::null()
        } else {
            let secs = (timeout_ns / 1_000_000_000).min(i64::MAX as u64);
            let nsecs = timeout_ns % 1_000_000_000;
            ts_storage = libc::timespec {
                tv_sec: secs as libc::time_t,
                #[allow(clippy::cast_possible_truncation)]
                tv_nsec: nsecs as libc::c_long,
            };
            &raw const ts_storage
        };

        // SAFETY: Valid `kq`, `raw[..cap]`, and optional `timespec`.
        let rc = unsafe {
            libc::kevent(
                self.kq,
                ptr::null(),
                0,
                raw.as_mut_ptr(),
                cap as libc::c_int,
                ts_ptr,
            )
        };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                // On `EINTR`, return 0 cleanly so the scheduler re-evaluates timers/shutdown.
                return Ok(0);
            }
            return Err(err);
        }
        let n = rc as usize;

        let mut written = 0usize;
        for ev in raw.iter().take(n) {
            let token = ev.udata.addr() as u64;
            if ev.filter == libc::EVFILT_USER && token == WAKE_TOKEN {
                // SeqCst pairs with `wake()`'s `swap(true, AcqRel)` and scheduler's
                // post-poll queue recheck.
                self.wake_pending.store(false, Ordering::SeqCst);
                continue;
            }
            let is_err = (ev.flags & libc::EV_ERROR) != 0;
            let is_eof = (ev.flags & libc::EV_EOF) != 0;
            let (readable, writable, read_eof, write_eof) = match ev.filter {
                libc::EVFILT_READ | libc::EVFILT_PROC => (true, false, is_eof, false),
                libc::EVFILT_WRITE => (false, true, false, is_eof),
                _ => (is_err, is_err, false, false),
            };
            out[written] = SysEvent {
                token,
                readable: readable || is_err,
                writable: writable || is_err,
                error: is_err,
                read_eof,
                write_eof,
            };
            written += 1;
        }
        Ok(written)
    }
}

impl Drop for SysPoller {
    fn drop(&mut self) {
        // SAFETY: Owned `kq` FD closed once on drop.
        unsafe { libc::close(self.kq) };
    }
}
