//! Zero-Tokio integrated edge-triggered OS netpoller (`bex2_netpoll`) for `bex2_scheduler`.
//!
//! - **macOS / BSD**: raw `libc::kqueue` (`EVFILT_READ` + `EVFILT_WRITE` armed once with
//!   `EV_ADD | EV_CLEAR`, lock-free coalesced `EVFILT_USER` + `NOTE_TRIGGER` `wake()`,
//!   and `EVFILT_PROC` + `NOTE_EXIT` for child processes).
//! - **Linux**: raw `libc::epoll` (`EPOLL_CLOEXEC`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//!   non-blocking `eventfd` for `wake()`, and `pidfd_open` for child processes).
//! - **Windows**: compiling `SysPoller` adapter stub preserving cross-platform builds.
//! - **Type-stable [`PollDescriptorSlab`]**: 2-level lock-free directory (`4096 × 256` slots) with
//!   single-word `[fd_generation: 39 | CLOSED: 1 | refs: 24]` lifecycle CAS (zero TOCTOU between
//!   generation validation, close, and `in_flight` syscall refcounting) and per-direction
//!   multi-waiter `ScheduledIo` readiness gates.
//! - **RAII [`OwnedPollHandle`]**: generation-checked handle used by `bex2_async_io`,
//!   `std_process`, and [`ProcExitHandle`] so stale `Drop` or concurrent I/O calls can
//!   never close or read another connection's recycled FD.
//! - **Multi-staticlib singleton safety**: coordinates through `bex2_runtime`'s process-wide
//!   `baml_rt_io_poller_get_or_init` and `baml_rt_register_net_wait_ops` C-ABI hooks so
//!   `libstd_net.a`, `libstd_http.a`, `libstd_ws.a`, and `libstd_process.a` share **exactly one**
//!   [`BexNetPoller`] instance.

#![allow(
    unsafe_code,
    clippy::missing_safety_doc,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::not_unsafe_ptr_arg_deref
)]

pub mod poll_desc;
pub(crate) mod sync_primitives;
#[cfg(not(baml_loom))]
mod sys;

use std::ffi::c_void;
#[cfg(not(baml_loom))]
use std::{
    io,
    task::{Context, Poll},
};

pub use poll_desc::{
    ArmOutcome, BexTaskGate, CloseOutcome, LIFECYCLE_CLOSED, LIFECYCLE_REF_MASK,
    LIFECYCLE_SEQ_MASK, LIFECYCLE_SEQ_SHIFT, MAX_POLL_DESC_CHUNKS, POLL_DESC_FLAG_EVENT_ERR,
    POLL_DESC_FLAG_PROC, POLL_DESC_FLAG_PROC_EXITED, POLL_DESC_FLAG_READ_EOF,
    POLL_DESC_FLAG_WRITE_EOF, POLL_DESCS_PER_CHUNK, PollDescriptor, PollDescriptorSlab, PollMode,
    PollWaiter, WAKE_TOKEN, WakeGateDropFn, WakeGateWakeFn, pack_lifecycle, pack_poll_token,
    unpack_lifecycle, unpack_poll_token,
};
#[cfg(not(baml_loom))]
pub use sys::Interest;

#[cfg(not(baml_loom))]
use crate::{
    sync_primitives::{AtomicUsize, Ordering},
    sys::{ProcRegOutcome, SysEvent, SysPoller},
};

// ============================================================================
// C-ABI VTable Definitions (Exact Match With `bex2_scheduler` & `bex2_runtime`)
// ============================================================================

/// Callback invoked by [`IoPollerOps::poll_nonblocking`] / [`IoPollerOps::poll_blocking`]
/// to wake each ready `RunItem` (`BexTask`) on its owning `BexScheduler` (routing cross-scheduler
/// wakes through `owner_gate`).
pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

/// Exact `#[repr(C)]` match of `bex2_scheduler::IoPollerOps`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoPollerOps {
    pub poll_nonblocking: unsafe extern "C" fn(
        state: *mut c_void,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub poll_blocking: unsafe extern "C" fn(
        state: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub wake: unsafe extern "C" fn(state: *mut c_void),
    pub has_waiters: unsafe extern "C" fn(state: *mut c_void) -> u8,
}

/// Exact `#[repr(C)]` match of `bex2_scheduler::NetWaitOps`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetWaitOps {
    pub try_arm: unsafe extern "C" fn(
        poll_desc: *mut c_void,
        mode: u32,
        task: *mut c_void,
        task_gen: u32,
        wake_gate: *const c_void,
        gate_wake: WakeGateWakeFn,
        gate_drop: WakeGateDropFn,
    ) -> i64,
    pub cancel_wait:
        unsafe extern "C" fn(poll_desc: *mut c_void, mode: u32, task: *mut c_void, task_gen: u32),
}

#[cfg(all(not(baml_loom), not(feature = "standalone")))]
unsafe extern "C" {
    fn baml_rt_io_poller_get_or_init(
        init_fn: unsafe extern "C" fn() -> *mut c_void,
        ops: *const IoPollerOps,
    ) -> *mut c_void;
    fn baml_rt_register_net_wait_ops(ops: *const NetWaitOps);
}

// ============================================================================
// RAII Generation-Checked InFlightGuard & OwnedPollHandle
// ============================================================================

/// RAII syscall guard pinning `in_flight` refcount on a [`PollDescriptor`] for a single
/// non-blocking OS syscall (`recv`, `send`, `accept`, `read`, `write`, `getsockopt`, ...).
///
/// Guarantees `libc::close(fd)` and slab recycling CANNOT occur until this guard drops.
#[cfg(not(baml_loom))]
pub struct InFlightGuard<'a> {
    poller: &'a BexNetPoller,
    desc: *mut PollDescriptor,
    fd: i64,
}

#[cfg(not(baml_loom))]
impl InFlightGuard<'_> {
    /// Returns the pinned OS file descriptor guaranteed live for the lifetime of this guard.
    #[inline]
    pub const fn raw_fd(&self) -> i64 {
        self.fd
    }

    /// Lock-free hot-path helper: clears `READY_BIT` on `mode` while the descriptor's
    /// generation is pinned by this `InFlightGuard`, returning the observed `readiness_gen`.
    #[inline]
    pub fn prepare(&self, mode: PollMode) -> u64 {
        // SAFETY: Holding `in_flight` ref guarantees `self.desc` is alive at its exact `fd_generation`.
        unsafe { &*self.desc }.prepare(mode)
    }

    /// Lock-free `prepare(PollMode::Read)` returning the observed read `readiness_gen`.
    #[inline]
    pub fn prepare_read(&self) -> u64 {
        self.prepare(PollMode::Read)
    }

    /// Lock-free `prepare(PollMode::Write)` returning the observed write `readiness_gen`.
    #[inline]
    pub fn prepare_write(&self) -> u64 {
        self.prepare(PollMode::Write)
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` for `mode`
    /// without clearing `READY_BIT`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        // SAFETY: Holding `in_flight` ref guarantees `self.desc` is alive at its exact `fd_generation`.
        unsafe { &*self.desc }.readiness_gen(mode)
    }

    /// Clears `READY_BIT` on `mode` iff `readiness_gen` is still `expected_gen`
    /// (called only after a non-blocking syscall returned `WouldBlock`).
    #[inline]
    pub fn clear_ready_if_gen(&self, mode: PollMode, expected_gen: u64) {
        // SAFETY: Holding `in_flight` ref guarantees `self.desc` is alive at its exact `fd_generation`.
        unsafe { &*self.desc }.clear_ready_if_gen(mode, expected_gen);
    }
}

#[cfg(not(baml_loom))]
impl Drop for InFlightGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.poller.release_ref(self.desc);
    }
}

/// Generation-checked RAII handle owning a registered OS descriptor on [`BexNetPoller`].
///
/// Pairs `(poller, desc, fd_generation)` so every `try_acquire()` (`in_flight` ref), readiness poll,
/// `clear_waker`, and `close()` / `Drop` atomically checks `fd_generation` against `PollDescriptor::lifecycle`.
/// Stale operations after explicit `close()` fail harmlessly with `BrokenPipe` and can NEVER
/// touch or close another connection's recycled FD or `PollDescriptor` slot!
#[cfg(not(baml_loom))]
pub struct OwnedPollHandle {
    poller: &'static BexNetPoller,
    desc: *mut PollDescriptor,
    fd_generation: u64,
}

#[cfg(not(baml_loom))]
// SAFETY: `desc` is a non-moving slab pointer synchronized via `lifecycle` CAS and direction mutexes.
unsafe impl Send for OwnedPollHandle {}
#[cfg(not(baml_loom))]
// SAFETY: Concurrent operations validate `fd_generation` atomically in `lifecycle`.
unsafe impl Sync for OwnedPollHandle {}

#[cfg(not(baml_loom))]
impl OwnedPollHandle {
    /// Registers an OS file descriptor on [`BexNetPoller::global()`] with `interest`.
    #[cfg(unix)]
    pub fn register(fd: std::os::fd::RawFd, interest: Interest) -> io::Result<Self> {
        BexNetPoller::global().register_fd_handle(fd, interest)
    }

    /// Returns the underlying non-moving [`PollDescriptor`] pointer.
    #[inline]
    pub const fn poll_desc(&self) -> *mut PollDescriptor {
        self.desc
    }

    /// Returns this handle's 39-bit activation `fd_generation` generation.
    #[inline]
    pub const fn fd_generation(&self) -> u64 {
        self.fd_generation
    }

    /// Returns `true` if this handle's descriptor has been closed (or slot recycled).
    #[inline]
    pub fn is_closed(&self) -> bool {
        if self.desc.is_null() {
            return true;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.is_closed_for(self.fd_generation)
    }

    /// Returns the raw OS file descriptor (`-1` if closed or generation mismatched).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        if self.is_closed() {
            return -1;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.raw_fd()
    }

    /// Atomically verifies `fd_generation` and `!CLOSED` and pins an `in_flight` syscall reference
    /// (**0 locks**, 1 single-word 64-bit CAS!).
    #[inline]
    pub fn try_acquire(&self) -> io::Result<InFlightGuard<'_>> {
        if self.desc.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        // SAFETY: Non-moving slab pointer.
        let desc = unsafe { &*self.desc };
        if !desc.try_acquire_ref(self.fd_generation) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        let fd = desc.raw_fd();
        Ok(InFlightGuard {
            poller: self.poller,
            desc: self.desc,
            fd,
        })
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` for `mode`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        if self.desc.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.readiness_gen(mode)
    }

    /// Generation-checked multi-waiter readiness poll comparing against `observed_gen`
    /// captured by [`InFlightGuard::prepare`] BEFORE the non-blocking syscall returned `EAGAIN`.
    #[inline]
    pub fn poll_ready_since(
        &self,
        mode: PollMode,
        observed_gen: u64,
        prev_waiter_id: u64,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if self.desc.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.poll_waker_ready_with_dedup(
            mode,
            Some(self.fd_generation),
            Some(observed_gen),
            prev_waiter_id,
            false,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    /// Generation-checked multi-waiter edge readiness poll (for standalone `readable()`/`writable()`).
    #[inline]
    pub fn poll_ready(
        &self,
        mode: PollMode,
        prev_waiter_id: u64,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if self.desc.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.poll_waker_ready_with_dedup(
            mode,
            Some(self.fd_generation),
            None,
            prev_waiter_id,
            false,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    /// Untracked generation-checked edge readiness poll deduplicating identical wakers
    /// (for callers like `ProcExitHandle::poll_exit` that do not store a `waiter_id`).
    #[inline]
    pub fn poll_ready_dedup(&self, mode: PollMode, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.desc.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            )));
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }
            .poll_waker_ready_with_dedup(
                mode,
                Some(self.fd_generation),
                None,
                0,
                true,
                cx.waker(),
                &self.poller.active_waiters,
            )
            .0
    }

    /// Generation-checked removal of a registered waker on future `Drop`.
    #[inline]
    pub fn clear_waker(&self, mode: PollMode, waiter_id: u64) -> bool {
        if self.desc.is_null() || waiter_id == 0 {
            return false;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.clear_waker(
            mode,
            Some(self.fd_generation),
            waiter_id,
            &self.poller.active_waiters,
        )
    }

    /// Idempotently closes this descriptor for `self.fd_generation`, waking all parked waiters
    /// and closing the OS FD immediately once `in_flight` refs reach 0.
    #[inline]
    pub fn close(&self) {
        if !self.desc.is_null() {
            self.poller
                .deregister_and_close_seq(self.desc, self.fd_generation);
        }
    }
}

#[cfg(not(baml_loom))]
impl Drop for OwnedPollHandle {
    fn drop(&mut self) {
        self.close();
    }
}

// ============================================================================
// BexNetPoller (Integrated Edge-Triggered OS Reactor)
// ============================================================================

#[cfg(not(baml_loom))]
const POLL_BATCH_SIZE: usize = 128;

/// Integrated edge-triggered OS I/O poller (`kqueue` / `epoll` / Windows stub) backed
/// by a type-stable non-moving [`PollDescriptorSlab`].
#[cfg(not(baml_loom))]
pub struct BexNetPoller {
    sys: SysPoller,
    slab: PollDescriptorSlab,
    active_waiters: AtomicUsize,
}

#[cfg(not(baml_loom))]
// SAFETY: `SysPoller` FDs and `PollDescriptorSlab` are thread-safe via kernel & atomic synchronization.
unsafe impl Send for BexNetPoller {}
#[cfg(not(baml_loom))]
// SAFETY: Concurrent registration, close, wake, and polling are synchronized via atomics.
unsafe impl Sync for BexNetPoller {}

/// Handle tracking a child process registered via [`BexNetPoller::register_proc_exit`].
#[cfg(not(baml_loom))]
pub struct ProcExitHandle {
    handle: Option<OwnedPollHandle>,
    already_exited: bool,
}

#[cfg(not(baml_loom))]
impl ProcExitHandle {
    /// Returns the underlying [`PollDescriptor`] pointer (null if process had already exited).
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDescriptor {
        self.handle
            .as_ref()
            .map_or(std::ptr::null_mut(), OwnedPollHandle::poll_desc)
    }

    /// Polls whether the tracked process has exited, registering `cx.waker()` if still running.
    pub fn poll_exit(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.already_exited {
            return Poll::Ready(Ok(()));
        }
        let Some(handle) = &self.handle else {
            return Poll::Ready(Ok(()));
        };
        // SAFETY: `handle` owns a live generation on `PollDescriptor` until `Drop`.
        let desc = unsafe { &*handle.poll_desc() };
        if (desc.flags.load(Ordering::Acquire) & POLL_DESC_FLAG_PROC_EXITED) != 0 {
            return Poll::Ready(Ok(()));
        }
        match handle.poll_ready_dedup(PollMode::Read, cx) {
            Poll::Ready(res) => Poll::Ready(res),
            Poll::Pending => {
                if (desc.flags.load(Ordering::Acquire) & POLL_DESC_FLAG_PROC_EXITED) != 0 {
                    Poll::Ready(Ok(()))
                } else {
                    Poll::Pending
                }
            }
        }
    }

    /// Returns `true` if the process had already exited when registered.
    #[inline]
    pub const fn already_exited(&self) -> bool {
        self.already_exited
    }
}

#[cfg(not(baml_loom))]
impl BexNetPoller {
    /// Constructs a standalone [`BexNetPoller`] instance (primarily for isolated tests).
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            sys: SysPoller::new()?,
            slab: PollDescriptorSlab::new(),
            active_waiters: AtomicUsize::new(0),
        })
    }

    /// Returns the process-wide singleton [`BexNetPoller`], initializing it once and
    /// registering its [`IoPollerOps`] + [`NetWaitOps`] vtables with `bex2_scheduler`
    /// through `bex2_runtime`'s process-wide `extern "C"` hooks.
    pub fn global() -> &'static Self {
        #[cfg(not(feature = "standalone"))]
        {
            unsafe extern "C" fn init_global() -> *mut c_void {
                let poller = Box::new(
                    BexNetPoller::new().expect("failed to initialize global BexNetPoller"),
                );
                let ptr = Box::into_raw(poller).cast::<c_void>();
                // SAFETY: `GLOBAL_NET_WAIT_OPS` is `'static`.
                unsafe { baml_rt_register_net_wait_ops(&raw const GLOBAL_NET_WAIT_OPS) };
                ptr
            }

            // SAFETY: `init_global` returns a leaked `'static` `BexNetPoller` pointer and
            // `GLOBAL_IO_POLLER_OPS` is `'static`.
            let raw = unsafe {
                baml_rt_io_poller_get_or_init(init_global, &raw const GLOBAL_IO_POLLER_OPS)
            };
            // SAFETY: `baml_rt_io_poller_get_or_init` always returns the valid singleton pointer.
            unsafe { &*raw.cast::<Self>() }
        }
        #[cfg(feature = "standalone")]
        {
            static LOCAL: std::sync::OnceLock<BexNetPoller> = std::sync::OnceLock::new();
            LOCAL.get_or_init(|| {
                BexNetPoller::new().expect("failed to initialize standalone BexNetPoller")
            })
        }
    }

    /// Returns the static [`IoPollerOps`] vtable for wiring a [`BexNetPoller`] into `BexScheduler`.
    #[inline]
    pub const fn io_poller_ops() -> &'static IoPollerOps {
        &GLOBAL_IO_POLLER_OPS
    }

    /// Returns the static [`NetWaitOps`] vtable for wiring a [`BexNetPoller`] into `BexScheduler`.
    #[inline]
    pub const fn net_wait_ops() -> &'static NetWaitOps {
        &GLOBAL_NET_WAIT_OPS
    }

    /// Registers an OS file descriptor (`fd`) for persistent edge-triggered `ReadWrite`
    /// readiness notifications, returning `(pd_ptr, fd_generation)`.
    #[cfg(unix)]
    pub fn register_fd_with_seq(
        &self,
        fd: std::os::fd::RawFd,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    /// Registers an OS file descriptor (`fd`) with explicit [`Interest`], returning `(pd_ptr, fd_generation)`.
    #[cfg(unix)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(i64::from(fd), false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            // Roll back slot without closing caller's `fd`.
            let _ = desc.mark_closed(fd_generation);
            let _ = desc.release_ref_raw();
            desc.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fd_generation))
    }

    /// Registers an OS file descriptor (`fd`) with explicit [`Interest`], returning an RAII
    /// generation-checked [`OwnedPollHandle`].
    #[cfg(unix)]
    pub fn register_fd_handle(
        &'static self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (desc, fd_generation) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            desc,
            fd_generation,
        })
    }

    /// Convenience wrapper returning `*mut PollDescriptor` for isolated tests.
    #[cfg(unix)]
    pub fn register_fd(&self, fd: std::os::fd::RawFd) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

    /// Windows placeholder FD registration matching Unix signature shape.
    #[cfg(windows)]
    pub fn register_fd_with_seq(&self, fd: i64) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    /// Windows placeholder FD registration with explicit [`Interest`].
    #[cfg(windows)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        let pd_ptr = self.slab.allocate();
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(fd, false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            let _ = desc.mark_closed(fd_generation);
            let _ = desc.release_ref_raw();
            desc.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fd_generation))
    }

    /// Windows placeholder FD registration returning [`OwnedPollHandle`].
    #[cfg(windows)]
    pub fn register_fd_handle(
        &'static self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (desc, fd_generation) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            desc,
            fd_generation,
        })
    }

    /// Windows placeholder FD registration returning `*mut PollDescriptor`.
    #[cfg(windows)]
    pub fn register_fd(&self, fd: i64) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

    /// Registers a child process `pid` for exit readiness (`EVFILT_PROC` `NOTE_EXIT` on
    /// macOS/BSD, `pidfd_open` on Linux).
    pub fn register_proc_exit(&'static self, pid: u32) -> io::Result<ProcExitHandle> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let desc = unsafe { &*pd_ptr };
        let (token, fd_generation) = desc.activate(i64::from(pid), true);
        match self.sys.register_proc_exit(pid, token) {
            Ok(ProcRegOutcome::Registered) => Ok(ProcExitHandle {
                handle: Some(OwnedPollHandle {
                    poller: self,
                    desc: pd_ptr,
                    fd_generation,
                }),
                already_exited: false,
            }),
            Ok(ProcRegOutcome::AlreadyExited) => {
                let _ = desc.mark_closed(fd_generation);
                let _ = desc.release_ref_raw();
                desc.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Ok(ProcExitHandle {
                    handle: None,
                    already_exited: true,
                })
            }
            Ok(ProcRegOutcome::PidFd(pidfd)) => {
                desc.fd.store(pidfd, Ordering::Release);
                Ok(ProcExitHandle {
                    handle: Some(OwnedPollHandle {
                        poller: self,
                        desc: pd_ptr,
                        fd_generation,
                    }),
                    already_exited: false,
                })
            }
            Err(err) => {
                let _ = desc.mark_closed(fd_generation);
                let _ = desc.release_ref_raw();
                desc.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Err(err)
            }
        }
    }

    /// Generation-checked idempotent close for `(pd_ptr, expected_seq)`:
    /// 1. Single-word `SeqCst` CAS verifies `fd_generation == expected_seq` and sets `LIFECYCLE_CLOSED`.
    /// 2. Wakes **all** parked read and write waiters on `pd_ptr`.
    /// 3. Releases the owner's base reference via [`Self::release_ref`]; actual kernel
    ///    deregistration, `libc::close(fd)`, `fd_generation` bump, and slab recycle fire immediately
    ///    once all `in_flight` syscalls finish (`refs == 0`).
    pub fn deregister_and_close_seq(&self, pd_ptr: *mut PollDescriptor, expected_seq: u64) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        let desc = unsafe { &*pd_ptr };
        if desc.mark_closed(expected_seq) != CloseOutcome::MarkedClosed {
            return;
        }
        let waiters = desc.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        self.release_ref(pd_ptr);
    }

    /// Convenience close using `desc`'s current `fd_generation` (for isolated tests owning raw `*mut PollDescriptor`).
    pub fn deregister_and_close(&self, pd_ptr: *mut PollDescriptor) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: Non-moving slab pointer.
        let seq = unsafe { &*pd_ptr }.fd_generation();
        self.deregister_and_close_seq(pd_ptr, seq);
    }

    /// Generation-checked `in_flight` increment on `(pd_ptr, expected_seq)`.
    #[inline]
    pub fn try_acquire_ref(pd_ptr: *mut PollDescriptor, expected_seq: u64) -> bool {
        if pd_ptr.is_null() {
            return false;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        unsafe { &*pd_ptr }.try_acquire_ref(expected_seq)
    }

    /// Decrements the `in_flight` reference count on `pd_ptr`, executing final kernel
    /// deregistration, `libc::close(fd)`, `fd_generation` bump, and slab recycle if refcount hit `0` while closed.
    #[inline]
    pub fn release_ref(&self, pd_ptr: *mut PollDescriptor) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        let desc = unsafe { &*pd_ptr };
        if desc.release_ref_raw() {
            self.finalize_closed_desc(pd_ptr);
        }
    }

    fn finalize_closed_desc(&self, pd_ptr: *mut PollDescriptor) {
        // SAFETY: `refs == 0` and `CLOSED == 1`, so we have exclusive teardown ownership.
        let desc = unsafe { &*pd_ptr };
        let fd = desc.raw_fd();
        let is_proc = desc.is_proc();

        if fd >= 0 {
            if is_proc {
                #[cfg(target_os = "linux")]
                {
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    // SAFETY: Exclusive ownership of Linux `pidfd` after `refs == 0`.
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(not(target_os = "linux"))]
                {
                    self.sys.deregister_proc(fd as u32);
                }
            } else {
                #[cfg(unix)]
                {
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    // SAFETY: Exclusive ownership of `raw_fd` after `refs == 0`.
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(windows)]
                {
                    self.sys.deregister_fd(fd);
                }
            }
        }

        // Drain any last-instant racing waiters and bump `fd_generation` BEFORE returning to slab!
        let waiters = desc.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        desc.reset_for_recycle(&self.active_waiters);
        self.slab.recycle(pd_ptr);
    }

    /// Lock-free hot-path helper clearing `READY_BIT` on `Read` and returning `readiness_gen`.
    #[inline]
    pub fn prepare_read(pd_ptr: *mut PollDescriptor) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.prepare(PollMode::Read)
    }

    /// Lock-free hot-path helper clearing `READY_BIT` on `Write` and returning `readiness_gen`.
    #[inline]
    pub fn prepare_write(pd_ptr: *mut PollDescriptor) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.prepare(PollMode::Write)
    }

    /// Polls read readiness on a raw `pd_ptr`, registering `cx.waker()` if not yet ready.
    #[inline]
    pub fn poll_read_ready(
        &self,
        pd_ptr: *mut PollDescriptor,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDescriptor",
            )));
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }
            .poll_waker_ready(
                PollMode::Read,
                None,
                None,
                0,
                cx.waker(),
                &self.active_waiters,
            )
            .0
    }

    /// Polls write readiness on a raw `pd_ptr`, registering `cx.waker()` if not yet ready.
    #[inline]
    pub fn poll_write_ready(
        &self,
        pd_ptr: *mut PollDescriptor,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDescriptor",
            )));
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }
            .poll_waker_ready(
                PollMode::Write,
                None,
                None,
                0,
                cx.waker(),
                &self.active_waiters,
            )
            .0
    }

    /// Arms a `BexTask` waiter on `pd_ptr` for naked `baml_rt_net_wait`:
    /// returns `0` = armed, `1` = already ready, `-1` = closed.
    #[inline]
    pub fn wait_net_bex_task_try_arm(
        &self,
        pd_ptr: *mut PollDescriptor,
        mode: PollMode,
        task: *mut c_void,
        task_gen: u32,
        gate: BexTaskGate,
    ) -> i64 {
        if pd_ptr.is_null() {
            return -1;
        }
        // SAFETY: Non-moving slab pointer.
        match unsafe { &*pd_ptr }.try_arm_bex_task(
            mode,
            None,
            task,
            task_gen,
            gate,
            &self.active_waiters,
        ) {
            ArmOutcome::Armed => 0,
            ArmOutcome::AlreadyReady => 1,
            ArmOutcome::Closed => -1,
        }
    }

    /// Removes a previously armed `BexTask` waiter on timeout or cancellation.
    #[inline]
    pub fn wait_net_bex_task_cancel(
        &self,
        pd_ptr: *mut PollDescriptor,
        mode: PollMode,
        task: *mut c_void,
        task_gen: u32,
    ) {
        if !pd_ptr.is_null() {
            // SAFETY: Non-moving slab pointer.
            let _ = unsafe { &*pd_ptr }.cancel_bex_task(
                mode,
                task,
                Some(task_gen),
                &self.active_waiters,
            );
        }
    }

    /// Lock-free coalesced wakeup kicking any `OSWorker` blocked in [`Self::poll_blocking`].
    #[inline]
    pub fn wake(&self) {
        self.sys.wake();
    }

    /// Returns `true` if at least one I/O waiter is currently parked on this poller.
    #[inline]
    pub fn has_waiters(&self) -> bool {
        self.active_waiters.load(Ordering::Acquire) > 0
    }

    /// Returns the number of currently live (un-recycled) [`PollDescriptor`] descriptors.
    #[inline]
    pub fn live_descriptors(&self) -> usize {
        self.slab.live_count()
    }

    /// Non-blocking poll (`timeout = 0`), dispatching ready waiters via `wake_cb` (for
    /// `BexTask`s) and `Waker::wake()` (for Rust `Future`s).
    pub fn poll_nonblocking(&self, wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>) -> usize {
        self.poll_with_timeout(0, wake_cb)
    }

    /// Blocking poll up to `timeout_ns` (`u64::MAX` = indefinite), dispatching ready
    /// waiters via `wake_cb` and `Waker::wake()`.
    pub fn poll_blocking(
        &self,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        self.poll_with_timeout(timeout_ns, wake_cb)
    }

    fn poll_with_timeout(
        &self,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        let mut events = [SysEvent::default(); POLL_BATCH_SIZE];
        let Ok(n) = self.sys.poll(timeout_ns, &mut events) else {
            return 0;
        };

        let mut woken = 0usize;
        for ev in events.iter().take(n) {
            let (slab_idx, event_seq) = unpack_poll_token(ev.token);
            if event_seq == 0 {
                continue;
            }
            let pd_ptr = self.slab.get_by_index(slab_idx);
            if pd_ptr.is_null() {
                continue;
            }
            // SAFETY: Non-moving slab pointer.
            let desc = unsafe { &*pd_ptr };

            // Single-word CAS validates `fd_generation == event_seq && !CLOSED` AND pins `in_flight`!
            if !desc.try_acquire_ref(event_seq) {
                continue;
            }

            // Record advisory error/EOF/proc-exit flags BEFORE notifying waiters.
            let mut flag_bits = 0u32;
            if ev.error {
                flag_bits |= POLL_DESC_FLAG_EVENT_ERR;
            }
            if ev.read_eof {
                flag_bits |= POLL_DESC_FLAG_READ_EOF;
            }
            if ev.write_eof {
                flag_bits |= POLL_DESC_FLAG_WRITE_EOF;
            }
            if ev.readable && desc.is_proc() {
                flag_bits |= POLL_DESC_FLAG_PROC_EXITED;
            }
            if flag_bits != 0 {
                desc.flags.fetch_or(flag_bits, Ordering::Release);
            }

            let read_waiters = if ev.readable {
                desc.notify(PollMode::Read, &self.active_waiters)
            } else {
                Vec::new()
            };
            let write_waiters = if ev.writable {
                desc.notify(PollMode::Write, &self.active_waiters)
            } else {
                Vec::new()
            };

            // Release `in_flight` ref BEFORE invoking user/scheduler wake callbacks!
            self.release_ref(pd_ptr);

            for waiter in read_waiters {
                dispatch_waiter(waiter, wake_cb);
                woken += 1;
            }
            for waiter in write_waiters {
                dispatch_waiter(waiter, wake_cb);
                woken += 1;
            }
        }
        woken
    }
}

#[cfg(not(baml_loom))]
fn dispatch_waiter(waiter: PollWaiter, wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>) {
    match waiter {
        PollWaiter::Waker(waker) => {
            waker.wake();
        }
        PollWaiter::BexTask {
            task,
            expected_gen,
            gate,
        } => {
            if let Some((cb, sched_ctx)) = wake_cb {
                // SAFETY: `gate` stays alive for the duration of `cb` and drops immediately after.
                unsafe { cb(sched_ctx, task.cast::<u8>(), expected_gen, gate.raw_ptr()) };
            } else {
                gate.wake_direct(task, expected_gen);
            }
        }
    }
}

#[cfg(not(baml_loom))]
fn wake_waiter_direct(waiter: PollWaiter) {
    match waiter {
        PollWaiter::Waker(waker) => waker.wake(),
        PollWaiter::BexTask {
            task,
            expected_gen,
            gate,
        } => {
            gate.wake_direct(task, expected_gen);
        }
    }
}

// ============================================================================
// Static C-ABI Trampolines for `IoPollerOps` & `NetWaitOps`
// ============================================================================

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_poll_nonblocking(
    state: *mut c_void,
    wake_cb: IoWakeCallbackFn,
    sched_ctx: *mut c_void,
) -> usize {
    if state.is_null() {
        return 0;
    }
    // SAFETY: `state` is the registered `*mut BexNetPoller`.
    let poller = unsafe { &*state.cast::<BexNetPoller>() };
    poller.poll_nonblocking(Some((wake_cb, sched_ctx)))
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_poll_blocking(
    state: *mut c_void,
    timeout_ns: u64,
    wake_cb: IoWakeCallbackFn,
    sched_ctx: *mut c_void,
) -> usize {
    if state.is_null() {
        return 0;
    }
    // SAFETY: `state` is the registered `*mut BexNetPoller`.
    let poller = unsafe { &*state.cast::<BexNetPoller>() };
    poller.poll_blocking(timeout_ns, Some((wake_cb, sched_ctx)))
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_wake(state: *mut c_void) {
    if !state.is_null() {
        // SAFETY: `state` is the registered `*mut BexNetPoller`.
        unsafe { &*state.cast::<BexNetPoller>() }.wake();
    }
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_has_waiters(state: *mut c_void) -> u8 {
    if state.is_null() {
        return 0;
    }
    // SAFETY: `state` is the registered `*mut BexNetPoller`.
    u8::from(unsafe { &*state.cast::<BexNetPoller>() }.has_waiters())
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_net_wait_try_arm(
    poll_desc: *mut c_void,
    mode: u32,
    task: *mut c_void,
    task_gen: u32,
    wake_gate: *const c_void,
    gate_wake: WakeGateWakeFn,
    gate_drop: WakeGateDropFn,
) -> i64 {
    let poller = BexNetPoller::global();
    let gate = BexTaskGate::from_raw(wake_gate, Some(gate_wake), Some(gate_drop));
    poller.wait_net_bex_task_try_arm(
        poll_desc.cast::<PollDescriptor>(),
        PollMode::from_u32(mode),
        task,
        task_gen,
        gate,
    )
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_net_wait_cancel(
    poll_desc: *mut c_void,
    mode: u32,
    task: *mut c_void,
    task_gen: u32,
) {
    let poller = BexNetPoller::global();
    poller.wait_net_bex_task_cancel(
        poll_desc.cast::<PollDescriptor>(),
        PollMode::from_u32(mode),
        task,
        task_gen,
    );
}

#[cfg(not(baml_loom))]
static GLOBAL_IO_POLLER_OPS: IoPollerOps = IoPollerOps {
    poll_nonblocking: c_poll_nonblocking,
    poll_blocking: c_poll_blocking,
    wake: c_wake,
    has_waiters: c_has_waiters,
};

#[cfg(not(baml_loom))]
static GLOBAL_NET_WAIT_OPS: NetWaitOps = NetWaitOps {
    try_arm: c_net_wait_try_arm,
    cancel_wait: c_net_wait_cancel,
};
