//! Atomics and locks, switched to `loom`'s under `cfg(baml_loom)`, so that the models
//! check the code that the scheduler runs.

#[cfg(not(baml_loom))]
pub(crate) use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, Ordering, fence};
#[cfg(not(any(baml_loom, stackless)))]
pub(crate) use std::sync::{
    Condvar, Mutex as StdMutex,
    atomic::{AtomicU16, AtomicUsize},
};
use std::{
    cell::UnsafeCell,
    marker::PhantomData,
    ops::{Deref, DerefMut},
};
#[cfg(not(baml_loom))]
use std::{hint::spin_loop, thread::yield_now};

#[cfg(baml_loom)]
pub(crate) use loom::sync::{
    Condvar, Mutex as StdMutex, MutexGuard,
    atomic::{
        AtomicBool, AtomicPtr, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
    },
};
#[cfg(baml_loom)]
use loom::{hint::spin_loop, thread::yield_now};
#[cfg(not(baml_loom))]
pub(crate) use parking_lot::{Mutex, MutexGuard};

/// `loom`'s mutex with the interface of `parking_lot`'s.
#[cfg(baml_loom)]
pub(crate) struct Mutex<T>(StdMutex<T>);

#[cfg(baml_loom)]
impl<T> Mutex<T> {
    pub(crate) fn new(value: T) -> Self {
        Self(StdMutex::new(value))
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, T> {
        self.0.lock().unwrap()
    }

    pub(crate) fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        self.0.try_lock().ok()
    }
}

#[cfg(baml_loom)]
impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

/// A spinlock, for the locks that many workers fight over: that of a channel and that
/// of the admission table.
///
/// They are held for so short a time that putting a waiting thread to sleep, as
/// [`Mutex`] does, costs far more than the wait. With 32 tasks on one channel and 16
/// workers, everything took about 1.6 times as long.
///
/// Never hold one across a heap allocation, a safepoint, a wake or a park: the threads
/// that wait for it keep their CPUs busy, and never reach a safepoint themselves.
#[derive(Default)]
pub struct FastMutex<T> {
    locked: AtomicBool,
    value: UnsafeCell<T>,
}

// SAFETY: the lock gives out `value` to one thread at a time.
unsafe impl<T: Send> Sync for FastMutex<T> {}

pub struct FastMutexGuard<'a, T> {
    mutex: &'a FastMutex<T>,
    /// The guard may be shared between threads only if `T` may.
    value: PhantomData<&'a mut T>,
}

impl<T> FastMutex<T> {
    pub fn new(value: T) -> Self {
        Self {
            locked: AtomicBool::new(false),
            value: UnsafeCell::new(value),
        }
    }

    #[inline]
    pub fn lock(&self) -> FastMutexGuard<'_, T> {
        loop {
            if let Some(guard) = self.try_lock() {
                return guard;
            }
            self.wait();
        }
    }

    #[inline]
    pub fn try_lock(&self) -> Option<FastMutexGuard<'_, T>> {
        self.locked
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
            .then(|| FastMutexGuard {
                mutex: self,
                value: PhantomData,
            })
    }

    /// Waits until the lock looks free. Now and then lets other threads run, in case
    /// the holder has lost its CPU.
    #[cold]
    fn wait(&self) {
        const SPINS_PER_YIELD: u32 = 64;
        let mut spins = 0;
        while self.locked.load(Ordering::Relaxed) {
            if spins < SPINS_PER_YIELD {
                spin_loop();
                spins += 1;
            } else {
                yield_now();
                spins = 0;
            }
        }
    }
}

impl<T> Deref for FastMutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: this holds the lock.
        unsafe { &*self.mutex.value.get() }
    }
}

impl<T> DerefMut for FastMutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        // SAFETY: as above.
        unsafe { &mut *self.mutex.value.get() }
    }
}

impl<T> Drop for FastMutexGuard<'_, T> {
    #[inline]
    fn drop(&mut self) {
        self.mutex.locked.store(false, Ordering::Release);
    }
}

/// Set by wakers after they publish data, cleared by a poller before it reads it.
///
/// Both sides are read-modify-writes, so [`Self::clear`] acquires the data of
/// every waker since the last clear, not only of the last one. A plain store on
/// either side breaks that chain. The poller would then miss data whose wakeup
/// it has just erased, and could wait forever. `SeqCst` also orders [`Self::set`] and
/// [`Self::clear`] against the task state word when the task parks.
pub struct WakeFlag(AtomicBool);

impl Default for WakeFlag {
    fn default() -> Self {
        Self(AtomicBool::new(false))
    }
}

impl WakeFlag {
    pub fn new() -> Self {
        Self::default()
    }

    #[inline]
    pub fn set(&self) {
        self.0.swap(true, Ordering::SeqCst);
    }

    #[inline]
    pub fn clear(&self) {
        self.0.swap(false, Ordering::SeqCst);
    }

    #[cfg(baml_loom)]
    pub fn is_set(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
