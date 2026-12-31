//! Platform-specific OS readiness poller backends (`kqueue`, `epoll`, Windows stub).

#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
mod kqueue;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd",
    target_os = "dragonfly"
))]
pub(crate) use kqueue::{SysPoller, SysWaker};

#[cfg(target_os = "linux")]
mod epoll;
#[cfg(target_os = "linux")]
pub(crate) use epoll::{SysPoller, SysWaker};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{SysPoller, SysWaker};

/// Normalized OS readiness event returned by [`SysPoller::poll`].
#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct SysEvent {
    pub(crate) token: u64,
    pub(crate) readable: bool,
    pub(crate) writable: bool,
    pub(crate) error: bool,
    pub(crate) read_eof: bool,
    pub(crate) write_eof: bool,
}

/// Which readiness directions to arm on an OS file descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interest {
    ReadOnly,
    WriteOnly,
    ReadWrite,
}

/// Outcome of registering a child process PID for exit notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcRegOutcome {
    /// Registered directly in the kernel poller (e.g., `kqueue` `EVFILT_PROC`).
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    Registered,
    /// Process had already exited (`ESRCH`) before registration.
    AlreadyExited,
    /// Linux `pidfd_open` returned a pollable file descriptor registered in `epoll`.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    PidFd(i64),
}
