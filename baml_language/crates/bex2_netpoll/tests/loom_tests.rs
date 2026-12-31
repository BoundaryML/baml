//! Gate 1 exhaustive `loom` concurrency model checks for `bex2_netpoll`
//! (`RUSTFLAGS="--cfg baml_loom" cargo test -p bex2_netpoll`).
//!
//! Proves formal race-, ABA-, leak-, and lost-wakeup-freedom for:
//! 1. `PollDescriptor::poll_waker_ready` vs `notify` (zero lost wakeups).
//! 2. `PollDescriptor::poll_waker_ready` + `clear_waker` vs `notify` (exactly-once claim, `active_waiters == 0`,
//!    zero UAF, zero double-free, zero leaked `Waker`s).
//! 3. `PollDescriptor::poll_waker_ready` vs concurrent `mark_closed` + `drain_on_close`
//!    (proves a waiter can NEVER remain parked on a closed `PollDescriptor`).
//! 4. Single-word packed `PollDescriptor::lifecycle` `[fd_generation: 39 | CLOSED: 1 | refs: 24]`
//!    `try_acquire_ref(seq)` / `release_ref_raw` vs `mark_closed(seq)` (proves `libc::close(fd)` fires
//!    exactly once, NEVER while a syscall is in flight, and stale `fd_generation` is rejected).
//! 5. Full-duplex independence of `read` and `write` directions.
//! 6. Multi-waiter fanout (`NB-51`): 2 concurrent waiters on the same direction are BOTH woken!

#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::task::{Poll, RawWaker, RawWakerVTable, Waker};

use bex2_netpoll::{CloseOutcome, PollDescriptor, PollMode};
use loom::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
};

struct CountingWakerState {
    wakes: AtomicUsize,
    live_clones: AtomicUsize,
}

impl CountingWakerState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            wakes: AtomicUsize::new(0),
            live_clones: AtomicUsize::new(0),
        })
    }

    fn into_waker(state: &Arc<Self>) -> Waker {
        state.live_clones.fetch_add(1, Ordering::SeqCst);
        let raw = Arc::into_raw(Arc::clone(state)).cast::<()>();
        unsafe { Waker::from_raw(RawWaker::new(raw, &VTABLE)) }
    }
}

const VTABLE: RawWakerVTable = RawWakerVTable::new(
    |data| {
        let state = unsafe { &*data.cast::<CountingWakerState>() };
        state.live_clones.fetch_add(1, Ordering::SeqCst);
        unsafe { Arc::increment_strong_count(data.cast::<CountingWakerState>()) };
        RawWaker::new(data, &VTABLE)
    },
    |data| {
        let state = unsafe { Arc::from_raw(data.cast::<CountingWakerState>()) };
        state.wakes.fetch_add(1, Ordering::SeqCst);
        state.live_clones.fetch_sub(1, Ordering::SeqCst);
    },
    |data| {
        let state = unsafe { &*data.cast::<CountingWakerState>() };
        state.wakes.fetch_add(1, Ordering::SeqCst);
    },
    |data| {
        let state = unsafe { Arc::from_raw(data.cast::<CountingWakerState>()) };
        state.live_clones.fetch_sub(1, Ordering::SeqCst);
    },
);

#[test]
fn loom_waker_poll_vs_notify_no_lost_wakeup() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(0));
        let active = Arc::new(AtomicUsize::new(0));
        let (_, seq) = desc.activate(7, false);
        let wstate = CountingWakerState::new();

        let pd_n = Arc::clone(&desc);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || {
            for waiter in pd_n.notify(PollMode::Read, &active_n) {
                waiter.wake();
            }
        });

        let (res, _) = {
            let waker = CountingWakerState::into_waker(&wstate);
            desc.poll_waker_ready(PollMode::Read, Some(seq), None, 0, &waker, &active)
        };
        notifier.join().unwrap();

        let wakes = wstate.wakes.load(Ordering::SeqCst);
        match res {
            Poll::Ready(Ok(())) => assert_eq!(wakes, 0, "cannot both consume READY and wake"),
            Poll::Pending => assert_eq!(wakes, 1, "a waiter MUST be woken by concurrent notify"),
            Poll::Ready(Err(err)) => panic!("descriptor was not closed: {err}"),
        }
        assert_eq!(wstate.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_waker_poll_clear_vs_notify_no_leak_no_double_free() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(2));
        let active = Arc::new(AtomicUsize::new(0));
        let (_, seq) = desc.activate(11, false);
        let wstate = CountingWakerState::new();

        let (poll_res, waiter_id) = {
            let waker = CountingWakerState::into_waker(&wstate);
            desc.poll_waker_ready(PollMode::Read, Some(seq), None, 0, &waker, &active)
        };
        assert!(matches!(poll_res, Poll::Pending));
        assert_ne!(waiter_id, 0);
        assert_eq!(active.load(Ordering::SeqCst), 1);

        let pd_n = Arc::clone(&desc);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || {
            let waiters = pd_n.notify(PollMode::Read, &active_n);
            if let Some(w) = waiters.into_iter().next() {
                w.wake();
                true
            } else {
                false
            }
        });

        let cleared = desc.clear_waker(PollMode::Read, Some(seq), waiter_id, &active);
        let woken = notifier.join().unwrap();

        assert!(
            cleared ^ woken,
            "exactly one of clear_waker ({cleared}) or notify ({woken}) must claim Waker"
        );
        assert_eq!(wstate.wakes.load(Ordering::SeqCst), usize::from(woken));
        assert_eq!(
            wstate.live_clones.load(Ordering::SeqCst),
            0,
            "zero leaked Waker clones"
        );
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_waker_poll_vs_close_never_parks_on_closed() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(4));
        let active = Arc::new(AtomicUsize::new(0));
        let (_, seq) = desc.activate(13, false);
        let wstate = CountingWakerState::new();

        let pd_c = Arc::clone(&desc);
        let active_c = Arc::clone(&active);
        let closer = thread::spawn(move || {
            assert_eq!(pd_c.mark_closed(seq), CloseOutcome::MarkedClosed);
            let drained = pd_c.drain_on_close(&active_c);
            let mut woke = false;
            for w in drained {
                w.wake();
                woke = true;
            }
            woke
        });

        let (res, _) = {
            let waker = CountingWakerState::into_waker(&wstate);
            desc.poll_waker_ready(PollMode::Read, Some(seq), None, 0, &waker, &active)
        };
        let closer_woke = closer.join().unwrap();

        assert!(
            matches!(res, Poll::Ready(Err(_))) || closer_woke,
            "waiter parked on closed descriptor: res={res:?}, closer_woke={closer_woke}"
        );
        let _ = desc.release_ref_raw();
        desc.reset_for_recycle(&active);
        assert_eq!(wstate.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_lifecycle_in_flight_refcount_defers_close_until_zero() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(5));
        let (_, seq) = desc.activate(14, false);
        let in_syscall = Arc::new(AtomicBool::new(false));
        let fd_closed = Arc::new(AtomicBool::new(false));
        let close_count = Arc::new(AtomicUsize::new(0));

        let pd_s = Arc::clone(&desc);
        let in_s = Arc::clone(&in_syscall);
        let fd_c_s = Arc::clone(&fd_closed);
        let cc_s = Arc::clone(&close_count);
        let reader = thread::spawn(move || {
            if pd_s.try_acquire_ref(seq) {
                in_s.store(true, Ordering::SeqCst);
                assert!(
                    !fd_c_s.load(Ordering::SeqCst),
                    "FD must NEVER be closed while in_flight syscall holds ref"
                );
                in_s.store(false, Ordering::SeqCst);
                if pd_s.release_ref_raw() {
                    assert!(!in_s.load(Ordering::SeqCst));
                    fd_c_s.store(true, Ordering::SeqCst);
                    cc_s.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        assert_eq!(desc.mark_closed(seq), CloseOutcome::MarkedClosed);
        if desc.release_ref_raw() {
            assert!(
                !in_syscall.load(Ordering::SeqCst),
                "close fired while syscall was in flight"
            );
            fd_closed.store(true, Ordering::SeqCst);
            close_count.fetch_add(1, Ordering::SeqCst);
        }

        reader.join().unwrap();
        assert_eq!(
            close_count.load(Ordering::SeqCst),
            1,
            "final close must execute exactly once"
        );
        // Stale close and stale `try_acquire_ref` MUST both fail!
        assert_eq!(desc.mark_closed(seq), CloseOutcome::StaleOrAlreadyClosed);
        assert!(!desc.try_acquire_ref(seq));
    });
}

#[test]
fn loom_full_duplex_read_write_independence() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(6));
        let active = Arc::new(AtomicUsize::new(0));
        let (_, seq) = desc.activate(15, false);
        let w_read = CountingWakerState::new();
        let w_write = CountingWakerState::new();

        let pd2 = Arc::clone(&desc);
        let active2 = Arc::clone(&active);
        let w_write_t = Arc::clone(&w_write);
        let peer = thread::spawn(move || {
            let (pw, _) = {
                let w = CountingWakerState::into_waker(&w_write_t);
                pd2.poll_waker_ready(PollMode::Write, Some(seq), None, 0, &w, &active2)
            };
            for waiter in pd2.notify(PollMode::Read, &active2) {
                waiter.wake();
            }
            pw.is_ready()
        });

        let (pr, _) = {
            let w = CountingWakerState::into_waker(&w_read);
            desc.poll_waker_ready(PollMode::Read, Some(seq), None, 0, &w, &active)
        };
        for waiter in desc.notify(PollMode::Write, &active) {
            waiter.wake();
        }
        let write_was_ready = peer.join().unwrap();

        assert!(pr.is_ready() || w_read.wakes.load(Ordering::SeqCst) == 1);
        assert!(write_was_ready || w_write.wakes.load(Ordering::SeqCst) == 1);
        assert_eq!(w_read.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(w_write.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_multi_waiter_both_woken_on_single_edge() {
    loom::model(|| {
        let desc = Arc::new(PollDescriptor::new_inactive(7));
        let active = Arc::new(AtomicUsize::new(0));
        let (_, seq) = desc.activate(16, false);
        let obs_gen = desc.prepare(PollMode::Read);
        let w1 = CountingWakerState::new();
        let w2 = CountingWakerState::new();

        let pd_t = Arc::clone(&desc);
        let active_t = Arc::clone(&active);
        let w2_t = Arc::clone(&w2);
        let t2 = thread::spawn(move || {
            let waker = CountingWakerState::into_waker(&w2_t);
            pd_t.poll_waker_ready(
                PollMode::Read,
                Some(seq),
                Some(obs_gen),
                0,
                &waker,
                &active_t,
            )
            .0
            .is_ready()
        });

        let pd_n = Arc::clone(&desc);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || {
            for waiter in pd_n.notify(PollMode::Read, &active_n) {
                waiter.wake();
            }
        });

        let r1 = {
            let waker = CountingWakerState::into_waker(&w1);
            desc.poll_waker_ready(PollMode::Read, Some(seq), Some(obs_gen), 0, &waker, &active)
                .0
                .is_ready()
        };
        let r2 = t2.join().unwrap();
        notifier.join().unwrap();

        assert!(
            r1 || w1.wakes.load(Ordering::SeqCst) == 1,
            "waiter 1 stranded!"
        );
        assert!(
            r2 || w2.wakes.load(Ordering::SeqCst) == 1,
            "waiter 2 stranded!"
        );
        assert_eq!(w1.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(w2.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}
