//! Type-stable non-moving lock-free [`PollDescSlab`] and 64-byte-aligned [`PollDesc`]
//! with independent 4-state lock-free `read_waiter` and `write_waiter` gates plus
//! `in_flight` syscall refcounting (`lifecycle`) and 32-bit ABA `fdseq`.

use std::{
    ffi::c_void,
    io, ptr,
    task::{Poll, Waker},
};

use crate::sync_primitives::{
    AtomicI64, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Mutex, Ordering, fence, spin_hint,
};

// ============================================================================
// Constants & Token Packing
// ============================================================================

/// Number of [`PollDesc`] entries per fixed non-moving slab chunk.
pub const POLL_DESCS_PER_CHUNK: usize = 256;
/// Maximum number of chunks in [`PollDescSlab`] (`256 * 4096 = 1,048,576` concurrent FDs).
pub const MAX_POLL_DESC_CHUNKS: usize = 4096;

/// Waiter slot state: idle, no pending readiness edge, no waiter parked.
pub const PD_NIL: u64 = 0;
/// Waiter slot state: kernel signaled edge-triggered readiness (consumed by next arm/poll).
pub const PD_READY: u64 = 1;
/// Waiter slot state: transient reservation while installing a `BexTask` or `Waker`.
pub const PD_WAIT: u64 = 2;
/// Waiter slot state: transient claim while a notifier reads `read_task_gen`/`write_task_gen`.
pub const PD_CLAIMING: u64 = 3;

/// Low-bit tag distinguishing a heap-boxed Rust [`Waker`] pointer (`1`) from a raw
/// `*mut BexTask` pointer (`0`, 128-byte aligned).
pub const WAITER_TAG_WAKER: u64 = 1;

/// Bit 31 of [`PollDesc::lifecycle`] marking the descriptor as closing/closed.
pub const LIFECYCLE_CLOSED: u32 = 1 << 31;
/// Mask for the `in_flight` reference count stored in bits `0..31` of [`PollDesc::lifecycle`].
pub const LIFECYCLE_REF_MASK: u32 = !LIFECYCLE_CLOSED;

/// Flag set when the OS poller reported an error event (`EV_ERROR` / `EPOLLERR`).
pub const PD_FLAG_EVENT_ERR: u32 = 1 << 0;
/// Flag set when the OS poller reported read-side EOF (`EV_EOF` / `EPOLLRDHUP`).
pub const PD_FLAG_READ_EOF: u32 = 1 << 1;
/// Flag set when the OS poller reported write-side EOF / hangup (`EPOLLHUP`).
pub const PD_FLAG_WRITE_EOF: u32 = 1 << 2;
/// Flag set when this [`PollDesc`] tracks a process exit (`EVFILT_PROC`) rather than an FD.
pub const PD_FLAG_PROC: u32 = 1 << 3;
/// Sticky flag set once the tracked child process exit event has fired.
pub const PD_FLAG_PROC_EXITED: u32 = 1 << 4;

/// Sentinel `udata` / `u64` token reserved exclusively for `BexNetPoller::wake()`.
/// Valid [`PollDesc`] tokens always have `fdseq >= 1`, so `WAKE_TOKEN == 0` never collides.
pub const WAKE_TOKEN: u64 = 0;

/// Packs `(slab_index: u32, fdseq: u32)` into a 64-bit kernel event token stored in
/// `kevent.udata` / `epoll_event.u64` (zero pointer-tagging UB, full 32-bit ABA generation).
#[inline]
pub const fn pack_poll_token(slab_index: u32, fdseq: u32) -> u64 {
    ((slab_index as u64) << 32) | (fdseq as u64)
}

/// Unpacks `(slab_index, fdseq)` from a 64-bit kernel event token.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn unpack_poll_token(token: u64) -> (u32, u32) {
    ((token >> 32) as u32, (token & 0xFFFF_FFFF) as u32)
}

/// I/O wait direction on a [`PollDesc`].
#[repr(u32)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollMode {
    Read = 0,
    Write = 1,
}

impl PollMode {
    #[inline]
    pub const fn from_u32(mode: u32) -> Self {
        if mode == 0 { Self::Read } else { Self::Write }
    }
}

/// Outcome of attempting to arm a `BexTask` waiter on a [`PollDesc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmOutcome {
    /// Waiter was installed; caller must commit `TASK_PARKED`.
    Armed,
    /// Kernel edge readiness (`PD_READY`) was already present and consumed; retry syscall now.
    AlreadyReady,
    /// Descriptor is closed or closing; abort wait immediately.
    Closed,
}

/// A waiter popped from [`PollDesc::read_waiter`] or [`PollDesc::write_waiter`] to be woken.
pub enum PollWaiter {
    /// Stackful `BexTask` waiter registered via `NetWaitOps::try_arm` (`baml_rt_net_wait`).
    BexTask {
        task: *mut c_void,
        expected_gen: u32,
    },
    /// Rust [`Waker`] waiter registered via `poll_read_ready` / `poll_write_ready`.
    Waker(Waker),
}

// SAFETY: `PollWaiter` transfers exclusive wakeup ownership of either a non-moving
// `*mut BexTask` or a `Send` `Waker`.
unsafe impl Send for PollWaiter {}

// ============================================================================
// PollDesc (64-Byte Aligned, Type-Stable Non-Moving Descriptor)
// ============================================================================

/// Type-stable, non-moving I/O descriptor allocated inside [`PollDescSlab`].
///
/// Independent `read_waiter` and `write_waiter` words enable true lock-free full-duplex
/// concurrent reading and writing on the same socket. `lifecycle` pairs a `CLOSED` bit
/// with an `in_flight` syscall refcount so `libc::close(fd)` never fires while another
/// thread is executing a syscall on `fd`.
#[repr(C, align(64))]
pub struct PollDesc {
    /// Underlying OS file descriptor (or PID when `PD_FLAG_PROC` is set; `-1` when unused).
    pub fd: AtomicI64,
    /// Independent lock-free read-side waiter gate (`PD_NIL` / `PD_READY` / `PD_WAIT` / `PD_CLAIMING` / ptr).
    pub read_waiter: AtomicU64,
    /// Independent lock-free write-side waiter gate (`PD_NIL` / `PD_READY` / `PD_WAIT` / `PD_CLAIMING` / ptr).
    pub write_waiter: AtomicU64,
    /// Immutable slab index assigned once when the chunk is allocated.
    slab_index: u32,
    /// Monotonic non-zero ABA generation incremented on close/recycle (`0` is skipped).
    pub fdseq: AtomicU32,
    /// Bit 31 = `LIFECYCLE_CLOSED`, bits `0..31` = `in_flight` syscall refcount.
    pub lifecycle: AtomicU32,
    /// Advisory event flags (`PD_FLAG_*`).
    pub flags: AtomicU32,
    /// Expected `BexTask` generation for `read_waiter` (written under `PD_WAIT`, read under `PD_CLAIMING`).
    read_task_gen: AtomicU32,
    /// Expected `BexTask` generation for `write_waiter` (written under `PD_WAIT`, read under `PD_CLAIMING`).
    write_task_gen: AtomicU32,
}

const _: () = assert!(align_of::<PollDesc>() == 64);

// SAFETY: All mutable fields are synchronized via atomic operations.
unsafe impl Send for PollDesc {}
// SAFETY: Concurrent access is lock-free and synchronized via atomic orderings.
unsafe impl Sync for PollDesc {}

impl PollDesc {
    /// Creates an inactive [`PollDesc`] slot at `slab_index` (closed, `fd = -1`, `fdseq = 1`).
    pub fn new_inactive(slab_index: u32) -> Self {
        Self {
            fd: AtomicI64::new(-1),
            read_waiter: AtomicU64::new(PD_NIL),
            write_waiter: AtomicU64::new(PD_NIL),
            slab_index,
            fdseq: AtomicU32::new(1),
            lifecycle: AtomicU32::new(LIFECYCLE_CLOSED),
            flags: AtomicU32::new(0),
            read_task_gen: AtomicU32::new(0),
            write_task_gen: AtomicU32::new(0),
        }
    }

    /// Initializes this recycled slot for a newly opened OS `fd` (or `pid` when `is_proc`).
    /// Returns the packed 64-bit `(slab_index, fdseq)` kernel event token.
    pub fn activate(&self, fd: i64, is_proc: bool) -> u64 {
        debug_assert!(self.is_closed(), "PollDesc::activate on live descriptor");
        debug_assert_eq!(self.read_waiter.load(Ordering::Relaxed), PD_NIL);
        debug_assert_eq!(self.write_waiter.load(Ordering::Relaxed), PD_NIL);
        self.fd.store(fd, Ordering::Relaxed);
        self.flags
            .store(if is_proc { PD_FLAG_PROC } else { 0 }, Ordering::Relaxed);
        self.read_task_gen.store(0, Ordering::Relaxed);
        self.write_task_gen.store(0, Ordering::Relaxed);
        // Bump generation on every activation (skipping 0 so token never equals `WAKE_TOKEN`).
        let mut seq = self.fdseq.load(Ordering::Relaxed).wrapping_add(1);
        if seq == 0 {
            seq = 1;
        }
        self.fdseq.store(seq, Ordering::Release);
        // Base owner refcount = 1, CLOSED bit = 0. Release publishes `fd`, `flags`, `fdseq`.
        self.lifecycle.store(1, Ordering::Release);
        pack_poll_token(self.slab_index, seq)
    }

    /// Returns this descriptor's immutable index inside [`PollDescSlab`].
    #[inline]
    pub const fn slab_index(&self) -> u32 {
        self.slab_index
    }

    /// Returns the currently stored OS file descriptor (or `-1` if inactive).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        self.fd.load(Ordering::Acquire)
    }

    /// Returns the current monotonic `fdseq` generation.
    #[inline]
    pub fn fdseq(&self) -> u32 {
        self.fdseq.load(Ordering::Acquire)
    }

    /// Returns `true` if `PD_FLAG_PROC` is set.
    #[inline]
    pub fn is_proc(&self) -> bool {
        (self.flags.load(Ordering::Acquire) & PD_FLAG_PROC) != 0
    }

    /// Returns `true` if `LIFECYCLE_CLOSED` is set.
    #[inline]
    pub fn is_closed(&self) -> bool {
        (self.lifecycle.load(Ordering::Acquire) & LIFECYCLE_CLOSED) != 0
    }

    /// Atomically increments the `in_flight` syscall refcount unless `LIFECYCLE_CLOSED` is set.
    ///
    /// Every syscall (`recv`, `send`, `accept`, `recvfrom`, `sendto`) MUST hold an `in_flight`
    /// reference so concurrent `deregister_and_close` defers `libc::close(fd)` until `in_flight == 0`.
    #[inline]
    pub fn try_incref(&self) -> bool {
        let mut cur = self.lifecycle.load(Ordering::Acquire);
        loop {
            if (cur & LIFECYCLE_CLOSED) != 0 {
                return false;
            }
            let next = cur + 1;
            debug_assert!((next & LIFECYCLE_CLOSED) == 0, "PollDesc refcount overflow");
            match self.lifecycle.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Decrements the `in_flight` refcount. Returns `true` iff refcount reached `0` while
    /// `LIFECYCLE_CLOSED` is set — meaning THIS caller exclusively owns final teardown
    /// (deregister, `libc::close`, `fdseq` bump, and slab recycle).
    #[inline]
    pub fn decref_raw(&self) -> bool {
        let prev = self.lifecycle.fetch_sub(1, Ordering::AcqRel);
        let prev_refs = prev & LIFECYCLE_REF_MASK;
        debug_assert!(prev_refs >= 1, "PollDesc decref underflow");
        if prev_refs == 1 && (prev & LIFECYCLE_CLOSED) != 0 {
            // Acquire fence synchronizes with all prior Release decrefs before closing FD.
            fence(Ordering::Acquire);
            true
        } else {
            false
        }
    }

    /// Marks `LIFECYCLE_CLOSED` with `SeqCst` (Dekker pair with `try_arm_bex_task` and
    /// `poll_waker_ready` post-`PD_WAIT` `SeqCst` close check).
    ///
    /// Returns `true` iff THIS call transitioned `CLOSED` from `0 -> 1` (idempotent close).
    #[inline]
    pub fn mark_closed(&self) -> bool {
        let prev = self.lifecycle.fetch_or(LIFECYCLE_CLOSED, Ordering::SeqCst);
        (prev & LIFECYCLE_CLOSED) == 0
    }

    /// Clears a stale `PD_READY` edge token before attempting an optimistic non-blocking
    /// syscall (`recv`/`send`/`accept`), preventing an unnecessary retry on the next `EAGAIN`
    /// while remaining 100% lost-wakeup-free.
    #[inline]
    pub fn prepare(&self, mode: PollMode) {
        let slot = self.waiter_slot(mode);
        let _ = slot.compare_exchange(PD_READY, PD_NIL, Ordering::AcqRel, Ordering::Relaxed);
    }

    #[inline]
    fn waiter_slot(&self, mode: PollMode) -> &AtomicU64 {
        match mode {
            PollMode::Read => &self.read_waiter,
            PollMode::Write => &self.write_waiter,
        }
    }

    #[inline]
    fn task_gen_slot(&self, mode: PollMode) -> &AtomicU32 {
        match mode {
            PollMode::Read => &self.read_task_gen,
            PollMode::Write => &self.write_task_gen,
        }
    }

    /// Lock-free 4-state arming for a stackful `BexTask` waiter (`baml_rt_net_wait`).
    ///
    /// Zero heap allocations: stores `task_gen` under `PD_WAIT` exclusivity, then publishes
    /// the raw `*mut BexTask` (128-byte aligned, low bit `0`).
    pub fn try_arm_bex_task(
        &self,
        mode: PollMode,
        task: *mut c_void,
        task_gen: u32,
        active_waiters: &AtomicUsize,
    ) -> ArmOutcome {
        debug_assert!(!task.is_null());
        let task_word = task as usize as u64;
        debug_assert!(
            task_word >= 4 && (task_word & WAITER_TAG_WAKER) == 0,
            "BexTask pointer must be aligned >= 4"
        );

        if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
            return ArmOutcome::Closed;
        }

        let slot = self.waiter_slot(mode);
        let gen_slot = self.task_gen_slot(mode);

        loop {
            let cur = slot.load(Ordering::Acquire);
            match cur {
                PD_READY => {
                    if slot
                        .compare_exchange_weak(
                            PD_READY,
                            PD_NIL,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                            return ArmOutcome::Closed;
                        }
                        return ArmOutcome::AlreadyReady;
                    }
                }
                PD_NIL => {
                    // Reserve exclusive write access to `gen_slot` via `PD_WAIT`.
                    if slot
                        .compare_exchange_weak(PD_NIL, PD_WAIT, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        continue;
                    }
                    gen_slot.store(task_gen, Ordering::Release);

                    // Dekker SeqCst check: if `mark_closed()` ran before we publish `task_word`,
                    // abort without parking so we never miss a close wakeup!
                    if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                        let _ = slot.compare_exchange(
                            PD_WAIT,
                            PD_NIL,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                        return ArmOutcome::Closed;
                    }

                    // Increment `active_waiters` BEFORE publishing `task_word` so `has_waiters()`
                    // never transiently observes 0 while a waiter is parked.
                    active_waiters.fetch_add(1, Ordering::Release);

                    match slot.compare_exchange(
                        PD_WAIT,
                        task_word,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    ) {
                        Ok(_) => {
                            // Full Dekker SeqCst fence pairing with `drain_on_close`'s SeqCst fence.
                            fence(Ordering::SeqCst);
                            // Post-publish SeqCst close recheck: if `mark_closed()` raced after
                            // our pre-check and already finished draining, `cancel_bex_task`
                            // cleanly reclaims `task_word` if still present.
                            if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                let _ = self.cancel_bex_task(mode, task, active_waiters);
                                return ArmOutcome::Closed;
                            }
                            return ArmOutcome::Armed;
                        }
                        Err(actual) => {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                return ArmOutcome::Closed;
                            }
                            if actual == PD_READY
                                && slot
                                    .compare_exchange(
                                        PD_READY,
                                        PD_NIL,
                                        Ordering::AcqRel,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                return ArmOutcome::AlreadyReady;
                            }
                        }
                    }
                }
                PD_WAIT | PD_CLAIMING => {
                    spin_hint();
                }
                existing => {
                    // Replace a stale waiter (e.g., cancelled previous waiter on same socket).
                    if (existing & WAITER_TAG_WAKER) != 0 {
                        if slot
                            .compare_exchange_weak(
                                existing,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            // SAFETY: Exclusively claimed the boxed `Waker` from `slot`.
                            unsafe { drop_tagged_waker(existing) };
                        }
                    } else if existing == task_word {
                        // Already armed with this exact task pointer: update gen via PD_CLAIMING.
                        if slot
                            .compare_exchange_weak(
                                existing,
                                PD_WAIT,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            gen_slot.store(task_gen, Ordering::Release);
                            active_waiters.fetch_add(1, Ordering::Release);
                            if slot
                                .compare_exchange(
                                    PD_WAIT,
                                    task_word,
                                    Ordering::SeqCst,
                                    Ordering::SeqCst,
                                )
                                .is_ok()
                            {
                                return ArmOutcome::Armed;
                            }
                            active_waiters.fetch_sub(1, Ordering::Release);
                        }
                    } else {
                        // Evict old `BexTask` slot safely (single-reader/single-writer invariant).
                        if slot
                            .compare_exchange_weak(
                                existing,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                        }
                    }
                }
            }
        }
    }

    /// Cancels a previously armed `BexTask` waiter if it is still installed in `mode`.
    /// Returns `true` if removed, `false` if already claimed/woken by a notifier.
    pub fn cancel_bex_task(
        &self,
        mode: PollMode,
        task: *mut c_void,
        active_waiters: &AtomicUsize,
    ) -> bool {
        let task_word = task as usize as u64;
        let slot = self.waiter_slot(mode);
        if slot
            .compare_exchange(task_word, PD_NIL, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            active_waiters.fetch_sub(1, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Lock-free 4-state readiness poll for Rust `Future`s (`AsyncTcpStream`, `AsyncTcpListener`,
    /// `AsyncUdpSocket`, `ProcExitHandle`).
    ///
    /// Returns `(Poll::Ready(Ok(())), 0)` when edge readiness was already present (or
    /// arrived during registration), `(Poll::Ready(Err(BrokenPipe)), 0)` if closed, or
    /// `(Poll::Pending, registered_tagged_ptr)` if parked (caller may optionally pass
    /// `registered_tagged_ptr` to [`Self::clear_waker`] on `Drop`).
    pub fn poll_waker_ready(
        &self,
        mode: PollMode,
        waker: &Waker,
        active_waiters: &AtomicUsize,
    ) -> (Poll<io::Result<()>>, u64) {
        if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor closed",
                ))),
                0,
            );
        }

        let slot = self.waiter_slot(mode);

        loop {
            let cur = slot.load(Ordering::Acquire);
            match cur {
                PD_READY => {
                    if slot
                        .compare_exchange_weak(
                            PD_READY,
                            PD_NIL,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                            return (
                                Poll::Ready(Err(io::Error::new(
                                    io::ErrorKind::BrokenPipe,
                                    "descriptor closed",
                                ))),
                                0,
                            );
                        }
                        return (Poll::Ready(Ok(())), 0);
                    }
                }
                PD_NIL => {
                    if slot
                        .compare_exchange_weak(PD_NIL, PD_WAIT, Ordering::AcqRel, Ordering::Acquire)
                        .is_err()
                    {
                        continue;
                    }
                    if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                        let _ = slot.compare_exchange(
                            PD_WAIT,
                            PD_NIL,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                        return (
                            Poll::Ready(Err(io::Error::new(
                                io::ErrorKind::BrokenPipe,
                                "descriptor closed",
                            ))),
                            0,
                        );
                    }

                    let tagged = box_tagged_waker(waker.clone());
                    active_waiters.fetch_add(1, Ordering::Release);

                    match slot.compare_exchange(PD_WAIT, tagged, Ordering::SeqCst, Ordering::SeqCst)
                    {
                        Ok(_) => {
                            fence(Ordering::SeqCst);
                            if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                let _ = self.clear_waker(mode, tagged, active_waiters);
                                return (
                                    Poll::Ready(Err(io::Error::new(
                                        io::ErrorKind::BrokenPipe,
                                        "descriptor closed",
                                    ))),
                                    0,
                                );
                            }
                            return (Poll::Pending, tagged);
                        }
                        Err(actual) => {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            // SAFETY: `tagged` was never published to another thread.
                            unsafe { drop_tagged_waker(tagged) };
                            if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                return (
                                    Poll::Ready(Err(io::Error::new(
                                        io::ErrorKind::BrokenPipe,
                                        "descriptor closed",
                                    ))),
                                    0,
                                );
                            }
                            if actual == PD_READY
                                && slot
                                    .compare_exchange(
                                        PD_READY,
                                        PD_NIL,
                                        Ordering::AcqRel,
                                        Ordering::Relaxed,
                                    )
                                    .is_ok()
                            {
                                return (Poll::Ready(Ok(())), 0);
                            }
                        }
                    }
                }
                PD_WAIT | PD_CLAIMING => {
                    spin_hint();
                }
                existing => {
                    if (existing & WAITER_TAG_WAKER) != 0 {
                        // Claim existing `Box<Waker>` into `PD_WAIT` so we can reuse its allocation
                        // if `will_wake` matches or overwrite in-place with zero extra allocation!
                        if slot
                            .compare_exchange_weak(
                                existing,
                                PD_WAIT,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_err()
                        {
                            continue;
                        }
                        // SAFETY: Exclusively claimed `existing` out of `slot`.
                        let mut boxed = unsafe { take_tagged_waker(existing) };
                        if !boxed.will_wake(waker) {
                            (*boxed).clone_from(waker);
                        }
                        let new_tagged = box_existing_tagged_waker(boxed);

                        if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            // SAFETY: Exclusively owned.
                            unsafe { drop_tagged_waker(new_tagged) };
                            let _ = slot.compare_exchange(
                                PD_WAIT,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Relaxed,
                            );
                            return (
                                Poll::Ready(Err(io::Error::new(
                                    io::ErrorKind::BrokenPipe,
                                    "descriptor closed",
                                ))),
                                0,
                            );
                        }

                        match slot.compare_exchange(
                            PD_WAIT,
                            new_tagged,
                            Ordering::SeqCst,
                            Ordering::SeqCst,
                        ) {
                            Ok(_) => {
                                fence(Ordering::SeqCst);
                                if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                    let _ = self.clear_waker(mode, new_tagged, active_waiters);
                                    return (
                                        Poll::Ready(Err(io::Error::new(
                                            io::ErrorKind::BrokenPipe,
                                            "descriptor closed",
                                        ))),
                                        0,
                                    );
                                }
                                return (Poll::Pending, new_tagged);
                            }
                            Err(actual) => {
                                active_waiters.fetch_sub(1, Ordering::Release);
                                // SAFETY: `new_tagged` was never published.
                                unsafe { drop_tagged_waker(new_tagged) };
                                if (self.lifecycle.load(Ordering::SeqCst) & LIFECYCLE_CLOSED) != 0 {
                                    return (
                                        Poll::Ready(Err(io::Error::new(
                                            io::ErrorKind::BrokenPipe,
                                            "descriptor closed",
                                        ))),
                                        0,
                                    );
                                }
                                if actual == PD_READY
                                    && slot
                                        .compare_exchange(
                                            PD_READY,
                                            PD_NIL,
                                            Ordering::AcqRel,
                                            Ordering::Relaxed,
                                        )
                                        .is_ok()
                                {
                                    return (Poll::Ready(Ok(())), 0);
                                }
                            }
                        }
                    } else {
                        // Evict a stale `BexTask` pointer and loop to install our `Waker`.
                        if slot
                            .compare_exchange_weak(
                                existing,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                        }
                    }
                }
            }
        }
    }

    /// Reclaims and drops a previously registered `Waker` pointer if still installed
    /// (called on `Drop` of a cancelled/timed-out read or write future).
    pub fn clear_waker(
        &self,
        mode: PollMode,
        expected_tagged: u64,
        active_waiters: &AtomicUsize,
    ) -> bool {
        if expected_tagged < 4 || (expected_tagged & WAITER_TAG_WAKER) == 0 {
            return false;
        }
        let slot = self.waiter_slot(mode);
        if slot
            .compare_exchange(expected_tagged, PD_NIL, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
        {
            active_waiters.fetch_sub(1, Ordering::Release);
            // SAFETY: Exclusively claimed `expected_tagged` out of `slot`.
            unsafe { drop_tagged_waker(expected_tagged) };
            true
        } else {
            false
        }
    }

    /// Signals edge-triggered readiness on `mode` (`Read` or `Write`).
    ///
    /// - `PD_NIL` / `PD_WAIT` -> `PD_READY` (returns `None`).
    /// - `PD_READY` -> unchanged (returns `None`).
    /// - Armed `BexTask` -> `PD_CLAIMING`, reads `task_gen`, stores `PD_NIL`, returns `Some(BexTask)`.
    /// - Armed `Waker` -> `PD_NIL`, returns `Some(Waker)`.
    pub fn notify(&self, mode: PollMode, active_waiters: &AtomicUsize) -> Option<PollWaiter> {
        let slot = self.waiter_slot(mode);
        let gen_slot = self.task_gen_slot(mode);

        loop {
            let cur = slot.load(Ordering::Acquire);
            match cur {
                PD_READY => return None,
                PD_NIL | PD_WAIT => {
                    if slot
                        .compare_exchange_weak(cur, PD_READY, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                    {
                        return None;
                    }
                }
                PD_CLAIMING => {
                    spin_hint();
                }
                waiter_word => {
                    if (waiter_word & WAITER_TAG_WAKER) != 0 {
                        if slot
                            .compare_exchange_weak(
                                waiter_word,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            // SAFETY: Exclusively claimed `waiter_word` out of `slot`.
                            let waker = unsafe { *take_tagged_waker(waiter_word) };
                            return Some(PollWaiter::Waker(waker));
                        }
                    } else {
                        // Claim `BexTask` via `PD_CLAIMING` so `gen_slot` cannot be overwritten
                        // while we read `expected_gen` (100% ABA-free!).
                        if slot
                            .compare_exchange_weak(
                                waiter_word,
                                PD_CLAIMING,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            let expected_gen = gen_slot.load(Ordering::Acquire);
                            // Release publishes `PD_NIL` to any spinning notifier/waiter.
                            slot.store(PD_NIL, Ordering::Release);
                            active_waiters.fetch_sub(1, Ordering::Release);
                            #[allow(clippy::cast_possible_truncation)]
                            let task = (waiter_word as usize) as *mut c_void;
                            return Some(PollWaiter::BexTask { task, expected_gen });
                        }
                    }
                }
            }
        }
    }

    /// Drains both `read_waiter` and `write_waiter` during `deregister_and_close`, resetting
    /// them to `PD_NIL` (never leaving stale `PD_READY` or leaked `Waker`s before recycle).
    pub fn drain_on_close(
        &self,
        active_waiters: &AtomicUsize,
    ) -> (Option<PollWaiter>, Option<PollWaiter>) {
        // Full Dekker SeqCst fence pairing with `mark_closed()` and waiters'
        // post-publish `fence(SeqCst)` + `lifecycle.load(SeqCst)`.
        fence(Ordering::SeqCst);
        let r = self.drain_one_on_close(PollMode::Read, active_waiters);
        let w = self.drain_one_on_close(PollMode::Write, active_waiters);
        (r, w)
    }

    fn drain_one_on_close(
        &self,
        mode: PollMode,
        active_waiters: &AtomicUsize,
    ) -> Option<PollWaiter> {
        let slot = self.waiter_slot(mode);
        let gen_slot = self.task_gen_slot(mode);

        loop {
            // SeqCst load forms the full Dekker pair with `mark_closed()` (SeqCst) and
            // waiters' `CAS(PD_WAIT -> ptr, SeqCst)` + `lifecycle.load(SeqCst)`.
            let cur = slot.load(Ordering::SeqCst);
            match cur {
                PD_NIL => return None,
                PD_READY => {
                    if slot
                        .compare_exchange_weak(
                            PD_READY,
                            PD_NIL,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return None;
                    }
                }
                PD_WAIT => {
                    // Transition `PD_WAIT -> PD_READY` so the racing waiter's CAS fails
                    // immediately and observes `LIFECYCLE_CLOSED`.
                    if slot
                        .compare_exchange_weak(
                            PD_WAIT,
                            PD_READY,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        return None;
                    }
                }
                PD_CLAIMING => {
                    spin_hint();
                }
                waiter_word => {
                    if (waiter_word & WAITER_TAG_WAKER) != 0 {
                        if slot
                            .compare_exchange_weak(
                                waiter_word,
                                PD_NIL,
                                Ordering::AcqRel,
                                Ordering::Acquire,
                            )
                            .is_ok()
                        {
                            active_waiters.fetch_sub(1, Ordering::Release);
                            // SAFETY: Exclusively claimed `waiter_word` out of `slot`.
                            let waker = unsafe { *take_tagged_waker(waiter_word) };
                            return Some(PollWaiter::Waker(waker));
                        }
                    } else if slot
                        .compare_exchange_weak(
                            waiter_word,
                            PD_CLAIMING,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        )
                        .is_ok()
                    {
                        let expected_gen = gen_slot.load(Ordering::Acquire);
                        slot.store(PD_NIL, Ordering::Release);
                        active_waiters.fetch_sub(1, Ordering::Release);
                        #[allow(clippy::cast_possible_truncation)]
                        let task = (waiter_word as usize) as *mut c_void;
                        return Some(PollWaiter::BexTask { task, expected_gen });
                    }
                }
            }
        }
    }

    /// Final reset right before returning this closed [`PollDesc`] slot to [`PollDescSlab`].
    /// Ensures `read_waiter == PD_NIL`, `write_waiter == PD_NIL`, and `fd == -1`.
    pub fn reset_for_recycle(&self, active_waiters: &AtomicUsize) {
        let _ = self.drain_on_close(active_waiters);
        // Clear any lingering `PD_READY` set by a racing `PD_WAIT -> PD_READY` transition.
        let _ = self.read_waiter.compare_exchange(
            PD_READY,
            PD_NIL,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
        let _ = self.write_waiter.compare_exchange(
            PD_READY,
            PD_NIL,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
        self.fd.store(-1, Ordering::Release);
        self.flags.store(0, Ordering::Release);
        // Increment `fdseq` on close as well so any stale event still sitting in the
        // kernel queue is rejected immediately before this slot is even reallocated!
        let mut seq = self.fdseq.load(Ordering::Relaxed).wrapping_add(1);
        if seq == 0 {
            seq = 1;
        }
        self.fdseq.store(seq, Ordering::Release);
    }
}

#[inline]
fn box_tagged_waker(waker: Waker) -> u64 {
    box_existing_tagged_waker(Box::new(waker))
}

#[inline]
fn box_existing_tagged_waker(boxed: Box<Waker>) -> u64 {
    let raw = Box::into_raw(boxed) as usize as u64;
    debug_assert!(raw >= 4 && (raw & WAITER_TAG_WAKER) == 0);
    raw | WAITER_TAG_WAKER
}

#[inline]
#[allow(clippy::cast_possible_truncation, clippy::unnecessary_box_returns)]
unsafe fn take_tagged_waker(tagged: u64) -> Box<Waker> {
    let ptr = ((tagged & !WAITER_TAG_WAKER) as usize) as *mut Waker;
    // SAFETY: Caller exclusively claimed `tagged` created by `box_tagged_waker`.
    unsafe { Box::from_raw(ptr) }
}

#[inline]
unsafe fn drop_tagged_waker(tagged: u64) {
    // SAFETY: Caller exclusively claimed `tagged` created by `box_tagged_waker`.
    drop(unsafe { take_tagged_waker(tagged) });
}

// ============================================================================
// PollDescSlab (Lock-Free Two-Level Non-Moving Directory)
// ============================================================================

/// Lock-free two-level directory owning all [`PollDesc`] slots (`4096 × 256 = 1,048,576`).
///
/// [`Self::get_by_index`] is 100% lock-free (1 `Acquire` load + direct array index) and
/// pointers to [`PollDesc`] never move for the lifetime of the slab.
pub struct PollDescSlab {
    chunks: Box<[AtomicPtr<[PollDesc; POLL_DESCS_PER_CHUNK]>; MAX_POLL_DESC_CHUNKS]>,
    chunk_count: AtomicUsize,
    free_list: Mutex<Vec<u32>>,
    live_count: AtomicUsize,
}

// SAFETY: Chunks are heap-allocated, immutable once published, and freed only in `Drop`.
unsafe impl Send for PollDescSlab {}
// SAFETY: Concurrent access is synchronized by atomic chunk loads and `free_list` mutex.
unsafe impl Sync for PollDescSlab {}

impl PollDescSlab {
    /// Creates an empty [`PollDescSlab`] (0 chunks allocated until first FD is registered).
    pub fn new() -> Self {
        let mut vec = Vec::with_capacity(MAX_POLL_DESC_CHUNKS);
        for _ in 0..MAX_POLL_DESC_CHUNKS {
            vec.push(AtomicPtr::new(ptr::null_mut()));
        }
        let chunks: Box<[AtomicPtr<[PollDesc; POLL_DESCS_PER_CHUNK]>; MAX_POLL_DESC_CHUNKS]> = vec
            .into_boxed_slice()
            .try_into()
            .unwrap_or_else(|_| unreachable!("exact chunk array length"));
        Self {
            chunks,
            chunk_count: AtomicUsize::new(0),
            free_list: Mutex::new(Vec::new()),
            live_count: AtomicUsize::new(0),
        }
    }

    /// Lock-free $O(1)$ lookup by `slab_index`. Returns null if out of range.
    #[inline]
    pub fn get_by_index(&self, slab_index: u32) -> *mut PollDesc {
        let idx = slab_index as usize;
        let chunk_idx = idx / POLL_DESCS_PER_CHUNK;
        let offset = idx % POLL_DESCS_PER_CHUNK;
        if chunk_idx >= MAX_POLL_DESC_CHUNKS {
            return ptr::null_mut();
        }
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        if chunk_ptr.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: Published chunk holds `POLL_DESCS_PER_CHUNK` initialized `PollDesc`s.
        unsafe { chunk_ptr.cast::<PollDesc>().add(offset) }
    }

    /// Allocates an inactive [`PollDesc`] slot (reusing a recycled slot or growing a new chunk).
    pub fn allocate(&self) -> *mut PollDesc {
        let mut free = self.free_list.lock().unwrap();
        let idx = if let Some(idx) = free.pop() {
            idx
        } else {
            let chunk_idx = self.chunk_count.load(Ordering::Relaxed);
            assert!(
                chunk_idx < MAX_POLL_DESC_CHUNKS,
                "PollDescSlab exhausted (> 1,048,576 concurrent FDs)"
            );
            #[allow(clippy::cast_possible_truncation)]
            let base = (chunk_idx * POLL_DESCS_PER_CHUNK) as u32;
            let chunk: Box<[PollDesc; POLL_DESCS_PER_CHUNK]> = Box::new(std::array::from_fn(|i| {
                #[allow(clippy::cast_possible_truncation)]
                PollDesc::new_inactive(base + i as u32)
            }));
            let raw = Box::into_raw(chunk);
            self.chunks[chunk_idx].store(raw, Ordering::Release);
            self.chunk_count.store(chunk_idx + 1, Ordering::Release);
            // Push slots `1..256` in reverse so slot `base` is returned first and subsequent
            // pops hand out sequential cache-local slots.
            free.reserve(POLL_DESCS_PER_CHUNK - 1);
            for i in (1..POLL_DESCS_PER_CHUNK).rev() {
                #[allow(clippy::cast_possible_truncation)]
                free.push(base + i as u32);
            }
            base
        };
        drop(free);
        self.live_count.fetch_add(1, Ordering::Release);
        self.get_by_index(idx)
    }

    /// Returns a closed, reset [`PollDesc`] slot back to the free list.
    pub fn recycle(&self, pd: *mut PollDesc) {
        debug_assert!(!pd.is_null());
        // SAFETY: `pd` belongs to this slab and has `in_flight == 0` & `CLOSED == 1`.
        let idx = unsafe { (*pd).slab_index() };
        self.live_count.fetch_sub(1, Ordering::Release);
        self.free_list.lock().unwrap().push(idx);
    }

    /// Returns the number of currently live (allocated, un-recycled) [`PollDesc`]s.
    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count.load(Ordering::Acquire)
    }
}

impl Default for PollDescSlab {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PollDescSlab {
    fn drop(&mut self) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for i in 0..count {
            let p = self.chunks[i].load(Ordering::Acquire);
            if !p.is_null() {
                // SAFETY: Allocated via `Box::into_raw` in `allocate`.
                unsafe { drop(Box::from_raw(p)) };
            }
        }
    }
}
