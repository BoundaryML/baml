use std::ptr;

use crate::sync_primitives::{AtomicPtr, AtomicU32, AtomicU64, Ordering};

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

unsafe impl<T> Send for ChaseLevDeque<T> {}
unsafe impl<T> Sync for ChaseLevDeque<T> {}

impl<T> ChaseLevDeque<T> {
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

    #[inline]
    pub fn len(&self) -> usize {
        let (_, real) = unpack_head(self.head.load(Ordering::Relaxed));
        let tail = self.tail.load(Ordering::Relaxed);
        tail.wrapping_sub(real) as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn push_bottom(&self, item: *mut T) -> Result<(), *mut T> {
        debug_assert!(!item.is_null());
        let tail = self.tail.load(Ordering::Relaxed);
        let (steal, _) = unpack_head(self.head.load(Ordering::Acquire));
        if tail.wrapping_sub(steal) >= DEQUE_CAPACITY_U32 {
            return Err(item);
        }
        self.buffer[tail as usize & DEQUE_MASK].store(item, Ordering::Relaxed);
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    #[inline]
    pub fn pop_bottom(&self) -> Option<*mut T> {
        let mut head = self.head.load(Ordering::Acquire);
        loop {
            let (steal, real) = unpack_head(head);
            let tail = self.tail.load(Ordering::Relaxed);
            if real == tail {
                return None;
            }
            let next_real = real.wrapping_add(1);
            let next_steal = if steal == real { next_real } else { steal };
            let item = self.buffer[real as usize & DEQUE_MASK].load(Ordering::Relaxed);
            match self.head.compare_exchange_weak(
                head,
                pack_head(next_steal, next_real),
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(item),
                Err(actual) => head = actual,
            }
        }
    }

    #[inline]
    pub fn steal_one(&self) -> Option<*mut T> {
        let mut attempts = 0u32;
        while attempts < 4 {
            attempts += 1;
            let head = self.head.load(Ordering::Acquire);
            let (steal, real) = unpack_head(head);
            if steal != real {
                return None;
            }
            let tail = self.tail.load(Ordering::Acquire);
            if tail == real {
                return None;
            }
            let next_real = real.wrapping_add(1);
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

    pub fn steal_half_into(
        &self,
        dst: &Self,
        mut on_overflow: impl FnMut(*mut T),
    ) -> Option<*mut T> {
        let _ = &mut on_overflow;

        let dst_tail = dst.tail.load(Ordering::Relaxed);
        let (dst_steal, _) = unpack_head(dst.head.load(Ordering::Acquire));
        let dst_used = dst_tail.wrapping_sub(dst_steal) as usize;
        let dst_free = DEQUE_CAPACITY.saturating_sub(dst_used);
        let max_can_take = dst_free.saturating_add(1).min(DEQUE_CAPACITY / 2);

        let mut attempts = 0u32;
        while attempts < 3 {
            attempts += 1;
            let head = self.head.load(Ordering::Acquire);
            let (steal, real) = unpack_head(head);
            if steal != real {
                return None;
            }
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

            let first = self.buffer[real as usize & DEQUE_MASK].load(Ordering::Relaxed);
            let copied_to_dst = n - 1;
            for i in 0..copied_to_dst {
                let src_idx = real.wrapping_add(1 + i) as usize & DEQUE_MASK;
                let dst_idx = dst_tail.wrapping_add(i) as usize & DEQUE_MASK;
                let item = self.buffer[src_idx].load(Ordering::Relaxed);
                dst.buffer[dst_idx].store(item, Ordering::Relaxed);
            }

            self.release_steal(real);

            if copied_to_dst > 0 {
                dst.tail
                    .store(dst_tail.wrapping_add(copied_to_dst), Ordering::Release);
            }
            return Some(first);
        }
        None
    }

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
