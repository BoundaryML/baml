#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::{cell::UnsafeCell as StdCell, ptr, sync::atomic::AtomicI64 as StdAtomicI64};

use bex2_heap_types::Value;
use bex2_scheduler::{
    BexTask, CANCEL_INLINE_MAX, CancelNode, CancelTokenInner, ChaseLevDeque, IDLE_EMPTY,
    NativeFutureState, OSWorkerParker, PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome,
    StateWord, WaiterNode, WaiterTarget, WakeFlag,
    future::{link_waiter, settle_waiters, unlink_waiter},
};
use loom::{
    cell::UnsafeCell,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, fence},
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

/// The state word as the scheduler uses it. Its lock bit is a spin loop, which
/// loom can follow with two threads but not with three.
struct SpinWord(AtomicU64);

impl StateWord for SpinWord {
    fn get(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
    fn replace(&self, old: u64, new: u64) -> bool {
        self.0
            .compare_exchange(old, new, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
    fn set(&self, state: u64) {
        self.0.store(state, Ordering::SeqCst);
    }
    fn wait(&self, _spins: u32) {
        thread::yield_now();
    }
}

/// The same word behind a loom mutex, which is held as long as the lock bit is,
/// so that nobody ever spins on the bit.
struct GatedWord {
    word: SpinWord,
    gate: Mutex<()>,
    held: StdCell<Option<MutexGuard<'static, ()>>>,
}

// SAFETY: `held` is accessed only by the thread that holds `gate`.
unsafe impl Send for GatedWord {}
// SAFETY: As above.
unsafe impl Sync for GatedWord {}

impl StateWord for GatedWord {
    fn get(&self) -> u64 {
        // The first step of `lock`: take the gate before looking at the word, and
        // keep it only if the word can be locked.
        let gate = self.gate.lock().unwrap();
        let state = self.word.get();
        if state & 3 == 0 {
            // SAFETY: This thread holds `gate`. `set` drops the guard before the
            // word can be dropped.
            unsafe {
                *self.held.get() = Some(std::mem::transmute::<
                    MutexGuard<'_, ()>,
                    MutexGuard<'static, ()>,
                >(gate));
            }
        }
        state
    }
    fn replace(&self, old: u64, new: u64) -> bool {
        self.word.replace(old, new)
    }
    fn set(&self, state: u64) {
        self.word.set(state);
        // SAFETY: This thread holds `gate`, since it locked the word.
        drop(unsafe { (*self.held.get()).take() });
    }
    fn wait(&self, _spins: u32) {
        unreachable!("the gate keeps others away from a locked word");
    }
}

struct ModelFuture<W> {
    state: W,
    value: UnsafeCell<u64>,
}

// SAFETY: `value` is what the models check: loom reports a racing access.
unsafe impl<W: Send> Send for ModelFuture<W> {}
// SAFETY: As above.
unsafe impl<W: Sync> Sync for ModelFuture<W> {}

fn spin_future() -> Arc<ModelFuture<SpinWord>> {
    Arc::new(ModelFuture {
        state: SpinWord(AtomicU64::new(0)),
        value: UnsafeCell::new(0),
    })
}

fn gated_future() -> Arc<ModelFuture<GatedWord>> {
    Arc::new(ModelFuture {
        state: GatedWord {
            word: SpinWord(AtomicU64::new(0)),
            gate: Mutex::new(()),
            held: StdCell::new(None),
        },
        value: UnsafeCell::new(0),
    })
}

/// Settles `future` and returns how many tasks that woke.
fn settle(future: &ModelFuture<impl StateWord>) -> usize {
    let mut woken = 0;
    let publish = || future.value.with_mut(|value| unsafe { *value = 42 });
    assert!(unsafe { settle_waiters(&future.state, 1, publish, |_, _| woken += 1) });
    woken
}

fn waiter(first_of: Option<(*const StdAtomicI64, i64)>) -> *mut WaiterNode {
    let target = WaiterTarget::Task {
        task: ptr::null_mut(),
        generation: 1,
        first_of,
    };
    Box::into_raw(Box::new(WaiterNode::new(Value::NULL, target)))
}

/// Ends the wait of `node` and frees it at once, as a task may.
unsafe fn end_wait(future: &ModelFuture<impl StateWord>, node: *mut WaiterNode) -> bool {
    unsafe {
        let pending = unlink_waiter(&future.state, node);
        (*node).race.with_mut(|_| ());
        drop(Box::from_raw(node));
        pending
    }
}

#[test]
fn loom_future_wait_ends_while_the_future_settles() {
    loom::model(|| {
        let future = spin_future();
        let node = waiter(None);
        assert!(unsafe { link_waiter(&future.state, node) });
        let settler = {
            let future = Arc::clone(&future);
            thread::spawn(move || settle(&future))
        };
        let pending = unsafe { end_wait(&future, node) };
        if !pending {
            future.value.with(|value| assert_eq!(unsafe { *value }, 42));
        }
        let woken = settler.join().unwrap();
        assert_eq!(woken, usize::from(!pending));
    });
}

#[test]
fn loom_future_wait_starts_while_the_future_settles() {
    loom::model(|| {
        let future = spin_future();
        let settler = {
            let future = Arc::clone(&future);
            thread::spawn(move || settle(&future))
        };
        let node = waiter(None);
        let linked = unsafe { link_waiter(&future.state, node) };
        assert_eq!(settler.join().unwrap(), usize::from(linked));
        assert!(!unsafe { end_wait(&future, node) });
    });
}

#[test]
fn loom_future_callback_runs_once() {
    unsafe extern "C" fn count(ctx: *mut std::ffi::c_void) {
        unsafe { &*ctx.cast::<AtomicUsize>() }.fetch_add(1, Ordering::SeqCst);
    }
    loom::model(|| {
        let future = spin_future();
        let calls = Arc::new(AtomicUsize::new(0));
        let settler = {
            let future = Arc::clone(&future);
            thread::spawn(move || settle(&future))
        };
        let target = WaiterTarget::Callback {
            run: count,
            ctx: Arc::as_ptr(&calls).cast_mut().cast(),
        };
        let node = Box::into_raw(Box::new(WaiterNode::new(Value::NULL, target)));
        let linked = unsafe { link_waiter(&future.state, node) };
        if !linked {
            drop(unsafe { Box::from_raw(node) });
        }
        assert_eq!(settler.join().unwrap(), 0, "a callback is no task");
        assert_eq!(calls.load(Ordering::SeqCst), usize::from(linked));
    });
}

#[test]
fn loom_two_future_waits_end_while_the_future_settles() {
    loom::model(|| {
        let future = gated_future();
        let nodes = [waiter(None), waiter(None)];
        for node in nodes {
            assert!(unsafe { link_waiter(&future.state, node) });
        }
        let [first, second] = nodes.map(|node| node as usize);
        let other = {
            let future = Arc::clone(&future);
            thread::spawn(move || unsafe { end_wait(&future, first as *mut WaiterNode) })
        };
        let settler = {
            let future = Arc::clone(&future);
            thread::spawn(move || settle(&future))
        };
        let pending = [
            unsafe { end_wait(&future, second as *mut WaiterNode) },
            other.join().unwrap(),
        ];
        let settled_first = pending.into_iter().filter(|pending| !pending).count();
        assert_eq!(settler.join().unwrap(), settled_first);
    });
}

/// The wait ends at any point of two settlements. Neither may touch the winner after
/// that, since the task may already be waiting for something else.
#[test]
fn loom_wait_for_the_first_of_two_futures_has_one_winner() {
    loom::model(|| {
        let futures = [gated_future(), gated_future()];
        let winner = Box::new(StdAtomicI64::new(-1));
        let nodes = [0, 1].map(|i| waiter(Some((&raw const *winner, i))));
        for (future, node) in futures.iter().zip(nodes) {
            assert!(unsafe { link_waiter(&future.state, node) });
        }
        let settlers = futures.clone().map(|f| thread::spawn(move || settle(&f)));
        for (future, node) in futures.iter().zip(nodes) {
            unsafe { end_wait(future, node) };
        }
        let seen = winner.load(Ordering::SeqCst);
        let woken: usize = settlers.into_iter().map(|s| s.join().unwrap()).sum();
        assert_eq!(winner.load(Ordering::SeqCst), seen);
        assert_eq!(woken, usize::from(seen >= 0));
    });
}

struct ModelNativeFuture {
    state: NativeFutureState,
    queued: AtomicUsize,
    /// What the future waits for: relaxed, so only a wakeup makes them visible.
    ready: [AtomicBool; 2],
    polling: AtomicBool,
}

impl ModelNativeFuture {
    fn wake(&self, cancel: bool) {
        if self.state.wake(cancel) {
            self.queued.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Runs the task as a worker that took it from a queue.
    fn run(&self) {
        while let Some(cancelled) = self.state.start() {
            assert!(!self.polling.swap(true, Ordering::Relaxed), "two pollers");
            let ready = self.ready.iter().all(|r| r.load(Ordering::Relaxed));
            self.polling.store(false, Ordering::Relaxed);
            if cancelled || ready {
                self.state.finish();
                return;
            }
            if !self.state.pause() {
                return;
            }
        }
    }
}

fn check_native_future(cancel: bool) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(move || {
        let task = Arc::new(ModelNativeFuture {
            state: NativeFutureState::scheduled(),
            queued: AtomicUsize::new(0),
            ready: [AtomicBool::new(false), AtomicBool::new(false)],
            polling: AtomicBool::new(false),
        });
        let worker = {
            let task = Arc::clone(&task);
            thread::spawn(move || task.run())
        };
        let waker = {
            let task = Arc::clone(&task);
            thread::spawn(move || {
                task.ready[0].store(true, Ordering::Relaxed);
                task.wake(false);
            })
        };
        if !cancel {
            task.ready[1].store(true, Ordering::Relaxed);
        }
        task.wake(cancel);
        worker.join().unwrap();
        waker.join().unwrap();
        for _ in 0..task.queued.load(Ordering::Acquire) {
            task.run();
        }
        assert!(task.state.is_done(), "a wakeup was lost");
    });
}

#[test]
fn loom_native_future_wakeup_is_never_lost() {
    check_native_future(false);
}

#[test]
fn loom_native_future_cancellation_is_never_lost() {
    check_native_future(true);
}
