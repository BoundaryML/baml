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
            if self
                .locked
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return SpinLockGuard { lock: self };
            }
            self.lock_contended()
        }
        #[cfg(baml_loom)]
        {
            SpinLockGuard {
                _guard: self.inner.lock().unwrap(),
            }
        }
    }

    #[cfg(not(baml_loom))]
    #[cold]
    fn lock_contended(&self) -> SpinLockGuard<'_> {
        let mut spins: u32 = 0;
        loop {
            while self.locked.load(Ordering::Relaxed) {
                if spins < 64 {
                    core::hint::spin_loop();
                    spins += 1;
                } else {
                    std::thread::yield_now();
                    spins = 0;
                }
            }
            if self
                .locked
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_ok()
            {
                return SpinLockGuard { lock: self };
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

/// Adaptive TTAS spin-mutex layered directly on [`SpinLock`] (reusing its
/// `cfg(baml_loom)` backend) for short critical sections never held across GC
/// allocations, safepoints, or blocking syscalls.
pub(crate) struct FastMutex<T> {
    lock: SpinLock,
    data: std::cell::UnsafeCell<T>,
}

// SAFETY: Synchronized exclusively by `SpinLock`.
unsafe impl<T: Send> Send for FastMutex<T> {}
// SAFETY: Synchronized exclusively by `SpinLock`.
unsafe impl<T: Send> Sync for FastMutex<T> {}

pub(crate) struct FastMutexGuard<'a, T> {
    _guard: SpinLockGuard<'a>,
    data: &'a mut T,
}

impl<T> FastMutex<T> {
    #[inline]
    pub(crate) fn new(value: T) -> Self {
        Self {
            lock: SpinLock::new(),
            data: std::cell::UnsafeCell::new(value),
        }
    }

    #[inline]
    pub(crate) fn lock(&self) -> FastMutexGuard<'_, T> {
        let guard = self.lock.lock();
        // SAFETY: Holding `self.lock` grants exclusive mutable access to `data`.
        let data = unsafe { &mut *self.data.get() };
        FastMutexGuard {
            _guard: guard,
            data,
        }
    }

    #[inline]
    pub(crate) fn try_lock(&self) -> Option<FastMutexGuard<'_, T>> {
        let guard = self.lock.try_lock()?;
        // SAFETY: Holding `self.lock` grants exclusive mutable access to `data`.
        let data = unsafe { &mut *self.data.get() };
        Some(FastMutexGuard {
            _guard: guard,
            data,
        })
    }
}

impl<T> std::ops::Deref for FastMutexGuard<'_, T> {
    type Target = T;
    #[inline]
    fn deref(&self) -> &Self::Target {
        self.data
    }
}

impl<T> std::ops::DerefMut for FastMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.data
    }
}
