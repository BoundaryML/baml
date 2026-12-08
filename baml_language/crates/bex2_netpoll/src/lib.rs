//! Zero-Tokio integrated edge-triggered OS netpoller (`bex2_netpoll`) for `bex2_scheduler`.
//!
//! - **macOS / BSD**: raw `libc::kqueue` (`EVFILT_READ` + `EVFILT_WRITE` armed once with
//!   `EV_ADD | EV_CLEAR`, lock-free coalesced `EVFILT_USER` + `NOTE_TRIGGER` `wake()`,
//!   and `EVFILT_PROC` + `NOTE_EXIT` for child processes).
//! - **Linux**: raw `libc::epoll` (`EPOLL_CLOEXEC`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//!   non-blocking `eventfd` for `wake()`, and `pidfd_open` for child processes).
//! - **Windows**: compiling `SysPoller` adapter stub preserving cross-platform builds.
//! - **Type-stable [`PollDescSlab`]**: 2-level lock-free directory (`4096 × 256` slots) with
//!   single-word `[fdseq: 39 | CLOSED: 1 | refs: 24]` lifecycle CAS (zero TOCTOU between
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
    LIFECYCLE_SEQ_MASK, LIFECYCLE_SEQ_SHIFT, MAX_POLL_DESC_CHUNKS, PD_FLAG_EVENT_ERR, PD_FLAG_PROC,
    PD_FLAG_PROC_EXITED, PD_FLAG_READ_EOF, PD_FLAG_WRITE_EOF, POLL_DESCS_PER_CHUNK, PollDesc,
    PollDescSlab, PollMode, PollWaiter, WAKE_TOKEN, WakeGateDropFn, WakeGateWakeFn, pack_lifecycle,
    pack_poll_token, unpack_lifecycle, unpack_poll_token,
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

/// RAII syscall guard pinning `in_flight` refcount on a [`PollDesc`] for a single
/// non-blocking OS syscall (`recv`, `send`, `accept`, `read`, `write`, `getsockopt`, ...).
///
/// Guarantees `libc::close(fd)` and slab recycling CANNOT occur until this guard drops.
#[cfg(not(baml_loom))]
pub struct InFlightGuard<'a> {
    poller: &'a BexNetPoller,
    pd: *mut PollDesc,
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
        // SAFETY: Holding `in_flight` ref guarantees `self.pd` is alive at its exact `fdseq`.
        unsafe { &*self.pd }.prepare(mode)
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
}

#[cfg(not(baml_loom))]
impl Drop for InFlightGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.poller.decref(self.pd);
    }
}

/// Generation-checked RAII handle owning a registered OS descriptor on [`BexNetPoller`].
///
/// Pairs `(poller, pd, fdseq)` so every `try_acquire()` (`in_flight` ref), readiness poll,
/// `clear_waker`, and `close()` / `Drop` atomically checks `fdseq` against `PollDesc::lifecycle`.
/// Stale operations after explicit `close()` fail harmlessly with `BrokenPipe` and can NEVER
/// touch or close another connection's recycled FD or `PollDesc` slot!
#[cfg(not(baml_loom))]
pub struct OwnedPollHandle {
    poller: &'static BexNetPoller,
    pd: *mut PollDesc,
    fdseq: u64,
}

#[cfg(not(baml_loom))]
// SAFETY: `pd` is a non-moving slab pointer synchronized via `lifecycle` CAS and direction mutexes.
unsafe impl Send for OwnedPollHandle {}
#[cfg(not(baml_loom))]
// SAFETY: Concurrent operations validate `fdseq` atomically in `lifecycle`.
unsafe impl Sync for OwnedPollHandle {}

#[cfg(not(baml_loom))]
impl OwnedPollHandle {
    /// Registers an OS file descriptor on [`BexNetPoller::global()`] with `interest`.
    #[cfg(unix)]
    pub fn register(fd: std::os::fd::RawFd, interest: Interest) -> io::Result<Self> {
        BexNetPoller::global().register_fd_handle(fd, interest)
    }

    /// Returns the underlying non-moving [`PollDesc`] pointer.
    #[inline]
    pub const fn poll_desc(&self) -> *mut PollDesc {
        self.pd
    }

    /// Returns this handle's 39-bit activation `fdseq` generation.
    #[inline]
    pub const fn fdseq(&self) -> u64 {
        self.fdseq
    }

    /// Returns `true` if this handle's descriptor has been closed (or slot recycled).
    #[inline]
    pub fn is_closed(&self) -> bool {
        if self.pd.is_null() {
            return true;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.is_closed_for(self.fdseq)
    }

    /// Returns the raw OS file descriptor (`-1` if closed or generation mismatched).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        if self.is_closed() {
            return -1;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.raw_fd()
    }

    /// Atomically verifies `fdseq` and `!CLOSED` and pins an `in_flight` syscall reference
    /// (**0 locks**, 1 single-word 64-bit CAS!).
    #[inline]
    pub fn try_acquire(&self) -> io::Result<InFlightGuard<'_>> {
        if self.pd.is_null() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        // SAFETY: Non-moving slab pointer.
        let pd = unsafe { &*self.pd };
        if !pd.try_incref(self.fdseq) {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "descriptor is closed",
            ));
        }
        let fd = pd.raw_fd();
        Ok(InFlightGuard {
            poller: self.poller,
            pd: self.pd,
            fd,
        })
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` for `mode`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        if self.pd.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.readiness_gen(mode)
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
        if self.pd.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.poll_waker_ready(
            mode,
            Some(self.fdseq),
            Some(observed_gen),
            prev_waiter_id,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    /// Generation-checked multi-waiter edge readiness poll (for standalone `readable()`/`writable()`
    /// or `ProcExitHandle`).
    #[inline]
    pub fn poll_ready(
        &self,
        mode: PollMode,
        prev_waiter_id: u64,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if self.pd.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor is closed",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.poll_waker_ready(
            mode,
            Some(self.fdseq),
            None,
            prev_waiter_id,
            cx.waker(),
            &self.poller.active_waiters,
        )
    }

    /// Generation-checked removal of a registered waker on future `Drop`.
    #[inline]
    pub fn clear_waker(&self, mode: PollMode, waiter_id: u64) -> bool {
        if self.pd.is_null() || waiter_id == 0 {
            return false;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.pd }.clear_waker(
            mode,
            Some(self.fdseq),
            waiter_id,
            &self.poller.active_waiters,
        )
    }

    /// Idempotently closes this descriptor for `self.fdseq`, waking all parked waiters
    /// and closing the OS FD immediately once `in_flight` refs reach 0.
    #[inline]
    pub fn close(&self) {
        if !self.pd.is_null() {
            self.poller.deregister_and_close_seq(self.pd, self.fdseq);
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
/// by a type-stable non-moving [`PollDescSlab`].
#[cfg(not(baml_loom))]
pub struct BexNetPoller {
    sys: SysPoller,
    slab: PollDescSlab,
    active_waiters: AtomicUsize,
}

#[cfg(not(baml_loom))]
// SAFETY: `SysPoller` FDs and `PollDescSlab` are thread-safe via kernel & atomic synchronization.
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
    /// Returns the underlying [`PollDesc`] pointer (null if process had already exited).
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDesc {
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
        // SAFETY: `handle` owns a live generation on `PollDesc` until `Drop`.
        let pd = unsafe { &*handle.poll_desc() };
        if (pd.flags.load(Ordering::Acquire) & PD_FLAG_PROC_EXITED) != 0 {
            return Poll::Ready(Ok(()));
        }
        match handle.poll_ready(PollMode::Read, 0, cx).0 {
            Poll::Ready(res) => Poll::Ready(res),
            Poll::Pending => {
                if (pd.flags.load(Ordering::Acquire) & PD_FLAG_PROC_EXITED) != 0 {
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
            slab: PollDescSlab::new(),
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
    /// readiness notifications, returning `(pd_ptr, fdseq)`.
    #[cfg(unix)]
    pub fn register_fd_with_seq(&self, fd: std::os::fd::RawFd) -> io::Result<(*mut PollDesc, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    /// Registers an OS file descriptor (`fd`) with explicit [`Interest`], returning `(pd_ptr, fdseq)`.
    #[cfg(unix)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<(*mut PollDesc, u64)> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let pd = unsafe { &*pd_ptr };
        let (token, fdseq) = pd.activate(i64::from(fd), false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            // Roll back slot without closing caller's `fd`.
            let _ = pd.mark_closed(fdseq);
            let _ = pd.decref_raw();
            pd.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fdseq))
    }

    /// Registers an OS file descriptor (`fd`) with explicit [`Interest`], returning an RAII
    /// generation-checked [`OwnedPollHandle`].
    #[cfg(unix)]
    pub fn register_fd_handle(
        &'static self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (pd, fdseq) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            pd,
            fdseq,
        })
    }

    /// Convenience wrapper returning `*mut PollDesc` for isolated tests.
    #[cfg(unix)]
    pub fn register_fd(&self, fd: std::os::fd::RawFd) -> io::Result<*mut PollDesc> {
        self.register_fd_with_seq(fd).map(|(pd, _)| pd)
    }

    /// Windows placeholder FD registration matching Unix signature shape.
    #[cfg(windows)]
    pub fn register_fd_with_seq(&self, fd: i64) -> io::Result<(*mut PollDesc, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

    /// Windows placeholder FD registration with explicit [`Interest`].
    #[cfg(windows)]
    pub fn register_fd_interest_with_seq(
        &self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<(*mut PollDesc, u64)> {
        let pd_ptr = self.slab.allocate();
        let pd = unsafe { &*pd_ptr };
        let (token, fdseq) = pd.activate(fd, false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            let _ = pd.mark_closed(fdseq);
            let _ = pd.decref_raw();
            pd.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok((pd_ptr, fdseq))
    }

    /// Windows placeholder FD registration returning [`OwnedPollHandle`].
    #[cfg(windows)]
    pub fn register_fd_handle(
        &'static self,
        fd: i64,
        interest: Interest,
    ) -> io::Result<OwnedPollHandle> {
        let (pd, fdseq) = self.register_fd_interest_with_seq(fd, interest)?;
        Ok(OwnedPollHandle {
            poller: self,
            pd,
            fdseq,
        })
    }

    /// Windows placeholder FD registration returning `*mut PollDesc`.
    #[cfg(windows)]
    pub fn register_fd(&self, fd: i64) -> io::Result<*mut PollDesc> {
        self.register_fd_with_seq(fd).map(|(pd, _)| pd)
    }

    /// Registers a child process `pid` for exit readiness (`EVFILT_PROC` `NOTE_EXIT` on
    /// macOS/BSD, `pidfd_open` on Linux).
    pub fn register_proc_exit(&'static self, pid: u32) -> io::Result<ProcExitHandle> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let pd = unsafe { &*pd_ptr };
        let (token, fdseq) = pd.activate(i64::from(pid), true);
        match self.sys.register_proc_exit(pid, token) {
            Ok(ProcRegOutcome::Registered) => Ok(ProcExitHandle {
                handle: Some(OwnedPollHandle {
                    poller: self,
                    pd: pd_ptr,
                    fdseq,
                }),
                already_exited: false,
            }),
            Ok(ProcRegOutcome::AlreadyExited) => {
                let _ = pd.mark_closed(fdseq);
                let _ = pd.decref_raw();
                pd.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Ok(ProcExitHandle {
                    handle: None,
                    already_exited: true,
                })
            }
            Ok(ProcRegOutcome::PidFd(pidfd)) => {
                pd.fd.store(pidfd, Ordering::Release);
                Ok(ProcExitHandle {
                    handle: Some(OwnedPollHandle {
                        poller: self,
                        pd: pd_ptr,
                        fdseq,
                    }),
                    already_exited: false,
                })
            }
            Err(err) => {
                let _ = pd.mark_closed(fdseq);
                let _ = pd.decref_raw();
                pd.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Err(err)
            }
        }
    }

    /// Generation-checked idempotent close for `(pd_ptr, expected_seq)`:
    /// 1. Single-word `SeqCst` CAS verifies `fdseq == expected_seq` and sets `LIFECYCLE_CLOSED`.
    /// 2. Wakes **all** parked read and write waiters on `pd_ptr`.
    /// 3. Releases the owner's base reference via [`Self::decref`]; actual kernel
    ///    deregistration, `libc::close(fd)`, `fdseq` bump, and slab recycle fire immediately
    ///    once all `in_flight` syscalls finish (`refs == 0`).
    pub fn deregister_and_close_seq(&self, pd_ptr: *mut PollDesc, expected_seq: u64) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        let pd = unsafe { &*pd_ptr };
        if pd.mark_closed(expected_seq) != CloseOutcome::MarkedClosed {
            return;
        }
        let waiters = pd.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        self.decref(pd_ptr);
    }

    /// Convenience close using `pd`'s current `fdseq` (for isolated tests owning raw `*mut PollDesc`).
    pub fn deregister_and_close(&self, pd_ptr: *mut PollDesc) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: Non-moving slab pointer.
        let seq = unsafe { &*pd_ptr }.fdseq();
        self.deregister_and_close_seq(pd_ptr, seq);
    }

    /// Generation-checked `in_flight` increment on `(pd_ptr, expected_seq)`.
    #[inline]
    pub fn try_incref(pd_ptr: *mut PollDesc, expected_seq: u64) -> bool {
        if pd_ptr.is_null() {
            return false;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        unsafe { &*pd_ptr }.try_incref(expected_seq)
    }

    /// Decrements the `in_flight` reference count on `pd_ptr`, executing final kernel
    /// deregistration, `libc::close(fd)`, `fdseq` bump, and slab recycle if refcount hit `0` while closed.
    #[inline]
    pub fn decref(&self, pd_ptr: *mut PollDesc) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        let pd = unsafe { &*pd_ptr };
        if pd.decref_raw() {
            self.finalize_closed_desc(pd_ptr);
        }
    }

    fn finalize_closed_desc(&self, pd_ptr: *mut PollDesc) {
        // SAFETY: `refs == 0` and `CLOSED == 1`, so we have exclusive teardown ownership.
        let pd = unsafe { &*pd_ptr };
        let fd = pd.raw_fd();
        let is_proc = pd.is_proc();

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

        // Drain any last-instant racing waiters and bump `fdseq` BEFORE returning to slab!
        let waiters = pd.drain_on_close(&self.active_waiters);
        for waiter in waiters {
            wake_waiter_direct(waiter);
        }
        pd.reset_for_recycle(&self.active_waiters);
        self.slab.recycle(pd_ptr);
    }

    /// Lock-free hot-path helper clearing `READY_BIT` on `Read` and returning `readiness_gen`.
    #[inline]
    pub fn prepare_read(pd_ptr: *mut PollDesc) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.prepare(PollMode::Read)
    }

    /// Lock-free hot-path helper clearing `READY_BIT` on `Write` and returning `readiness_gen`.
    #[inline]
    pub fn prepare_write(pd_ptr: *mut PollDesc) -> u64 {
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
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDesc",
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
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        if pd_ptr.is_null() {
            return Poll::Ready(Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "null PollDesc",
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
        pd_ptr: *mut PollDesc,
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
        pd_ptr: *mut PollDesc,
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

    /// Returns the number of currently live (un-recycled) [`PollDesc`] descriptors.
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
            let pd = unsafe { &*pd_ptr };

            // Single-word CAS validates `fdseq == event_seq && !CLOSED` AND pins `in_flight`!
            if !pd.try_incref(event_seq) {
                continue;
            }

            // Record advisory error/EOF/proc-exit flags BEFORE notifying waiters.
            let mut flag_bits = 0u32;
            if ev.error {
                flag_bits |= PD_FLAG_EVENT_ERR;
            }
            if ev.read_eof {
                flag_bits |= PD_FLAG_READ_EOF;
            }
            if ev.write_eof {
                flag_bits |= PD_FLAG_WRITE_EOF;
            }
            if ev.readable && pd.is_proc() {
                flag_bits |= PD_FLAG_PROC_EXITED;
            }
            if flag_bits != 0 {
                pd.flags.fetch_or(flag_bits, Ordering::Release);
            }

            let read_waiters = if ev.readable {
                pd.notify(PollMode::Read, &self.active_waiters)
            } else {
                Vec::new()
            };
            let write_waiters = if ev.writable {
                pd.notify(PollMode::Write, &self.active_waiters)
            } else {
                Vec::new()
            };

            // Release `in_flight` ref BEFORE invoking user/scheduler wake callbacks!
            self.decref(pd_ptr);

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
        poll_desc.cast::<PollDesc>(),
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
        poll_desc.cast::<PollDesc>(),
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
