#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::ptr;

use bex2_scheduler::{
    BexTask, CANCEL_INLINE_MAX, CancelNode, ChaseLevDeque, IDLE_EMPTY, OSWorkerParker,
    PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome, WakeFlag,
};
use loom::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering, fence},
    },
    thread,
};

#[test]
fn loom_scheduler_park_state_delicate_dance_no_lost_wakeup() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| {
        struct Model {
            park_state: SchedulerParkState,
            parkers: [OSWorkerParker; 2],
            work_count: AtomicUsize,
            consumed: AtomicUsize,
            done: AtomicBool,
        }

        let m = Arc::new(Model {
            park_state: SchedulerParkState::new(),
            parkers: [OSWorkerParker::new(), OSWorkerParker::new()],
            work_count: AtomicUsize::new(0),
            consumed: AtomicUsize::new(0),
            done: AtomicBool::new(false),
        });

        let spawn_worker = |slot: usize, m: Arc<Model>| {
            thread::spawn(move || {
                let mut is_searching = false;
                loop {
                    if m.done.load(Ordering::Acquire) {
                        if is_searching {
                            let _ = m.park_state.stop_searching();
                        }
                        break;
                    }

                    let mut claimed = false;
                    let mut cur = m.work_count.load(Ordering::Acquire);
                    while cur > 0 {
                        match m.work_count.compare_exchange_weak(
                            cur,
                            cur - 1,
                            Ordering::AcqRel,
                            Ordering::Acquire,
                        ) {
                            Ok(_) => {
                                claimed = true;
                                break;
                            }
                            Err(actual) => cur = actual,
                        }
                    }

                    if claimed {
                        if is_searching {
                            is_searching = false;
                            if m.park_state.stop_searching() {
                                m.park_state.maybe_wake_worker(&m.parkers, || {});
                            }
                        }
                        if m.consumed.fetch_add(1, Ordering::AcqRel) + 1 == 2 {
                            m.done.store(true, Ordering::SeqCst);
                            m.park_state.wake_all_idle(&m.parkers, || {});
                        }
                        continue;
                    }

                    if !is_searching && m.park_state.try_start_searching(1) {
                        is_searching = true;
                        continue;
                    }

                    if is_searching {
                        is_searching = false;
                        if m.park_state.stop_searching() {
                            fence(Ordering::SeqCst);
                            if m.work_count.load(Ordering::SeqCst) > 0
                                || m.done.load(Ordering::SeqCst)
                            {
                                continue;
                            }
                        }
                    }

                    if m.done.load(Ordering::SeqCst) || m.work_count.load(Ordering::SeqCst) > 0 {
                        continue;
                    }

                    match m.park_state.push_idle(slot, &m.parkers) {
                        PushIdleOutcome::BecameSearching => {
                            is_searching = true;
                            continue;
                        }
                        PushIdleOutcome::PushedIdle => {}
                    }

                    if m.done.load(Ordering::SeqCst) {
                        m.park_state.wake_all_idle(&m.parkers, || {});
                        is_searching = m.parkers[slot].park();
                        continue;
                    }
                    if m.work_count.load(Ordering::SeqCst) > 0
                        && m.park_state.try_pop_self_or_wake_top(slot, &m.parkers)
                    {
                        is_searching = true;
                        continue;
                    }

                    is_searching = m.parkers[slot].park();
                }
            })
        };

        let w0 = spawn_worker(0, Arc::clone(&m));
        let w1 = spawn_worker(1, Arc::clone(&m));

        for _ in 0..2 {
            m.work_count.fetch_add(1, Ordering::Release);
            m.park_state.maybe_wake_worker(&m.parkers, || {});
        }

        w0.join().unwrap();
        w1.join().unwrap();

        assert_eq!(m.consumed.load(Ordering::SeqCst), 2);
        let snap = m.park_state.load(Ordering::SeqCst);
        assert_eq!(snap.num_searching, 0, "num_searching leaked: {snap:?}");
        assert_eq!(
            snap.idle_head, IDLE_EMPTY,
            "idle_head not drained: {snap:?}"
        );
    });
}

#[test]
fn loom_scheduler_park_state_poller_parked_no_lost_wakeup() {
    loom::model(|| {
        let park_state = Arc::new(SchedulerParkState::new());
        let parkers = Arc::new([OSWorkerParker::new()]);
        let poller_parker = Arc::new(OSWorkerParker::new());
        let work_ready = Arc::new(AtomicBool::new(false));
        let consumed = Arc::new(AtomicBool::new(false));

        let ps = Arc::clone(&park_state);
        let pp = Arc::clone(&poller_parker);
        let wr = Arc::clone(&work_ready);
        let cs = Arc::clone(&consumed);

        let worker = thread::spawn(move || {
            loop {
                if wr.load(Ordering::Acquire) {
                    cs.store(true, Ordering::Release);
                    return;
                }
                match ps.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        let _ = ps.stop_searching();
                        continue;
                    }
                    SetPollerParkedOutcome::Set => {
                        if wr.load(Ordering::SeqCst) {
                            ps.clear_poller_parked();
                            cs.store(true, Ordering::Release);
                            return;
                        }
                        let _ = pp.park();
                        ps.clear_poller_parked();
                    }
                }
            }
        });

        work_ready.store(true, Ordering::Release);
        park_state.maybe_wake_worker(&*parkers, || {
            poller_parker.unpark_plain();
        });

        worker.join().unwrap();
        assert!(consumed.load(Ordering::Acquire));
        let snap = park_state.load(Ordering::SeqCst);
        assert!(!snap.poller_parked);
        assert_eq!(snap.num_searching, 0);
    });
}

#[test]
fn loom_chase_lev_deque_batch_steal_conservation() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| {
        let victim = Arc::new(ChaseLevDeque::<usize>::new());

        for i in 1..=5 {
            assert!(victim.push_bottom(ptr::without_provenance_mut(i)).is_ok());
            assert_eq!(victim.pop_bottom(), Some(ptr::without_provenance_mut(i)));
        }

        const TOTAL: usize = 5;
        let seen: Arc<[AtomicUsize; TOTAL]> =
            Arc::new(std::array::from_fn(|_| AtomicUsize::new(0)));

        for i in 1..=2 {
            assert!(victim.push_bottom(ptr::without_provenance_mut(i)).is_ok());
        }

        let mut thieves = Vec::new();
        for _ in 0..2 {
            let v = Arc::clone(&victim);
            let s = Arc::clone(&seen);
            thieves.push(thread::spawn(move || {
                let local = ChaseLevDeque::<usize>::new();
                for _ in 0..2 {
                    if let Some(p) = v.steal_half_into(&local, |_| panic!("unexpected overflow")) {
                        let idx = p as usize - 1;
                        s[idx].fetch_add(1, Ordering::Relaxed);
                        while let Some(q) = local.pop_bottom() {
                            let q_idx = q as usize - 1;
                            s[q_idx].fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }));
        }

        for i in 3..=TOTAL {
            let item = ptr::without_provenance_mut::<usize>(i);
            assert!(victim.push_bottom(item).is_ok());
            if i == 4
                && let Some(p) = victim.pop_bottom()
            {
                let idx = p as usize - 1;
                seen[idx].fetch_add(1, Ordering::Relaxed);
            }
        }
        while let Some(p) = victim.pop_bottom() {
            let idx = p as usize - 1;
            seen[idx].fetch_add(1, Ordering::Relaxed);
        }

        for h in thieves {
            h.join().unwrap();
        }
        while let Some(p) = victim.pop_bottom() {
            let idx = p as usize - 1;
            seen[idx].fetch_add(1, Ordering::Relaxed);
        }

        for (idx, slot) in seen.iter().enumerate() {
            assert_eq!(
                slot.load(Ordering::SeqCst),
                1,
                "item {} conservation violated",
                idx + 1
            );
        }
    });
}

#[test]
fn loom_cancel_node_shard_promotion_unlink_and_cascade() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| {
        let parent = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(100)));
        parent.activate(1);

        let initial_children: Vec<Arc<CancelNode>> = (0..usize::from(CANCEL_INLINE_MAX))
            .map(|i| {
                let c = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(
                    200 + i,
                )));
                c.activate(1);
                let mut wakes = Vec::new();
                // SAFETY: Non-moving `Arc<CancelNode>` pointers alive for the entire test.
                let cancelled = unsafe {
                    CancelNode::link_child(
                        Arc::as_ptr(&parent).cast_mut(),
                        1,
                        Arc::as_ptr(&c).cast_mut(),
                        1,
                        i,
                        &mut wakes,
                    )
                };
                assert!(!cancelled);
                c
            })
            .collect();
        assert!(!parent.is_sharded());

        let extra_child = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(300)));
        extra_child.activate(1);

        let p_a = Arc::clone(&parent);
        let c_extra = Arc::clone(&extra_child);
        let t_a = thread::spawn(move || {
            let mut wakes = Vec::new();
            // SAFETY: Both nodes remain alive until after all threads join.
            let _ = unsafe {
                CancelNode::link_child(
                    Arc::as_ptr(&p_a).cast_mut(),
                    1,
                    Arc::as_ptr(&c_extra).cast_mut(),
                    1,
                    3,
                    &mut wakes,
                )
            };
        });

        let c0 = Arc::clone(&initial_children[0]);
        let t_b = thread::spawn(move || {
            // SAFETY: Node and parent remain alive until after all threads join.
            let _ = unsafe { CancelNode::unlink_from_parent(Arc::as_ptr(&c0).cast_mut()) };
        });

        let mut wakes = Vec::new();
        // SAFETY: Parent and children remain alive until after all threads join.
        let transitioned =
            unsafe { CancelNode::cancel_subtree(Arc::as_ptr(&parent).cast_mut(), 1, &mut wakes) };
        assert!(transitioned);

        t_a.join().unwrap();
        t_b.join().unwrap();

        assert!(parent.is_cancelled());
        for c in &initial_children[1..] {
            assert!(c.is_cancelled(), "still-linked child missed cascade cancel");
        }
        assert!(
            extra_child.is_cancelled(),
            "9th child linked concurrently with cancel must be cancelled"
        );
    });
}

#[test]
fn loom_cancel_node_finish_races_with_child_unlink_and_cancel() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(|| {
        let parent = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(10)));
        parent.activate(1);
        let child = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(20)));
        child.activate(1);

        let mut wakes = Vec::new();
        // SAFETY: Both nodes stay alive until after join.
        unsafe {
            CancelNode::link_child(
                Arc::as_ptr(&parent).cast_mut(),
                1,
                Arc::as_ptr(&child).cast_mut(),
                1,
                0,
                &mut wakes,
            );
        }

        let c_a = Arc::clone(&child);
        let t_a = thread::spawn(move || {
            // SAFETY: Nodes live until after join.
            let _ = unsafe { CancelNode::unlink_from_parent(Arc::as_ptr(&c_a).cast_mut()) };
        });

        let p_b = Arc::clone(&parent);
        let t_b = thread::spawn(move || {
            let mut w = Vec::new();
            // SAFETY: Nodes live until after join.
            let _ = unsafe { CancelNode::cancel_subtree(Arc::as_ptr(&p_b).cast_mut(), 1, &mut w) };
        });

        let dead_flag = AtomicBool::new(false);
        // SAFETY: Nodes live until after join.
        let _outcome = unsafe {
            CancelNode::finish_node(Arc::as_ptr(&parent).cast_mut(), || {
                dead_flag.store(true, Ordering::SeqCst);
            })
        };
        assert!(dead_flag.load(Ordering::SeqCst));

        t_a.join().unwrap();
        t_b.join().unwrap();
    });
}

// ============================================================================
// 5. WakeFlag (Async Operation Polling)
// ============================================================================

/// Two wakers, because the second one must not hide the first one's data.
#[test]
fn loom_wake_flag_poller_sees_the_data_of_every_waker() {
    loom::model(|| {
        let flag = Arc::new(WakeFlag::new());
        let data = Arc::new([AtomicBool::new(false), AtomicBool::new(false)]);
        let wakers = [0, 1].map(|i| {
            let (flag, data) = (Arc::clone(&flag), Arc::clone(&data));
            thread::spawn(move || {
                data[i].store(true, Ordering::Relaxed);
                flag.set();
            })
        });

        flag.clear();
        let seen = [0, 1].map(|i| data[i].load(Ordering::Relaxed));

        for waker in wakers {
            waker.join().unwrap();
        }
        assert!(
            flag.is_set() || seen == [true, true],
            "the poll saw {seen:?} and no wakeup is left"
        );
    });
}
