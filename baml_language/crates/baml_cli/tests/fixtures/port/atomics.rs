use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

struct Owner {
    owner: AtomicUsize,
    locked: AtomicBool,
}

impl Owner {
    fn claim(&self, id: usize) -> bool {
        self.owner
            .compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

fn count(n: usize) -> usize {
    let counter = AtomicUsize::new(3);
    let mut i = 0;
    while i < n {
        counter.fetch_add(2, Ordering::Relaxed);
        i += 1;
    }
    let before = counter.fetch_sub(1, Ordering::SeqCst);
    let state = Owner {
        owner: AtomicUsize::new(0),
        locked: AtomicBool::new(false),
    };
    let first = state.claim(7) as usize;
    let second = state.claim(9) as usize;
    state.locked.store(true, Ordering::Release);
    let old = state.locked.swap(false, Ordering::AcqRel) as usize;
    before * 1000
        + counter.load(Ordering::Relaxed) * 10
        + first
        + second
        + old * 100
        + state.owner.load(Ordering::Relaxed) * 100000
}

#[test]
fn updates_atomics_in_place() {
    assert_eq!(count(2), 7000 + 60 + 1 + 100 + 700000);
    assert_eq!(count(0), 3000 + 20 + 1 + 100 + 700000);
}
