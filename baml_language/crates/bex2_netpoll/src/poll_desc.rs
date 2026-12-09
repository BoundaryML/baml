//! Type-stable non-moving lock-free [`PollDescriptorSlab`] and 64-byte-aligned [`PollDescriptor`]
//! with single-word generation-checked lifecycle (`[fd_generation: 39 | CLOSED: 1 | refs: 24]`)
//! and per-direction multi-waiter `ScheduledIo` readiness gates.

use std::{
    ffi::c_void,
    io, ptr,
    task::{Poll, Waker},
};

use crate::sync_primitives::{
    AtomicI64, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Mutex, Ordering, fence,
};

// ============================================================================
// Constants & Token Packing
// ============================================================================

/// Number of [`PollDescriptor`] entries per fixed non-moving slab chunk.
pub const POLL_DESCS_PER_CHUNK: usize = 256;
/// Maximum number of chunks in [`PollDescriptorSlab`] (`256 * 4096 = 1,048,576` concurrent FDs).
pub const MAX_POLL_DESC_CHUNKS: usize = 4096;

/// Mask for the 24-bit `in_flight` syscall refcount in bits `0..24` of [`PollDescriptor::lifecycle`].
pub const LIFECYCLE_REF_MASK: u64 = (1u64 << 24) - 1;
/// Bit 24 of [`PollDescriptor::lifecycle`] marking the descriptor as closing/closed.
pub const LIFECYCLE_CLOSED: u64 = 1u64 << 24;
/// Bit shift of the 39-bit monotonic `fd_generation` generation in bits `25..64` of [`PollDescriptor::lifecycle`].
pub const LIFECYCLE_SEQ_SHIFT: u32 = 25;
/// Mask for the 39-bit non-zero `fd_generation` generation.
pub const LIFECYCLE_SEQ_MASK: u64 = (1u64 << 39) - 1;

/// Bit 0 of per-direction `readiness` state indicating an unconsumed kernel readiness edge.
const READY_BIT: u64 = 1;

/// Flag set when the OS poller reported an error event (`EV_ERROR` / `EPOLLERR`).
pub const POLL_DESC_FLAG_EVENT_ERR: u32 = 1 << 0;
/// Flag set when the OS poller reported read-side EOF (`EV_EOF` / `EPOLLRDHUP`).
pub const POLL_DESC_FLAG_READ_EOF: u32 = 1 << 1;
/// Flag set when the OS poller reported write-side EOF / hangup (`EPOLLHUP`).
pub const POLL_DESC_FLAG_WRITE_EOF: u32 = 1 << 2;
/// Flag set when this [`PollDescriptor`] tracks a process exit (`EVFILT_PROC`) rather than an FD.
pub const POLL_DESC_FLAG_PROC: u32 = 1 << 3;
/// Sticky flag set once the tracked child process exit event has fired.
pub const POLL_DESC_FLAG_PROC_EXITED: u32 = 1 << 4;

/// Sentinel `udata` / `u64` token reserved exclusively for `BexNetPoller::wake()`.
/// Valid [`PollDescriptor`] tokens always have `fd_generation >= 1`, so `WAKE_TOKEN == 0` never collides.
pub const WAKE_TOKEN: u64 = 0;

/// Packs `[fd_generation: 39 | CLOSED: 1 | refs: 24]` into a single 64-bit lifecycle word.
#[inline]
pub const fn pack_lifecycle(fd_generation: u64, closed: bool, refs: u64) -> u64 {
    ((fd_generation & LIFECYCLE_SEQ_MASK) << LIFECYCLE_SEQ_SHIFT)
        | (if closed { LIFECYCLE_CLOSED } else { 0 })
        | (refs & LIFECYCLE_REF_MASK)
}

/// Unpacks `(fd_generation, closed, refs)` from a 64-bit lifecycle word.
#[inline]
pub const fn unpack_lifecycle(raw: u64) -> (u64, bool, u64) {
    let fd_generation = raw >> LIFECYCLE_SEQ_SHIFT;
    let closed = (raw & LIFECYCLE_CLOSED) != 0;
    let refs = raw & LIFECYCLE_REF_MASK;
    (fd_generation, closed, refs)
}

#[inline]
const fn next_fd_generation(seq: u64) -> u64 {
    let next = seq.wrapping_add(1) & LIFECYCLE_SEQ_MASK;
    if next == 0 { 1 } else { next }
}

/// Packs `(slab_index: 25 bits, fd_generation: 39 bits)` into a 64-bit kernel event token stored in
/// `kevent.udata` / `epoll_event.u64` (zero pointer-tagging UB, full 39-bit ABA generation).
#[inline]
pub const fn pack_poll_token(slab_index: u32, fd_generation: u64) -> u64 {
    ((slab_index as u64) << 39) | (fd_generation & LIFECYCLE_SEQ_MASK)
}

/// Unpacks `(slab_index, fd_generation)` from a 64-bit kernel event token.
#[inline]
#[allow(clippy::cast_possible_truncation)]
pub const fn unpack_poll_token(token: u64) -> (u32, u64) {
    ((token >> 39) as u32, token & LIFECYCLE_SEQ_MASK)
}

/// I/O wait direction on a [`PollDescriptor`].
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

/// Outcome of attempting to mark a [`PollDescriptor`] closed for a specific `fd_generation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseOutcome {
    /// Generation mismatch or already closed — caller MUST do nothing.
    StaleOrAlreadyClosed,
    /// Transitioned `CLOSED: 0 -> 1` for `expected_seq`; caller owns waiter drain and base `release_ref`.
    MarkedClosed,
}

/// Outcome of attempting to arm a `BexTask` waiter on a [`PollDescriptor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmOutcome {
    /// Waiter was installed; caller must commit `TASK_PARKED`.
    Armed,
    /// Kernel edge readiness was already present and consumed; retry syscall now.
    AlreadyReady,
    /// Descriptor is closed or generation mismatched; abort wait immediately.
    Closed,
}

/// C-ABI function waking `(task, expected_gen)` on its owning scheduler's `SchedulerWakeGate`.
pub type WakeGateWakeFn =
    unsafe extern "C" fn(gate: *const c_void, task: *mut c_void, expected_gen: u32);

/// C-ABI function releasing an owned reference to a scheduler's `SchedulerWakeGate`.
pub type WakeGateDropFn = unsafe extern "C" fn(gate: *const c_void);

/// Owned routing handle binding a parked `BexTask` waiter to its owning `BexScheduler`'s
/// `SchedulerWakeGate` so cross-scheduler wakes and `close()` wakes always route to the
/// right scheduler with zero global state.
pub struct BexTaskGate {
    gate: *const c_void,
    wake_fn: Option<WakeGateWakeFn>,
    drop_fn: Option<WakeGateDropFn>,
}

// SAFETY: Opaque `SchedulerWakeGate` pointer is `Send + Sync` by C-ABI contract.
unsafe impl Send for BexTaskGate {}
// SAFETY: Operations on `SchedulerWakeGate` are thread-safe.
unsafe impl Sync for BexTaskGate {}

impl BexTaskGate {
    /// Empty routing handle (for unit/loom tests without a live `BexScheduler`).
    #[inline]
    pub const fn none() -> Self {
        Self {
            gate: ptr::null(),
            wake_fn: None,
            drop_fn: None,
        }
    }

    /// Creates an owned routing handle from a raw `Arc::into_raw(SchedulerWakeGate)` pointer
    /// and its wake/drop C-ABI trampolines.
    #[inline]
    pub const fn from_raw(
        gate: *const c_void,
        wake_fn: Option<WakeGateWakeFn>,
        drop_fn: Option<WakeGateDropFn>,
    ) -> Self {
        Self {
            gate,
            wake_fn,
            drop_fn,
        }
    }

    /// Raw opaque `SchedulerWakeGate` pointer for fast same-scheduler identity checks.
    #[inline]
    pub const fn raw_ptr(&self) -> *const c_void {
        self.gate
    }

    /// Wakes `(task, expected_gen)` directly through the owning scheduler's `SchedulerWakeGate`.
    #[inline]
    pub fn wake_direct(&self, task: *mut c_void, expected_gen: u32) {
        if let Some(wake_fn) = self.wake_fn {
            // SAFETY: `self.gate` is kept alive by this owned `BexTaskGate` until `Drop`.
            unsafe { wake_fn(self.gate, task, expected_gen) };
        }
    }
}

impl Drop for BexTaskGate {
    fn drop(&mut self) {
        if !self.gate.is_null()
            && let Some(drop_fn) = self.drop_fn
        {
            let g = std::mem::replace(&mut self.gate, ptr::null());
            // SAFETY: Transfers ownership of the `Arc<SchedulerWakeGate>` ref.
            unsafe { drop_fn(g) };
        }
    }
}

/// A waiter drained from a [`PollDescriptor`] direction gate to be woken outside its lock.
pub enum PollWaiter {
    /// Stackful `BexTask` waiter registered via `NetWaitOps::try_arm` (`baml_rt_net_wait`).
    BexTask {
        task: *mut c_void,
        expected_gen: u32,
        gate: BexTaskGate,
    },
    /// Rust [`Waker`] waiter registered via `poll_read_ready` / `poll_write_ready`.
    Waker(Waker),
}

// SAFETY: `PollWaiter` transfers exclusive wakeup ownership of either a non-moving
// `*mut BexTask` + `BexTaskGate` or a `Send` `Waker`.
unsafe impl Send for PollWaiter {}

// ============================================================================
// Per-Direction Multi-Waiter ScheduledIo Gate
// ============================================================================

enum WaiterEntry {
    BexTask {
        task: *mut c_void,
        expected_gen: u32,
        gate: BexTaskGate,
    },
    Waker {
        id: u64,
        waker: Waker,
    },
}

// SAFETY: Protected strictly by `PollDirectionGate::waiters` mutex.
unsafe impl Send for WaiterEntry {}

struct WaiterList {
    entries: Vec<WaiterEntry>,
    next_id: u64,
}

impl WaiterList {
    fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_id: 1,
        }
    }

    #[inline]
    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        let next = id.wrapping_add(1);
        self.next_id = if next == 0 { 1 } else { next };
        id
    }

    fn remove_waker_id(&mut self, target_id: u64, active_waiters: &AtomicUsize) -> bool {
        if target_id == 0 {
            return false;
        }
        if let Some(pos) = self
            .entries
            .iter()
            .position(|e| matches!(e, WaiterEntry::Waker { id, .. } if *id == target_id))
        {
            self.entries.swap_remove(pos);
            active_waiters.fetch_sub(1, Ordering::Release);
            true
        } else {
            false
        }
    }

    fn drain_all(&mut self, active_waiters: &AtomicUsize, out: &mut Vec<PollWaiter>) {
        let count = self.entries.len();
        if count == 0 {
            return;
        }
        out.reserve(count);
        for entry in self.entries.drain(..) {
            match entry {
                WaiterEntry::BexTask {
                    task,
                    expected_gen,
                    gate,
                } => out.push(PollWaiter::BexTask {
                    task,
                    expected_gen,
                    gate,
                }),
                WaiterEntry::Waker { waker, .. } => out.push(PollWaiter::Waker(waker)),
            }
        }
        active_waiters.fetch_sub(count, Ordering::Release);
    }
}

struct PollDirectionGate {
    /// Packed `(readiness_gen << 1) | READY_BIT`.
    /// - Hot path (`prepare`): lock-free `fetch_and(!READY_BIT)` returning `readiness_gen`.
    /// - Readiness edge (`notify`): bumps `readiness_gen`, sets `READY_BIT`, wakes ALL waiters.
    readiness: AtomicU64,
    waiters: Mutex<WaiterList>,
}

impl PollDirectionGate {
    fn new() -> Self {
        Self {
            readiness: AtomicU64::new(0),
            waiters: Mutex::new(WaiterList::new()),
        }
    }

    #[inline]
    fn prepare(&self) -> u64 {
        self.readiness.fetch_and(!READY_BIT, Ordering::AcqRel) >> 1
    }

    #[inline]
    fn readiness_gen(&self) -> u64 {
        self.readiness.load(Ordering::Acquire) >> 1
    }

    /// Clears `READY_BIT` iff `readiness_gen` still equals `expected_gen` (meaning
    /// no newer readiness edge arrived since `expected_gen` was snapshotted).
    #[inline]
    fn clear_ready_if_gen(&self, expected_gen: u64) {
        let expected = (expected_gen << 1) | READY_BIT;
        let cleared = expected_gen << 1;
        let _ =
            self.readiness
                .compare_exchange(expected, cleared, Ordering::AcqRel, Ordering::Acquire);
    }

    #[inline]
    fn bump_gen_and_mark_ready(&self) {
        let mut cur = self.readiness.load(Ordering::Acquire);
        loop {
            let next = ((cur >> 1).wrapping_add(1) << 1) | READY_BIT;
            match self.readiness.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    #[inline]
    fn bump_gen_and_clear_ready(&self) {
        let mut cur = self.readiness.load(Ordering::Acquire);
        loop {
            let next = (cur >> 1).wrapping_add(1) << 1;
            match self.readiness.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }
}

// ============================================================================
// PollDescriptor (64-Byte Aligned, Type-Stable Non-Moving Descriptor)
// ============================================================================

/// Type-stable, non-moving I/O descriptor allocated inside [`PollDescriptorSlab`].
///
/// - Single-word `lifecycle: AtomicU64` packs `[fd_generation: 39 | CLOSED: 1 | refs: 24]`
///   eliminating any TOCTOU between generation validation, close, and `in_flight`
///   syscall refcounting.
/// - Independent per-direction `read` and `write` `PollDirectionGate` gates support
///   full-duplex I/O AND unlimited concurrent waiters per direction (e.g., multiple
///   concurrent acceptors or readers on edge-triggered `kqueue`/`EPOLLET`) with
///   **0 locks** on the optimistic non-blocking hot path!
#[repr(align(64))]
pub struct PollDescriptor {
    /// Single-word packed lifecycle: `[fd_generation: 39 | CLOSED: 1 | refs: 24]`.
    pub lifecycle: AtomicU64,
    /// Underlying OS file descriptor (or PID when `POLL_DESC_FLAG_PROC` is set; `-1` when unused).
    pub fd: AtomicI64,
    /// Immutable slab index assigned once when the chunk is allocated.
    slab_index: u32,
    /// Advisory event flags (`POLL_DESC_FLAG_*`).
    pub flags: AtomicU32,
    /// Independent read-side multi-waiter `ScheduledIo` gate.
    read: PollDirectionGate,
    /// Independent write-side multi-waiter `ScheduledIo` gate.
    write: PollDirectionGate,
}

const _: () = assert!(align_of::<PollDescriptor>() == 64);

// SAFETY: All mutable fields are synchronized via atomics and per-direction mutexes.
unsafe impl Send for PollDescriptor {}
// SAFETY: Concurrent access is synchronized via atomics and per-direction mutexes.
unsafe impl Sync for PollDescriptor {}

impl PollDescriptor {
    /// Creates an inactive [`PollDescriptor`] slot at `slab_index` (closed, `fd = -1`, `fd_generation = 1`, `refs = 0`).
    pub fn new_inactive(slab_index: u32) -> Self {
        Self {
            lifecycle: AtomicU64::new(pack_lifecycle(1, true, 0)),
            fd: AtomicI64::new(-1),
            slab_index,
            flags: AtomicU32::new(0),
            read: PollDirectionGate::new(),
            write: PollDirectionGate::new(),
        }
    }

    /// Initializes this recycled slot for a newly opened OS `fd` (or `pid` when `is_proc`).
    /// Returns `(kernel_token, fd_generation)`.
    pub fn activate(&self, fd: i64, is_proc: bool) -> (u64, u64) {
        let cur = self.lifecycle.load(Ordering::Acquire);
        let (prev_seq, closed, refs) = unpack_lifecycle(cur);
        debug_assert!(
            closed && refs == 0,
            "PollDescriptor::activate on live descriptor"
        );

        self.fd.store(fd, Ordering::Relaxed);
        self.flags.store(
            if is_proc { POLL_DESC_FLAG_PROC } else { 0 },
            Ordering::Relaxed,
        );
        // Clear any stale READY_BIT while preserving monotonic readiness_gen.
        self.read.readiness.fetch_and(!READY_BIT, Ordering::Relaxed);
        self.write
            .readiness
            .fetch_and(!READY_BIT, Ordering::Relaxed);

        let seq = next_fd_generation(prev_seq);
        // Single-word Release store publishes `fd`, `flags`, new `fd_generation`, `CLOSED = 0`, `refs = 1`.
        self.lifecycle
            .store(pack_lifecycle(seq, false, 1), Ordering::Release);
        (pack_poll_token(self.slab_index, seq), seq)
    }

    /// Returns this descriptor's immutable index inside [`PollDescriptorSlab`].
    #[inline]
    pub const fn slab_index(&self) -> u32 {
        self.slab_index
    }

    /// Returns the currently stored OS file descriptor (or `-1` if inactive).
    #[inline]
    pub fn raw_fd(&self) -> i64 {
        self.fd.load(Ordering::Acquire)
    }

    /// Returns the current monotonic 39-bit `fd_generation` generation.
    #[inline]
    pub fn fd_generation(&self) -> u64 {
        unpack_lifecycle(self.lifecycle.load(Ordering::Acquire)).0
    }

    /// Returns `true` if `POLL_DESC_FLAG_PROC` is set.
    #[inline]
    pub fn is_proc(&self) -> bool {
        (self.flags.load(Ordering::Acquire) & POLL_DESC_FLAG_PROC) != 0
    }

    /// Returns `true` if `LIFECYCLE_CLOSED` is set on the current lifecycle word.
    #[inline]
    pub fn is_closed(&self) -> bool {
        (self.lifecycle.load(Ordering::Acquire) & LIFECYCLE_CLOSED) != 0
    }

    /// Returns `true` if `LIFECYCLE_CLOSED` is set OR `fd_generation != expected_seq`.
    #[inline]
    pub fn is_closed_for(&self, expected_seq: u64) -> bool {
        let (seq, closed, _) = unpack_lifecycle(self.lifecycle.load(Ordering::Acquire));
        seq != expected_seq || closed
    }

    /// Atomically verifies `fd_generation == expected_seq && !CLOSED` and increments the 24-bit
    /// `in_flight` syscall refcount in a **single 64-bit CAS** (zero TOCTOU!).
    #[inline]
    pub fn try_acquire_ref(&self, expected_seq: u64) -> bool {
        let mut cur = self.lifecycle.load(Ordering::Acquire);
        loop {
            let (seq, closed, refs) = unpack_lifecycle(cur);
            if seq != expected_seq || closed {
                return false;
            }
            debug_assert!(
                refs < LIFECYCLE_REF_MASK,
                "PollDescriptor refcount overflow"
            );
            match self.lifecycle.compare_exchange_weak(
                cur,
                cur + 1,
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
    /// (deregister, `libc::close`, `fd_generation` bump, and slab recycle).
    #[inline]
    pub fn release_ref_raw(&self) -> bool {
        let prev = self.lifecycle.fetch_sub(1, Ordering::AcqRel);
        let (_, closed, prev_refs) = unpack_lifecycle(prev);
        debug_assert!(prev_refs >= 1, "PollDescriptor release_ref underflow");
        if prev_refs == 1 && closed {
            // Acquire fence synchronizes with all prior Release `release_ref` calls before closing FD.
            fence(Ordering::Acquire);
            true
        } else {
            false
        }
    }

    /// Single-word `SeqCst` CAS setting `LIFECYCLE_CLOSED` iff `fd_generation == expected_seq`
    /// and `CLOSED == 0`.
    ///
    /// Returns [`CloseOutcome::MarkedClosed`] at most once per activation generation;
    /// stale or duplicate close calls return [`CloseOutcome::StaleOrAlreadyClosed`].
    #[inline]
    pub fn mark_closed(&self, expected_seq: u64) -> CloseOutcome {
        let mut cur = self.lifecycle.load(Ordering::SeqCst);
        loop {
            let (seq, closed, _) = unpack_lifecycle(cur);
            if seq != expected_seq || closed {
                return CloseOutcome::StaleOrAlreadyClosed;
            }
            match self.lifecycle.compare_exchange_weak(
                cur,
                cur | LIFECYCLE_CLOSED,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return CloseOutcome::MarkedClosed,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Lock-free hot-path helper: clears `READY_BIT` on `mode` before an optimistic
    /// non-blocking syscall and returns the observed `readiness_gen` snapshot.
    #[inline]
    pub fn prepare(&self, mode: PollMode) -> u64 {
        self.dir(mode).prepare()
    }

    /// Lock-free snapshot of the current monotonic `readiness_gen` on `mode`.
    #[inline]
    pub fn readiness_gen(&self, mode: PollMode) -> u64 {
        self.dir(mode).readiness_gen()
    }

    /// Clears `READY_BIT` on `mode` iff `readiness_gen` still equals `expected_gen`
    /// (used after a non-blocking syscall returned `WouldBlock`).
    #[inline]
    pub fn clear_ready_if_gen(&self, mode: PollMode, expected_gen: u64) {
        self.dir(mode).clear_ready_if_gen(expected_gen);
    }

    #[inline]
    fn dir(&self, mode: PollMode) -> &PollDirectionGate {
        match mode {
            PollMode::Read => &self.read,
            PollMode::Write => &self.write,
        }
    }

    #[inline]
    fn check_closed_opt(&self, expected_seq: Option<u64>) -> bool {
        match expected_seq {
            Some(seq) => self.is_closed_for(seq),
            None => self.is_closed(),
        }
    }

    /// Multi-waiter arming for a stackful `BexTask` waiter (`baml_rt_net_wait`).
    ///
    /// Runs ONLY on the cold `EAGAIN` park path (acquires the per-fd direction mutex).
    pub fn try_arm_bex_task(
        &self,
        mode: PollMode,
        expected_seq: Option<u64>,
        task: *mut c_void,
        task_gen: u32,
        gate: BexTaskGate,
        active_waiters: &AtomicUsize,
    ) -> ArmOutcome {
        debug_assert!(!task.is_null());
        let dir = self.dir(mode);
        let mut list = dir.waiters.lock().unwrap();

        if self.check_closed_opt(expected_seq) {
            return ArmOutcome::Closed;
        }
        if (dir.readiness.load(Ordering::Acquire) & READY_BIT) != 0 {
            dir.readiness.fetch_and(!READY_BIT, Ordering::AcqRel);
            if self.check_closed_opt(expected_seq) {
                return ArmOutcome::Closed;
            }
            return ArmOutcome::AlreadyReady;
        }

        // Update existing registration for the same task in place if already queued.
        for entry in &mut list.entries {
            if let WaiterEntry::BexTask {
                task: t,
                expected_gen: g,
                gate: existing_gate,
            } = entry
                && *t == task
            {
                *g = task_gen;
                *existing_gate = gate;
                return ArmOutcome::Armed;
            }
        }

        list.entries.push(WaiterEntry::BexTask {
            task,
            expected_gen: task_gen,
            gate,
        });
        active_waiters.fetch_add(1, Ordering::Release);
        ArmOutcome::Armed
    }

    /// Removes a previously armed `BexTask` waiter on timeout or cancellation.
    /// Returns `true` if removed, `false` if already claimed/woken by a notifier.
    pub fn cancel_bex_task(
        &self,
        mode: PollMode,
        task: *mut c_void,
        expected_gen: Option<u32>,
        active_waiters: &AtomicUsize,
    ) -> bool {
        let dir = self.dir(mode);
        let mut list = dir.waiters.lock().unwrap();
        if let Some(pos) = list.entries.iter().position(|e| {
            matches!(
                e,
                WaiterEntry::BexTask {
                    task: t,
                    expected_gen: g,
                    ..
                } if *t == task && expected_gen.is_none_or(|eg| *g == eg)
            )
        }) {
            list.entries.swap_remove(pos);
            active_waiters.fetch_sub(1, Ordering::Release);
            true
        } else {
            false
        }
    }

    /// Multi-waiter readiness registration for Rust `Future`s (`AsyncTcpStream`,
    /// `AsyncTcpListener`, `AsyncUdpSocket`, `AsyncPipeState`, `ProcExitHandle`).
    ///
    /// - If `observed_gen` is `Some(g)`: returns `Poll::Ready(Ok(()))` immediately if
    ///   `readiness_gen` has advanced past `g` (multiple concurrent waiters all observe
    ///   the readiness edge without stealing it from one another!).
    /// - If `observed_gen` is `None`: returns `Poll::Ready(Ok(()))` if `READY_BIT` is set
    ///   (clearing `READY_BIT`).
    /// - Otherwise registers `waker` (updating `prev_waiter_id` in place if non-zero)
    ///   and returns `(Poll::Pending, waiter_id)`.
    pub fn poll_waker_ready(
        &self,
        mode: PollMode,
        expected_seq: Option<u64>,
        observed_gen: Option<u64>,
        prev_waiter_id: u64,
        waker: &Waker,
        active_waiters: &AtomicUsize,
    ) -> (Poll<io::Result<()>>, u64) {
        self.poll_waker_ready_with_dedup(
            mode,
            expected_seq,
            observed_gen,
            prev_waiter_id,
            true,
            waker,
            active_waiters,
        )
    }

    /// Like [`Self::poll_waker_ready`], controlling whether an initial registration
    /// (`prev_waiter_id == 0`) deduplicates against an existing entry with the same `Waker`.
    ///
    /// Tracked futures (`ReadSliceFuture`, `WriteSliceFuture`, `ReadyFuture`, etc.) that
    /// call [`Self::clear_waker`] on `Drop` MUST pass `dedup_waker = false` so two futures
    /// sharing a task waker (e.g. inside `select!` or `join!`) receive independent waiter IDs
    /// and dropping one never cancels the other. Untracked callers that discard the returned
    /// ID pass `dedup_waker = true`.
    #[allow(clippy::too_many_arguments)]
    pub fn poll_waker_ready_with_dedup(
        &self,
        mode: PollMode,
        expected_seq: Option<u64>,
        observed_gen: Option<u64>,
        prev_waiter_id: u64,
        dedup_waker: bool,
        waker: &Waker,
        active_waiters: &AtomicUsize,
    ) -> (Poll<io::Result<()>>, u64) {
        let dir = self.dir(mode);
        let mut list = dir.waiters.lock().unwrap();

        if self.check_closed_opt(expected_seq) {
            let _ = list.remove_waker_id(prev_waiter_id, active_waiters);
            return (
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "descriptor closed",
                ))),
                0,
            );
        }

        let cur = dir.readiness.load(Ordering::Acquire);
        let is_ready = match observed_gen {
            Some(obs) => (cur >> 1) != obs,
            None => {
                if (cur & READY_BIT) != 0 {
                    dir.readiness.fetch_and(!READY_BIT, Ordering::AcqRel);
                    true
                } else {
                    false
                }
            }
        };

        if is_ready {
            let _ = list.remove_waker_id(prev_waiter_id, active_waiters);
            return (Poll::Ready(Ok(())), 0);
        }

        // Update tracked registration in place on re-poll.
        if prev_waiter_id != 0 {
            for entry in &mut list.entries {
                if let WaiterEntry::Waker { id, waker: w } = entry
                    && *id == prev_waiter_id
                {
                    if !w.will_wake(waker) {
                        w.clone_from(waker);
                    }
                    return (Poll::Pending, prev_waiter_id);
                }
            }
        } else if dedup_waker {
            // Untracked caller: deduplicate identical wakers.
            for entry in &list.entries {
                if let WaiterEntry::Waker { id, waker: w } = entry
                    && w.will_wake(waker)
                {
                    return (Poll::Pending, *id);
                }
            }
        }

        let id = list.alloc_id();
        list.entries.push(WaiterEntry::Waker {
            id,
            waker: waker.clone(),
        });
        active_waiters.fetch_add(1, Ordering::Release);
        (Poll::Pending, id)
    }

    /// Removes a previously registered `Waker` by `waiter_id` (called on `Drop` of
    /// cancelled/timed-out readiness futures). Generation-checked when `expected_seq` is `Some`.
    pub fn clear_waker(
        &self,
        mode: PollMode,
        expected_seq: Option<u64>,
        waiter_id: u64,
        active_waiters: &AtomicUsize,
    ) -> bool {
        if waiter_id == 0 || self.check_closed_opt(expected_seq) {
            return false;
        }
        let dir = self.dir(mode);
        let mut list = dir.waiters.lock().unwrap();
        if self.check_closed_opt(expected_seq) {
            return false;
        }
        list.remove_waker_id(waiter_id, active_waiters)
    }

    /// Signals edge-triggered readiness on `mode` (`Read` or `Write`):
    /// bumps `readiness_gen`, sets `READY_BIT`, and drains **ALL** parked waiters
    /// on `mode` so edge-triggered `kqueue`/`EPOLLET` never strands a concurrent
    /// acceptor or reader.
    pub fn notify(&self, mode: PollMode, active_waiters: &AtomicUsize) -> Vec<PollWaiter> {
        let dir = self.dir(mode);
        let mut out = Vec::new();
        {
            let mut list = dir.waiters.lock().unwrap();
            dir.bump_gen_and_mark_ready();
            list.drain_all(active_waiters, &mut out);
        }
        out
    }

    /// Drains **ALL** parked read and write waiters during `deregister_and_close` and
    /// bumps both directions' `readiness_gen` so concurrent parkers observe `CLOSED`.
    pub fn drain_on_close(&self, active_waiters: &AtomicUsize) -> Vec<PollWaiter> {
        let mut out = Vec::new();
        {
            let mut r = self.read.waiters.lock().unwrap();
            self.read.bump_gen_and_clear_ready();
            r.drain_all(active_waiters, &mut out);
        }
        {
            let mut w = self.write.waiters.lock().unwrap();
            self.write.bump_gen_and_clear_ready();
            w.drain_all(active_waiters, &mut out);
        }
        out
    }

    /// Final reset right before returning this closed [`PollDescriptor`] slot to [`PollDescriptorSlab`].
    /// Bumps `fd_generation` inside `lifecycle` (`[bumped_seq | CLOSED=1 | refs=0]`) so any stale
    /// kernel event or stale handle is rejected immediately even before slot reuse.
    pub fn reset_for_recycle(&self, active_waiters: &AtomicUsize) {
        let _ = self.drain_on_close(active_waiters);
        {
            let mut r = self.read.waiters.lock().unwrap();
            if r.entries.capacity() > 8 {
                r.entries.shrink_to(0);
            }
        }
        {
            let mut w = self.write.waiters.lock().unwrap();
            if w.entries.capacity() > 8 {
                w.entries.shrink_to(0);
            }
        }
        self.fd.store(-1, Ordering::Release);
        self.flags.store(0, Ordering::Release);

        let cur = self.lifecycle.load(Ordering::Relaxed);
        let (seq, closed, refs) = unpack_lifecycle(cur);
        debug_assert!(
            closed && refs == 0,
            "reset_for_recycle called with live refs or open state"
        );
        let bumped = next_fd_generation(seq);
        self.lifecycle
            .store(pack_lifecycle(bumped, true, 0), Ordering::Release);
    }
}

// ============================================================================
// PollDescriptorSlab (Lock-Free Two-Level Non-Moving Directory)
// ============================================================================

/// Lock-free two-level directory owning all [`PollDescriptor`] slots (`4096 × 256 = 1,048,576`).
///
/// [`Self::get_by_index`] is 100% lock-free (1 `Acquire` load + direct array index) and
/// pointers to [`PollDescriptor`] never move for the lifetime of the slab.
pub struct PollDescriptorSlab {
    chunks: Box<[AtomicPtr<[PollDescriptor; POLL_DESCS_PER_CHUNK]>; MAX_POLL_DESC_CHUNKS]>,
    chunk_count: AtomicUsize,
    free_list: Mutex<Vec<u32>>,
    live_count: AtomicUsize,
}

// SAFETY: Chunks are heap-allocated, immutable once published, and freed only in `Drop`.
unsafe impl Send for PollDescriptorSlab {}
// SAFETY: Concurrent access is synchronized by atomic chunk loads and `free_list` mutex.
unsafe impl Sync for PollDescriptorSlab {}

impl PollDescriptorSlab {
    /// Creates an empty [`PollDescriptorSlab`] (0 chunks allocated until first FD is registered).
    pub fn new() -> Self {
        let mut vec = Vec::with_capacity(MAX_POLL_DESC_CHUNKS);
        for _ in 0..MAX_POLL_DESC_CHUNKS {
            vec.push(AtomicPtr::new(ptr::null_mut()));
        }
        let chunks: Box<[AtomicPtr<[PollDescriptor; POLL_DESCS_PER_CHUNK]>; MAX_POLL_DESC_CHUNKS]> =
            vec.into_boxed_slice()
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
    pub fn get_by_index(&self, slab_index: u32) -> *mut PollDescriptor {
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
        // SAFETY: Published chunk holds `POLL_DESCS_PER_CHUNK` initialized `PollDescriptor`s.
        unsafe { chunk_ptr.cast::<PollDescriptor>().add(offset) }
    }

    /// Allocates an inactive [`PollDescriptor`] slot (reusing a recycled slot or growing a new chunk).
    pub fn allocate(&self) -> *mut PollDescriptor {
        let mut free = self.free_list.lock().unwrap();
        let idx = if let Some(idx) = free.pop() {
            idx
        } else {
            let chunk_idx = self.chunk_count.load(Ordering::Relaxed);
            assert!(
                chunk_idx < MAX_POLL_DESC_CHUNKS,
                "PollDescriptorSlab exhausted (> 1,048,576 concurrent FDs)"
            );
            #[allow(clippy::cast_possible_truncation)]
            let base = (chunk_idx * POLL_DESCS_PER_CHUNK) as u32;
            let chunk: Box<[PollDescriptor; POLL_DESCS_PER_CHUNK]> =
                Box::new(std::array::from_fn(|i| {
                    #[allow(clippy::cast_possible_truncation)]
                    PollDescriptor::new_inactive(base + i as u32)
                }));
            let raw = Box::into_raw(chunk);
            self.chunks[chunk_idx].store(raw, Ordering::Release);
            self.chunk_count.store(chunk_idx + 1, Ordering::Release);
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

    /// Returns a closed, reset [`PollDescriptor`] slot back to the free list.
    pub fn recycle(&self, desc: *mut PollDescriptor) {
        debug_assert!(!desc.is_null());
        // SAFETY: `desc` belongs to this slab and has `in_flight == 0` & `CLOSED == 1`.
        let idx = unsafe { (*desc).slab_index() };
        self.live_count.fetch_sub(1, Ordering::Release);
        self.free_list.lock().unwrap().push(idx);
    }

    /// Returns the number of currently live (allocated, un-recycled) [`PollDescriptor`]s.
    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count.load(Ordering::Acquire)
    }
}

impl Default for PollDescriptorSlab {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for PollDescriptorSlab {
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
