#![cfg(baml_loom)]
#![allow(unsafe_code)]

use std::{
    cell::UnsafeCell as StdCell, ptr, sync::atomic::AtomicI64 as StdAtomicI64, time::Duration,
};

use bex2_heap_types::Value;
use bex2_scheduler::{
    BexTask, CancelTokenInner, RunItem,
    internals::{
        AdmissionTable, CANCEL_INLINE_MAX, CancelNode, ChaseLevDeque, FastMutex, GlobalQueue,
        IDLE_EMPTY, NativeFutureState, Need, OSWorkerParker, ParkHost, SchedulerParkState,
        SemaphoreInner, StateWord, TASK_RUNNABLE, Ticket, TimerTarget, Timers, WaiterNode,
        WaiterTarget, WakeFlag, Watchdog, link_waiter, pack_state_gen, settle_waiters,
        unlink_waiter, wait_until, wake_waiting,
    },
};
use loom::{
    cell::UnsafeCell,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    thread,
};

/// Tasks to queue. The queue links them, so they have to be real.
struct ModelTasks(Vec<*mut BexTask>);

// SAFETY: the models only queue the tasks, and never look into them.
unsafe impl Send for ModelTasks {}
// SAFETY: As above.
unsafe impl Sync for ModelTasks {}

impl ModelTasks {
    fn new(count: usize) -> Self {
        let task = |id| Box::into_raw(Box::new(BexTask::new_free(id)));
        Self((0..u32::try_from(count).unwrap()).map(task).collect())
    }

    fn item(&self, id: usize) -> RunItem {
        RunItem::from_bex_task(self.0[id])
    }

    fn id(&self, item: RunItem) -> usize {
        let task = item.as_bex_task().unwrap();
        self.0.iter().position(|&t| t == task).unwrap()
    }
}

impl Drop for ModelTasks {
    fn drop(&mut self) {
        for &task in &self.0 {
            // SAFETY: from `Box::into_raw` in `new`.
            drop(unsafe { Box::from_raw(task) });
        }
    }
}

/// Two threads add items while two take them: every item comes out once, and those of
/// one producer in the order in which it added them.
#[test]
fn loom_global_queue_keeps_every_item_and_the_order_of_each_producer() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(|| {
        let shared = Arc::new((GlobalQueue::new(), ModelTasks::new(4)));
        let producer = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let (queue, tasks) = &*shared;
                queue.push_batch([tasks.item(0), tasks.item(1)]);
            })
        };
        let consumer = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let (queue, tasks) = &*shared;
                Vec::from_iter(queue.pop_one().map(|item| tasks.id(item)))
            })
        };
        let (queue, tasks) = &*shared;
        queue.push(tasks.item(2));
        queue.push(tasks.item(3));
        let mut extra = Vec::new();
        let first = queue.pop_batch(1, |item| {
            extra.push(tasks.id(item));
            true
        });
        let mut taken: Vec<_> = first.map(|item| tasks.id(item)).into_iter().collect();
        taken.append(&mut extra);
        producer.join().unwrap();
        let other = consumer.join().unwrap();
        let left: Vec<_> = std::iter::from_fn(|| queue.pop_one())
            .map(|item| tasks.id(item))
            .collect();
        assert!(queue.is_empty());

        let mut all = [&taken[..], &other, &left].concat();
        all.sort_unstable();
        assert_eq!(all, [0, 1, 2, 3]);
        assert!(![&[1, 0][..], &[3, 2]].contains(&&taken[..]), "{taken:?}");
        for [older, newer] in [[0, 1], [2, 3]] {
            if let Some(at) = left.iter().position(|&id| id == older) {
                assert!(
                    left[at..].contains(&newer),
                    "{newer} came out before {older}"
                );
            }
        }
    });
}

/// Workers that take items from the queue and park, on the scheduler's own code. loom
/// reports a deadlock if every worker sleeps while an item is queued.
struct WorkModel {
    park_state: SchedulerParkState,
    queue: GlobalQueue,
    tasks: ModelTasks,
    has_io_poller: bool,
    /// Whether an item keeps its worker busy until every item has a worker.
    items_block: bool,
    all_started: OSWorkerParker,
    kicks: OSWorkerParker,
    left: AtomicUsize,
}

impl WorkModel {
    fn new(workers: usize, items: usize, has_io_poller: bool, items_block: bool) -> Arc<Self> {
        Arc::new(Self {
            park_state: SchedulerParkState::new(workers),
            queue: GlobalQueue::new(),
            tasks: ModelTasks::new(items),
            has_io_poller,
            items_block,
            all_started: OSWorkerParker::new(),
            kicks: OSWorkerParker::new(),
            left: AtomicUsize::new(items),
        })
    }

    fn submit(&self, id: usize) {
        self.queue.push(self.tasks.item(id));
        self.park_state.maybe_wake_worker(self);
    }

    fn worker(&self, slot: usize) {
        let mut is_searching = false;
        while !self.is_stopping() {
            if self.queue.pop_one().is_some() {
                if std::mem::take(&mut is_searching) {
                    self.park_state.finish_search(self);
                }
                if self.left.fetch_sub(1, Ordering::SeqCst) == 1 {
                    self.park_state.wake_all_idle(self);
                    self.all_started.unpark();
                } else if self.items_block {
                    self.all_started.park(None);
                }
            } else if !is_searching && self.park_state.try_start_searching(1) {
                is_searching = true;
            } else {
                if self.park_state.give_up_search(self, &mut is_searching) {
                    self.park_state.park(slot, self);
                    is_searching = true;
                }
            }
        }
        if is_searching {
            self.park_state.stop_searching();
        }
    }

    /// Runs the workers while `items` are submitted.
    fn run(workers: usize, items: usize, has_io_poller: bool, items_block: bool) {
        let m = Self::new(workers, items, has_io_poller, items_block);
        let threads: Vec<_> = (0..workers)
            .map(|slot| {
                let m = Arc::clone(&m);
                thread::spawn(move || m.worker(slot))
            })
            .collect();
        for id in 0..items {
            m.submit(id);
        }
        for t in threads {
            t.join().unwrap();
        }
        let state = m.park_state.load(Ordering::SeqCst);
        assert_eq!(state.num_searching, 0, "a searching count leaked");
        assert_eq!(
            state.idle_head, IDLE_EMPTY,
            "a worker is still on the stack"
        );
        assert!(!state.poller_parked);
    }
}

impl ParkHost for WorkModel {
    fn is_stopping(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }

    fn has_work(&self) -> bool {
        !self.queue.is_empty()
    }

    fn has_io_poller(&self) -> bool {
        self.has_io_poller
    }

    fn needs_poller(&self) -> bool {
        false
    }

    fn poll(&self) {
        self.kicks.park(None);
    }

    fn kick_poller(&self) {
        self.kicks.unpark();
    }
}

#[test]
fn loom_scheduler_park_state_delicate_dance_no_lost_wakeup() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| WorkModel::run(2, 2, false, false));
}

/// New work wakes nobody while a worker searches. When that worker finds something else
/// that keeps it busy, it has to wake another one.
#[test]
fn loom_scheduler_park_state_long_items_run_side_by_side() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| WorkModel::run(2, 2, false, true));
}

/// The preemption monitor must not sleep through the start of a run.
#[test]
fn loom_watchdog_notices_a_run_that_starts_as_it_falls_asleep() {
    loom::model(|| {
        let shared = Arc::new((Watchdog::default(), AtomicBool::new(false)));
        let monitor = {
            let shared = Arc::clone(&shared);
            thread::spawn(move || {
                let (watchdog, is_running) = &*shared;
                while !is_running.load(Ordering::Relaxed) {
                    watchdog.sleep(|| is_running.load(Ordering::Relaxed).then_some(Duration::ZERO));
                }
            })
        };
        let (watchdog, is_running) = &*shared;
        is_running.store(true, Ordering::Relaxed);
        watchdog.wake_if_asleep();
        monitor.join().unwrap();
    });
}

#[test]
fn loom_scheduler_park_state_poller_parked_no_lost_wakeup() {
    loom::model(|| WorkModel::run(1, 1, true, false));
}

/// One worker is in the poller, and the other one on the idle stack.
#[test]
fn loom_scheduler_park_state_poller_and_idle_worker_no_lost_wakeup() {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(2);
    builder.check(|| WorkModel::run(2, 1, true, false));
}

/// A worker with nothing to do, in a process that starts to use I/O. loom reports a
/// deadlock if it sleeps anywhere but in the I/O poller.
struct IoModel {
    park_state: SchedulerParkState,
    has_io_poller: AtomicBool,
    has_polled: OSWorkerParker,
    kicks: OSWorkerParker,
    is_stopping: AtomicBool,
}

impl IoModel {
    /// Runs `main` beside the worker, and returns once the worker waits for I/O.
    fn check(has_io_poller: bool, main: impl Fn(&Self) + Sync + Send + 'static) {
        let mut builder = loom::model::Builder::new();
        builder.preemption_bound = Some(3);
        builder.check(move || {
            let m = Arc::new(Self {
                park_state: SchedulerParkState::new(1),
                has_io_poller: AtomicBool::new(has_io_poller),
                has_polled: OSWorkerParker::new(),
                kicks: OSWorkerParker::new(),
                is_stopping: AtomicBool::new(false),
            });
            let worker = {
                let m = Arc::clone(&m);
                thread::spawn(move || {
                    let mut is_searching = false;
                    while m.park_state.give_up_search(&*m, &mut is_searching) {
                        m.park_state.park(0, &*m);
                        is_searching = true;
                    }
                })
            };
            main(&m);
            m.has_polled.park(None);
            m.is_stopping.store(true, Ordering::SeqCst);
            m.park_state.wake_all_idle(&*m);
            worker.join().unwrap();
        });
    }
}

impl ParkHost for IoModel {
    fn is_stopping(&self) -> bool {
        self.is_stopping.load(Ordering::SeqCst)
    }

    fn has_work(&self) -> bool {
        false
    }

    fn has_io_poller(&self) -> bool {
        self.has_io_poller.load(Ordering::SeqCst)
    }

    fn needs_poller(&self) -> bool {
        false
    }

    fn poll(&self) {
        self.has_polled.unpark();
        self.kicks.park(None);
    }

    fn kick_poller(&self) {
        self.kicks.unpark();
    }
}

/// The first I/O may start on an `OsThread`, whose tasks never wait in the poller.
#[test]
fn loom_idle_worker_notices_a_new_io_poller() {
    IoModel::check(false, |m| {
        m.has_io_poller.store(true, Ordering::SeqCst);
        m.park_state.staff_poller(m);
    });
}

/// The preemption monitor polls too, but never waits in the poller.
#[test]
fn loom_idle_worker_takes_over_from_a_monitor_that_polled() {
    IoModel::check(true, |m| {
        if m.park_state.try_claim_poller() {
            m.park_state.release_poller(m);
            m.park_state.staff_poller(m);
        }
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
                    if let Some(p) = v.steal_half_into(&local) {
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

/// Whoever holds a `FastMutex` is alone with the value and sees what the last holder
/// wrote: loom reports a racing access. Two threads, because waiters that spin past each
/// other exceed loom's limits.
#[test]
fn loom_fast_mutex_gives_the_value_to_one_thread_at_a_time() {
    fn add(value: &UnsafeCell<usize>) {
        value.with_mut(|value| unsafe { *value += 1 });
    }
    loom::model(|| {
        let mutex = Arc::new(FastMutex::new(UnsafeCell::new(0)));
        let other = {
            let mutex = Arc::clone(&mutex);
            thread::spawn(move || {
                add(&mutex.lock());
                mutex.try_lock().map(|value| add(&value)).is_some()
            })
        };
        add(&mutex.lock());
        let tries = [
            mutex.try_lock().map(|value| add(&value)).is_some(),
            other.join().unwrap(),
        ];
        let value = mutex.try_lock().expect("nobody holds it");
        let added = 2 + tries.into_iter().filter(|&got_it| got_it).count();
        value.with(|value| assert_eq!(unsafe { *value }, added));
    });
}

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

/// Workers that only fire timers, on the code the scheduler parks with. There is no
/// preemption monitor to make up for a missed wakeup: loom reports a deadlock if every
/// worker sleeps while a timer is due.
struct TimerModel {
    park_state: SchedulerParkState,
    timers: Timers,
    /// Moves on only while a worker sleeps until a timer, and at most to `horizon`.
    now: AtomicU64,
    horizon: u64,
    kicks: OSWorkerParker,
    left: AtomicUsize,
}

impl TimerModel {
    fn new(workers: usize, horizon: u64, timers_to_fire: usize) -> Arc<Self> {
        Arc::new(Self {
            park_state: SchedulerParkState::new(workers),
            timers: Timers::new(2),
            now: AtomicU64::new(0),
            horizon,
            kicks: OSWorkerParker::new(),
            left: AtomicUsize::new(timers_to_fire),
        })
    }

    /// Uses a different heap for each deadline.
    fn arm(&self, deadline: u64) {
        let target = TimerTarget::BexTask {
            task: ptr::without_provenance_mut(16),
            task_gen: 1,
        };
        if self
            .timers
            .arm(usize::try_from(deadline).unwrap() % 2, deadline, target)
            .1
        {
            self.park_state.wake_for_earlier_timer(self);
        }
    }

    fn worker(&self, slot: usize) {
        let mut is_searching = self.park_state.try_start_searching(1);
        loop {
            let fired = self
                .timers
                .take_expired(None, self.now.load(Ordering::SeqCst))
                .len();
            if fired > 0 && self.left.fetch_sub(fired, Ordering::SeqCst) == fired {
                self.park_state.wake_all_idle(self);
            }
            if is_searching {
                self.park_state.stop_searching();
            }
            if self.is_stopping() {
                return;
            }
            self.park_state.park(slot, self);
            is_searching = true;
        }
    }

    fn spawn_worker(model: &Arc<Self>, slot: usize) -> thread::JoinHandle<()> {
        let model = Arc::clone(model);
        thread::spawn(move || model.worker(slot))
    }
}

impl ParkHost for TimerModel {
    fn is_stopping(&self) -> bool {
        self.left.load(Ordering::SeqCst) == 0
    }

    fn has_work(&self) -> bool {
        false
    }

    fn has_io_poller(&self) -> bool {
        false
    }

    fn needs_poller(&self) -> bool {
        self.timers.next_deadline() != u64::MAX
    }

    fn poll(&self) {
        let deadline = self.timers.next_deadline();
        if deadline <= self.horizon {
            self.now.fetch_max(deadline, Ordering::SeqCst);
        } else {
            self.kicks.park(None);
        }
    }

    fn kick_poller(&self) {
        self.kicks.unpark();
    }
}

fn check_timers(model: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(model);
}

/// Every check that sends a worker to sleep races with the timer being armed.
#[test]
fn loom_timer_armed_while_workers_park_is_watched() {
    check_timers(|| {
        let m = TimerModel::new(2, 1, 1);
        let workers = [0, 1].map(|slot| TimerModel::spawn_worker(&m, slot));
        m.arm(1);
        for w in workers {
            w.join().unwrap();
        }
    });
}

/// The worker may fire the first timer, and then see none, just before the second one
/// is armed. The second one is later, but is then the earliest.
#[test]
fn loom_timer_armed_while_an_earlier_one_fires_is_watched() {
    check_timers(|| {
        let m = TimerModel::new(1, 2, 2);
        m.arm(1);
        let worker = TimerModel::spawn_worker(&m, 0);
        m.arm(2);
        worker.join().unwrap();
    });
}

/// A busy worker's quick look at the poller makes the other one skip poller duty. The
/// busy one then goes on with its own work, so it has to hand the duty back.
#[test]
fn loom_timer_is_watched_after_a_busy_worker_polled() {
    check_timers(|| {
        let m = TimerModel::new(1, 1, 1);
        m.arm(1);
        let worker = TimerModel::spawn_worker(&m, 0);
        if m.park_state.try_claim_poller() {
            m.park_state.release_poller(&*m);
        }
        worker.join().unwrap();
    });
}

/// A worker sleeping until a distant timer must notice an earlier one.
#[test]
fn loom_earlier_timer_ends_the_sleep_until_a_later_one() {
    check_timers(|| {
        let m = TimerModel::new(2, 1, 1);
        m.arm(2);
        let workers = [0, 1].map(|slot| TimerModel::spawn_worker(&m, slot));
        m.arm(1);
        for w in workers {
            w.join().unwrap();
        }
    });
}

// ============================================================================
// The Wait Driver
// ============================================================================

/// A task that waits with the scheduler's own [`wait_until`] and [`wake_waiting`].
struct WaitingTask {
    state: AtomicU64,
    queued: AtomicUsize,
    cancelled: AtomicBool,
}

impl WaitingTask {
    fn new() -> Self {
        Self {
            state: AtomicU64::new(pack_state_gen(TASK_RUNNABLE, 1)),
            queued: AtomicUsize::new(0),
            cancelled: AtomicBool::new(false),
        }
    }

    fn wake(&self) {
        if wake_waiting(&self.state, 1) {
            assert_eq!(
                self.queued.fetch_add(1, Ordering::AcqRel),
                0,
                "queued twice"
            );
        }
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.wake();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// Runs the task's wait against `wakers`, resuming it whenever it is queued. Returns how
/// it ended. Once the wakers are done it must have ended: nobody would wake it again.
fn run_wait<T, S: Send + Sync + 'static>(
    model: &Arc<S>,
    task: impl Fn(&S) -> &WaitingTask,
    poll: impl Fn(&S) -> Option<T>,
    wakers: Vec<fn(&S)>,
) -> T {
    let threads: Vec<_> = wakers
        .into_iter()
        .map(|waker| {
            let model = Arc::clone(model);
            thread::spawn(move || waker(&model))
        })
        .collect();
    let task = task(model);
    let wait = || wait_until(&task.state, || poll(model), || {});
    let mut end = wait();
    for thread in threads {
        thread.join().unwrap();
    }
    while end.is_none() {
        assert_eq!(
            task.queued.swap(0, Ordering::AcqRel),
            1,
            "a wakeup was lost"
        );
        end = wait();
    }
    assert_eq!(
        task.queued.load(Ordering::Acquire),
        0,
        "woken after its wait"
    );
    end.unwrap()
}

fn check_wait(model: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(model);
}

/// A slot is granted while the task that waits for it is cancelled: the task either has
/// the slot or has given it back.
#[test]
fn loom_wait_for_a_slot_races_grant_and_cancel() {
    struct Model {
        task: WaitingTask,
        admissions: AdmissionTable,
        holder: std::sync::Arc<Ticket>,
        ticket: std::sync::Arc<Ticket>,
    }
    check_wait(|| {
        let semaphore = SemaphoreInner::new(1);
        let admissions = AdmissionTable::default();
        let request = || {
            let slot = vec![Need::Slot(std::sync::Arc::clone(&semaphore))];
            admissions.request(slot, ptr::null_mut(), 1)
        };
        let (holder, ticket) = (request(), request());
        let model = Arc::new(Model {
            task: WaitingTask::new(),
            admissions,
            holder,
            ticket,
        });
        let poll = |m: &Model| {
            let cancelled = m.task.is_cancelled();
            if m.ticket.is_granted() {
                Some(true)
            } else if cancelled {
                m.admissions.release(&m.ticket);
                Some(false)
            } else {
                None
            }
        };
        let grant = |m: &Model| {
            for _ in m.admissions.release(&m.holder) {
                m.task.wake();
            }
        };
        let granted = run_wait(&model, |m| &m.task, poll, vec![grant, |m| m.task.cancel()]);
        assert_eq!(semaphore.active_count(), usize::from(granted));
        assert_eq!(semaphore.queued_count(), 0);
    });
}

/// A future settles while the task that awaits it is cancelled.
#[test]
fn loom_wait_for_a_future_races_settle_and_cancel() {
    struct Model {
        task: WaitingTask,
        future: Arc<ModelFuture<GatedWord>>,
        node: *mut WaiterNode,
    }
    // SAFETY: `node` is used under the lock of `future`.
    unsafe impl Send for Model {}
    // SAFETY: As above.
    unsafe impl Sync for Model {}

    check_wait(|| {
        let model = Arc::new(Model {
            task: WaitingTask::new(),
            future: gated_future(),
            node: waiter(None),
        });
        let poll = |m: &Model| unsafe {
            let cancelled = m.task.is_cancelled();
            if !link_waiter(&m.future.state, m.node) {
                Some(true)
            } else if cancelled {
                Some(!unlink_waiter(&m.future.state, m.node))
            } else {
                None
            }
        };
        let settle = |m: &Model| {
            for _ in 0..settle(&m.future) {
                m.task.wake();
            }
        };
        let settled = run_wait(&model, |m| &m.task, poll, vec![settle, |m| m.task.cancel()]);
        if settled {
            model
                .future
                .value
                .with(|value| assert_eq!(unsafe { *value }, 42));
        }
        // SAFETY: the wait has ended, so nothing else uses the node.
        drop(unsafe { Box::from_raw(model.node) });
    });
}

/// Two wakers complete one asynchronous operation. Their data is relaxed, so that only
/// the wakeups make it visible to the poll.
#[test]
fn loom_wait_for_an_operation_sees_the_data_of_every_waker() {
    struct Model {
        task: WaitingTask,
        io_notified: WakeFlag,
        data: [AtomicBool; 2],
    }
    impl Model {
        fn complete(&self, part: usize) {
            self.data[part].store(true, Ordering::Relaxed);
            self.io_notified.set();
            self.task.wake();
        }
    }
    check_wait(|| {
        let model = Arc::new(Model {
            task: WaitingTask::new(),
            io_notified: WakeFlag::new(),
            data: [AtomicBool::new(false), AtomicBool::new(false)],
        });
        let poll = |m: &Model| {
            m.io_notified.clear();
            let ready = m.data.iter().all(|part| part.load(Ordering::Relaxed));
            ready.then_some(())
        };
        run_wait(
            &model,
            |m| &m.task,
            poll,
            vec![|m| m.complete(0), |m| m.complete(1)],
        );
    });
}
