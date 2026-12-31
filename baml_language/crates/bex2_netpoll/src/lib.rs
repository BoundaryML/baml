//! Zero-Tokio integrated edge-triggered OS netpoller (`bex2_netpoll`) for `bex2_scheduler`.
//!
//! - **macOS / BSD**: raw `libc::kqueue` (`EVFILT_READ` + `EVFILT_WRITE` armed once with
//!   `EV_ADD | EV_CLEAR`, one private `EVFILT_USER` queue per [`NetPollWaker`],
//!   and `EVFILT_PROC` + `NOTE_EXIT` for child processes).
//! - **Linux**: raw `libc::epoll` (`EPOLL_CLOEXEC`, `EPOLLET | EPOLLIN | EPOLLOUT | EPOLLRDHUP`,
//!   one non-blocking `eventfd` per [`NetPollWaker`], and `pidfd_open` for child processes).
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
#[cfg(all(unix, not(baml_loom)))]
use std::os::fd::RawFd;
#[cfg(not(baml_loom))]
use std::{
    future::poll_fn,
    io,
    task::{Context, Poll, ready},
};

pub use poll_desc::{
    ArmOutcome, BexTaskGate, CloseOutcome, LIFECYCLE_CLOSED, LIFECYCLE_REF_MASK,
    LIFECYCLE_SEQ_MASK, LIFECYCLE_SEQ_SHIFT, MAX_POLL_DESC_CHUNKS, POLL_DESC_FLAG_EVENT_ERR,
    POLL_DESC_FLAG_PROC, POLL_DESC_FLAG_PROC_EXITED, POLL_DESC_FLAG_READ_EOF,
    POLL_DESC_FLAG_WRITE_EOF, POLL_DESCS_PER_CHUNK, PollDescriptor, PollDescriptorSlab, PollMode,
    PollWaiter, WakeGateDropFn, WakeGateWakeFn, pack_lifecycle, pack_poll_token, unpack_lifecycle,
    unpack_poll_token,
};
#[cfg(not(baml_loom))]
pub use sys::Interest;

#[cfg(not(baml_loom))]
use crate::{
    sync_primitives::{AtomicUsize, Ordering},
    sys::{ProcRegOutcome, SysEvent, SysPoller, SysWaker},
};

#[cfg(all(windows, not(baml_loom)))]
pub type RawFd = i64;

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
        waker: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub waker_new: unsafe extern "C" fn(state: *mut c_void) -> *mut c_void,
    pub waker_free: unsafe extern "C" fn(waker: *mut c_void),
    pub wake: unsafe extern "C" fn(waker: *mut c_void),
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

#[cfg(not(baml_loom))]
unsafe extern "C" {
    fn baml_rt_io_poller_get_or_init(
        init_fn: unsafe extern "C" fn() -> *mut c_void,
        ops: *const IoPollerOps,
    ) -> *mut c_void;
    fn baml_rt_register_net_wait_ops(ops: *const NetWaitOps);
}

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

    #[inline]
    pub fn prepare_read(&self) -> u64 {
        self.prepare(PollMode::Read)
    }

    #[inline]
    pub fn prepare_write(&self) -> u64 {
        self.prepare(PollMode::Write)
    }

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
    #[cfg(unix)]
    pub fn register(fd: std::os::fd::RawFd, interest: Interest) -> io::Result<Self> {
        BexNetPoller::global().register_fd_handle(fd, interest)
    }

    #[inline]
    pub const fn poll_desc(&self) -> *mut PollDescriptor {
        self.desc
    }

    #[inline]
    pub const fn fd_generation(&self) -> u64 {
        self.fd_generation
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        if self.desc.is_null() {
            return true;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.is_closed_for(self.fd_generation)
    }

    #[inline]
    pub fn raw_fd(&self) -> i64 {
        if self.is_closed() {
            return -1;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*self.desc }.raw_fd()
    }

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

    /// Runs a non-blocking `syscall` on the descriptor, again whenever a signal
    /// interrupts it. The descriptor cannot be closed or recycled meanwhile.
    ///
    /// An error comes with the `readiness_gen` read before the syscall, for
    /// [`Self::poll_ready_since`]. `WouldBlock` clears that generation's readiness.
    pub fn try_io<T>(
        &self,
        mode: PollMode,
        mut syscall: impl FnMut(RawFd) -> io::Result<T>,
    ) -> Result<T, (io::Error, u64)> {
        let guard = self.try_acquire().map_err(|e| (e, 0))?;
        let observed_gen = guard.readiness_gen(mode);
        #[allow(clippy::unnecessary_cast)]
        let fd = guard.raw_fd() as RawFd;
        loop {
            match syscall(fd) {
                Ok(value) => return Ok(value),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => {
                    if e.kind() == io::ErrorKind::WouldBlock {
                        guard.clear_ready_if_gen(mode, observed_gen);
                    }
                    return Err((e, observed_gen));
                }
            }
        }
    }

    /// Repeats [`Self::try_io`] until it returns something else than `WouldBlock`,
    /// waiting for the next readiness edge in between.
    ///
    /// `waiter_id` starts at 0 and says which waiter is registered. A caller that
    /// gives up while it is not 0 passes it to [`Self::clear_waker`].
    pub fn poll_io<T>(
        &self,
        mode: PollMode,
        waiter_id: &mut u64,
        cx: &mut Context<'_>,
        mut syscall: impl FnMut(RawFd) -> io::Result<T>,
    ) -> Poll<io::Result<T>> {
        loop {
            match self.try_io(mode, &mut syscall) {
                Err((e, observed_gen)) if e.kind() == io::ErrorKind::WouldBlock => {
                    let (ready, id) = self.poll_ready_since(mode, observed_gen, *waiter_id, cx);
                    *waiter_id = id;
                    ready!(ready)?;
                }
                result => {
                    *waiter_id = 0;
                    return Poll::Ready(result.map_err(|(e, _)| e));
                }
            }
        }
    }

    /// [`Self::poll_io`] as a future. Dropping it removes its waiter.
    pub async fn io<T>(
        &self,
        mode: PollMode,
        mut syscall: impl FnMut(RawFd) -> io::Result<T>,
    ) -> io::Result<T> {
        let mut waiter = Waiter::new(self, mode);
        poll_fn(|cx| self.poll_io(mode, &mut waiter.id, cx, &mut syscall)).await
    }

    /// Waits for a readiness edge after `observed_gen`, which was read with
    /// [`Self::readiness_gen`] before the syscall that returned `WouldBlock`.
    pub async fn ready_since(&self, mode: PollMode, observed_gen: u64) -> io::Result<()> {
        let mut waiter = Waiter::new(self, mode);
        poll_fn(|cx| {
            let (ready, id) = self.poll_ready_since(mode, observed_gen, waiter.id, cx);
            waiter.id = id;
            ready
        })
        .await
    }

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

/// The waiter a future has registered, if `id` is not 0.
#[cfg(not(baml_loom))]
struct Waiter<'a> {
    handle: &'a OwnedPollHandle,
    mode: PollMode,
    id: u64,
}

#[cfg(not(baml_loom))]
impl<'a> Waiter<'a> {
    const fn new(handle: &'a OwnedPollHandle, mode: PollMode) -> Self {
        Self {
            handle,
            mode,
            id: 0,
        }
    }
}

#[cfg(not(baml_loom))]
impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.handle.clear_waker(self.mode, self.id);
    }
}

#[cfg(not(baml_loom))]
const POLL_BATCH_SIZE: usize = 128;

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

/// Wakes one thread out of [`BexNetPoller::poll_blocking`].
///
/// Several schedulers in a process share one [`BexNetPoller`], and each can have a worker
/// blocked in it. Every scheduler therefore blocks with its own waker, so that a wake
/// reaches the worker it is meant for and no other. A wake is kept until the next
/// `poll_blocking` with this waker. Only one thread at a time may block with a given waker.
#[cfg(not(baml_loom))]
pub struct NetPollWaker(SysWaker);

#[cfg(not(baml_loom))]
impl NetPollWaker {
    /// Lock-free coalesced wakeup of the current or next `poll_blocking` with this waker.
    #[inline]
    pub fn wake(&self) {
        self.0.wake();
    }
}

#[cfg(not(baml_loom))]
pub struct ProcExitHandle {
    handle: Option<OwnedPollHandle>,
    already_exited: bool,
}

#[cfg(not(baml_loom))]
impl ProcExitHandle {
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

    #[inline]
    pub const fn already_exited(&self) -> bool {
        self.already_exited
    }
}

#[cfg(not(baml_loom))]
impl BexNetPoller {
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
        unsafe extern "C" fn init_global() -> *mut c_void {
            let poller =
                Box::new(BexNetPoller::new().expect("failed to initialize global BexNetPoller"));
            let ptr = Box::into_raw(poller).cast::<c_void>();
            // SAFETY: `GLOBAL_NET_WAIT_OPS` is `'static`.
            unsafe { baml_rt_register_net_wait_ops(&raw const GLOBAL_NET_WAIT_OPS) };
            ptr
        }

        // SAFETY: `init_global` returns a leaked `'static` `BexNetPoller` pointer and
        // `GLOBAL_IO_POLLER_OPS` is `'static`.
        let raw =
            unsafe { baml_rt_io_poller_get_or_init(init_global, &raw const GLOBAL_IO_POLLER_OPS) };
        // SAFETY: `baml_rt_io_poller_get_or_init` always returns the valid singleton pointer.
        unsafe { &*raw.cast::<Self>() }
    }

    #[cfg(unix)]
    pub fn register_fd_with_seq(
        &self,
        fd: std::os::fd::RawFd,
    ) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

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

    #[cfg(unix)]
    pub fn register_fd(&self, fd: std::os::fd::RawFd) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

    #[cfg(windows)]
    pub fn register_fd_with_seq(&self, fd: i64) -> io::Result<(*mut PollDescriptor, u64)> {
        self.register_fd_interest_with_seq(fd, Interest::ReadWrite)
    }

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

    #[cfg(windows)]
    pub fn register_fd(&self, fd: i64) -> io::Result<*mut PollDescriptor> {
        self.register_fd_with_seq(fd).map(|(desc, _)| desc)
    }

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

    pub fn deregister_and_close(&self, pd_ptr: *mut PollDescriptor) {
        if pd_ptr.is_null() {
            return;
        }
        // SAFETY: Non-moving slab pointer.
        let seq = unsafe { &*pd_ptr }.fd_generation();
        self.deregister_and_close_seq(pd_ptr, seq);
    }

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

    #[inline]
    pub fn prepare_read(pd_ptr: *mut PollDescriptor) -> u64 {
        if pd_ptr.is_null() {
            return 0;
        }
        // SAFETY: Non-moving slab pointer.
        unsafe { &*pd_ptr }.prepare(PollMode::Read)
    }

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

    /// Creates a waker for one thread at a time to block with in [`Self::poll_blocking`].
    pub fn new_waker(&self) -> io::Result<NetPollWaker> {
        SysWaker::new(&self.sys).map(NetPollWaker)
    }

    #[inline]
    pub fn has_waiters(&self) -> bool {
        self.active_waiters.load(Ordering::Acquire) > 0
    }

    #[inline]
    pub fn live_descriptors(&self) -> usize {
        self.slab.live_count()
    }

    pub fn poll_nonblocking(&self, wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>) -> usize {
        self.poll_with_timeout(None, 0, wake_cb)
    }

    /// Blocking poll up to `timeout_ns` (`u64::MAX` = indefinite), dispatching ready
    /// waiters via `wake_cb` and `Waker::wake()`. `waker` can end the wait early; without
    /// one, only an I/O event or the timeout does.
    pub fn poll_blocking(
        &self,
        waker: Option<&NetPollWaker>,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        self.poll_with_timeout(waker, timeout_ns, wake_cb)
    }

    fn poll_with_timeout(
        &self,
        waker: Option<&NetPollWaker>,
        timeout_ns: u64,
        wake_cb: Option<(IoWakeCallbackFn, *mut c_void)>,
    ) -> usize {
        let mut events = [SysEvent::default(); POLL_BATCH_SIZE];
        let polled = match waker {
            Some(waker) => self.sys.poll_blocking(&waker.0, timeout_ns, &mut events),
            None => self.sys.poll(timeout_ns, &mut events),
        };
        let Ok(n) = polled else {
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
    waker: *mut c_void,
    timeout_ns: u64,
    wake_cb: IoWakeCallbackFn,
    sched_ctx: *mut c_void,
) -> usize {
    if state.is_null() {
        return 0;
    }
    // SAFETY: `state` is the registered `*mut BexNetPoller`.
    let poller = unsafe { &*state.cast::<BexNetPoller>() };
    // SAFETY: `waker` is null or a live `c_waker_new` result.
    let waker = unsafe { waker.cast::<NetPollWaker>().as_ref() };
    poller.poll_blocking(waker, timeout_ns, Some((wake_cb, sched_ctx)))
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_waker_new(state: *mut c_void) -> *mut c_void {
    if state.is_null() {
        return std::ptr::null_mut();
    }
    // SAFETY: `state` is the registered `*mut BexNetPoller`.
    unsafe { &*state.cast::<BexNetPoller>() }
        .new_waker()
        .map_or(std::ptr::null_mut(), |waker| {
            Box::into_raw(Box::new(waker)).cast()
        })
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_waker_free(waker: *mut c_void) {
    if !waker.is_null() {
        // SAFETY: `waker` came from `c_waker_new` and is freed once.
        drop(unsafe { Box::from_raw(waker.cast::<NetPollWaker>()) });
    }
}

#[cfg(not(baml_loom))]
unsafe extern "C" fn c_wake(waker: *mut c_void) {
    // SAFETY: `waker` is null or a live `c_waker_new` result.
    if let Some(waker) = unsafe { waker.cast::<NetPollWaker>().as_ref() } {
        waker.wake();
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
    waker_new: c_waker_new,
    waker_free: c_waker_free,
    wake: c_wake,
    has_waiters: c_has_waiters,
};

#[cfg(not(baml_loom))]
static GLOBAL_NET_WAIT_OPS: NetWaitOps = NetWaitOps {
    try_arm: c_net_wait_try_arm,
    cancel_wait: c_net_wait_cancel,
};
