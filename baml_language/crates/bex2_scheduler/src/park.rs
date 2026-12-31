//! How workers go idle and are woken ([`SchedulerParkState`], [`OSWorkerParker`]), and the
//! global run queue ([`GlobalQueue`]).
//!
//! Uses `crate::sync_primitives`, so that the `loom` models run this exact code.

use std::{collections::VecDeque, ptr, time::Duration};

use crate::{
    sync_primitives::{
        AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Condvar, Mutex,
        Ordering, StdMutex, fence,
    },
    task::RunItem,
};

/// `idle_head` / `next_idle` value of an empty idle stack.
pub const IDLE_EMPTY: u16 = 0xFFFF;

const SHIFT_IDLE_HEAD: u32 = 16;
const SHIFT_IDLE_ABA: u32 = 32;
const BIT_POLLER_PARKED: u64 = 1 << 48;

/// The unpacked state word of [`SchedulerParkState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParkStateSnapshot {
    /// Workers looking for work. While there are any, new work wakes nobody: the last
    /// one to stop searching checks for work again.
    pub num_searching: u16,
    /// Top of the stack of idle workers, linked through `OSWorkerParker::next_idle`.
    pub idle_head: u16,
    /// Changes with every push and pop, so that a stale `idle_head` is noticed.
    pub idle_aba: u16,
    /// Whether an idle worker is in [`ParkHost::poll`].
    pub poller_parked: bool,
}

impl ParkStateSnapshot {
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    const fn unpack(raw: u64) -> Self {
        Self {
            num_searching: raw as u16,
            idle_head: (raw >> SHIFT_IDLE_HEAD) as u16,
            idle_aba: (raw >> SHIFT_IDLE_ABA) as u16,
            poller_parked: (raw & BIT_POLLER_PARKED) != 0,
        }
    }

    #[inline]
    const fn pack(self) -> u64 {
        (self.num_searching as u64)
            | ((self.idle_head as u64) << SHIFT_IDLE_HEAD)
            | ((self.idle_aba as u64) << SHIFT_IDLE_ABA)
            | if self.poller_parked {
                BIT_POLLER_PARKED
            } else {
                0
            }
    }
}

/// Which workers are searching for work, idle, or in the poller.
///
/// No wakeup is lost, because both sides publish before they look: whoever adds work
/// publishes it, fences, and reads this state; a worker that goes idle publishes that
/// here, fences, and checks for work again.
#[repr(C, align(128))]
pub struct SchedulerParkState {
    raw: AtomicU64,
    /// Held by the one thread that polls for I/O or sleeps until the next timer.
    poller_claimed: AtomicBool,
    parkers: Box<[OSWorkerParker]>,
}

/// What [`SchedulerParkState::park`] needs to know about the rest of the scheduler.
///
/// All checks must see what was published before a `SeqCst` fence that precedes them.
pub trait ParkHost {
    /// Whether the worker has to leave its loop.
    fn is_stopping(&self) -> bool;
    /// Whether a task is queued anywhere.
    fn has_work(&self) -> bool;
    /// Whether an idle worker always waits for I/O.
    fn has_io_poller(&self) -> bool;
    /// Whether timers are armed or tasks wait for I/O.
    fn needs_poller(&self) -> bool;
    /// Blocks until the next timer is due, I/O is ready, or [`Self::kick_poller`].
    fn poll(&self);
    /// Ends the current [`Self::poll`], or the next one if none is running.
    fn kick_poller(&self);
}

impl SchedulerParkState {
    pub fn new(workers: usize) -> Self {
        let state = ParkStateSnapshot {
            num_searching: 0,
            idle_head: IDLE_EMPTY,
            idle_aba: 0,
            poller_parked: false,
        };
        Self {
            raw: AtomicU64::new(state.pack()),
            poller_claimed: AtomicBool::new(false),
            parkers: (0..workers).map(|_| OSWorkerParker::new()).collect(),
        }
    }

    #[inline]
    pub fn load(&self, order: Ordering) -> ParkStateSnapshot {
        ParkStateSnapshot::unpack(self.raw.load(order))
    }

    /// Applies `change` atomically, unless it returns `None`.
    #[inline]
    fn update<R>(&self, mut change: impl FnMut(&mut ParkStateSnapshot) -> Option<R>) -> Option<R> {
        let mut raw = self.raw.load(Ordering::SeqCst);
        loop {
            let mut state = ParkStateSnapshot::unpack(raw);
            let result = change(&mut state)?;
            match self.raw.compare_exchange_weak(
                raw,
                state.pack(),
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(result),
                Err(actual) => raw = actual,
            }
        }
    }

    /// Takes the top worker off the idle stack in `state`. It then counts as searching.
    #[inline]
    fn pop_idle(&self, state: &mut ParkStateSnapshot) -> Option<usize> {
        if state.idle_head == IDLE_EMPTY {
            return None;
        }
        let slot = usize::from(state.idle_head);
        // Pairs with the store in `push_idle`.
        state.idle_head = self.parkers[slot].next_idle.load(Ordering::Acquire);
        state.idle_aba = state.idle_aba.wrapping_add(1);
        state.num_searching += 1;
        Some(slot)
    }

    /// Lets a worker search if fewer than `max_searching` do.
    #[inline]
    pub fn try_start_searching(&self, max_searching: u16) -> bool {
        self.update(|s| (s.num_searching < max_searching).then(|| s.num_searching += 1))
            .is_some()
    }

    /// Ends a search. Returns whether it was the last one, in which case the caller must
    /// check for work again: whoever added some may have relied on this search.
    #[inline]
    pub fn stop_searching(&self) -> bool {
        self.update(|s| {
            debug_assert!(s.num_searching >= 1, "stop_searching underflow");
            s.num_searching -= 1;
            Some(s.num_searching == 0)
        }) == Some(true)
    }

    /// Ends the search of a worker that found something to do. If it was the last one
    /// and more is left to do, wakes another worker for that.
    #[inline]
    pub fn finish_search(&self, host: &impl ParkHost) {
        if self.stop_searching() {
            // Pairs with the fence in `maybe_wake_worker`.
            fence(Ordering::SeqCst);
            if self.needs_worker(host) {
                self.maybe_wake_worker(host);
            }
        }
    }

    /// Ends a search that found nothing, before [`Self::park`]. Returns `false` if there is
    /// something to do after all. The worker must then look again, still searching if it
    /// was, because whoever added work may have relied on that.
    #[inline]
    pub fn give_up_search(&self, host: &impl ParkHost, is_searching: &mut bool) -> bool {
        if host.is_stopping() || host.has_work() {
            return false;
        }
        if std::mem::take(is_searching) {
            // `park` checks for work again.
            self.stop_searching();
        }
        true
    }

    /// Whether there is something to do that no worker is taking care of.
    #[inline]
    fn needs_worker(&self, host: &impl ParkHost) -> bool {
        host.has_work() || (host.needs_poller() && !self.poller_claimed.load(Ordering::SeqCst))
    }

    /// Whether an idle worker belongs in the poller, and nobody is there.
    #[inline]
    fn lacks_poller(&self, host: &impl ParkHost) -> bool {
        (host.has_io_poller() || host.needs_poller()) && !self.poller_claimed.load(Ordering::SeqCst)
    }

    /// Sends an idle worker, if there is one, to a poller that lacks one. For threads that
    /// register an I/O poller, or that give up the poller claim and never park.
    pub fn staff_poller(&self, host: &impl ParkHost) {
        // Pairs with the fence in `push_idle`.
        fence(Ordering::SeqCst);
        if self.lacks_poller(host) {
            self.maybe_wake_worker(host);
        }
    }

    /// Parks worker `slot` until there may be something for it to do. It then counts as
    /// searching.
    ///
    /// Timers and I/O stay watched: whoever arms the earliest timer, gives up the poller
    /// claim, stops searching or goes idle checks that a worker is in the poller.
    pub fn park(&self, slot: usize, host: &impl ParkHost) {
        if self.lacks_poller(host) && self.try_claim_poller() {
            self.update(|s| {
                s.poller_parked = true;
                Some(())
            });
            // Pairs with the fences of everyone who may kick the poller.
            fence(Ordering::SeqCst);
            if !host.is_stopping() && !host.has_work() {
                host.poll();
            }
            self.update(|s| {
                s.poller_parked = false;
                s.num_searching += 1;
                Some(())
            });
            self.release_poller(host);
            return;
        }
        self.push_idle(slot);
        if host.is_stopping() {
            // `slot` may be anywhere in the idle stack, and has to leave it.
            self.wake_all_idle(host);
        } else if (host.has_work() || self.lacks_poller(host))
            && self.try_pop_self_or_wake_top(slot)
        {
            return;
        }
        self.wait_until_popped(slot);
    }

    /// Puts `slot` on the idle stack. It must then call [`Self::wait_until_popped`],
    /// unless it takes itself off again.
    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub fn push_idle(&self, slot: usize) {
        self.update(|s| {
            self.parkers[slot]
                .next_idle
                .store(s.idle_head, Ordering::Release);
            s.idle_head = slot as u16;
            s.idle_aba = s.idle_aba.wrapping_add(1);
            Some(())
        });
        // Pairs with the fences in `maybe_wake_worker` and `wake_all_idle`.
        fence(Ordering::SeqCst);
    }

    /// Sleeps until another thread has taken `slot` off the idle stack. Until then the
    /// worker must not go on, because it could push itself a second time.
    #[inline]
    pub fn wait_until_popped(&self, slot: usize) {
        self.parkers[slot].park(None);
    }

    /// For a worker that sees something to do after [`Self::push_idle`]. Returns `true`
    /// if it took itself off the stack. Otherwise it is not on top, so this wakes the
    /// worker that is, unless one is searching already.
    #[inline]
    fn try_pop_self_or_wake_top(&self, slot: usize) -> bool {
        let popped = self.update(|s| {
            if usize::from(s.idle_head) != slot && s.num_searching > 0 {
                return None;
            }
            self.pop_idle(s)
        });
        match popped {
            Some(top) if top == slot => true,
            Some(top) => {
                self.parkers[top].unpark();
                false
            }
            None => false,
        }
    }

    /// Claims the right to poll. Give it back with [`Self::release_poller`].
    #[inline]
    pub fn try_claim_poller(&self) -> bool {
        self.poller_claimed
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
    }

    /// Gives up the poller claim, and wakes a worker that may have gone idle because of
    /// it if timers or I/O are left to watch.
    pub fn release_poller(&self, host: &impl ParkHost) {
        self.poller_claimed.store(false, Ordering::SeqCst);
        // Pairs with the fence in `push_idle`.
        fence(Ordering::SeqCst);
        if host.needs_poller() {
            self.maybe_wake_worker(host);
        }
    }

    /// Makes sure that a worker sleeps no longer than until the timer that was just
    /// armed as the earliest one.
    pub fn wake_for_earlier_timer(&self, host: &impl ParkHost) {
        // Pairs with the fences in `park` and `push_idle`.
        fence(Ordering::SeqCst);
        if self.load(Ordering::SeqCst).poller_parked {
            host.kick_poller();
        } else {
            self.maybe_wake_worker(host);
        }
    }

    /// Call after publishing work. Wakes one idle worker, or else the one in the poller,
    /// unless a worker is already searching.
    #[inline]
    pub fn maybe_wake_worker(&self, host: &impl ParkHost) {
        // Pairs with the fences in `park`, `push_idle` and `finish_search`.
        fence(Ordering::SeqCst);
        let mut kick = false;
        let popped = self.update(|s| {
            kick = s.num_searching == 0 && s.poller_parked;
            if s.num_searching > 0 {
                return None;
            }
            self.pop_idle(s)
        });
        if let Some(slot) = popped {
            self.parkers[slot].unpark();
        } else if kick {
            host.kick_poller();
        }
    }

    /// Wakes every worker that is idle or in the poller at this moment, once.
    ///
    /// Takes the whole idle stack in one step. Popping workers until it is empty may
    /// never end, because a worker that finds nothing to do pushes itself again. One that
    /// does so after that step sees what the caller stored before.
    pub fn wake_all_idle(&self, host: &impl ParkHost) {
        // Pairs with the fences in `push_idle` and `park`.
        fence(Ordering::SeqCst);
        let mut idle = self
            .update(|s| {
                s.idle_aba = s.idle_aba.wrapping_add(1);
                Some(std::mem::replace(&mut s.idle_head, IDLE_EMPTY))
            })
            .unwrap_or(IDLE_EMPTY);
        while idle != IDLE_EMPTY {
            let parker = &self.parkers[usize::from(idle)];
            // Read the link first: once unparked, the worker may push itself again and
            // overwrite it. Until then nobody else can, because it is on no stack.
            idle = parker.next_idle.load(Ordering::Acquire);
            self.update(|s| {
                s.num_searching += 1;
                Some(())
            });
            parker.unpark();
        }
        host.kick_poller();
    }
}

// ============================================================================
// OSWorkerParker
// ============================================================================

const PARKER_EMPTY: u32 = 0;
const PARKER_PARKED: u32 = 1;
const PARKER_NOTIFIED: u32 = 2;

/// Lets one thread sleep until another one wakes it. A wakeup that comes first is kept
/// for the next [`Self::park`].
#[repr(C, align(128))]
pub struct OSWorkerParker {
    /// The worker below this one in the idle stack of [`SchedulerParkState`].
    next_idle: AtomicU16,
    state: AtomicU32,
    lock: StdMutex<()>,
    wakeup: Condvar,
}

impl OSWorkerParker {
    pub fn new() -> Self {
        Self {
            next_idle: AtomicU16::new(IDLE_EMPTY),
            state: AtomicU32::new(PARKER_EMPTY),
            lock: StdMutex::new(()),
            wakeup: Condvar::new(),
        }
    }

    #[inline]
    pub fn unpark(&self) {
        if self.state.swap(PARKER_NOTIFIED, Ordering::SeqCst) == PARKER_PARKED {
            // The sleeper holds the lock until it waits for `wakeup`.
            drop(self.lock.lock().unwrap());
            self.wakeup.notify_one();
        }
    }

    /// Sleeps until [`Self::unpark`]. With a `timeout`, may also return early.
    pub fn park(&self, timeout: Option<Duration>) {
        let mut guard = self.lock.lock().unwrap();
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
            if let Some(timeout) = timeout {
                drop(self.wakeup.wait_timeout(guard, timeout).unwrap());
            } else {
                while self.state.load(Ordering::Acquire) == PARKER_PARKED {
                    guard = self.wakeup.wait(guard).unwrap();
                }
            }
        }
        // A wakeup that arrives together with the timeout is used up as well: the caller
        // looks for work in both cases.
        self.state.swap(PARKER_EMPTY, Ordering::SeqCst);
    }
}

impl Default for OSWorkerParker {
    fn default() -> Self {
        Self::new()
    }
}

/// Lets a thread that watches others sleep while there is nothing to watch.
#[derive(Default)]
pub struct Watchdog {
    asleep: AtomicBool,
    parker: OSWorkerParker,
}

impl Watchdog {
    /// Sleeps until [`Self::wake`], at most for `interval`.
    pub fn wait(&self, interval: Duration) {
        self.parker.park(Some(interval));
    }

    /// Sleeps until [`Self::wake`] or [`Self::wake_if_asleep`], at most for the time that
    /// `limit` returns, if any.
    pub fn sleep(&self, limit: impl FnOnce() -> Option<Duration>) {
        self.asleep.store(true, Ordering::Relaxed);
        // Pairs with the fence in `wake_if_asleep`.
        fence(Ordering::SeqCst);
        let limit = limit();
        if limit != Some(Duration::ZERO) {
            self.parker.park(limit);
        }
        self.asleep.store(false, Ordering::Relaxed);
    }

    /// Call after a store that makes the limit of [`Self::sleep`] shorter.
    #[inline]
    pub fn wake_if_asleep(&self) {
        fence(Ordering::SeqCst);
        if self.asleep.load(Ordering::Relaxed) {
            self.wake();
        }
    }

    pub fn wake(&self) {
        self.parker.unpark();
    }
}

/// Turning the stack over early keeps `outlet_len` near the length of the whole queue, so
/// that workers take batches and need the lock less often.
const REFILL_BELOW: usize = 64;

#[repr(align(128))]
struct OwnCacheLine<T>(T);

/// FIFO of tasks that any worker may run: those woken from other threads, those that
/// yield, and what does not fit into a worker's own deque.
///
/// Adding a task never waits for a lock. It goes on top of a stack linked through the
/// tasks, which a worker turns over into `outlet` once that runs low.
pub struct GlobalQueue {
    intake: OwnCacheLine<AtomicPtr<u8>>,
    outlet: OwnCacheLine<Mutex<VecDeque<RunItem>>>,
    /// The length of `outlet`, for checks without the lock. Already above zero when
    /// `intake` is emptied into it, so that no item is ever out of sight.
    outlet_len: OwnCacheLine<AtomicUsize>,
}

impl GlobalQueue {
    pub fn new() -> Self {
        Self {
            intake: OwnCacheLine(AtomicPtr::new(ptr::null_mut())),
            outlet: OwnCacheLine(Mutex::new(VecDeque::new())),
            outlet_len: OwnCacheLine(AtomicUsize::new(0)),
        }
    }

    /// How many items a worker can take as a batch. Leaves out those added since the
    /// stack was last turned over.
    #[inline]
    pub fn outlet_len(&self) -> usize {
        self.outlet_len.0.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        // In this order, against the opposite one in `pop_batch`.
        self.intake.0.load(Ordering::Acquire).is_null() && self.outlet_len() == 0
    }

    /// `item` must be in no other queue.
    #[inline]
    pub fn push(&self, item: RunItem) {
        let raw = item.into_raw();
        let mut head = self.intake.0.load(Ordering::Relaxed);
        loop {
            // SAFETY: the caller hands over `item`, and nobody else sees it yet.
            unsafe { item.next_queued() }.store(head, Ordering::Relaxed);
            // Release publishes the item. The swap in `pop_batch` acquires every push
            // since the last swap, because they are all read-modify-writes.
            match self.intake.0.compare_exchange_weak(
                head,
                raw,
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(current) => head = current,
            }
        }
    }

    pub fn push_batch(&self, batch: impl IntoIterator<Item = RunItem>) {
        for item in batch {
            self.push(item);
        }
    }

    #[inline]
    pub fn pop_one(&self) -> Option<RunItem> {
        self.pop_batch(0, |_| false)
    }

    /// Pops one item, and moves up to `max_extra` more to `take_extra` until that
    /// refuses one, which then stays queued.
    pub fn pop_batch(
        &self,
        max_extra: usize,
        mut take_extra: impl FnMut(RunItem) -> bool,
    ) -> Option<RunItem> {
        if self.is_empty() {
            return None;
        }
        let mut outlet = self.outlet.0.lock();
        if outlet.len() < REFILL_BELOW && !self.intake.0.load(Ordering::Relaxed).is_null() {
            let start = outlet.len();
            self.outlet_len.0.store(start.max(1), Ordering::Relaxed);
            // Release shows the new `outlet_len` to whoever finds the stack empty.
            let mut next = self.intake.0.swap(ptr::null_mut(), Ordering::AcqRel);
            while let Some(item) = RunItem::from_raw(next) {
                // SAFETY: the swap took over the whole list, and none of it runs yet.
                next = unsafe { item.next_queued() }.load(Ordering::Relaxed);
                outlet.push_back(item);
            }
            // The stack had the newest item on top.
            outlet.make_contiguous()[start..].reverse();
        }
        let first = outlet.pop_front()?;
        for _ in 0..max_extra {
            if !outlet.front().is_some_and(|&item| take_extra(item)) {
                break;
            }
            outlet.pop_front();
        }
        self.outlet_len.0.store(outlet.len(), Ordering::Release);
        Some(first)
    }
}

impl Default for GlobalQueue {
    fn default() -> Self {
        Self::new()
    }
}
