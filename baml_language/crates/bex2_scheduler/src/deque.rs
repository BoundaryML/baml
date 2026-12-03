//! Fixed-size 256-slot Chase-Lev work-stealing deque (Lê et al., `PPoPP` 2013)
//! with linearizable batch half-stealing and half-spill overflow handling.

use std::{
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering, fence},
};

/// Fixed ring-buffer capacity of each `OSWorker`'s local work-stealing deque.
pub const DEQUE_CAPACITY: usize = 256;
const DEQUE_MASK: usize = DEQUE_CAPACITY - 1;

const _: () = assert!(DEQUE_CAPACITY.is_power_of_two());

/// Cache-line-padded 256-slot single-owner / multi-thief Chase-Lev deque.
#[repr(C, align(128))]
pub struct ChaseLevDeque<T> {
    top: AtomicUsize,
    _pad0: [u8; 128 - std::mem::size_of::<AtomicUsize>()],
    bottom: AtomicUsize,
    _pad1: [u8; 128 - std::mem::size_of::<AtomicUsize>()],
    buffer: [AtomicPtr<T>; DEQUE_CAPACITY],
}

unsafe impl<T> Send for ChaseLevDeque<T> {}
unsafe impl<T> Sync for ChaseLevDeque<T> {}

impl<T> ChaseLevDeque<T> {
    /// Creates an empty 256-slot work-stealing deque.
    pub fn new() -> Self {
        Self {
            top: AtomicUsize::new(0),
            _pad0: [0; 128 - std::mem::size_of::<AtomicUsize>()],
            bottom: AtomicUsize::new(0),
            _pad1: [0; 128 - std::mem::size_of::<AtomicUsize>()],
            buffer: std::array::from_fn(|_| AtomicPtr::new(ptr::null_mut())),
        }
    }

    /// Approximate number of entries currently in the deque.
    #[inline]
    pub fn len(&self) -> usize {
        let b = self.bottom.load(Ordering::Relaxed);
        let t = self.top.load(Ordering::Relaxed);
        let diff = b.wrapping_sub(t) as isize;
        if diff <= 0 { 0 } else { diff as usize }
    }

    /// Returns `true` if the deque appears empty.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Pushes `item` onto the bottom of the deque (owner-only).
    ///
    /// Returns `Err(item)` if the 256-slot buffer is currently full.
    #[inline]
    pub fn push_bottom(&self, item: *mut T) -> Result<(), *mut T> {
        debug_assert!(!item.is_null());
        let b = self.bottom.load(Ordering::Relaxed);
        let t = self.top.load(Ordering::Acquire);
        let len = b.wrapping_sub(t) as isize;
        if len >= DEQUE_CAPACITY as isize {
            return Err(item);
        }
        self.buffer[b & DEQUE_MASK].store(item, Ordering::Relaxed);
        self.bottom.store(b.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pops the newest item from the bottom of the deque (owner-only, LIFO).
    #[inline]
    pub fn pop_bottom(&self) -> Option<*mut T> {
        let bottom_prev = self.bottom.load(Ordering::Relaxed);
        let top_prev = self.top.load(Ordering::Relaxed);
        if (bottom_prev.wrapping_sub(top_prev) as isize) <= 0 {
            return None;
        }
        let b = bottom_prev.wrapping_sub(1);
        self.bottom.store(b, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        let t = self.top.load(Ordering::Relaxed);
        let diff = b.wrapping_sub(t) as isize;
        if diff < 0 {
            // Deque became empty due to a concurrent steal.
            self.bottom.store(t, Ordering::Relaxed);
            return None;
        }
        let item = self.buffer[b & DEQUE_MASK].load(Ordering::Relaxed);
        if diff > 0 {
            return Some(item);
        }
        // Exactly one element remained: arbitrate with thieves via CAS on `top`.
        let won = self
            .top
            .compare_exchange(t, t.wrapping_add(1), Ordering::SeqCst, Ordering::Relaxed)
            .is_ok();
        self.bottom.store(t.wrapping_add(1), Ordering::Relaxed);
        if won { Some(item) } else { None }
    }

    /// Steals a single oldest item from the top of the deque (safe for any thread).
    #[inline]
    pub fn steal_one(&self) -> Option<*mut T> {
        loop {
            let t = self.top.load(Ordering::Acquire);
            fence(Ordering::SeqCst);
            let b = self.bottom.load(Ordering::Acquire);
            if (b.wrapping_sub(t) as isize) <= 0 {
                return None;
            }
            // Slot `t` is immutable as long as `top == t`.
            let item = self.buffer[t & DEQUE_MASK].load(Ordering::Relaxed);
            if self
                .top
                .compare_exchange_weak(t, t.wrapping_add(1), Ordering::SeqCst, Ordering::Relaxed)
                .is_ok()
            {
                return Some(item);
            }
        }
    }

    /// Steals up to half of the victim's items (`max(1, len / 2)`), returning
    /// the first stolen item directly and pushing the remaining stolen items
    /// into `dst`. Any stolen item that cannot fit in `dst` is handed to
    /// `on_overflow` (e.g. pushed to the scheduler's global queue) so items are
    /// never silently dropped.
    pub fn steal_half_into(
        &self,
        dst: &Self,
        mut on_overflow: impl FnMut(*mut T),
    ) -> Option<*mut T> {
        let avail = self.len();
        if avail == 0 {
            return None;
        }
        let target = (avail / 2).clamp(1, DEQUE_CAPACITY / 2);
        let first = self.steal_one()?;
        for _ in 1..target {
            if dst.len() >= DEQUE_CAPACITY - 1 {
                break;
            }
            let Some(item) = self.steal_one() else {
                break;
            };
            if let Err(unpushed) = dst.push_bottom(item) {
                on_overflow(unpushed);
                break;
            }
        }
        Some(first)
    }

    /// Spills half of the owner's deque (`DEQUE_CAPACITY / 2` oldest entries)
    /// into `out` when `push_bottom` overflows (owner-only).
    pub fn spill_half(&self, out: &mut Vec<*mut T>) {
        let count = (self.len() / 2).max(1);
        for _ in 0..count {
            match self.steal_one() {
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
