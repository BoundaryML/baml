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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interest {
    ReadOnly,
    WriteOnly,
    ReadWrite,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProcRegOutcome {
    #[cfg_attr(any(target_os = "linux", windows), allow(dead_code))]
    Registered,
    #[cfg_attr(windows, allow(dead_code))]
    AlreadyExited,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    PidFd(i64),
}
