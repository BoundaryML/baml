//! Unified [`SchedulerParkState`] (`num_searching` + `need_searching` + LIFO
//! `idle_head` + `poller_parked`), 128-byte-aligned per-`OSWorker`
//! [`OSWorkerParker`], wait-free Vyukov intrusive MPSC global queue, and
//! cache-friendly 4-ary min-heap [`TimerHeap`].
//!
//! Uses `crate::sync_primitives` so Gate 1 `loom` model checks exhaustively
//! verify the exact production `SchedulerParkState` + `OSWorkerParker` protocol.

use std::{
    cell::UnsafeCell,
    ffi::c_void,
    ptr,
    sync::atomic::{
        AtomicPtr as StdAtomicPtr, AtomicUsize as StdAtomicUsize, Ordering as StdOrdering,
    },
    time::Duration,
};

#[cfg(any(not(target_os = "linux"), baml_loom))]
use crate::sync_primitives::{Condvar, Mutex};
use crate::{
    sync_primitives::{AtomicU16, AtomicU32, AtomicU64, Ordering, SpinLock, fence},
    task::{BexTask, NativeFutureTask, RUN_ITEM_TAG_NATIVE_FUTURE, RunItem},
};

// ============================================================================
// SchedulerParkState (Single-Word Packed AtomicU64)
// ============================================================================

/// Sentinel `idle_head` / `next_idle` value indicating an empty LIFO idle stack.
pub const IDLE_EMPTY: u16 = 0xFFFF;

const SHIFT_IDLE_HEAD: u32 = 16;
const SHIFT_IDLE_ABA: u32 = 32;
const BIT_POLLER_PARKED: u64 = 1 << 48;
const BIT_NEED_SEARCHING: u64 = 1 << 49;

/// Unpacked snapshot of [`SchedulerParkState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkStateSnapshot {
    pub num_searching: u16,
    pub idle_head: u16,
    pub idle_aba: u16,
    pub poller_parked: bool,
    pub need_searching: bool,
}

impl ParkStateSnapshot {
    #[inline]
    pub const fn unpack(raw: u64) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        Self {
            num_searching: (raw & 0xFFFF) as u16,
            idle_head: ((raw >> SHIFT_IDLE_HEAD) & 0xFFFF) as u16,
            idle_aba: ((raw >> SHIFT_IDLE_ABA) & 0xFFFF) as u16,
            poller_parked: (raw & BIT_POLLER_PARKED) != 0,
            need_searching: (raw & BIT_NEED_SEARCHING) != 0,
        }
    }

    #[inline]
    pub const fn pack(self) -> u64 {
        (self.num_searching as u64)
            | ((self.idle_head as u64) << SHIFT_IDLE_HEAD)
            | ((self.idle_aba as u64) << SHIFT_IDLE_ABA)
            | (if self.poller_parked {
                BIT_POLLER_PARKED
            } else {
                0
            })
            | (if self.need_searching {
                BIT_NEED_SEARCHING
            } else {
                0
            })
    }
}

/// Outcome of attempting to push an idle `OSWorker` onto `SchedulerParkState::idle_head`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushIdleOutcome {
    /// Worker was pushed onto `idle_head` and MUST NOT return until popped/unparked.
    PushedIdle,
    /// `need_searching` was set concurrently; worker atomically claimed a searching
    /// token (`num_searching += 1`) instead of parking.
    BecameSearching,
}

/// Outcome of attempting to claim the single `poller_parked` slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetPollerParkedOutcome {
    /// Successfully set `poller_parked = 1`.
    Set,
    /// `need_searching` was set concurrently; caller claimed a searching token instead.
    BecameSearching,
}

/// Single-word atomic parking/spinning state shared across all `OSWorker`s:
/// - `num_searching: u16` (bits `0..16`, capped at `max(1, N / 2)`)
/// - `idle_head: u16` (bits `16..32`, LIFO index into `OSWorkerParker`s, `0xFFFF` = empty)
/// - `idle_aba: u16` (bits `32..48`, monotonic ABA counter)
/// - `poller_parked: u1` (bit `48`, whether one idle worker is blocked in `IoPollerOps` / timer wait)
/// - `need_searching: u1` (bit `49`, Go's `sched.needspinning` race-closer)
#[repr(C, align(128))]
pub struct SchedulerParkState {
    raw: AtomicU64,
}

impl SchedulerParkState {
    /// Creates an initial park state with `0` searching workers and empty LIFO idle stack.
    pub fn new() -> Self {
        let init = ParkStateSnapshot {
            num_searching: 0,
            idle_head: IDLE_EMPTY,
            idle_aba: 0,
            poller_parked: false,
            need_searching: false,
        };
        Self {
            raw: AtomicU64::new(init.pack()),
        }
    }

    /// Loads the current unpacked snapshot.
    #[inline]
    pub fn load(&self, order: Ordering) -> ParkStateSnapshot {
        ParkStateSnapshot::unpack(self.raw.load(order))
    }

    /// Returns `true` if a worker is currently parked in `IoPollerOps::poll_blocking`
    /// or `timer_parker.park_timeout`.
    #[inline]
    pub fn is_poller_parked(&self) -> bool {
        (self.raw.load(Ordering::SeqCst) & BIT_POLLER_PARKED) != 0
    }

    /// Attempts to transition a non-searching worker into searching mode if
    /// `num_searching < max_searching`. Clears `need_searching` on success.
    #[inline]
    pub fn try_start_searching(&self, max_searching: u16) -> bool {
        let mut cur = self.raw.load(Ordering::Acquire);
        loop {
            let mut s = ParkStateSnapshot::unpack(cur);
            if s.num_searching >= max_searching {
                return false;
            }
            s.num_searching += 1;
            s.need_searching = false;
            match self
                .raw
                .compare_exchange_weak(cur, s.pack(), Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Transitions a searching worker out of searching mode (`num_searching -= 1`).
    ///
    /// Uses `SeqCst` to pair with `maybe_wake_worker`'s `SeqCst` fence/load in the
    /// Delicate Dance. Returns `true` iff this worker was the LAST searching worker
    /// (`num_searching: 1 -> 0`).
    #[inline]
    pub fn stop_searching(&self) -> bool {
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let mut s = ParkStateSnapshot::unpack(cur);
            debug_assert!(s.num_searching >= 1, "stop_searching underflow");
            let was_last = s.num_searching == 1;
            s.num_searching -= 1;
            match self
                .raw
                .compare_exchange_weak(cur, s.pack(), Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return was_last,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Atomically pushes `slot` onto the LIFO `idle_head` stack (unless `need_searching`
    /// is set, in which case it consumes `need_searching` and transitions straight
    /// into searching mode with zero parking!).
    ///
    /// Uses `SeqCst` CAS to pair with `maybe_wake_worker`'s `SeqCst` fence.
    #[inline]
    pub fn push_idle(&self, slot: usize, parkers: &[OSWorkerParker]) -> PushIdleOutcome {
        #[allow(clippy::cast_possible_truncation)]
        let slot_u16 = slot as u16;
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let mut s = ParkStateSnapshot::unpack(cur);
            if s.need_searching {
                s.need_searching = false;
                s.num_searching += 1;
                match self.raw.compare_exchange_weak(
                    cur,
                    s.pack(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return PushIdleOutcome::BecameSearching,
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            // Store `next_idle` BEFORE publishing `slot_u16` as `idle_head` (`SeqCst` CAS).
            parkers[slot]
                .next_idle
                .store(s.idle_head, Ordering::Release);
            s.idle_head = slot_u16;
            s.idle_aba = s.idle_aba.wrapping_add(1);
            match self
                .raw
                .compare_exchange_weak(cur, s.pack(), Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => {
                    // Explicit SeqCst fence pairs with `maybe_wake_worker` / `wake_all_idle`
                    // (ensures Dekker ordering under both hardware and `loom`).
                    fence(Ordering::SeqCst);
                    return PushIdleOutcome::PushedIdle;
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Attempts to claim `poller_parked = 1` (caller must already hold `poller_lock`).
    /// If `need_searching` is set, consumes it and becomes searching instead.
    #[inline]
    pub fn set_poller_parked(&self) -> SetPollerParkedOutcome {
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let mut s = ParkStateSnapshot::unpack(cur);
            if s.need_searching {
                s.need_searching = false;
                s.num_searching += 1;
                match self.raw.compare_exchange_weak(
                    cur,
                    s.pack(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return SetPollerParkedOutcome::BecameSearching,
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            s.poller_parked = true;
            match self
                .raw
                .compare_exchange_weak(cur, s.pack(), Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => {
                    // Explicit SeqCst fence pairs with `maybe_wake_worker` / `wake_all_idle`.
                    fence(Ordering::SeqCst);
                    return SetPollerParkedOutcome::Set;
                }
                Err(actual) => cur = actual,
            }
        }
    }

    /// Clears `poller_parked = 0` after returning from `IoPollerOps::poll_blocking`
    /// or `timer_parker.park_timeout`.
    #[inline]
    pub fn clear_poller_parked(&self) {
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let mut s = ParkStateSnapshot::unpack(cur);
            if !s.poller_parked {
                return;
            }
            s.poller_parked = false;
            match self
                .raw
                .compare_exchange_weak(cur, s.pack(), Ordering::SeqCst, Ordering::SeqCst)
            {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Submission fast path invoked AFTER work has been published (`Release`).
    ///
    /// - Emits a `SeqCst` fence pairing with `stop_searching` / `push_idle`.
    /// - If `num_searching > 0`, returns immediately (**0 locks, 0 syscalls**).
    /// - If an idle `OSWorker` is on `idle_head`, pops it LIFO, increments
    ///   `num_searching: 0 -> 1`, and unparks ONLY that single `OSWorker`.
    /// - Else if `poller_parked`, kicks the polling/timer worker via `wake_poller()`.
    /// - Else sets `need_searching = true` so any worker about to enter idle
    ///   immediately flips into searching mode without parking.
    #[inline]
    pub fn maybe_wake_worker(&self, parkers: &[OSWorkerParker], wake_poller: impl FnOnce()) {
        // SeqCst fence: pairs with parking worker's `stop_searching`/`push_idle` SeqCst CAS
        // followed by queue recheck (full Dekker barrier on ARM64).
        fence(Ordering::SeqCst);
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let s = ParkStateSnapshot::unpack(cur);
            if s.num_searching > 0 {
                return;
            }
            if s.idle_head != IDLE_EMPTY {
                let w = s.idle_head as usize;
                // Acquire pairs with `push_idle`'s Release store of `next_idle`.
                let next = parkers[w].next_idle.load(Ordering::Acquire);
                let mut new_s = s;
                new_s.idle_head = next;
                new_s.idle_aba = s.idle_aba.wrapping_add(1);
                new_s.num_searching = 1;
                new_s.need_searching = false;
                match self.raw.compare_exchange_weak(
                    cur,
                    new_s.pack(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => {
                        parkers[w].unpark_searching();
                        return;
                    }
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            if s.poller_parked {
                wake_poller();
                return;
            }
            if s.need_searching {
                return;
            }
            let mut new_s = s;
            new_s.need_searching = true;
            match self.raw.compare_exchange_weak(
                cur,
                new_s.pack(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Post-`push_idle` recovery when a worker observes queued work AFTER pushing
    /// itself onto `idle_head`:
    /// - If `slot` is still at the top of `idle_head`, pops ITSELF (avoiding a
    ///   self-park/unpark) and returns `true` (caller now owns a searching token).
    /// - Else if another worker `w` is at `idle_head` and `num_searching == 0`,
    ///   pops and wakes `w` (`num_searching: 0 -> 1`) and returns `false` (caller
    ///   must still call `parkers[slot].park()` to preserve the no-cycle invariant).
    /// - Else returns `false` (someone else is already searching or already popped `slot`).
    #[inline]
    pub fn try_pop_self_or_wake_top(&self, slot: usize, parkers: &[OSWorkerParker]) -> bool {
        #[allow(clippy::cast_possible_truncation)]
        let slot_u16 = slot as u16;
        let mut cur = self.raw.load(Ordering::SeqCst);
        loop {
            let s = ParkStateSnapshot::unpack(cur);
            if s.idle_head == slot_u16 {
                let next = parkers[slot].next_idle.load(Ordering::Acquire);
                let mut new_s = s;
                new_s.idle_head = next;
                new_s.idle_aba = s.idle_aba.wrapping_add(1);
                new_s.num_searching += 1;
                new_s.need_searching = false;
                match self.raw.compare_exchange_weak(
                    cur,
                    new_s.pack(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => return true,
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            if s.num_searching == 0 && s.idle_head != IDLE_EMPTY {
                let w = s.idle_head as usize;
                let next = parkers[w].next_idle.load(Ordering::Acquire);
                let mut new_s = s;
                new_s.idle_head = next;
                new_s.idle_aba = s.idle_aba.wrapping_add(1);
                new_s.num_searching = 1;
                new_s.need_searching = false;
                match self.raw.compare_exchange_weak(
                    cur,
                    new_s.pack(),
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                ) {
                    Ok(_) => {
                        parkers[w].unpark_searching();
                        return false;
                    }
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            return false;
        }
    }

    /// Unparks every `OSWorker` that is idle at this moment, once, with
    /// `unpark_plain()` (no `num_searching` token), and invokes `wake_poller()`.
    /// Used on `root_done` / `shutdown` teardown.
    ///
    /// The whole idle stack is detached in one CAS. Popping workers until the stack
    /// is empty may never end: a background worker that finds nothing to do (before
    /// `shutdown` is set) pushes itself again, and on an idle machine it does so as
    /// fast as it is popped. A worker that pushes itself after the CAS needs no wakeup,
    /// because its recheck after `push_idle` sees what the caller stored before.
    pub fn wake_all_idle(&self, parkers: &[OSWorkerParker], wake_poller: impl FnOnce()) {
        // Explicit SeqCst fence pairs with `push_idle` / `set_poller_parked` so
        // `done = true; wake_all_idle()` never races past a concurrently parking worker
        // (full Dekker barrier under hardware and `loom`).
        fence(Ordering::SeqCst);
        let mut cur = self.raw.load(Ordering::SeqCst);
        let mut idle = loop {
            let s = ParkStateSnapshot::unpack(cur);
            if s.idle_head == IDLE_EMPTY {
                break IDLE_EMPTY;
            }
            let mut new_s = s;
            new_s.idle_head = IDLE_EMPTY;
            new_s.idle_aba = s.idle_aba.wrapping_add(1);
            match self.raw.compare_exchange_weak(
                cur,
                new_s.pack(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => break s.idle_head,
                Err(actual) => cur = actual,
            }
        };
        while idle != IDLE_EMPTY {
            let parker = &parkers[idle as usize];
            // Read the link first: once unparked, the worker may push itself again and
            // overwrite it. Until then nobody else can, because it is on no stack.
            idle = parker.next_idle.load(Ordering::Acquire);
            parker.unpark_plain();
        }
        wake_poller();
    }
}

impl Default for SchedulerParkState {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// OSWorkerParker (128-Byte Cache-Line-Aligned Per-Worker LIFO Parker)
// ============================================================================

const PARKER_EMPTY: u32 = 0;
const PARKER_NOTIFIED_SEARCHING: u32 = 1;
const PARKER_PARKED: u32 = 2;
const PARKER_NOTIFIED_PLAIN: u32 = 3;

/// Per-`OSWorker` 128-byte-aligned LIFO parking primitive.
///
/// Guarantees a parked worker NEVER returns from [`Self::park`] on spurious OS
/// wakeups — it only returns after an explicit `unpark_searching()` or
/// `unpark_plain()` (which only happens after popping this slot from `idle_head`).
#[repr(C, align(128))]
pub struct OSWorkerParker {
    /// Intrusive LIFO link for `SchedulerParkState::idle_head` (`IDLE_EMPTY` = tail).
    pub next_idle: AtomicU16,
    /// Atomic parker state (`EMPTY | NOTIFIED_SEARCHING | PARKED | NOTIFIED_PLAIN`).
    state: AtomicU32,
    #[cfg(any(not(target_os = "linux"), baml_loom))]
    lock: Mutex<()>,
    #[cfg(any(not(target_os = "linux"), baml_loom))]
    cv: Condvar,
}

impl OSWorkerParker {
    pub fn new() -> Self {
        Self {
            next_idle: AtomicU16::new(IDLE_EMPTY),
            state: AtomicU32::new(PARKER_EMPTY),
            #[cfg(any(not(target_os = "linux"), baml_loom))]
            lock: Mutex::new(()),
            #[cfg(any(not(target_os = "linux"), baml_loom))]
            cv: Condvar::new(),
        }
    }

    /// Unparks this worker and transfers a `num_searching` token to it.
    #[inline]
    pub fn unpark_searching(&self) {
        self.unpark_with(PARKER_NOTIFIED_SEARCHING);
    }

    /// Unparks this worker WITHOUT transferring a `num_searching` token (e.g. shutdown).
    #[inline]
    pub fn unpark_plain(&self) {
        self.unpark_with(PARKER_NOTIFIED_PLAIN);
    }

    #[inline]
    fn unpark_with(&self, token: u32) {
        #[cfg(all(target_os = "linux", not(baml_loom)))]
        {
            // SeqCst swap pairs with park()'s EMPTY -> PARKED CAS and FUTEX_WAIT check.
            let prev = self.state.swap(token, Ordering::SeqCst);
            if prev == PARKER_PARKED {
                // SAFETY: Valid futex word address, wake 1 private waiter.
                unsafe {
                    libc::syscall(
                        libc::SYS_futex,
                        (&raw const self.state).cast::<u32>(),
                        libc::FUTEX_WAKE | libc::FUTEX_PRIVATE_FLAG,
                        1i32,
                    );
                }
            }
        }
        #[cfg(any(not(target_os = "linux"), baml_loom))]
        {
            // SeqCst swap pairs with park()'s EMPTY -> PARKED transition.
            let prev = self.state.swap(token, Ordering::SeqCst);
            if prev == PARKER_PARKED {
                let _g = self.lock.lock().unwrap();
                self.cv.notify_one();
            }
        }
    }

    /// Parks indefinitely until woken by `unpark_searching()` (returns `true`) or
    /// `unpark_plain()` (returns `false`). Immune to spurious OS wakeups.
    pub fn park(&self) -> bool {
        // Fast path: consume an already-delivered notification with zero syscalls/locks.
        if let Some(is_searching) = self.try_consume_notification() {
            return is_searching;
        }

        #[cfg(all(target_os = "linux", not(baml_loom)))]
        {
            loop {
                if let Some(is_searching) = self.try_consume_notification() {
                    return is_searching;
                }
                if self
                    .state
                    .compare_exchange(
                        PARKER_EMPTY,
                        PARKER_PARKED,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    while self.state.load(Ordering::Acquire) == PARKER_PARKED {
                        // SAFETY: Valid futex word address, wait while state == PARKER_PARKED.
                        unsafe {
                            libc::syscall(
                                libc::SYS_futex,
                                (&raw const self.state).cast::<u32>(),
                                libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG,
                                PARKER_PARKED,
                                ptr::null::<libc::timespec>(),
                            );
                        }
                    }
                }
            }
        }

        #[cfg(any(not(target_os = "linux"), baml_loom))]
        {
            let mut guard = self.lock.lock().unwrap();
            loop {
                if let Some(is_searching) = self.try_consume_notification() {
                    return is_searching;
                }
                if self
                    .state
                    .compare_exchange(
                        PARKER_EMPTY,
                        PARKER_PARKED,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    )
                    .is_ok()
                {
                    while self.state.load(Ordering::Acquire) == PARKER_PARKED {
                        guard = self.cv.wait(guard).unwrap();
                    }
                }
            }
        }
    }

    /// Parks for at most `timeout` (used ONLY by the single pure-compute timer
    /// sleeper when no `IoPollerOps` plugin is registered; NEVER used for workers
    /// in `idle_head`).
    pub fn park_timeout(&self, timeout: Duration) {
        if self.try_consume_notification().is_some() {
            return;
        }
        #[cfg(baml_loom)]
        {
            let _ = timeout;
            let _ = self.park();
        }
        #[cfg(all(target_os = "linux", not(baml_loom)))]
        {
            if self
                .state
                .compare_exchange(
                    PARKER_EMPTY,
                    PARKER_PARKED,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                let ts = libc::timespec {
                    tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
                    tv_nsec: libc::c_long::from(timeout.subsec_nanos()),
                };
                // SAFETY: Valid futex word address and relative timeout `timespec`.
                unsafe {
                    libc::syscall(
                        libc::SYS_futex,
                        (&raw const self.state).cast::<u32>(),
                        libc::FUTEX_WAIT | libc::FUTEX_PRIVATE_FLAG,
                        PARKER_PARKED,
                        &raw const ts,
                    );
                }
                self.state.store(PARKER_EMPTY, Ordering::Release);
            } else {
                let _ = self.try_consume_notification();
            }
        }
        #[cfg(all(not(target_os = "linux"), not(baml_loom)))]
        {
            let guard = self.lock.lock().unwrap();
            if self.try_consume_notification().is_some() {
                return;
            }
            if self
                .state
                .compare_exchange(
                    PARKER_EMPTY,
                    PARKER_PARKED,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                )
                .is_ok()
            {
                let (_g, _) = self.cv.wait_timeout(guard, timeout).unwrap();
                self.state.store(PARKER_EMPTY, Ordering::Release);
            } else {
                let _ = self.try_consume_notification();
            }
        }
    }

    #[inline]
    fn try_consume_notification(&self) -> Option<bool> {
        let cur = self.state.load(Ordering::Acquire);
        if cur == PARKER_NOTIFIED_SEARCHING
            && self
                .state
                .compare_exchange(
                    PARKER_NOTIFIED_SEARCHING,
                    PARKER_EMPTY,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            return Some(true);
        }
        if cur == PARKER_NOTIFIED_PLAIN
            && self
                .state
                .compare_exchange(
                    PARKER_NOTIFIED_PLAIN,
                    PARKER_EMPTY,
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_ok()
        {
            return Some(false);
        }
        None
    }
}

impl Default for OSWorkerParker {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Wait-Free-Consumer Treiber Batch Stack Global Run Queue (FIFO Reversal)
// ============================================================================

struct ConsumerInbox {
    /// Already-reversed FIFO local inbox drained from `head` (pop from `front`).
    front: *mut u8,
    back: *mut u8,
}

/// Multi-producer / wait-free-consumer intrusive global run queue over [`RunItem`]
/// (`BexTask` + `NativeFutureTask`), using the embedded `sched_next` field in each
/// runnable item (zero heap allocation, zero sentinel stub, zero consumer spinning!).
///
/// Producers push onto the lock-free Treiber stack `head`; the consumer detaches the
/// entire stack in ONE wait-free `head.swap(null, AcqRel)` and reverses it locally
/// into `inbox` for strict FIFO ordering without ever spinning under `consumer_lock`.
pub struct VyukovMpscQueue {
    /// Lock-free Treiber stack head (most-recently-pushed item).
    head: StdAtomicPtr<u8>,
    /// Consumer-only reversed FIFO inbox (protected by `consumer_lock`).
    inbox: UnsafeCell<ConsumerInbox>,
    /// Consumer-only lock serializing `inbox` pops (NEVER spins on producers!).
    consumer_lock: SpinLock,
    /// Approximate queued item count (incremented BEFORE push and decremented AFTER pop
    /// so `has_items(SeqCst)` never misses an in-flight push in the Delicate Dance).
    approx_len: StdAtomicUsize,
}

// SAFETY: Producers synchronize via `head` CAS (`AcqRel`); consumer detaches batches
// atomically via `head.swap(null, AcqRel)` and serializes `inbox` via `consumer_lock`.
unsafe impl Send for VyukovMpscQueue {}
// SAFETY: Concurrent pushes are lock-free; pops are serialized by `consumer_lock`.
unsafe impl Sync for VyukovMpscQueue {}

impl VyukovMpscQueue {
    pub fn new() -> Self {
        Self {
            head: StdAtomicPtr::new(ptr::null_mut()),
            inbox: UnsafeCell::new(ConsumerInbox {
                front: ptr::null_mut(),
                back: ptr::null_mut(),
            }),
            consumer_lock: SpinLock::new(),
            approx_len: StdAtomicUsize::new(0),
        }
    }

    #[inline]
    unsafe fn next_field<'a>(raw: *mut u8) -> &'a StdAtomicPtr<u8> {
        if (raw as usize & RUN_ITEM_TAG_NATIVE_FUTURE) != 0 {
            let nf = raw
                .map_addr(|a| a & !RUN_ITEM_TAG_NATIVE_FUTURE)
                .cast::<NativeFutureTask>();
            // SAFETY: Tagged `RunItem` points to a live `NativeFutureTask`.
            unsafe { &(*nf).sched_next }
        } else {
            let task = raw.cast::<BexTask>();
            // SAFETY: Untagged `RunItem` points to a non-moving `BexTask`.
            unsafe { &(*task).sched_next }
        }
    }

    /// Lock-free $O(1)$ intrusive push (zero locks, zero heap allocation).
    #[inline]
    pub fn push(&self, item: RunItem) {
        // Increment `approx_len` BEFORE publishing to `head` so Delicate Dance `SeqCst`
        // emptiness checks never observe `0` while a push is in progress.
        self.approx_len.fetch_add(1, StdOrdering::Release);
        let raw = item.into_raw();
        // SAFETY: Caller transferred exclusive runnable ownership of `item`.
        unsafe { self.push_chain(raw, raw) };
    }

    /// Lock-free batch push preserving exact slice FIFO order with a single CAS loop.
    #[inline]
    pub fn push_batch(&self, items: &[RunItem]) {
        if items.is_empty() {
            return;
        }
        self.approx_len.fetch_add(items.len(), StdOrdering::Release);
        // Build local LIFO chain `items[n-1] -> ... -> items[1] -> items[0]` so that
        // after consumer reversal, `items[0]` is popped FIRST (exact FIFO!).
        let tail = items[0].into_raw();
        let mut head = tail;
        for &item in &items[1..] {
            let raw = item.into_raw();
            // SAFETY: Exclusively owned runnable item in this batch.
            unsafe { Self::next_field(raw).store(head, StdOrdering::Relaxed) };
            head = raw;
        }
        // SAFETY: `head..=tail` is a valid exclusively-owned intrusive chain.
        unsafe { self.push_chain(head, tail) };
    }

    #[inline]
    unsafe fn push_chain(&self, chain_head: *mut u8, chain_tail: *mut u8) {
        // SAFETY: `chain_tail` is an exclusively owned `RunItem`.
        let tail_next = unsafe { Self::next_field(chain_tail) };
        let mut cur = self.head.load(StdOrdering::Relaxed);
        loop {
            tail_next.store(cur, StdOrdering::Relaxed);
            match self.head.compare_exchange_weak(
                cur,
                chain_head,
                StdOrdering::AcqRel,
                StdOrdering::Relaxed,
            ) {
                Ok(_) => return,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Returns `true` if `approx_len > 0` (checked with `order`, e.g. `SeqCst` in Delicate Dance).
    #[inline]
    pub fn has_items(&self, order: StdOrdering) -> bool {
        self.approx_len.load(order) > 0
    }

    /// Approximate queued count (for batch sizing).
    #[inline]
    pub fn approx_len(&self) -> usize {
        self.approx_len.load(StdOrdering::Acquire)
    }

    /// Pops one [`RunItem`] from the global queue (consumer-serialized, wait-free batch drain).
    #[inline]
    pub fn pop_one(&self) -> Option<RunItem> {
        if self.approx_len.load(StdOrdering::Acquire) == 0 {
            return None;
        }
        let _guard = self.consumer_lock.lock();
        // SAFETY: Holding `consumer_lock`.
        let res = unsafe { self.pop_one_locked() };
        if res.is_some() {
            self.approx_len.fetch_sub(1, StdOrdering::Release);
        }
        res
    }

    /// Pops one [`RunItem`] and opportunistically pulls up to `max_extra` more items
    /// into `on_extra` under one consumer-lock acquisition.
    pub fn pop_batch(
        &self,
        max_extra: usize,
        mut on_extra: impl FnMut(RunItem) -> bool,
    ) -> Option<RunItem> {
        if self.approx_len.load(StdOrdering::Acquire) == 0 {
            return None;
        }
        let _guard = self.consumer_lock.lock();
        // SAFETY: Holding `consumer_lock`.
        let first = unsafe { self.pop_one_locked() }?;
        let mut popped = 1usize;
        for _ in 0..max_extra {
            // SAFETY: Holding `consumer_lock`.
            let Some(item) = (unsafe { self.pop_one_locked() }) else {
                break;
            };
            popped += 1;
            if !on_extra(item) {
                break;
            }
        }
        self.approx_len.fetch_sub(popped, StdOrdering::Release);
        Some(first)
    }

    unsafe fn refill_inbox_locked(&self) {
        let mut stack = self.head.swap(ptr::null_mut(), StdOrdering::AcqRel);
        if stack.is_null() {
            return;
        }
        // Reverse detached LIFO stack into FIFO chain `(rev_head ..= rev_tail)`.
        let mut rev_head: *mut u8 = ptr::null_mut();
        let rev_tail = stack;
        while !stack.is_null() {
            // SAFETY: Exclusively detached chain of valid `RunItem`s.
            let nf = unsafe { Self::next_field(stack) };
            let next = nf.load(StdOrdering::Relaxed);
            nf.store(rev_head, StdOrdering::Relaxed);
            rev_head = stack;
            stack = next;
        }
        // SAFETY: Holding `consumer_lock`.
        let inbox = unsafe { &mut *self.inbox.get() };
        if inbox.front.is_null() {
            inbox.front = rev_head;
            inbox.back = rev_tail;
        } else {
            // SAFETY: `inbox.back` is a valid tail node in `inbox`.
            unsafe { Self::next_field(inbox.back).store(rev_head, StdOrdering::Relaxed) };
            inbox.back = rev_tail;
        }
    }

    unsafe fn pop_one_locked(&self) -> Option<RunItem> {
        // SAFETY: Exclusive consumer access under `consumer_lock`.
        let inbox = unsafe { &mut *self.inbox.get() };
        if inbox.front.is_null() {
            // SAFETY: Holding `consumer_lock`.
            unsafe { self.refill_inbox_locked() };
        }
        let node = inbox.front;
        if node.is_null() {
            return None;
        }
        // SAFETY: `node` is a valid queued `RunItem`.
        let next = unsafe { Self::next_field(node).load(StdOrdering::Relaxed) };
        inbox.front = next;
        if next.is_null() {
            inbox.back = ptr::null_mut();
        }
        // SAFETY: Clear `sched_next` before returning runnable ownership.
        unsafe { Self::next_field(node).store(ptr::null_mut(), StdOrdering::Relaxed) };
        RunItem::from_raw(node)
    }
}

impl Default for VyukovMpscQueue {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Indexed Cancellable 4-Ary Min-Heap Timer Queue (Per-OSWorker & External)
// ============================================================================

/// Sentinel `worker_slot` identifying the scheduler's `external_timers` heap.
pub const TIMER_SLOT_EXTERNAL: u8 = 0xFF;

const HEAP_IDX_NONE: u32 = u32::MAX;

/// Compact 64-bit generation-checked handle identifying an armed timer inside a
/// worker's (or `external_timers`'s) indexed 4-ary [`TimerHeap`].
///
/// Layout: `[gen: 32 (non-zero) | slab_idx: 24 | worker_slot: 8]`.
/// `TimerHandle::NONE (0)` represents no armed timer.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerHandle(pub u64);

impl TimerHandle {
    pub const NONE: Self = Self(0);

    #[inline]
    pub const fn pack(worker_slot: u8, slab_idx: u32, generation: u32) -> Self {
        debug_assert!(generation != 0);
        Self(
            ((generation as u64) << 32)
                | (((slab_idx & 0x00FF_FFFF) as u64) << 8)
                | (worker_slot as u64),
        )
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub const fn unpack(self) -> (u8, u32, u32) {
        let worker_slot = (self.0 & 0xFF) as u8;
        let slab_idx = ((self.0 >> 8) & 0x00FF_FFFF) as u32;
        let generation = (self.0 >> 32) as u32;
        (worker_slot, slab_idx, generation)
    }

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

/// Target woken when a timer expires.
#[derive(Clone, Copy)]
pub enum TimerTarget {
    BexTask {
        task: *mut BexTask,
        task_gen: u32,
    },
    NativeCallback {
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    },
}

// SAFETY: `BexTask` pointers are non-moving slab entries; native timer callbacks
// (`BexHyperTimer`) are required by contract to be `Send`.
unsafe impl Send for TimerTarget {}

#[derive(Clone, Copy)]
pub struct TimerEntry {
    pub deadline_ns: u64,
    pub seq: u64,
    pub target: TimerTarget,
}

impl TimerEntry {
    #[inline]
    fn is_earlier_than(&self, other: &Self) -> bool {
        (self.deadline_ns, self.seq) < (other.deadline_ns, other.seq)
    }
}

struct TimerSlot {
    heap_idx: u32,
    generation: u32,
}

struct HeapNode {
    entry: TimerEntry,
    slab_idx: u32,
}

/// Indexed cache-friendly 4-ary min-heap (`log_4(N)` depth = half the tree height of a
/// binary heap) supporting `O(log_4 N)` push, pop, AND generation-checked cancellation!
pub struct TimerHeap {
    entries: Vec<HeapNode>,
    slots: Vec<TimerSlot>,
    free_slots: Vec<u32>,
}

impl TimerHeap {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            slots: Vec::new(),
            free_slots: Vec::new(),
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn peek_deadline(&self) -> u64 {
        self.entries
            .first()
            .map_or(u64::MAX, |n| n.entry.deadline_ns)
    }

    /// Inserts `entry` in `O(log_4 N)`, returning `(slab_idx, gen)` for `O(log_4 N)` cancellation.
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub fn push(&mut self, entry: TimerEntry) -> (u32, u32) {
        let heap_idx = self.entries.len();
        let (slab_idx, generation) = if let Some(idx) = self.free_slots.pop() {
            let slot = &mut self.slots[idx as usize];
            slot.heap_idx = heap_idx as u32;
            (idx, slot.generation)
        } else {
            let idx = self.slots.len() as u32;
            self.slots.push(TimerSlot {
                heap_idx: heap_idx as u32,
                generation: 1,
            });
            (idx, 1)
        };
        self.entries.push(HeapNode { entry, slab_idx });
        self.sift_up(heap_idx);
        (slab_idx, generation)
    }

    /// Pops the earliest timer in `O(log_4 N)`.
    #[inline]
    pub fn pop(&mut self) -> Option<TimerEntry> {
        self.remove_at(0)
    }

    /// Cancels an armed timer by `(slab_idx, expected_gen)` in `O(log_4 N)`.
    /// Returns `Some(entry)` iff the timer was still armed and removed BEFORE firing.
    #[inline]
    pub fn cancel(&mut self, slab_idx: u32, expected_gen: u32) -> Option<TimerEntry> {
        let slot = self.slots.get(slab_idx as usize)?;
        if slot.generation != expected_gen || slot.heap_idx == HEAP_IDX_NONE {
            return None;
        }
        let heap_idx = slot.heap_idx as usize;
        self.remove_at(heap_idx)
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn remove_at(&mut self, idx: usize) -> Option<TimerEntry> {
        if idx >= self.entries.len() {
            return None;
        }
        let removed = self.entries.swap_remove(idx);
        // Invalidate removed slot and recycle with bumped non-zero generation.
        let slot = &mut self.slots[removed.slab_idx as usize];
        slot.heap_idx = HEAP_IDX_NONE;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free_slots.push(removed.slab_idx);

        if idx < self.entries.len() {
            let moved_slab = self.entries[idx].slab_idx as usize;
            self.slots[moved_slab].heap_idx = idx as u32;
            let new_idx = self.sift_up(idx);
            if new_idx == idx {
                self.sift_down(idx);
            }
        }
        Some(removed.entry)
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn sift_up(&mut self, mut idx: usize) -> usize {
        while idx > 0 {
            let parent = (idx - 1) >> 2;
            if self.entries[idx]
                .entry
                .is_earlier_than(&self.entries[parent].entry)
            {
                self.entries.swap(idx, parent);
                let idx_slab = self.entries[idx].slab_idx as usize;
                let par_slab = self.entries[parent].slab_idx as usize;
                self.slots[idx_slab].heap_idx = idx as u32;
                self.slots[par_slab].heap_idx = parent as u32;
                idx = parent;
            } else {
                break;
            }
        }
        idx
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    fn sift_down(&mut self, mut idx: usize) {
        let len = self.entries.len();
        loop {
            let first_child = (idx << 2) + 1;
            if first_child >= len {
                break;
            }
            let last_child = (first_child + 4).min(len);
            let mut smallest = first_child;
            for c in (first_child + 1)..last_child {
                if self.entries[c]
                    .entry
                    .is_earlier_than(&self.entries[smallest].entry)
                {
                    smallest = c;
                }
            }
            if self.entries[smallest]
                .entry
                .is_earlier_than(&self.entries[idx].entry)
            {
                self.entries.swap(idx, smallest);
                let idx_slab = self.entries[idx].slab_idx as usize;
                let sm_slab = self.entries[smallest].slab_idx as usize;
                self.slots[idx_slab].heap_idx = idx as u32;
                self.slots[sm_slab].heap_idx = smallest as u32;
                idx = smallest;
            } else {
                break;
            }
        }
    }

    /// Pops all entries with `deadline_ns <= now_ns` into `out` and returns the
    /// new earliest deadline (`u64::MAX` if empty).
    #[inline]
    pub fn drain_expired(&mut self, now_ns: u64, out: &mut Vec<TimerTarget>) -> u64 {
        while let Some(top) = self.entries.first() {
            if top.entry.deadline_ns <= now_ns {
                if let Some(e) = self.pop() {
                    out.push(e.target);
                }
            } else {
                break;
            }
        }
        self.peek_deadline()
    }
}

impl Default for TimerHeap {
    fn default() -> Self {
        Self::new()
    }
}
