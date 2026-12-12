//! Atomic & synchronization primitives switched between `std::sync` (production)
//! and `loom::sync` (`cfg(baml_loom)`) so Gate 1 `loom` model checks exercise
//! the exact production algorithms (`ChaseLevDeque`, `SchedulerParkState`,
//! `OSWorkerParker`, and sharded intrusive `CancelNode`).

#[cfg(not(baml_loom))]
pub(crate) use std::sync::atomic::{
    AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, Ordering, fence,
};
#[cfg(all(not(baml_loom), not(target_os = "linux")))]
pub(crate) use std::sync::{Condvar, Mutex};

#[cfg(baml_loom)]
pub(crate) use loom::sync::{
    Condvar, Mutex,
    atomic::{AtomicPtr, AtomicU16, AtomicU32, AtomicU64, Ordering, fence},
};

/// Busy polls of a held [`SpinLock`] before the waiter starts yielding its CPU.
#[cfg(not(baml_loom))]
const SPIN_LIMIT: u32 = 128;

/// Lightweight non-blocking spinlock for leaf scheduler data structures
/// (intrusive `CancelNode` lists, `PaddedChildShard`s, and Vyukov MPSC consumer side).
///
/// Under `cfg(baml_loom)`, delegates to `loom::sync::Mutex<()>` so loom explores
/// lock contention interleavings without unbounded spin loops.
///
/// Invariant: NEVER held across GC allocations, safepoints, or blocking syscalls.
pub(crate) struct SpinLock {
    #[cfg(not(baml_loom))]
    locked: AtomicBool,
    #[cfg(baml_loom)]
    inner: Mutex<()>,
}

pub(crate) struct SpinLockGuard<'a> {
    #[cfg(not(baml_loom))]
    lock: &'a SpinLock,
    #[cfg(baml_loom)]
    _guard: loom::sync::MutexGuard<'a, ()>,
}

impl SpinLock {
    #[inline]
    pub(crate) fn new() -> Self {
        #[cfg(not(baml_loom))]
        {
            Self {
                locked: AtomicBool::new(false),
            }
        }
        #[cfg(baml_loom)]
        {
            Self {
                inner: Mutex::new(()),
            }
        }
    }

    #[inline]
    pub(crate) fn lock(&self) -> SpinLockGuard<'_> {
        #[cfg(not(baml_loom))]
        {
            // TTAS spinlock: Acquire pairs with unlock's Release store.
            // After `SPIN_LIMIT` busy polls the waiter yields its CPU on every poll:
            // when there are more runnable threads than cores, the holder may be
            // descheduled, and spinning would only burn the time it needs to finish.
            let mut spins = 0u32;
            while self
                .locked
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                while self.locked.load(Ordering::Relaxed) {
                    if spins < SPIN_LIMIT {
                        spins += 1;
                        core::hint::spin_loop();
                    } else {
                        std::thread::yield_now();
                    }
                }
            }
            SpinLockGuard { lock: self }
        }
        #[cfg(baml_loom)]
        {
            SpinLockGuard {
                _guard: self.inner.lock().unwrap(),
            }
        }
    }

    #[inline]
    #[allow(dead_code)]
    pub(crate) fn try_lock(&self) -> Option<SpinLockGuard<'_>> {
        #[cfg(not(baml_loom))]
        {
            if self
                .locked
                .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                Some(SpinLockGuard { lock: self })
            } else {
                None
            }
        }
        #[cfg(baml_loom)]
        {
            self.inner
                .try_lock()
                .ok()
                .map(|_guard| SpinLockGuard { _guard })
        }
    }
}

#[cfg(not(baml_loom))]
impl Drop for SpinLockGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        // Release pairs with next lock()'s Acquire CAS.
        self.lock.locked.store(false, Ordering::Release);
    }
}

#[inline]
#[allow(dead_code)]
pub(crate) fn spin_hint() {
    #[cfg(not(baml_loom))]
    core::hint::spin_loop();
    #[cfg(baml_loom)]
    loom::thread::yield_now();
}
