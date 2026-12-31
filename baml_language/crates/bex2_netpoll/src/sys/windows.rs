//! Windows `SysPoller` adapter stub (`wepoll`/IOCP-compatible API surface so
//! cross-compilation stays green on Windows targets).

use std::{
    io,
    sync::{Condvar, Mutex},
    time::Duration,
};

use super::{Interest, ProcRegOutcome, SysEvent};

pub(crate) struct SysPoller;

/// One blocking poller's private wake source.
pub(crate) struct SysWaker {
    woken: Mutex<bool>,
    cv: Condvar,
}

impl SysWaker {
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn new(_poller: &SysPoller) -> io::Result<Self> {
        Ok(Self {
            woken: Mutex::new(false),
            cv: Condvar::new(),
        })
    }

    pub(crate) fn wake(&self) {
        *self.woken.lock().unwrap() = true;
        self.cv.notify_one();
    }
}

impl SysPoller {
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub(crate) fn register_fd(&self, _fd: i64, _token: u64, _interest: Interest) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bex2_netpoll Windows wepoll backend not yet wired",
        ))
    }

    pub(crate) fn deregister_fd(&self, _fd: i64) {}

    pub(crate) fn register_proc_exit(&self, _pid: u32, _token: u64) -> io::Result<ProcRegOutcome> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "bex2_netpoll Windows process wait backend not yet wired",
        ))
    }

    pub(crate) fn deregister_proc(&self, _pid: u32) {}

    /// Blocks until `waker.wake()` or the timeout.
    ///
    /// A wake sent before this call is kept in `waker` and makes it return immediately.
    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn poll_blocking(
        &self,
        waker: &SysWaker,
        timeout_ns: u64,
        _out: &mut [SysEvent],
    ) -> io::Result<usize> {
        let mut woken = waker.woken.lock().unwrap();
        if timeout_ns == u64::MAX {
            while !*woken {
                woken = waker.cv.wait(woken).unwrap();
            }
        } else if !*woken {
            (woken, _) = waker
                .cv
                .wait_timeout(woken, Duration::from_nanos(timeout_ns))
                .unwrap();
        }
        *woken = false;
        Ok(0)
    }

    #[allow(clippy::unnecessary_wraps)]
    pub(crate) fn poll(&self, timeout_ns: u64, _out: &mut [SysEvent]) -> io::Result<usize> {
        if timeout_ns != 0 {
            std::thread::sleep(Duration::from_nanos(timeout_ns));
        }
        Ok(0)
    }
}
