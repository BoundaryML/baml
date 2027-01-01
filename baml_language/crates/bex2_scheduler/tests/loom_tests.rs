#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::ptr;

use bex2_scheduler::{
    BexTask, CANCEL_INLINE_MAX, CancelNode, CancelTokenInner, ChaseLevDeque, IDLE_EMPTY,
    OSWorkerParker, PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome, WakeFlag,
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

type Node = Arc<CancelNode>;

fn cancel_model(preemptions: usize, f: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(preemptions);
    builder.check(f);
}

/// A live node whose task pointer is `i`.
fn node(i: usize) -> Node {
    let node = Arc::new(CancelNode::new(ptr::without_provenance_mut::<BexTask>(i)));
    node.activate(1);
    node
}

fn raw(node: &Node) -> *mut CancelNode {
    Arc::as_ptr(node).cast_mut()
}

// SAFETY, for the four below: the nodes never move, and the models keep them
// alive until every thread has joined.
fn link(parent: &Node, child: &Node, shard: usize) {
    unsafe { CancelNode::link_child(raw(parent), raw(child), shard, &mut Vec::new()) };
}

fn cancel(node: &Node) {
    unsafe { CancelNode::cancel_subtree(raw(node), 1, &mut Vec::new()) };
}

fn finish(node: &Node) {
    unsafe { CancelNode::finish(raw(node), &mut Vec::new()) };
}

fn attach(node: &Node, token: &std::sync::Arc<CancelTokenInner>) {
    assert!(unsafe { CancelNode::attach_ext_token(raw(node), 1, token, &mut Vec::new()) });
}

/// Fires `token` as the scheduler does. `nodes[i]` has the task pointer `i + 1`.
fn fire(token: &std::sync::Arc<CancelTokenInner>, nodes: &[&Node]) {
    let mut tasks = Vec::new();
    token.fire(&mut tasks);
    for (task, _) in tasks {
        cancel(nodes[task.addr() - 1]);
    }
}

fn spawn(node: &Node, f: fn(&Node)) -> thread::JoinHandle<()> {
    let node = Arc::clone(node);
    thread::spawn(move || f(&node))
}

/// Links as many children to `parent` as its own list takes.
fn fill_inline(parent: &Node) -> Vec<Node> {
    let children: Vec<_> = (0..CANCEL_INLINE_MAX).map(|i| node(200 + i)).collect();
    for child in &children {
        link(parent, child, 0);
    }
    assert!(!parent.is_sharded());
    children
}

/// One child is linked, which is the first to need the shards, while another
/// finishes and the parent is cancelled.
#[test]
fn loom_cancel_node_shard_promotion_unlink_and_cascade() {
    cancel_model(2, || {
        let parent = node(100);
        let children = fill_inline(&parent);
        let extra = node(300);

        let (p, c) = (Arc::clone(&parent), Arc::clone(&extra));
        let linking = thread::spawn(move || link(&p, &c, 3));
        let finishing = spawn(&children[0], finish);
        cancel(&parent);
        linking.join().unwrap();
        finishing.join().unwrap();

        assert!(parent.is_cancelled());
        for child in &children[1..] {
            assert!(child.is_cancelled(), "a linked child was not cancelled");
        }
        assert!(extra.is_cancelled(), "the new child was not cancelled");
    });
}

/// A node, its child and a cancellation of it all race. The grandchild, which
/// is left, must be cancelled if the node was.
#[test]
fn loom_cancel_node_finish_races_with_child_unlink_and_cancel() {
    cancel_model(3, || {
        let (parent, child, grandchild) = (node(1), node(2), node(3));
        link(&parent, &child, 0);
        link(&child, &grandchild, 0);
        let finishing = spawn(&child, finish);
        let cancelling = spawn(&parent, cancel);
        finish(&parent);
        finishing.join().unwrap();
        cancelling.join().unwrap();
        assert_eq!(parent.is_cancelled(), grandchild.is_cancelled());
    });
}

#[test]
fn loom_cancel_races_middle_finish() {
    cancel_model(3, || {
        let (top, middle, bottom) = (node(1), node(2), node(3));
        link(&top, &middle, 0);
        link(&middle, &bottom, 0);
        let finishing = spawn(&middle, finish);
        cancel(&top);
        finishing.join().unwrap();
        assert!(bottom.is_cancelled());
    });
}

#[test]
fn loom_adjacent_finishes_then_cancel() {
    cancel_model(3, || {
        let (top, upper, lower, bottom) = (node(1), node(2), node(3), node(4));
        link(&top, &upper, 0);
        link(&upper, &lower, 0);
        link(&lower, &bottom, 0);
        let finishing = spawn(&lower, finish);
        finish(&upper);
        finishing.join().unwrap();
        cancel(&top);
        assert!(bottom.is_cancelled());
    });
}

#[test]
fn loom_adjacent_finishes_race_cancel() {
    cancel_model(3, || {
        let (top, upper, lower, bottom) = (node(1), node(2), node(3), node(4));
        link(&top, &upper, 0);
        link(&upper, &lower, 0);
        link(&lower, &bottom, 0);
        let finishing = [spawn(&lower, finish), spawn(&upper, finish)];
        cancel(&top);
        for thread in finishing {
            thread.join().unwrap();
        }
        assert!(bottom.is_cancelled());
    });
}

#[test]
fn loom_sharded_link_races_cancel() {
    cancel_model(3, || {
        let (parent, first, second) = (node(100), node(1), node(2));
        let children = fill_inline(&parent);
        let cancelling = spawn(&parent, cancel);
        link(&parent, &first, 0);
        link(&parent, &second, 1);
        cancelling.join().unwrap();
        assert!(children.iter().all(|child| child.is_cancelled()));
        assert!(first.is_cancelled() && second.is_cancelled());
    });
}

/// The finishing node is on a shard of its parent, and has shards of its own.
#[test]
fn loom_sharded_finish_races_cancel() {
    cancel_model(2, || {
        let (top, middle, bottom) = (node(100), node(101), node(1));
        let _siblings = fill_inline(&top);
        link(&top, &middle, 1);
        let children = fill_inline(&middle);
        link(&middle, &bottom, 0);
        let finishing = spawn(&middle, finish);
        cancel(&top);
        finishing.join().unwrap();
        assert!(children.iter().all(|child| child.is_cancelled()));
        assert!(bottom.is_cancelled());
    });
}

/// Cancelling a node that has finished must not reach a child it adopts late.
#[test]
fn loom_cancel_after_finish_spares_adopted_child() {
    cancel_model(3, || {
        let (top, upper, lower, bottom) = (node(1), node(2), node(3), node(4));
        link(&top, &upper, 0);
        link(&upper, &lower, 0);
        link(&lower, &bottom, 0);
        finish(&upper);
        let finishing = spawn(&lower, finish);
        cancel(&upper);
        finishing.join().unwrap();
        assert!(!bottom.is_cancelled());
        cancel(&top);
        assert!(bottom.is_cancelled());
    });
}

#[test]
fn loom_token_survives_adjacent_finishes() {
    cancel_model(3, || {
        let token = CancelTokenInner::new();
        let (upper, lower, bottom) = (node(1), node(2), node(3));
        link(&upper, &lower, 0);
        link(&lower, &bottom, 0);
        attach(&upper, &token);
        let finishing = spawn(&lower, finish);
        finish(&upper);
        finishing.join().unwrap();
        fire(&token, &[&upper, &lower, &bottom]);
        assert!(bottom.is_cancelled());
    });
}

#[test]
fn loom_token_fire_races_finish() {
    cancel_model(3, || {
        let token = CancelTokenInner::new();
        let (upper, lower, bottom) = (node(1), node(2), node(3));
        link(&upper, &lower, 0);
        link(&lower, &bottom, 0);
        attach(&upper, &token);
        let finishing = spawn(&upper, finish);
        fire(&token, &[&upper, &lower, &bottom]);
        finishing.join().unwrap();
        assert!(lower.is_cancelled() && bottom.is_cancelled());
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
