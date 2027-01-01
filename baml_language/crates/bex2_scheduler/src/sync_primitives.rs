#[cfg(not(baml_loom))]
pub(crate) use std::sync::atomic::{
    AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, Ordering, fence,
};
#[cfg(all(not(baml_loom), not(target_os = "linux")))]
pub(crate) use std::sync::{Condvar, Mutex};

#[cfg(baml_loom)]
pub(crate) use loom::sync::{
    Condvar, Mutex,
    atomic::{AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, Ordering, fence},
};

/// Set by wakers after they publish data, cleared by a poller before it reads it.
///
/// Both sides are read-modify-writes, so [`Self::clear`] acquires the data of
/// every waker since the last clear, not only of the last one. A plain store on
/// either side breaks that chain. The poller would then miss data whose wakeup
/// it has just erased, and could wait forever. `SeqCst` also orders [`Self::set`] and
/// [`Self::is_set`] against the task state word when the task parks.
pub struct WakeFlag(AtomicBool);

impl WakeFlag {
    pub fn new() -> Self {
        Self(AtomicBool::new(false))
    }

    #[inline]
    pub fn set(&self) {
        self.0.swap(true, Ordering::SeqCst);
    }

    #[inline]
    pub fn clear(&self) {
        self.0.swap(false, Ordering::SeqCst);
    }

    #[inline]
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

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
        self.lock.locked.store(false, Ordering::Release);
    }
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
