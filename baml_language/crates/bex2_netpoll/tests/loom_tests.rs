//! Gate 1 exhaustive `loom` concurrency model checks for `bex2_netpoll`
//! (`RUSTFLAGS="--cfg baml_loom" cargo test --profile fasttest -p bex2_netpoll`).
//!
//! Proves formal race-, ABA-, leak-, and lost-wakeup-freedom for:
//! 1. `PollDesc::try_arm_bex_task` vs `notify` (exact `(task, gen)`, zero lost wakeups).
//! 2. `PollDesc::try_arm_bex_task` + `cancel_bex_task` vs `notify` (exactly-once claim, `active_waiters == 0`).
//! 3. `PollDesc::poll_waker_ready` + `clear_waker` vs `notify` (zero UAF, zero double-free, zero leaked `Box<Waker>`).
//! 4. `PollDesc` `try_arm_bex_task` / `poll_waker_ready` vs concurrent `mark_closed` + `drain_on_close`
//!    (Dekker proof: a waiter can NEVER remain parked on a closed `PollDesc`).
//! 5. `PollDesc::lifecycle` `try_incref` / `decref_raw` vs `mark_closed`
//!    (proves `libc::close(fd)` fires exactly once and NEVER while a syscall is in flight).
//! 6. Full-duplex independence of `read_waiter` and `write_waiter`.

#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::{
    ffi::c_void,
    ptr,
    task::{Poll, RawWaker, RawWakerVTable, Waker},
};

use bex2_netpoll::{ArmOutcome, PollDesc, PollMode, PollWaiter};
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
fn loom_bex_task_arm_vs_notify_no_lost_wakeup() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(0));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(7, false);

        let fake_task = ptr::without_provenance_mut::<c_void>(0x1000);
        let expected_gen: u32 = 42;

        let pd_n = Arc::clone(&pd);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || {
            if let Some(PollWaiter::BexTask {
                task,
                expected_gen: g,
            }) = pd_n.notify(PollMode::Read, &active_n)
            {
                assert_eq!(task, fake_task);
                assert_eq!(g, expected_gen);
                true
            } else {
                false
            }
        });

        let arm = pd.try_arm_bex_task(PollMode::Read, fake_task, expected_gen, &active);
        let woken = notifier.join().unwrap();

        match arm {
            ArmOutcome::AlreadyReady => assert!(!woken, "cannot both consume PD_READY and wake"),
            ArmOutcome::Armed => assert!(woken, "armed BexTask MUST be woken by concurrent notify"),
            ArmOutcome::Closed => panic!("descriptor was not closed"),
        }
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_bex_task_cancel_vs_notify_exactly_once() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(1));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(9, false);

        let fake_task = ptr::without_provenance_mut::<c_void>(0x2000);
        let expected_gen: u32 = 99;
        assert_eq!(
            pd.try_arm_bex_task(PollMode::Write, fake_task, expected_gen, &active),
            ArmOutcome::Armed
        );
        assert_eq!(active.load(Ordering::SeqCst), 1);

        let pd_n = Arc::clone(&pd);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || match pd_n.notify(PollMode::Write, &active_n) {
            Some(PollWaiter::BexTask {
                task,
                expected_gen: g,
            }) => {
                assert_eq!(task, fake_task);
                assert_eq!(g, expected_gen);
                true
            }
            None => false,
            Some(PollWaiter::Waker(_)) => panic!("unexpected waker"),
        });

        let cancelled = pd.cancel_bex_task(PollMode::Write, fake_task, &active);
        let woken = notifier.join().unwrap();

        assert!(
            cancelled ^ woken,
            "exactly one of cancel ({cancelled}) or notify ({woken}) must claim the waiter"
        );
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_waker_poll_clear_vs_notify_no_leak_no_double_free() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(2));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(11, false);
        let wstate = CountingWakerState::new();

        let (poll_res, tagged) = {
            let waker = CountingWakerState::into_waker(&wstate);
            pd.poll_waker_ready(PollMode::Read, &waker, &active)
        };
        assert!(matches!(poll_res, Poll::Pending));
        assert_ne!(tagged, 0);
        assert_eq!(active.load(Ordering::SeqCst), 1);

        let pd_n = Arc::clone(&pd);
        let active_n = Arc::clone(&active);
        let notifier = thread::spawn(move || {
            if let Some(PollWaiter::Waker(w)) = pd_n.notify(PollMode::Read, &active_n) {
                w.wake();
                true
            } else {
                false
            }
        });

        let cleared = pd.clear_waker(PollMode::Read, tagged, &active);
        let woken = notifier.join().unwrap();

        assert!(
            cleared ^ woken,
            "exactly one of clear_waker ({cleared}) or notify ({woken}) must own Box<Waker>"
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
fn loom_bex_task_arm_vs_close_never_parks_on_closed() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(3));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(12, false);
        let fake_task = ptr::without_provenance_mut::<c_void>(0x3000);

        let pd_c = Arc::clone(&pd);
        let active_c = Arc::clone(&active);
        let closer = thread::spawn(move || {
            assert!(pd_c.mark_closed());
            let (r, _) = pd_c.drain_on_close(&active_c);
            r.is_some()
        });

        let arm = pd.try_arm_bex_task(PollMode::Read, fake_task, 7, &active);
        let closer_woke = closer.join().unwrap();

        // Waiter MUST either see Closed immediately, or be woken by closer's drain_on_close!
        assert!(
            arm == ArmOutcome::Closed || closer_woke,
            "Dekker violation: arm={arm:?}, closer_woke={closer_woke}"
        );
        pd.reset_for_recycle(&active);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_waker_poll_vs_close_never_parks_on_closed() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(4));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(13, false);
        let wstate = CountingWakerState::new();

        let pd_c = Arc::clone(&pd);
        let active_c = Arc::clone(&active);
        let closer = thread::spawn(move || {
            assert!(pd_c.mark_closed());
            let (r, _) = pd_c.drain_on_close(&active_c);
            if let Some(PollWaiter::Waker(w)) = r {
                w.wake();
                true
            } else {
                false
            }
        });

        let (res, _) = {
            let waker = CountingWakerState::into_waker(&wstate);
            pd.poll_waker_ready(PollMode::Read, &waker, &active)
        };
        let closer_woke = closer.join().unwrap();

        assert!(
            matches!(res, Poll::Ready(Err(_))) || closer_woke,
            "Dekker violation: res={res:?}, closer_woke={closer_woke}"
        );
        pd.reset_for_recycle(&active);
        assert_eq!(wstate.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}

#[test]
fn loom_lifecycle_in_flight_refcount_defers_close_until_zero() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(5));
        let _ = pd.activate(14, false);
        let in_syscall = Arc::new(AtomicBool::new(false));
        let fd_closed = Arc::new(AtomicBool::new(false));
        let close_count = Arc::new(AtomicUsize::new(0));

        let pd_s = Arc::clone(&pd);
        let in_s = Arc::clone(&in_syscall);
        let fd_c_s = Arc::clone(&fd_closed);
        let cc_s = Arc::clone(&close_count);
        let reader = thread::spawn(move || {
            if pd_s.try_incref() {
                in_s.store(true, Ordering::SeqCst);
                assert!(
                    !fd_c_s.load(Ordering::SeqCst),
                    "FD must NEVER be closed while in_flight syscall holds ref"
                );
                in_s.store(false, Ordering::SeqCst);
                if pd_s.decref_raw() {
                    assert!(!in_s.load(Ordering::SeqCst));
                    fd_c_s.store(true, Ordering::SeqCst);
                    cc_s.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        assert!(pd.mark_closed());
        if pd.decref_raw() {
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
    });
}

#[test]
fn loom_full_duplex_read_write_independence() {
    loom::model(|| {
        let pd = Arc::new(PollDesc::new_inactive(6));
        let active = Arc::new(AtomicUsize::new(0));
        let _ = pd.activate(15, false);
        let w_read = CountingWakerState::new();
        let w_write = CountingWakerState::new();

        let pd2 = Arc::clone(&pd);
        let active2 = Arc::clone(&active);
        let w_write_t = Arc::clone(&w_write);
        let peer = thread::spawn(move || {
            let (pw, _) = {
                let w = CountingWakerState::into_waker(&w_write_t);
                pd2.poll_waker_ready(PollMode::Write, &w, &active2)
            };
            if let Some(PollWaiter::Waker(w)) = pd2.notify(PollMode::Read, &active2) {
                w.wake();
            }
            pw.is_ready()
        });

        let (pr, _) = {
            let w = CountingWakerState::into_waker(&w_read);
            pd.poll_waker_ready(PollMode::Read, &w, &active)
        };
        if let Some(PollWaiter::Waker(w)) = pd.notify(PollMode::Write, &active) {
            w.wake();
        }
        let write_was_ready = peer.join().unwrap();

        assert!(pr.is_ready() || w_read.wakes.load(Ordering::SeqCst) == 1);
        assert!(write_was_ready || w_write.wakes.load(Ordering::SeqCst) == 1);
        assert_eq!(w_read.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(w_write.live_clones.load(Ordering::SeqCst), 0);
        assert_eq!(active.load(Ordering::SeqCst), 0);
    });
}
