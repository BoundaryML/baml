#![allow(unsafe_code)]

use std::sync::atomic::{AtomicU8, Ordering};

const UNLOCKED: u8 = 0;
const LOCKED: u8 = 1;

const FIRST_WAIT_SPINS: u32 = 128;

const MAX_WAIT_SPINS: u32 = 1024;

const SPINNING_LOOKS: u32 = 10;

#[derive(Debug)]
pub struct LazyBiasedMutex {
    state: AtomicU8,
}

impl LazyBiasedMutex {
    pub const fn new() -> Self {
        Self {
            state: AtomicU8::new(UNLOCKED),
        }
    }

    pub fn enter(&self) -> AccessGuard<'_> {
        if self
            .state
            .compare_exchange_weak(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
        {
            return AccessGuard { lbm: self };
        }
        self.enter_slow()
    }

    pub fn try_enter(&self) -> Option<AccessGuard<'_>> {
        self.state
            .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
            .is_ok()
            .then(|| AccessGuard { lbm: self })
    }

    #[cold]
    #[inline(never)]
    fn enter_slow(&self) -> AccessGuard<'_> {
        let mut wait = FIRST_WAIT_SPINS;
        let mut looks: u32 = 0;
        loop {
            if looks < SPINNING_LOOKS {
                for _ in 0..wait {
                    std::hint::spin_loop();
                }
                wait = (wait * 2).min(MAX_WAIT_SPINS);
                looks += 1;
            } else {
                std::thread::yield_now();
            }
            if self.state.load(Ordering::Relaxed) == UNLOCKED
                && self
                    .state
                    .compare_exchange(UNLOCKED, LOCKED, Ordering::Acquire, Ordering::Relaxed)
                    .is_ok()
            {
                return AccessGuard { lbm: self };
            }
        }
    }

    #[inline]
    pub fn access<R>(&self, op: impl FnOnce() -> R) -> R {
        let _g = self.enter();
        op()
    }
}

impl Default for LazyBiasedMutex {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for LazyBiasedMutex {
    fn clone(&self) -> Self {
        Self::new()
    }
}

pub struct AccessGuard<'a> {
    lbm: &'a LazyBiasedMutex,
}

impl Drop for AccessGuard<'_> {
    fn drop(&mut self) {
        self.lbm.state.store(UNLOCKED, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::UnsafeCell,
        sync::{
            Arc, Barrier,
            atomic::{AtomicBool, AtomicUsize},
        },
        thread,
        time::Duration,
    };

    use super::*;

    #[test]
    fn uncontended_fast_path() {
        let m = LazyBiasedMutex::new();
        let mut counter = 0;
        for _ in 0..1000 {
            m.access(|| counter += 1);
        }
        assert_eq!(counter, 1000);
        assert_eq!(m.state.load(Ordering::Acquire), UNLOCKED);
    }

    #[test]
    fn try_enter_fails_while_held() {
        let m = LazyBiasedMutex::new();
        let g = m.enter();
        assert!(m.try_enter().is_none());
        assert_eq!(m.state.load(Ordering::Relaxed), LOCKED);
        assert!(m.try_enter().is_none(), "the holder still has it");
        drop(g);
        assert_eq!(m.state.load(Ordering::Relaxed), UNLOCKED);
        let g = m.try_enter().expect("a released lock can be taken");
        assert!(m.try_enter().is_none());
        assert_eq!(m.state.load(Ordering::Relaxed), LOCKED);
        drop(g);
        assert_eq!(m.state.load(Ordering::Relaxed), UNLOCKED);
    }

    #[test]
    fn clone_is_unlocked() {
        let m = LazyBiasedMutex::new();
        let _g = m.enter();
        let copy = m.clone();
        assert!(copy.try_enter().is_some());
    }

    struct Unprotected {
        lock: LazyBiasedMutex,
        inside: AtomicBool,
        items: UnsafeCell<Vec<u64>>,
        reads: UnsafeCell<u64>,
    }

    unsafe impl Sync for Unprotected {}

    impl Unprotected {
        fn with<R>(&self, op: impl FnOnce(&mut Vec<u64>, &mut u64) -> R) -> R {
            let _g = self.lock.enter();
            assert!(
                !self.inside.swap(true, Ordering::Relaxed),
                "two threads inside the critical section"
            );
            let r = op(unsafe { &mut *self.items.get() }, unsafe {
                &mut *self.reads.get()
            });
            self.inside.store(false, Ordering::Relaxed);
            r
        }
    }

    #[test]
    fn racing_writers_and_readers_stay_serialized() {
        const WRITERS: usize = 4;
        const READERS: usize = 4;
        const PER_WRITER: u64 = 20_000;
        const PER_READER: usize = 20_000;

        let shared = Arc::new(Unprotected {
            lock: LazyBiasedMutex::new(),
            inside: AtomicBool::new(false),
            items: UnsafeCell::new(Vec::new()),
            reads: UnsafeCell::new(0),
        });
        let start = Arc::new(Barrier::new(WRITERS + READERS));
        let total = PER_WRITER * WRITERS as u64;

        let mut handles = vec![];
        for t in 0..WRITERS as u64 {
            let shared = Arc::clone(&shared);
            let start = Arc::clone(&start);
            handles.push(thread::spawn(move || {
                start.wait();
                for i in 0..PER_WRITER {
                    shared.with(|items, _| items.push(t * PER_WRITER + i));
                }
            }));
        }
        for r in 0..READERS {
            let shared = Arc::clone(&shared);
            let start = Arc::clone(&start);
            handles.push(thread::spawn(move || {
                start.wait();
                for i in 0..PER_READER {
                    let seen = shared.with(|items, reads| {
                        *reads += 1;
                        (!items.is_empty()).then(|| items[(i * 7 + r) % items.len()])
                    });
                    if let Some(v) = seen {
                        assert!(v < total, "read a value nobody wrote: {v}");
                    }
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        shared.with(|items, reads| {
            assert_eq!(*reads, (READERS * PER_READER) as u64, "lost a read count");
            assert_eq!(items.len() as u64, total, "lost a push");
            items.sort_unstable();
            for (expected, &got) in (0..total).zip(items.iter()) {
                assert_eq!(got, expected, "a push landed twice or not at all");
            }
        });
    }

    #[test]
    fn waiters_get_in_after_a_long_hold() {
        let m = Arc::new(LazyBiasedMutex::new());
        let entered = Arc::new(AtomicUsize::new(0));
        let g = m.enter();
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let m = Arc::clone(&m);
                let entered = Arc::clone(&entered);
                thread::spawn(move || {
                    m.access(|| entered.fetch_add(1, Ordering::Relaxed));
                })
            })
            .collect();
        thread::sleep(Duration::from_millis(50));
        assert_eq!(entered.load(Ordering::Relaxed), 0);
        drop(g);
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(entered.load(Ordering::Relaxed), 4);
    }
}
