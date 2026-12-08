//! Zero-Tokio integrated edge-triggered OS netpoller (`bex2_netpoll`) for `bex2_scheduler`.
//!
//! - **macOS / BSD**: raw `libc::kqueue` (`EVFILT_READ` + `EVFILT_WRITE` armed once with
//!   `EV_ADD | EV_CLEAR`, lock-free coalesced `EVFILT_USER` + `NOTE_TRIGGER` `wake()`,
//!   and `EVFILT_PROC` + `NOTE_EXIT` for child processes).
//! - **Linux**: raw `libc::epoll` (`EPOLL_CLOEXEC`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//!   non-blocking `eventfd` for `wake()`, and `pidfd_open` for child processes).
//! - **Windows**: compiling `SysPoller` adapter stub preserving cross-platform builds.
//! - **Type-stable [`PollDescSlab`]**: 2-level lock-free directory (`4096 × 256` slots) with
//!   `(slab_index << 32) | fdseq` kernel tokens (zero pointer-tagging UB, full 32-bit ABA
//!   generation) and `in_flight` syscall refcounting so `libc::close(fd)` never races with
//!   in-flight syscalls.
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
    ArmOutcome, LIFECYCLE_CLOSED, LIFECYCLE_REF_MASK, MAX_POLL_DESC_CHUNKS, PD_CLAIMING,
    PD_FLAG_EVENT_ERR, PD_FLAG_PROC, PD_FLAG_PROC_EXITED, PD_FLAG_READ_EOF, PD_FLAG_WRITE_EOF,
    PD_NIL, PD_READY, PD_WAIT, POLL_DESCS_PER_CHUNK, PollDesc, PollDescSlab, PollMode, PollWaiter,
    WAITER_TAG_WAKER, WAKE_TOKEN, pack_poll_token, unpack_poll_token,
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
/// to wake each ready `RunItem` (`BexTask`) directly on the polling `OSWorker`.
pub type IoWakeCallbackFn =
    unsafe extern "C" fn(sched_ctx: *mut c_void, item_raw: *mut u8, expected_gen: u32);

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
    fn baml_rt_wake_bex_task(task: *mut c_void, expected_gen: u32);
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
    poller: &'static BexNetPoller,
    pd: *mut PollDesc,
    already_exited: bool,
}

#[cfg(not(baml_loom))]
// SAFETY: `pd` is a non-moving slab pointer owned exclusively by this handle until `Drop`.
unsafe impl Send for ProcExitHandle {}
#[cfg(not(baml_loom))]
// SAFETY: Operations on `pd` are atomic.
unsafe impl Sync for ProcExitHandle {}

#[cfg(not(baml_loom))]
impl ProcExitHandle {
    /// Returns the underlying [`PollDesc`] pointer (null if process had already exited).
    #[inline]
    pub fn poll_desc(&self) -> *mut PollDesc {
        self.pd
    }

    /// Polls whether the tracked process has exited, registering `cx.waker()` if still running.
    pub fn poll_exit(&self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if self.already_exited || self.pd.is_null() {
            return Poll::Ready(Ok(()));
        }
        // SAFETY: `self.pd` is alive until `Drop`.
        let pd = unsafe { &*self.pd };
        if (pd.flags.load(Ordering::Acquire) & PD_FLAG_PROC_EXITED) != 0 {
            return Poll::Ready(Ok(()));
        }
        match self.poller.poll_read_ready(self.pd, cx) {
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
impl Drop for ProcExitHandle {
    fn drop(&mut self) {
        if !self.pd.is_null() {
            let pd = std::mem::replace(&mut self.pd, std::ptr::null_mut());
            self.poller.deregister_and_close(pd);
        }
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
                // Register `NetWaitOps` alongside `IoPollerOps` so naked `baml_rt_net_wait`
                // can arm `BexTask` waiters directly on `PollDesc`.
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
    /// readiness notifications, returning its non-moving [`PollDesc`] pointer.
    #[cfg(unix)]
    pub fn register_fd(&self, fd: std::os::fd::RawFd) -> io::Result<*mut PollDesc> {
        self.register_fd_interest(fd, Interest::ReadWrite)
    }

    /// Registers an OS file descriptor (`fd`) with explicit [`Interest`] (`ReadOnly`,
    /// `WriteOnly`, or `ReadWrite`).
    #[cfg(unix)]
    pub fn register_fd_interest(
        &self,
        fd: std::os::fd::RawFd,
        interest: Interest,
    ) -> io::Result<*mut PollDesc> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let pd = unsafe { &*pd_ptr };
        let token = pd.activate(i64::from(fd), false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            // Roll back slot without closing caller's `fd`.
            pd.mark_closed();
            let _ = pd.decref_raw();
            pd.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok(pd_ptr)
    }

    /// Windows placeholder FD registration matching Unix signature shape.
    #[cfg(windows)]
    pub fn register_fd(&self, fd: i64) -> io::Result<*mut PollDesc> {
        self.register_fd_interest(fd, Interest::ReadWrite)
    }

    /// Windows placeholder FD registration with explicit [`Interest`].
    #[cfg(windows)]
    pub fn register_fd_interest(&self, fd: i64, interest: Interest) -> io::Result<*mut PollDesc> {
        let pd_ptr = self.slab.allocate();
        let pd = unsafe { &*pd_ptr };
        let token = pd.activate(fd, false);
        if let Err(err) = self.sys.register_fd(fd, token, interest) {
            pd.mark_closed();
            let _ = pd.decref_raw();
            pd.reset_for_recycle(&self.active_waiters);
            self.slab.recycle(pd_ptr);
            return Err(err);
        }
        Ok(pd_ptr)
    }

    /// Registers a child process `pid` for exit readiness (`EVFILT_PROC` `NOTE_EXIT` on
    /// macOS/BSD, `pidfd_open` on Linux).
    pub fn register_proc_exit(&'static self, pid: u32) -> io::Result<ProcExitHandle> {
        let pd_ptr = self.slab.allocate();
        // SAFETY: Exclusively allocated above.
        let pd = unsafe { &*pd_ptr };
        let token = pd.activate(i64::from(pid), true);
        match self.sys.register_proc_exit(pid, token) {
            Ok(ProcRegOutcome::Registered) => Ok(ProcExitHandle {
                poller: self,
                pd: pd_ptr,
                already_exited: false,
            }),
            Ok(ProcRegOutcome::AlreadyExited) => {
                pd.mark_closed();
                let _ = pd.decref_raw();
                pd.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Ok(ProcExitHandle {
                    poller: self,
                    pd: std::ptr::null_mut(),
                    already_exited: true,
                })
            }
            Ok(ProcRegOutcome::PidFd(pidfd)) => {
                // Store the actual closeable `pidfd` while keeping `PD_FLAG_PROC` set so
                // readable readiness sets `PD_FLAG_PROC_EXITED`, and `finalize_closed_desc`
                // closes `pidfd` cleanly on Linux.
                pd.fd.store(pidfd, Ordering::Release);
                Ok(ProcExitHandle {
                    poller: self,
                    pd: pd_ptr,
                    already_exited: false,
                })
            }
            Err(err) => {
                pd.mark_closed();
                let _ = pd.decref_raw();
                pd.reset_for_recycle(&self.active_waiters);
                self.slab.recycle(pd_ptr);
                Err(err)
            }
        }
    }

    /// Idempotently closes a registered [`PollDesc`]:
    /// 1. Marks `LIFECYCLE_CLOSED` (`SeqCst`).
    /// 2. Immediately wakes any parked `read_waiter` and `write_waiter`.
    /// 3. Releases the owner's base reference via [`Self::decref`]; actual kernel
    ///    deregistration, `libc::close(fd)`, `fdseq` bump, and slab recycle fire only
    ///    once all `in_flight` syscalls finish (`in_flight == 0`).
    pub fn deregister_and_close(&self, pd_ptr: *mut PollDesc) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        let pd = unsafe { &*pd_ptr };
        if !pd.mark_closed() {
            // Already closed by another thread.
            return;
        }
        // Wake any parked readers/writers so they observe `CLOSED` and drop their `in_flight` refs.
        let (r_waiter, w_waiter) = pd.drain_on_close(&self.active_waiters);
        wake_waiter_direct(r_waiter);
        wake_waiter_direct(w_waiter);

        // Drop the owner's base reference (may immediately finalize if no syscalls are in flight).
        self.decref(pd_ptr);
    }

    /// Increments the `in_flight` syscall reference count on `pd_ptr` unless closed.
    #[inline]
    pub fn try_incref(pd_ptr: *mut PollDesc) -> bool {
        if pd_ptr.is_null() {
            return false;
        }
        // SAFETY: `pd_ptr` is a non-moving slab pointer.
        unsafe { &*pd_ptr }.try_incref()
    }

    /// Decrements the `in_flight` reference count on `pd_ptr`, executing final kernel
    /// deregistration, `libc::close(fd)`, and slab recycle if refcount hit `0` while closed.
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
        // SAFETY: `in_flight == 0` and `CLOSED == 1`, so we have exclusive teardown ownership.
        let pd = unsafe { &*pd_ptr };
        let fd = pd.raw_fd();
        let is_proc = pd.is_proc();

        if fd >= 0 {
            if is_proc {
                #[cfg(target_os = "linux")]
                {
                    #[allow(clippy::cast_possible_truncation)]
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    // SAFETY: Exclusive ownership of Linux `pidfd` after `in_flight == 0`.
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(not(target_os = "linux"))]
                {
                    #[allow(clippy::cast_possible_truncation)]
                    self.sys.deregister_proc(fd as u32);
                }
            } else {
                #[cfg(unix)]
                {
                    #[allow(clippy::cast_possible_truncation)]
                    let raw_fd = fd as std::os::fd::RawFd;
                    self.sys.deregister_fd(raw_fd);
                    // SAFETY: Exclusive ownership of `raw_fd` after `in_flight == 0`.
                    unsafe { libc::close(raw_fd) };
                }
                #[cfg(windows)]
                {
                    self.sys.deregister_fd(fd);
                }
            }
        }

        // Drain any last-instant racing waiter and bump `fdseq` BEFORE returning to slab!
        let (r_waiter, w_waiter) = pd.drain_on_close(&self.active_waiters);
        wake_waiter_direct(r_waiter);
        wake_waiter_direct(w_waiter);
        pd.reset_for_recycle(&self.active_waiters);
        self.slab.recycle(pd_ptr);
    }

    /// Clears any stale `PD_READY` read token before an optimistic non-blocking read syscall.
    #[inline]
    pub fn prepare_read(pd_ptr: *mut PollDesc) {
        if !pd_ptr.is_null() {
            // SAFETY: Non-moving slab pointer.
            unsafe { &*pd_ptr }.prepare(PollMode::Read);
        }
    }

    /// Clears any stale `PD_READY` write token before an optimistic non-blocking write syscall.
    #[inline]
    pub fn prepare_write(pd_ptr: *mut PollDesc) {
        if !pd_ptr.is_null() {
            // SAFETY: Non-moving slab pointer.
            unsafe { &*pd_ptr }.prepare(PollMode::Write);
        }
    }

    /// Polls read readiness on `pd_ptr`, registering `cx.waker()` if not yet ready.
    #[inline]
    pub fn poll_read_ready(
        &self,
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_read_ready_tracked(pd_ptr, cx).0
    }

    /// Polls write readiness on `pd_ptr`, registering `cx.waker()` if not yet ready.
    #[inline]
    pub fn poll_write_ready(
        &self,
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> Poll<io::Result<()>> {
        self.poll_write_ready_tracked(pd_ptr, cx).0
    }

    /// Polls read readiness and returns the registered tagged waker token for drop cancellation.
    #[inline]
    pub fn poll_read_ready_tracked(
        &self,
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if pd_ptr.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "null PollDesc",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.poll_waker_ready(PollMode::Read, cx.waker(), &self.active_waiters)
    }

    /// Polls write readiness and returns the registered tagged waker token for drop cancellation.
    #[inline]
    pub fn poll_write_ready_tracked(
        &self,
        pd_ptr: *mut PollDesc,
        cx: &mut Context<'_>,
    ) -> (Poll<io::Result<()>>, u64) {
        if pd_ptr.is_null() {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "null PollDesc",
                ))),
                0,
            );
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.poll_waker_ready(PollMode::Write, cx.waker(), &self.active_waiters)
    }

    /// Cancels a tracked `Waker` token on `pd_ptr` (called on `Drop` of cancelled readiness futures).
    #[inline]
    pub fn clear_waker(&self, pd_ptr: *mut PollDesc, mode: PollMode, tagged: u64) -> bool {
        if pd_ptr.is_null() {
            return false;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.clear_waker(mode, tagged, &self.active_waiters)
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
    ) -> i64 {
        if pd_ptr.is_null() {
            return -1;
        }
        // SAFETY: Non-moving slab pointer.
        match unsafe { &*pd_ptr }.try_arm_bex_task(mode, task, task_gen, &self.active_waiters) {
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
    ) {
        if !pd_ptr.is_null() {
            // SAFETY: Non-moving slab pointer.
            let _ = unsafe { &*pd_ptr }.cancel_bex_task(mode, task, &self.active_waiters);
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

            // Step 1: Fast `fdseq` ABA filter before taking an `in_flight` ref.
            if pd.fdseq() != event_seq {
                continue;
            }
            // Step 2: Pin `in_flight` ref so `pd` cannot be closed/recycled while we notify.
            if !pd.try_incref() {
                continue;
            }
            // Step 3: Re-verify `fdseq` after pinning (mathematically eliminates recycle race!).
            if pd.fdseq() != event_seq {
                self.decref(pd_ptr);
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

            let read_waiter = if ev.readable {
                pd.notify(PollMode::Read, &self.active_waiters)
            } else {
                None
            };
            let write_waiter = if ev.writable {
                pd.notify(PollMode::Write, &self.active_waiters)
            } else {
                None
            };

            // Release `in_flight` ref BEFORE invoking user/scheduler wake callbacks!
            self.decref(pd_ptr);

            if dispatch_waiter(read_waiter, wake_cb) {
                woken += 1;
            }
            if dispatch_waiter(write_waiter, wake_cb) {
                woken += 1;
            }
        }
        woken
    }
}

#[cfg(not(baml_loom))]
fn dispatch_waiter(
    waiter: Option<PollWaiter>,
    wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
) -> bool {
    match waiter {
        None => false,
        Some(PollWaiter::Waker(waker)) => {
            waker.wake();
            true
        }
        Some(PollWaiter::BexTask { task, expected_gen }) => {
            if let Some((cb, sched_ctx)) = wake_cb {
                // SAFETY: Invoking scheduler's `io_poller_wake_callback` on polling `OSWorker`.
                unsafe { cb(sched_ctx, task.cast::<u8>(), expected_gen) };
            } else {
                wake_bex_task_fallback(task, expected_gen);
            }
            true
        }
    }
}

#[cfg(not(baml_loom))]
fn wake_waiter_direct(waiter: Option<PollWaiter>) {
    match waiter {
        None => {}
        Some(PollWaiter::Waker(waker)) => waker.wake(),
        Some(PollWaiter::BexTask { task, expected_gen }) => {
            wake_bex_task_fallback(task, expected_gen);
        }
    }
}

#[cfg(not(baml_loom))]
fn wake_bex_task_fallback(task: *mut c_void, expected_gen: u32) {
    #[cfg(not(feature = "standalone"))]
    {
        // SAFETY: `task` is a non-moving `BexTask` slab pointer registered by `bex2_scheduler`.
        unsafe { baml_rt_wake_bex_task(task, expected_gen) };
    }
    #[cfg(feature = "standalone")]
    {
        let _ = (task, expected_gen);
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
) -> i64 {
    let poller = BexNetPoller::global();
    poller.wait_net_bex_task_try_arm(
        poll_desc.cast::<PollDesc>(),
        PollMode::from_u32(mode),
        task,
        task_gen,
    )
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_net_wait_cancel(
    poll_desc: *mut c_void,
    mode: u32,
    task: *mut c_void,
    _task_gen: u32,
) {
    let poller = BexNetPoller::global();
    poller.wait_net_bex_task_cancel(poll_desc.cast::<PollDesc>(), PollMode::from_u32(mode), task);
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
