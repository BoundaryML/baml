//! Timers ([`Timers`]).
//!
//! Uses `crate::sync_primitives`, so that the `loom` models run this exact code.

use std::ffi::c_void;

use crate::{
    sync_primitives::{AtomicU64, Mutex, Ordering, fence},
    task::BexTask,
};

const HEAP_IDX_NONE: u32 = u32::MAX;

/// Identifies one armed timer: `[generation: 32 (non-zero) | slot: 32]`.
/// `TimerHandle::NONE (0)` represents no armed timer.
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimerHandle(pub u64);

impl TimerHandle {
    pub const NONE: Self = Self(0);

    #[inline]
    pub const fn pack(slot: u32, generation: u32) -> Self {
        debug_assert!(generation != 0);
        Self(((generation as u64) << 32) | slot as u64)
    }

    #[inline]
    #[allow(clippy::cast_possible_truncation)]
    pub const fn unpack(self) -> (u32, u32) {
        (self.0 as u32, (self.0 >> 32) as u32)
    }

    #[inline]
    pub const fn is_valid(self) -> bool {
        self.0 != 0
    }
}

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

struct TimerSlot {
    heap_idx: u32,
    generation: u32,
}

struct HeapNode {
    /// `(deadline_ns, seq)`: timers with equal deadlines fire in arming order.
    key: (u64, u64),
    target: TimerTarget,
    slot: u32,
}

/// 4-ary min-heap whose entries know their position, so that cancelling a timer,
/// which is what usually happens to a timeout, is as cheap as arming it.
#[derive(Default)]
pub struct TimerHeap {
    entries: Vec<HeapNode>,
    slots: Vec<TimerSlot>,
    free_slots: Vec<u32>,
    next_seq: u64,
}

impl TimerHeap {
    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The earliest deadline, or `u64::MAX` if no timer is armed.
    #[inline]
    pub fn peek_deadline(&self) -> u64 {
        self.entries.first().map_or(u64::MAX, |n| n.key.0)
    }

    #[allow(clippy::cast_possible_truncation)]
    pub fn push(&mut self, deadline_ns: u64, target: TimerTarget) -> TimerHandle {
        let slot = self.free_slots.pop().unwrap_or_else(|| {
            self.slots.push(TimerSlot {
                heap_idx: HEAP_IDX_NONE,
                generation: 1,
            });
            self.slots.len() as u32 - 1
        });
        let idx = self.entries.len();
        self.entries.push(HeapNode {
            key: (deadline_ns, self.next_seq),
            target,
            slot,
        });
        self.next_seq += 1;
        self.slots[slot as usize].heap_idx = idx as u32;
        self.sift_up(idx);
        TimerHandle::pack(slot, self.slots[slot as usize].generation)
    }

    /// Returns `true` iff the timer was still armed. It then never fires.
    pub fn cancel(&mut self, handle: TimerHandle) -> bool {
        let (slot, generation) = handle.unpack();
        match self.slots.get(slot as usize) {
            Some(s) if s.generation == generation && s.heap_idx != HEAP_IDX_NONE => {
                self.remove_at(s.heap_idx as usize);
                true
            }
            _ => false,
        }
    }

    /// Moves the targets of all timers due at `now_ns` to `out`, earliest first.
    pub fn drain_expired(&mut self, now_ns: u64, out: &mut Vec<TimerTarget>) {
        while self.entries.first().is_some_and(|n| n.key.0 <= now_ns) {
            out.push(self.remove_at(0));
        }
    }

    fn remove_at(&mut self, idx: usize) -> TimerTarget {
        self.swap_nodes(idx, self.entries.len() - 1);
        let removed = self.entries.pop().expect("timer heap entry");
        let slot = &mut self.slots[removed.slot as usize];
        slot.heap_idx = HEAP_IDX_NONE;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        self.free_slots.push(removed.slot);
        if idx < self.entries.len() && self.sift_up(idx) == idx {
            self.sift_down(idx);
        }
        removed.target
    }

    #[allow(clippy::cast_possible_truncation)]
    fn swap_nodes(&mut self, a: usize, b: usize) {
        self.entries.swap(a, b);
        self.slots[self.entries[a].slot as usize].heap_idx = a as u32;
        self.slots[self.entries[b].slot as usize].heap_idx = b as u32;
    }

    fn sift_up(&mut self, mut idx: usize) -> usize {
        while idx > 0 {
            let parent = (idx - 1) / 4;
            if self.entries[parent].key <= self.entries[idx].key {
                break;
            }
            self.swap_nodes(idx, parent);
            idx = parent;
        }
        idx
    }

    fn sift_down(&mut self, mut idx: usize) {
        loop {
            let children = 4 * idx + 1..(4 * idx + 5).min(self.entries.len());
            let Some(smallest) = children.min_by_key(|&c| self.entries[c].key) else {
                return;
            };
            if self.entries[idx].key <= self.entries[smallest].key {
                return;
            }
            self.swap_nodes(idx, smallest);
            idx = smallest;
        }
    }
}

/// A scheduler's timers. Every worker has its own heap, so that workers arming and
/// cancelling timers do not wait for each other. Any worker may fire them.
pub struct Timers {
    heaps: Box<[WorkerTimers]>,
}

#[repr(align(128))]
struct WorkerTimers {
    heap: Mutex<TimerHeap>,
    /// The heap's earliest deadline, for checks without the lock.
    next_deadline_ns: AtomicU64,
}

impl WorkerTimers {
    fn next_deadline(&self) -> u64 {
        self.next_deadline_ns.load(Ordering::Acquire)
    }
}

impl Timers {
    pub fn new(workers: usize) -> Self {
        let heaps = (0..workers).map(|_| WorkerTimers {
            heap: Mutex::new(TimerHeap::default()),
            next_deadline_ns: AtomicU64::new(u64::MAX),
        });
        Self {
            heaps: heaps.collect(),
        }
    }

    /// The earliest deadline, or `u64::MAX` if no timer is armed.
    #[inline]
    pub fn next_deadline(&self) -> u64 {
        let deadlines = self.heaps.iter().map(WorkerTimers::next_deadline);
        deadlines.min().unwrap_or(u64::MAX)
    }

    /// The earliest deadline in the heap of `worker`.
    #[inline]
    pub fn next_deadline_of(&self, worker: usize) -> u64 {
        self.heaps[worker].next_deadline()
    }

    /// Arms a timer in the heap of `worker`. Also returns whether it is now the earliest
    /// of all, in which case the caller must call
    /// [`SchedulerParkState::wake_for_earlier_timer`].
    #[allow(clippy::cast_possible_truncation)]
    pub fn arm(&self, worker: usize, deadline_ns: u64, target: TimerTarget) -> (TimerHandle, bool) {
        let mut heap = self.heaps[worker].heap.lock();
        let mut is_earliest = deadline_ns < heap.peek_deadline();
        let (slot, generation) = heap.push(deadline_ns, target).unpack();
        if is_earliest {
            self.heaps[worker]
                .next_deadline_ns
                .store(deadline_ns, Ordering::Release);
            drop(heap);
            // Look at the other heaps only now. An earlier timer found there before this
            // one was visible could have fired since, and the worker that fired it could
            // have gone to sleep without seeing this one.
            fence(Ordering::SeqCst);
            is_earliest = deadline_ns <= self.next_deadline();
        }
        let id = slot as usize * self.heaps.len() + worker;
        let id = u32::try_from(id).expect("too many armed timers");
        (TimerHandle::pack(id, generation), is_earliest)
    }

    /// Returns `true` iff the timer was still armed. It then never fires.
    #[allow(clippy::cast_possible_truncation)]
    pub fn cancel(&self, handle: TimerHandle) -> bool {
        let (id, generation) = handle.unpack();
        // As in `TimerHandle::NONE`.
        if generation == 0 {
            return false;
        }
        let worker = id as usize % self.heaps.len();
        let slot = id as usize / self.heaps.len();
        let timers = &self.heaps[worker];
        let mut heap = timers.heap.lock();
        let was_armed = heap.cancel(TimerHandle::pack(slot as u32, generation));
        if was_armed {
            timers
                .next_deadline_ns
                .store(heap.peek_deadline(), Ordering::Release);
        }
        was_armed
    }

    /// Removes the timers of `worker`, or of all workers, that are due at `now_ns`. The
    /// caller fires them, outside the lock.
    pub fn take_expired(&self, worker: Option<usize>, now_ns: u64) -> Vec<TimerTarget> {
        let mut expired = Vec::new();
        let heaps = worker.map_or(&self.heaps[..], |w| std::slice::from_ref(&self.heaps[w]));
        for timers in heaps {
            if timers.next_deadline() <= now_ns {
                let mut heap = timers.heap.lock();
                heap.drain_expired(now_ns, &mut expired);
                timers
                    .next_deadline_ns
                    .store(heap.peek_deadline(), Ordering::Release);
            }
        }
        expired
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_handles_do_not_repeat_past_2_pow_24_slots() {
        let first = TimerHandle::pack(0, 1);
        let far = TimerHandle::pack(1 << 24, 1);
        assert_ne!(first, far);
        assert_eq!(far.unpack(), (1 << 24, 1));
        assert_eq!(
            TimerHandle::pack(u32::MAX, u32::MAX).unpack(),
            (u32::MAX, u32::MAX)
        );
        assert!(first.is_valid());
    }
}
