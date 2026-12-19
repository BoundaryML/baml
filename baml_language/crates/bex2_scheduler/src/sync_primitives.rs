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

#[inline]
#[allow(dead_code)]
pub(crate) fn spin_hint() {
    #[cfg(not(baml_loom))]
    core::hint::spin_loop();
    #[cfg(baml_loom)]
    loom::thread::yield_now();
}

pub(crate) struct FastMutex<T> {
    lock: SpinLock,
    data: std::cell::UnsafeCell<T>,
}

unsafe impl<T: Send> Send for FastMutex<T> {}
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
        let data = unsafe { &mut *self.data.get() };
        FastMutexGuard {
            _guard: guard,
            data,
        }
    }

    #[inline]
    pub(crate) fn try_lock(&self) -> Option<FastMutexGuard<'_, T>> {
        let guard = self.lock.try_lock()?;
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
