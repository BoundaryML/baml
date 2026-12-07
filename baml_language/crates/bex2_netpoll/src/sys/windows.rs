//! Windows `SysPoller` adapter stub (`wepoll`/IOCP-compatible API surface so
//! cross-compilation stays green on Windows targets).

use std::{
    io,
    sync::{Condvar, Mutex},
    time::Duration,
};

use super::{Interest, ProcRegOutcome, SysEvent};

pub(crate) struct SysPoller {
    wake_lock: Mutex<bool>,
    wake_cv: Condvar,
}

impl SysPoller {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            wake_lock: Mutex::new(false),
            wake_cv: Condvar::new(),
        })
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

    pub(crate) fn wake(&self) {
        let mut w = self.wake_lock.lock().unwrap();
        *w = true;
        self.wake_cv.notify_one();
    }

    pub(crate) fn poll(&self, timeout_ns: u64, _out: &mut [SysEvent]) -> io::Result<usize> {
        let mut w = self.wake_lock.lock().unwrap();
        if *w {
            *w = false;
            return Ok(0);
        }
        if timeout_ns == 0 {
            return Ok(0);
        }
        if timeout_ns == u64::MAX {
            let mut guard = self.wake_cv.wait(w).unwrap();
            *guard = false;
        } else {
            let (mut guard, _) = self
                .wake_cv
                .wait_timeout(w, Duration::from_nanos(timeout_ns))
                .unwrap();
            *guard = false;
        }
        Ok(0)
    }
}
