//! Atomics wrap at their width, and a load happens when Rust makes it.

use std::cell::Cell;
use std::io::IsTerminal;
use std::sync::Arc;
use std::sync::atomic::{
    AtomicBool, AtomicI8, AtomicI64, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};

static NEXT: AtomicUsize = AtomicUsize::new(3);

struct Pool {
    active: Arc<AtomicUsize>,
}
impl Pool {
    fn leave(&self) -> usize {
        self.active.fetch_sub(1, Ordering::Acquire) - 1
    }
    fn enter(&self) {
        self.active.fetch_add(1, Ordering::Release);
    }
}

#[test]
fn counts() {
    assert_eq!(NEXT.fetch_add(2, Ordering::Relaxed), 3);
    assert_eq!(
        NEXT.load(Ordering::Relaxed) + NEXT.fetch_add(1, Ordering::Relaxed),
        10
    );
    assert_eq!(NEXT.load(Ordering::Relaxed), 6);
    let shared = Arc::new(AtomicUsize::new(1));
    let pool = Pool {
        active: shared.clone(),
    };
    pool.enter();
    assert_eq!(pool.leave(), 1);
    assert_eq!(shared.load(Ordering::SeqCst), 1);
}

#[test]
fn wraps() {
    let a = AtomicU8::new(250);
    assert_eq!(a.fetch_add(10, Ordering::SeqCst), 250);
    assert_eq!(a.load(Ordering::SeqCst), 4);
    assert_eq!(a.fetch_sub(5, Ordering::SeqCst), 4);
    assert_eq!(a.load(Ordering::SeqCst), 255);
    let a = AtomicI8::new(i8::MAX);
    a.fetch_add(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), i8::MIN);
    a.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), i8::MAX);
    a.fetch_add(-128, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), -1);
    let a = AtomicU32::new(0);
    a.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), u32::MAX);
    let a = AtomicI64::new(i64::MAX);
    a.fetch_add(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), i64::MIN);
    a.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), i64::MAX);
    a.fetch_sub(i64::MIN, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), -1);
    let a = AtomicU64::new(0);
    a.fetch_sub(1, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), u64::MAX);
    a.fetch_add(u64::MAX, Ordering::SeqCst);
    assert_eq!(a.load(Ordering::SeqCst), u64::MAX - 1);
}

#[test]
fn exchanges() {
    let b = AtomicBool::new(false);
    assert!(!b.swap(true, Ordering::AcqRel));
    assert!(b.swap(false, Ordering::AcqRel));
    assert_eq!(
        b.compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed),
        Ok(false)
    );
    assert_eq!(
        b.compare_exchange(false, true, Ordering::SeqCst, Ordering::Relaxed),
        Err(true)
    );
    let n = AtomicUsize::new(5);
    assert_eq!(
        n.compare_exchange(5, 5, Ordering::SeqCst, Ordering::Relaxed),
        Ok(5)
    );
    assert_eq!(
        n.compare_exchange(4, 9, Ordering::SeqCst, Ordering::Relaxed),
        Err(5)
    );
    assert_eq!(n.load(Ordering::SeqCst), 5);
    let mut seen = n.load(Ordering::SeqCst);
    while let Err(now) =
        n.compare_exchange_weak(seen, seen * 2, Ordering::SeqCst, Ordering::Relaxed)
    {
        seen = now;
    }
    assert_eq!(n.swap(1, Ordering::SeqCst), 10);
    let before = n.load(Ordering::SeqCst);
    n.store(7, Ordering::SeqCst);
    assert_eq!((before, n.load(Ordering::SeqCst)), (1, 7));
}

#[test]
fn terminals() {
    let err = std::io::stderr();
    assert_eq!(err.is_terminal(), std::io::stderr().lock().is_terminal());
}

fn bump(c: &Cell<i32>) -> i32 {
    c.set(c.get() + 10);
    1
}
static SHARED: AtomicUsize = AtomicUsize::new(3);
fn double() -> usize {
    SHARED.store(SHARED.load(Ordering::SeqCst) * 2, Ordering::SeqCst);
    1
}
fn three(a: usize, b: usize, c: usize) -> usize {
    a * 100 + b * 10 + c
}
#[test]
fn ordering() {
    let c = Cell::new(1);
    assert_eq!(
        c.get() + {
            bump(&c);
            5
        },
        6
    );
    assert_eq!(
        c.get() + {
            c.set(50);
            c.get()
        },
        61
    );
    assert_eq!(
        three(
            SHARED.load(Ordering::SeqCst),
            {
                double();
                1
            },
            SHARED.load(Ordering::SeqCst)
        ),
        316
    );
    let a = SHARED.load(Ordering::SeqCst);
    SHARED.store(9, Ordering::SeqCst);
    assert_eq!(a, 6);
    assert_eq!(
        SHARED.load(Ordering::SeqCst) + {
            SHARED.store(1, Ordering::SeqCst);
            1
        },
        10
    );
}
