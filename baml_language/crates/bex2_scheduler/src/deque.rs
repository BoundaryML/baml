//! Fixed-size single-owner / multi-thief work-stealing deque with single-CAS
//! batch half-stealing (Tokio/Go `(steal, real)` packed-head protocol).
//!
//! Layout & memory-ordering contract:
//! - `head: AtomicU64` packs `(steal: u32 << 32) | (real: u32)` on its own
//!   128-byte cache line.
//! - `tail: AtomicU32` lives on a separate 128-byte cache line and is mutated
//!   exclusively by the owning `OSWorker`.
//! - `buffer: [AtomicPtr<T>; DEQUE_CAPACITY]` holds the ring slots.
//!
//! Ownership & happens-before edges:
//! 1. **Owner push (`push_bottom`)**: checks `tail - steal < DEQUE_CAPACITY`
//!    (`head.load(Acquire)` synchronizes with thief's `Release` commit advancing
//!    `steal`), stores `buffer[tail & MASK]` (`Relaxed`), publishes
//!    `tail.store(tail + 1, Release)` (synchronizes with thief's `tail.load(Acquire)`).
//! 2. **Owner pop (`pop_bottom`)**: loads `head` (`Acquire`), checks `real != tail`,
//!    reads `buffer[real & MASK]` (`Relaxed`), and CASes `head` advancing `real`
//!    by 1 (and `steal` by 1 iff `steal == real`) with `AcqRel`. Because only the
//!    owner mutates `tail`, `buffer[real]` cannot be overwritten while `pop_bottom`
//!    runs.
//! 3. **Thief single-CAS batch steal (`steal_half_into`)**:
//!    - Loads `head` (`Acquire`). If `steal != real`, another thief is mid-copy ->
//!      bail immediately (`None`) to avoid pile-up on one victim.
//!    - Loads `tail` (`Acquire`, pairs with owner's `tail.store(Release)`).
//!    - Computes `n = ((tail - real) / 2).clamp(1, min(DEQUE_CAPACITY / 2, dst_free + 1))`.
//!    - Claims `[real .. real + n)` in **one single CAS**:
//!      `head: (real, real) -> (real, real + n)` (`AcqRel`).
//!      Now `steal == real` blocks owner `push_bottom` from overwriting `[real .. real + n)`,
//!      `real_new = real + n` prevents owner `pop_bottom` from reading those slots,
//!      and `steal != real_new` prevents concurrent thieves.
//!    - Copies `buffer[real]` (returned directly) and `buffer[real + 1 .. real + n]`
//!      into exclusively-owned `dst.buffer[dst_tail .. dst_tail + n - 1]`, then
//!      publishes `dst.tail.store(dst_tail + n - 1, Release)`.
//!    - Commits `steal = current_real` via CAS loop (`Release`), freeing the stolen
//!      slots for future owner `push_bottom` calls.

use std::ptr;

use crate::sync_primitives::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

/// Fixed ring-buffer capacity of each `OSWorker`'s local work-stealing deque.
/// Shrunk to `8` under `cfg(baml_loom)` so exhaustive `loom` exploration fits
/// within loom's per-model atomic budget while preserving all wrap-around paths.
#[cfg(not(baml_loom))]
pub const DEQUE_CAPACITY: usize = 256;
#[cfg(baml_loom)]
pub const DEQUE_CAPACITY: usize = 8;

const DEQUE_MASK: usize = DEQUE_CAPACITY - 1;
#[allow(clippy::cast_possible_truncation)]
const DEQUE_CAPACITY_U32: u32 = DEQUE_CAPACITY as u32;
const _: () = assert!(DEQUE_CAPACITY.is_power_of_two());
const _: () = assert!(DEQUE_CAPACITY >= 4);

#[inline]
const fn pack_head(steal: u32, real: u32) -> u64 {
    ((steal as u64) << 32) | (real as u64)
}

#[inline]
const fn unpack_head(packed: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let real = packed as u32;
    #[allow(clippy::cast_possible_truncation)]
    let steal = (packed >> 32) as u32;
    (steal, real)
}

/// Cache-line-padded single-owner / multi-thief work-stealing deque.
#[repr(C, align(128))]
pub struct ChaseLevDeque<T> {
    head: AtomicU64,
    #[cfg(not(baml_loom))]
    _pad0: [u8; 128 - std::mem::size_of::<AtomicU64>()],
    tail: AtomicU32,
    #[cfg(not(baml_loom))]
    _pad1: [u8; 128 - std::mem::size_of::<AtomicU32>()],
    buffer: [AtomicPtr<T>; DEQUE_CAPACITY],
}

// SAFETY: Slots are transferred exclusively across threads via the Acquire/Release
// handshakes on `head` and `tail` documented at module level.
unsafe impl<T> Send for ChaseLevDeque<T> {}
// SAFETY: Concurrent access is synchronized by `head` CASes and owner-exclusive `tail`.
unsafe impl<T> Sync for ChaseLevDeque<T> {}

impl<T> ChaseLevDeque<T> {
    /// Creates an empty work-stealing deque.
    pub fn new() -> Self {
        Self {
            head: AtomicU64::new(0),
            #[cfg(not(baml_loom))]
            _pad0: [0; 128 - std::mem::size_of::<AtomicU64>()],
            tail: AtomicU32::new(0),
            #[cfg(not(baml_loom))]
            _pad1: [0; 128 - std::mem::size_of::<AtomicU32>()],
            buffer: std::array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
        }
    }

    /// Approximate number of unclaimed entries currently in the deque.
    #[inline]
    pub fn len(&self) -> usize {
        let (_, real) = unpack_head(self.head.load(Ordering::Relaxed));
        let tail = self.tail.load(Ordering::Relaxed);
        tail.wrapping_sub(real) as usize
    }

    /// Returns `true` if the deque appears empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pushes `item` onto the tail of the deque (owner-only).
    ///
    /// Returns `Err(item)` if the ring buffer has no free slot below `steal`.
    #[inline]
    pub fn push_bottom(&self, item: *mut T) -> Result<(), *mut T> {
        debug_assert!(!item.is_null());
        let tail = self.tail.load(Ordering::Relaxed);
        // Acquire synchronizes with thief's Release commit advancing `steal`,
        // ensuring all prior thief reads from `buffer[tail & MASK]` completed.
        let (steal, _) = unpack_head(self.head.load(Ordering::Acquire));
        if tail.wrapping_sub(steal) >= DEQUE_CAPACITY_U32 {
            return Err(item);
        }
        self.buffer[tail as usize & DEQUE_MASK].store(item, Ordering::Relaxed);
        // Release publishes `buffer[tail & MASK]` to concurrent thieves loading `tail` (Acquire).
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pops the next item from the deque (owner-only).
    #[inline]
    pub fn pop_bottom(&self) -> Option<*mut T> {
        // Acquire observes any thief's update to `real` before reading `buffer`.
        let mut head = self.head.load(Ordering::Acquire);
        loop {
            let (steal, real) = unpack_head(head);
            let tail = self.tail.load(Ordering::Relaxed);
            if real == tail {
                return None;
            }
            let next_real = real.wrapping_add(1);
            let next_steal = if steal == real { next_real } else { steal };
            // Safe to read before CAS: owner is the sole writer of `tail`, so
            // `buffer[real & MASK]` cannot be overwritten while this call runs.
            let item = self.buffer[real as usize & DEQUE_MASK].load(Ordering::Relaxed);
            match self.head.compare_exchange_weak(
                head,
                pack_head(next_steal, next_real),
                // AcqRel arbitrates exclusively with thieves claiming `real` and
                // releases the slot when `steal == real`.
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(item),
                Err(actual) => head = actual,
            }
        }
    }

    /// Steals a single oldest item from the deque (safe for any thread).
    #[inline]
    pub fn steal_one(&self) -> Option<*mut T> {
        let mut attempts = 0u32;
        while attempts < 4 {
            attempts += 1;
            let head = self.head.load(Ordering::Acquire);
            let (steal, real) = unpack_head(head);
            if steal != real {
                // Another thief is currently copying a batch from this victim.
                return None;
            }
            // Acquire pairs with owner's `tail.store(..., Release)` so `buffer[real]` is visible.
            let tail = self.tail.load(Ordering::Acquire);
            if tail == real {
                return None;
            }
            let next_real = real.wrapping_add(1);
            // Claim 1 slot exclusively: `steal` stays at `real` until copy finishes.
            if self
                .head
                .compare_exchange_weak(
                    head,
                    pack_head(real, next_real),
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_err()
            {
                continue;
            }
            let item = self.buffer[real as usize & DEQUE_MASK].load(Ordering::Relaxed);
            self.release_steal(real);
            return Some(item);
        }
        None
    }

    /// Single-CAS batch half-steal: steals `n = max(1, avail / 2)` items (clamped
    /// to `min(DEQUE_CAPACITY / 2, dst_free + 1)`), returning item 0 directly and
    /// writing items `1..n` into `dst` (owned exclusively by the calling thief).
    ///
    /// Retries at most 3 times on CAS contention before yielding `None` so the
    /// thief moves on to the next victim quickly.
    pub fn steal_half_into(
        &self,
        dst: &Self,
        mut on_overflow: impl FnMut(*mut T),
    ) -> Option<*mut T> {
        let _ = &mut on_overflow;

        // Compute free capacity in `dst` (owned exclusively by this thief).
        let dst_tail = dst.tail.load(Ordering::Relaxed);
        // Acquire pairs with any thief of `dst` committing `dst.head.steal`.
        let (dst_steal, _) = unpack_head(dst.head.load(Ordering::Acquire));
        let dst_used = dst_tail.wrapping_sub(dst_steal) as usize;
        let dst_free = DEQUE_CAPACITY.saturating_sub(dst_used);
        // Item 0 is returned directly; items `1..n` go into `dst`.
        let max_can_take = dst_free.saturating_add(1).min(DEQUE_CAPACITY / 2);

        let mut attempts = 0u32;
        while attempts < 3 {
            attempts += 1;
            let head = self.head.load(Ordering::Acquire);
            let (steal, real) = unpack_head(head);
            if steal != real {
                // Another thief is already mid-steal on this victim.
                return None;
            }
            // Acquire pairs with victim owner's `tail.store(..., Release)`.
            let tail = self.tail.load(Ordering::Acquire);
            let avail = tail.wrapping_sub(real) as usize;
            if avail == 0 {
                return None;
            }
            let half = (avail / 2).max(1);
            #[allow(clippy::cast_possible_truncation)]
            let n = half.min(max_can_take) as u32;
            debug_assert!(n >= 1);
            let next_real = real.wrapping_add(n);

            // Single claim CAS reserving `[real .. real + n)` exclusively.
            if self
                .head
                .compare_exchange_weak(
                    head,
                    pack_head(real, next_real),
                    Ordering::AcqRel,
                    Ordering::Relaxed,
                )
                .is_err()
            {
                continue;
            }

            // Copy claimed slots with zero data races:
            // - `steal == real` prevents victim's `push_bottom` from overwriting `[real..next_real)`.
            // - `real == next_real` prevents victim's `pop_bottom` from reading `[real..next_real)`.
            // - `steal != next_real` prevents any second thief from entering.
            let first = self.buffer[real as usize & DEQUE_MASK].load(Ordering::Relaxed);
            let copied_to_dst = n - 1;
            for i in 0..copied_to_dst {
                let src_idx = real.wrapping_add(1 + i) as usize & DEQUE_MASK;
                let dst_idx = dst_tail.wrapping_add(i) as usize & DEQUE_MASK;
                let item = self.buffer[src_idx].load(Ordering::Relaxed);
                dst.buffer[dst_idx].store(item, Ordering::Relaxed);
            }

            // Release `victim.steal` so victim's `push_bottom` may reuse `[real..next_real)`.
            self.release_steal(real);

            if copied_to_dst > 0 {
                // Release publishes all `copied_to_dst` slots in `dst.buffer` to peers.
                dst.tail
                    .store(dst_tail.wrapping_add(copied_to_dst), Ordering::Release);
            }
            return Some(first);
        }
        None
    }

    /// Commits thief completion by advancing `head.steal` from `claimed_steal`
    /// to the current `head.real` (`Release`), synchronizing with owner's
    /// `head.load(Acquire)` in `push_bottom`.
    #[inline]
    fn release_steal(&self, claimed_steal: u32) {
        let mut head = self.head.load(Ordering::Relaxed);
        loop {
            let (steal, real) = unpack_head(head);
            debug_assert_eq!(steal, claimed_steal);
            match self.head.compare_exchange_weak(
                head,
                pack_head(real, real),
                Ordering::Release,
                Ordering::Relaxed,
            ) {
                Ok(_) => return,
                Err(actual) => head = actual,
            }
        }
    }

    /// Spills half of the owner's deque (`DEQUE_CAPACITY / 2` oldest entries)
    /// into `out` when `push_bottom` overflows (owner-only).
    pub fn spill_half(&self, out: &mut Vec<*mut T>) {
        let count = (self.len() / 2).clamp(1, DEQUE_CAPACITY / 2);
        for _ in 0..count {
            match self.pop_bottom() {
                Some(item) => out.push(item),
                None => break,
            }
        }
    }
}

impl<T> Default for ChaseLevDeque<T> {
    fn default() -> Self {
        Self::new()
    }
}
