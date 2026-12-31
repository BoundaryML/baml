use std::{
    cell::Cell,
    ffi::c_void,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use bex2_abi::RtPanic;
use bex2_abi::{OSWorker, ProgramInitFn, TrampolineFn};
use bex2_heap::RootVisitor;
use bex2_heap_types::Value;

use super::{
    ActiveOsWorkerGuard, BexScheduler, IoPollerOps, PollDispatchCtx, WorkerSlot, WorkerSlotGuard,
    force_major_gc, io_poller_wake_callback,
};
pub(super) use crate::stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    deque::ChaseLevDeque,
    park::{GlobalQueue, OSWorkerParker, ParkHost, SchedulerParkState, Watchdog},
    pkg_init::program_init_trampoline,
    switch::{baml_rt_finalizer_loop_trampoline, baml_rt_task_boot_trampoline, enter_task},
    task::{BexTask, RunItem},
};

const PREEMPT_SLICE_NS: u64 = 10_000_000;
/// How often the preemption monitor looks at the workers.
const PREEMPT_POLL_INTERVAL: Duration = Duration::from_millis(5);
/// How many times in a row it has to find that nothing ran before it sleeps.
const PREEMPT_QUIET_TICKS: u32 = 4;

/// How often to look for a deadlock while nothing runs.
const DEADLOCK_POLL_INTERVAL: Duration = Duration::from_secs(1);
const NETPOLL_WORKER_INTERVAL_NS: u64 = 1_000_000;
const NETPOLL_PREEMPT_MONITOR_INTERVAL_NS: u64 = 2_000_000;
/// Longest `IoPollerOps::poll_blocking` wait when no waker could be created (out of file
/// descriptors), because nothing can end that wait early (10 ms).
const NETPOLL_NO_WAKER_TIMEOUT_NS: u64 = 10_000_000;
/// Bit set on `WorkerSlotExtra::preempt_guard` when an `OSWorker` is tearing down its loop.
const PREEMPT_EXITING: usize = 1usize << (usize::BITS - 1);
/// Consecutive picks from `next_run_item` before the deque gets a turn, so tasks
/// that keep waking each other cannot starve the ones queued behind them.
const NEXT_RUN_MAX_STREAK: u8 = 3;
const DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS: u64 = 5_000;

fn finalizer_shutdown_timeout() -> Duration {
    let ms = std::env::var("BAML_FINALIZER_SHUTDOWN_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS);
    Duration::from_millis(ms)
}

/// Monotonic nanoseconds since the first call, plus one.
#[inline]
pub fn monotonic_now_ns() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    #[allow(clippy::cast_possible_truncation)]
    {
        origin.elapsed().as_nanos() as u64 + 1
    }
}

pub(super) fn default_worker_count() -> usize {
    if let Ok(raw) = std::env::var("BAML_WORKERS")
        && let Ok(parsed) = raw.parse::<usize>()
    {
        return parsed.clamp(1, 64);
    }
    thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(1)
        .clamp(1, 64)
}

#[inline]
pub(super) fn normalize_worker_count(max_workers: usize) -> usize {
    max_workers.clamp(1, 64)
}

pub(super) fn detect_migrate_stress() -> bool {
    std::env::var("BAML_MIGRATE_STRESS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

#[inline]
pub(super) fn init_task_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(stack, baml_rt_task_boot_trampoline as *const () as usize);
}

#[inline]
pub(super) fn init_finalizer_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(
        stack,
        baml_rt_finalizer_loop_trampoline as *const () as usize,
    );
}

pub(super) struct LocalCacheExtra {
    pub(super) poll_tick: u64,
    /// Consecutive items taken from `next_run_item` (see [`NEXT_RUN_MAX_STREAK`]).
    next_run_streak: u8,
    rng_state: u64,
}

impl LocalCacheExtra {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            poll_tick: 0,
            next_run_streak: 0,
            rng_state: (slot as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    #[inline]
    pub(super) fn next_rand(&mut self) -> usize {
        let mut x = self.rng_state;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng_state = x;
        #[allow(clippy::cast_possible_truncation)]
        {
            x as usize
        }
    }
}

pub(super) struct WorkerSlotExtra {
    pub(super) next_run_item: AtomicPtr<u8>,
    /// Monotonic counter incremented by the owning worker on every `enqueue_run_item`
    /// into `next_run_item` so stealers can detect active local handoffs without ABA.
    pub(super) next_run_seq: AtomicU64,
    pub(super) deque: ChaseLevDeque<u8>,
    /// Counts how often a run of a task started or ended here: odd during a run. Unlike
    /// a start time, it needs no clock.
    run_seq: AtomicU64,
    pub(super) preempt_stack_limit_ptr: AtomicPtr<AtomicUsize>,
    /// Reader refcount + `PREEMPT_EXITING` bit guarding `preempt_stack_limit_ptr` teardown.
    pub(super) preempt_guard: AtomicUsize,
}

impl WorkerSlotExtra {
    pub(super) fn new() -> Self {
        Self {
            next_run_item: AtomicPtr::new(ptr::null_mut()),
            next_run_seq: AtomicU64::new(0),
            deque: ChaseLevDeque::new(),
            run_seq: AtomicU64::new(0),
            preempt_stack_limit_ptr: AtomicPtr::new(ptr::null_mut()),
            preempt_guard: AtomicUsize::new(PREEMPT_EXITING),
        }
    }
}

/// This scheduler's own waker for `IoPollerOps::poll_blocking`.
struct IoPollerWaker {
    raw: *mut c_void,
    wake: unsafe extern "C" fn(waker: *mut c_void),
    free: unsafe extern "C" fn(waker: *mut c_void),
}

// SAFETY: `IoPollerOps` wakers may be woken and freed from any thread.
unsafe impl Send for IoPollerWaker {}
// SAFETY: `IoPollerOps::wake` is thread-safe.
unsafe impl Sync for IoPollerWaker {}

impl Drop for IoPollerWaker {
    fn drop(&mut self) {
        // SAFETY: `raw` came from the matching `waker_new` and is freed once.
        unsafe { (self.free)(self.raw) };
    }
}

/// The part of the preemption monitor that its thread shares with the scheduler. It does
/// not keep the scheduler alive.
#[derive(Default)]
struct PreemptMonitor {
    stopped: AtomicBool,
    watchdog: Watchdog,
}

impl PreemptMonitor {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        self.watchdog.wake();
    }
}

pub(super) struct SchedulerBackend {
    pub(super) self_weak: OnceLock<Weak<BexScheduler>>,
    pub(super) max_searching: u16,
    pub(super) workers_spawned: AtomicBool,
    pub(super) preempt_mon_started: AtomicBool,
    pub(super) bg_workers: Mutex<Vec<JoinHandle<()>>>,
    pub(super) preempt_mon_handle: Mutex<Option<JoinHandle<()>>>,
    pub(super) park_state: SchedulerParkState,
    pub(super) global_queue: GlobalQueue,
    /// Where the worker in the poller sleeps while no `IoPollerOps` is registered.
    pub(super) timer_parker: OSWorkerParker,
    /// Created by the first worker that parks in `IoPollerOps::poll_blocking`.
    io_poller_waker: OnceLock<IoPollerWaker>,
    preempt_mon: Arc<PreemptMonitor>,
    pub(super) root_done: AtomicBool,
    /// GC-traced pinned values for stackful host operations (e.g., dynamic package `$init` futures).
    pub(super) pinned_values: Mutex<std::collections::HashMap<u64, Vec<Value>>>,
    pub(super) next_pin_id: AtomicU64,
    /// Active `run_pinned_task_step` executions currently running on `OsThread`s.
    /// Waited to zero before `shutdown_background_workers` / `detach` unregisters GC roots.
    pub(super) active_pinned_steps: AtomicUsize,
    pub(super) pinned_step_lock: Mutex<()>,
    pub(super) pinned_step_cv: Condvar,
    /// Raw `*const AtomicUsize` addresses of active pinned `OSWorker::stack_limit()` fields
    /// so `shutdown_background_workers` / `detach` can poison tight non-allocating BAML loops
    /// running on `OsThread`s before waiting for `active_pinned_steps == 0`.
    pub(super) pinned_stack_limits: Mutex<Vec<usize>>,
}

impl SchedulerBackend {
    pub(super) fn new(max_workers: usize) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let max_searching = (max_workers / 2).max(1) as u16;
        Self {
            self_weak: OnceLock::new(),
            max_searching,
            workers_spawned: AtomicBool::new(max_workers <= 1),
            preempt_mon_started: AtomicBool::new(false),
            bg_workers: Mutex::new(Vec::new()),
            preempt_mon_handle: Mutex::new(None),
            park_state: SchedulerParkState::new(max_workers),
            global_queue: GlobalQueue::new(),
            timer_parker: OSWorkerParker::new(),
            io_poller_waker: OnceLock::new(),
            preempt_mon: Arc::new(PreemptMonitor::default()),
            root_done: AtomicBool::new(false),
            pinned_values: Mutex::new(std::collections::HashMap::new()),
            next_pin_id: AtomicU64::new(1),
            active_pinned_steps: AtomicUsize::new(0),
            pinned_step_lock: Mutex::new(()),
            pinned_step_cv: Condvar::new(),
            pinned_stack_limits: Mutex::new(Vec::new()),
        }
    }

    pub(super) fn bind_self(&self, sched: &Arc<BexScheduler>) {
        let _ = self.self_weak.set(Arc::downgrade(sched));
    }
}

impl Drop for SchedulerBackend {
    fn drop(&mut self) {
        self.preempt_mon.stop();
    }
}

pub(super) struct TaskTurn;

impl TaskTurn {
    #[inline]
    pub(super) fn begin(_worker: &mut OSWorker, _ws: Option<&WorkerSlot>) -> Self {
        Self
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn mark_run_start(&self, sched: &BexScheduler, ws: &WorkerSlot) {
        sched.begin_run(ws);
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn should_yield_continuation(
        &self,
        sched: &BexScheduler,
        _worker: &mut OSWorker,
    ) -> bool {
        sched.migrate_stress && sched.max_workers > 1
    }
}

pub enum StackfulInitOutcome {
    Pending,
    Ok,
    Cancelled,
    Threw { value: Value, context: Value },
    Failed,
}

impl BexScheduler {
    #[inline]
    pub(super) unsafe fn visit_backend_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        let mut pins = self
            .backend
            .pinned_values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for vals in pins.values_mut() {
            for v in vals.iter_mut() {
                unsafe { visitor.visit_value(&raw mut *v, false) };
            }
        }
    }

    /// Spawns a child `BexTask` executing a dynamically grafted package's `$init`
    /// (`ProgramInitFn`) with zero Rust frames on its task stack.
    ///
    /// Returns `Some((pin_id, task_handle))` where `pin_id` identifies the GC-pinned
    /// `FutureObject` and `task_handle` can be passed to [`Self::cancel_task`], or
    /// `None` if spawning failed (e.g. task slab exhaustion, with `AllocFailure`
    /// already raised on `worker`). A pre-cancelled parent returns `Some((pin_id, 0))`
    /// with a settled cancellation `FutureObject`.
    ///
    /// # Safety
    /// `init` must be a valid `ProgramInitFn` for the current target, and
    /// `worker` must be in `SAFEPOINT_RUNNING`.
    pub unsafe fn spawn_package_init_stackful(
        &self,
        worker: &mut OSWorker,
        init: ProgramInitFn,
        on_done: Box<dyn FnOnce() + Send>,
    ) -> Option<(u64, u64)> {
        let mut on_done = Some(on_done);
        let mut task_handle = 0u64;
        // SAFETY: forwarded from caller.
        let fut = unsafe {
            self.spawn_child(worker, Value::NULL, |_, child| {
                child.boot_fn = program_init_trampoline as *const () as usize;
                child.boot_args_ptr = init as usize;
                child.boot_arg_count = 0;
                task_handle = child.handle();
                child.on_done = on_done.take();
            })
        };
        // `spawn_child` returns `Value::NULL` only when allocation failed (raising
        // `AllocFailure` on `worker`); a pre-cancelled parent returns a settled
        // cancellation `FutureObject`.
        crate::future::value_as_future(fut)?;
        let pin_id = self.backend.next_pin_id.fetch_add(1, Ordering::Relaxed);
        {
            let mut pins = self
                .backend
                .pinned_values
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            pins.insert(pin_id, vec![fut]);
        }
        if let Some(cb) = on_done {
            cb();
        }
        Some((pin_id, task_handle))
    }

    /// Reads the settled outcome of a stackful package `$init` spawned by
    /// [`Self::spawn_package_init_stackful`], releasing its GC pin once settled.
    ///
    /// # Safety
    /// `worker` must be a live mutator registered on this scheduler's runtime
    /// currently in `SAFEPOINT_RUNNING` (excluding moving GC while reading the
    /// pinned `FutureObject` and until the caller roots or consumes any returned
    /// `Value`s).
    pub unsafe fn take_package_init_outcome_stackful(
        &self,
        _worker: &OSWorker,
        pin_id: u64,
    ) -> StackfulInitOutcome {
        let fut_val = {
            let pins = self
                .backend
                .pinned_values
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(vals) = pins.get(&pin_id) else {
                return StackfulInitOutcome::Failed;
            };
            vals[0]
        };
        let Some(fut_ptr) = crate::future::value_as_future(fut_val) else {
            self.release_package_init_pin(pin_id);
            return StackfulInitOutcome::Failed;
        };
        // SAFETY: `worker` is in `SAFEPOINT_RUNNING` (no moving GC can relocate
        // `fut_ptr` or its settled fields), and `fut_ptr` is GC-pinned in
        // `pinned_values` until `release_package_init_pin` below.
        let status = unsafe { crate::future::future_status(fut_ptr) };
        if status == bex2_abi::FUTURE_PENDING {
            return StackfulInitOutcome::Pending;
        }
        let outcome = if status == bex2_heap_types::FUTURE_READY {
            StackfulInitOutcome::Ok
        } else {
            let (settled_status, value, context) =
                unsafe { crate::future::future_read_settled(fut_ptr) };
            if settled_status == bex2_heap_types::FUTURE_CANCELLED && value.is_null() {
                StackfulInitOutcome::Cancelled
            } else {
                StackfulInitOutcome::Threw { value, context }
            }
        };
        self.release_package_init_pin(pin_id);
        outcome
    }

    pub fn release_package_init_pin(&self, pin_id: u64) {
        let mut pins = self
            .backend
            .pinned_values
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        pins.remove(&pin_id);
    }

    #[inline]
    pub(super) fn on_earlier_timer_armed(&self) {
        self.backend
            .park_state
            .wake_for_earlier_timer(&self.park_host(false));
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn ensure_root_stack(
        &self,
        _slot: Option<usize>,
        _worker: &mut OSWorker,
        _task: *mut BexTask,
    ) -> bool {
        true
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) const fn is_root_abandoned(&self, _task: *mut BexTask) -> bool {
        false
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) unsafe fn execute_task_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        // SAFETY: `task.sp` points to a valid `SwitchFrame` on `task.stack`.
        unsafe {
            enter_task(ptr::from_mut(worker), task);
        }
    }

    pub(super) fn complete_root_task(&self, slot: Option<usize>, task: *mut BexTask) {
        self.release_task_resources(slot, task);
        self.backend.root_done.store(true, Ordering::SeqCst);
        self.wake_all_workers();
    }

    pub(super) fn drain_backend_queues_on_drop(&self) {
        use crate::task::NativeFutureTask;

        while let Some(item) = self.backend.global_queue.pop_one() {
            if let Some(nf) = item.as_native_future() {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
        for ws in &self.workers {
            if let Some(item) = RunItem::from_raw(
                ws.extra
                    .next_run_item
                    .swap(ptr::null_mut(), Ordering::AcqRel),
            ) && let Some(nf) = item.as_native_future()
            {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
            while let Some(raw) = ws.extra.deque.pop_bottom() {
                if let Some(item) = RunItem::from_raw(raw)
                    && let Some(nf) = item.as_native_future()
                {
                    // SAFETY: Consumes queue's reference on dropped scheduler.
                    unsafe { NativeFutureTask::release_ref(nf) };
                }
            }
        }
    }

    #[inline]
    pub fn workers_spawned(&self) -> bool {
        self.backend.workers_spawned.load(Ordering::Acquire)
    }

    pub fn ensure_workers_started(&self) {
        let need_workers =
            !self.backend.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1;
        let need_mon = !self.backend.preempt_mon_started.load(Ordering::Acquire);
        if !need_workers && !need_mon {
            return;
        }
        let Some(sched_arc) = self.backend.self_weak.get().and_then(Weak::upgrade) else {
            return;
        };
        // `shutdown` is set before the handles are taken under the same locks, so a
        // thread started here is always joined, and none starts after that.
        if need_workers {
            let mut guard = self.backend.bg_workers.lock().unwrap();
            if self.shutdown.load(Ordering::SeqCst) {
                return;
            }
            if !self.backend.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1 {
                for slot in 1..self.max_workers {
                    let sched_clone = Arc::clone(&sched_arc);
                    let handle = thread::Builder::new()
                        .name(format!("bex2-os-worker-{slot}"))
                        .spawn(move || {
                            #[cfg(unix)]
                            let _alt_stack = crate::os_thread::install_thread_alt_stack();
                            let mut worker = OSWorker::new(Arc::clone(&sched_clone.runtime));
                            sched_clone.background_worker_loop(slot, &mut worker);
                        })
                        .expect("spawn OSWorker thread");
                    guard.push(handle);
                }
                self.backend.workers_spawned.store(true, Ordering::Release);
            }
        }
        if need_mon {
            self.start_monitor(&sched_arc);
        }
    }

    fn start_monitor(&self, sched: &Arc<Self>) {
        let mut mon_guard = self.backend.preempt_mon_handle.lock().unwrap();
        if self.backend.preempt_mon_started.load(Ordering::Acquire) {
            return;
        }
        let monitor = Arc::clone(&self.backend.preempt_mon);
        // In this order, so that it cannot undo a `stop`, which follows `shutdown`.
        monitor.stopped.store(false, Ordering::SeqCst);
        if self.shutdown.load(Ordering::SeqCst) {
            return;
        }
        let sched = Arc::downgrade(sched);
        let mon_handle = thread::Builder::new()
            .name("bex2-preempt-monitor".to_owned())
            .spawn(move || Self::preempt_monitor_loop(&sched, &monitor))
            .expect("spawn preemption monitor thread");
        *mon_guard = Some(mon_handle);
        self.backend
            .preempt_mon_started
            .store(true, Ordering::Release);
    }

    /// Looks after queued work, timers and I/O while every worker is busy: a task that has
    /// run for `PREEMPT_SLICE_NS` while others wait is asked to yield.
    ///
    /// Runs until all workers have been joined, because one that is running a CPU-bound
    /// task notices a shutdown only if that task is made to yield.
    ///
    /// Sleeps once nothing has run for a while: idle workers look after new work, timers
    /// and I/O themselves. It wakes for the next run, and to trim the stack pool. Before
    /// it sleeps it looks for a deadlock, if [`Self::on_deadlock`] asked for that.
    fn preempt_monitor_loop(sched: &Weak<Self>, monitor: &PreemptMonitor) {
        let mut runs = Vec::new();
        let mut quiet_ticks = 0;
        loop {
            if quiet_ticks < PREEMPT_QUIET_TICKS {
                monitor.watchdog.wait(PREEMPT_POLL_INTERVAL);
            } else {
                monitor.watchdog.sleep(|| {
                    let sched = sched.upgrade().filter(|sched| sched.is_quiet(&runs));
                    match sched {
                        Some(sched) if !monitor.stopped.load(Ordering::SeqCst) => {
                            sched.time_to_sleep()
                        }
                        _ => Some(Duration::ZERO),
                    }
                });
                quiet_ticks -= 1;
            }
            if monitor.stopped.load(Ordering::SeqCst) {
                return;
            }
            let Some(sched) = sched.upgrade() else {
                return;
            };
            quiet_ticks = if sched.is_quiet(&runs) {
                quiet_ticks + 1
            } else {
                0
            };
            sched.preempt_monitor_tick(&mut runs);
            if quiet_ticks == PREEMPT_QUIET_TICKS && sched.look_for_deadlock() {
                quiet_ticks = 0;
            }
        }
    }

    /// Calls `hook`, on the monitor thread, if the program running on this
    /// scheduler deadlocks (see [`Self::is_deadlocked`]). Only for a process
    /// that runs one program and starts no other call into it: elsewhere the
    /// embedder may still do something that ends the wait.
    pub fn on_deadlock(&self, hook: super::DeadlockHook) {
        let _ = self.deadlock_hook.set(hook);
    }

    /// Calls the hook if the program is deadlocked. Returns whether to look again soon,
    /// because the tasks waited for each other but collecting garbage may have helped.
    fn look_for_deadlock(&self) -> bool {
        let Some(hook) = self.deadlock_hook.get() else {
            return false;
        };
        if self.has_pending_work() {
            return false;
        }
        let mut worker = OSWorker::new(Arc::clone(&self.runtime));
        if !self.all_tasks_stuck(&mut worker) {
            return false;
        }
        if self.is_deadlocked(&mut worker) {
            hook(&self.task_report(&mut worker));
        }
        true
    }

    /// Whether nothing has run since a tick stored `runs`, and nobody relies on the
    /// monitor to interrupt what runs outside the workers or to end the finalizer drain.
    fn is_quiet(&self, runs: &[(u64, u64)]) -> bool {
        runs.len() == self.max_workers
            && !self.shutdown.load(Ordering::SeqCst)
            && self.finalizers.drain_deadline_ns.load(Ordering::SeqCst) == u64::MAX
            && self.workers.iter().zip(runs).all(|(ws, &(seen, _))| {
                seen % 2 == 0 && ws.extra.run_seq.load(Ordering::SeqCst) == seen
            })
    }

    /// How long the monitor may sleep if nothing runs: until the stack pool has memory to
    /// give back, or until the next look for a deadlock. A program can become deadlocked
    /// without another run, when a native future ends that no task waits for.
    fn time_to_sleep(&self) -> Option<Duration> {
        let deadline = self.stacks.trim_deadline_ns();
        let trim = (deadline != u64::MAX)
            .then(|| Duration::from_nanos(deadline.saturating_sub(monotonic_now_ns())));
        let look = self.deadlock_hook.get().map(|_| DEADLOCK_POLL_INTERVAL);
        trim.into_iter().chain(look).min()
    }

    /// A stack is released after its task's last run, so the monitor may be asleep by then.
    #[inline]
    pub(super) fn on_stack_released(&self) {
        if self.stacks.trim_deadline_ns() != u64::MAX {
            self.backend.preempt_mon.watchdog.wake_if_asleep();
        }
    }

    /// `runs` holds, for every worker, the `run_seq` that earlier ticks saw, and when they
    /// first saw it.
    fn preempt_monitor_tick(&self, runs: &mut Vec<(u64, u64)>) {
        let now = monotonic_now_ns();
        runs.resize(self.max_workers, (0, now));
        for (ws, run) in self.workers.iter().zip(&mut *runs) {
            let seq = ws.extra.run_seq.load(Ordering::Acquire);
            if run.0 != seq {
                *run = (seq, now);
            }
        }
        let drain_timed_out = now >= self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
        if self.shutdown.load(Ordering::Acquire) || drain_timed_out {
            // CPU-bound tasks must yield for their workers to notice.
            self.preempt_all_runs();
            self.poison_active_pinned_stack_limits();
            if drain_timed_out {
                self.wake_all_workers();
            }
            return;
        }
        if self.stacks.trim_deadline_ns() != u64::MAX {
            self.stacks.trim(now);
        }
        if self.is_stopping(true) {
            return;
        }
        // Stand in for workers that are all busy. What this finds goes to the global
        // queue, and the check for queued work below makes a worker take it.
        self.try_poll_io_from_preempt_monitor();
        if !self.backend.park_state.load(Ordering::SeqCst).poller_parked {
            self.poll_expired_timers();
        }
        if self.has_queued_items() || self.has_task_waiting_for_turn() {
            for (slot, &(seq, since)) in runs.iter().enumerate() {
                if seq % 2 == 1 && now - since >= PREEMPT_SLICE_NS {
                    self.request_preempt_slot(slot);
                }
            }
        }
    }

    /// Makes every thread that runs tasks notice that `shutdown` was set.
    fn interrupt_all(&self) {
        self.preempt_all_runs();
        self.poison_active_pinned_stack_limits();
        self.wake_all_workers();
    }

    fn preempt_all_runs(&self) {
        for slot in (0..self.max_workers).filter(|&slot| self.is_running(slot)) {
            self.request_preempt_slot(slot);
        }
    }

    fn request_preempt_slot(&self, slot: usize) {
        let ws = &self.workers[slot];
        let mut cur = ws.extra.preempt_guard.load(Ordering::Acquire);
        loop {
            if (cur & PREEMPT_EXITING) != 0 {
                return;
            }
            match ws.extra.preempt_guard.compare_exchange_weak(
                cur,
                cur + 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }

        ws.preempt_requested.store(true, Ordering::Release);
        let sl_ptr = ws.extra.preempt_stack_limit_ptr.load(Ordering::Acquire);
        if !sl_ptr.is_null() {
            // SAFETY: Holding a `preempt_guard` reader reference guarantees `OSWorker`
            // has not exited `worker_loop` and `stack_limit` is live.
            // SeqCst poisons `stack_limit` for compiled prologue/backedge checks.
            unsafe { (*sl_ptr).store(usize::MAX, Ordering::SeqCst) };
        }

        ws.extra.preempt_guard.fetch_sub(1, Ordering::Release);
    }

    #[inline]
    pub(super) fn should_yield(&self, slot: usize) -> bool {
        self.workers[slot].preempt_requested.load(Ordering::Acquire)
    }

    /// Executes a BAML [`TrampolineFn`] inside a root [`BexTask`] on an 8 MiB
    /// guard-paged [`BexTaskStack`] with optional explicit `type_args`.
    ///
    /// # Safety
    /// - `args_ptr` must be valid for `argc` `Value`s and `type_args_ptr` must be
    ///   valid for `ntypeargs` `Value`s for the entire duration of the root task.
    /// - The caller MUST externally root every heap-bearing `Value` in
    ///   `args_ptr[0..argc]` and `type_args_ptr[0..ntypeargs]` (e.g. via
    ///   `OSWorker::push_external_value_root`, as `cli_entry.rs` does) so moving
    ///   GC updates them in place across execution.
    pub unsafe fn run_root_task_with_type_args(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
        type_args_ptr: *const Value,
        type_arg_count: usize,
    ) -> Value {
        self.backend.root_done.store(false, Ordering::Release);
        self.shutdown.store(false, Ordering::Release);

        let root_task = self.tasks.allocate();
        let root_stack = self.stacks.allocate_main_stack();

        // SAFETY: `root_task` was exclusively allocated above and not yet shared.
        unsafe {
            (*root_task).is_root = true;
            (*root_task).boot_fn = trampoline as usize;
            (*root_task).boot_args_ptr = args_ptr as usize;
            (*root_task).boot_arg_count = arg_count;
            (*root_task).boot_type_args_ptr = type_args_ptr as usize;
            (*root_task).boot_type_arg_count = type_arg_count;
            (*root_task).init_stack(
                root_stack,
                baml_rt_task_boot_trampoline as *const () as usize,
            );
        }

        self.enqueue_run_item(0, RunItem::from_bex_task(root_task));
        self.worker_loop(0, worker, true);
        self.shutdown_background_workers(worker);

        // SAFETY: `root_task` is `TASK_DEAD` and all background workers have joined.
        let (result, thrown_val, thrown_ctx, has_exc) = unsafe {
            (
                (*root_task).boot_out,
                (*root_task).thrown_value,
                (*root_task).thrown_context,
                (*root_task).has_exception,
            )
        };
        // SAFETY: Exclusive ownership of `TASK_DEAD` `root_task`.
        unsafe { self.tasks.free(root_task) };

        if has_exc != 0 {
            worker.rethrow_exception(thrown_val, thrown_ctx);
            Value::NULL
        } else {
            result
        }
    }

    /// Executes the root BAML entry function inside a root [`BexTask`] on an
    /// 8 MiB guard-paged [`BexTaskStack`].
    ///
    /// # Safety
    /// Same requirements as [`Self::run_root_task_with_type_args`]: the caller
    /// must externally root every heap-bearing `Value` in `args_ptr[0..argc]`
    /// across execution.
    pub unsafe fn run_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        argc: usize,
    ) -> Value {
        unsafe {
            self.run_root_task_with_type_args(worker, trampoline, args_ptr, argc, ptr::null(), 0)
        }
    }

    #[inline]
    #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
    fn with_fresh_direct_task_id<R>(
        worker: &mut OSWorker,
        f: impl FnOnce(&mut OSWorker) -> R,
    ) -> R {
        let prev = worker.replace_direct_task_id(0);
        let res = f(worker);
        worker.replace_direct_task_id(prev);
        res
    }

    pub unsafe fn run_program_init_once(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: ProgramInitFn,
    ) {
        if self.pkg_init.is_static_init_done() {
            return;
        }
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            // SAFETY: Caller guarantees `worker` and `init_fn` are valid.
            let Some(root_task) = (unsafe {
                self.pkg_init
                    .claim_static_init_for_root(worker, &self.tasks)
            }) else {
                return;
            };

            self.backend.root_done.store(false, Ordering::Release);
            self.shutdown.store(false, Ordering::Release);

            let root_stack = self.stacks.allocate_main_stack();

            // SAFETY: Exclusively owned newly allocated `root_task`.
            unsafe {
                (*root_task).is_root = true;
                (*root_task).boot_fn = program_init_trampoline as *const () as usize;
                (*root_task).boot_args_ptr = init_fn as usize;
                (*root_task).boot_arg_count = 0;
                (*root_task).init_stack(
                    root_stack,
                    baml_rt_task_boot_trampoline as *const () as usize,
                );
            }

            self.enqueue_run_item(0, RunItem::from_bex_task(root_task));
            self.worker_loop(0, worker, true);
            self.shutdown_background_workers(worker);

            // SAFETY: `root_task` is `TASK_DEAD` after root completion.
            let (thrown_val, thrown_ctx, has_exc) = unsafe {
                (
                    (*root_task).thrown_value,
                    (*root_task).thrown_context,
                    (*root_task).has_exception,
                )
            };
            // SAFETY: Complete static init and free `root_task`.
            unsafe {
                self.pkg_init
                    .complete_static_init_for_root(has_exc != 0, thrown_val, thrown_ctx);
                self.tasks.free(root_task);
            }
            if has_exc != 0 {
                worker.rethrow_exception(thrown_val, thrown_ctx);
            }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            if self.pkg_init.is_initializing_on_this_thread() {
                worker.throw_panic(RtPanic::UserPanic("cyclic static program initialization"));
                return;
            }
            // SAFETY: Caller guarantees `worker` is valid.
            let Some(root_task) = (unsafe {
                self.pkg_init
                    .claim_static_init_for_root(worker, &self.tasks)
            }) else {
                return;
            };
            Self::with_fresh_direct_task_id(worker, |w| {
                // SAFETY: Caller guarantees `init_fn` is valid.
                unsafe { init_fn(ptr::from_mut(w).cast::<c_void>()) };
            });
            // SAFETY: This call claimed static init, and `root_task` never ran.
            unsafe {
                self.pkg_init.complete_static_init_for_root(
                    worker.has_exception(),
                    worker.ext.thrown_value,
                    worker.ext.thrown_context,
                );
                self.tasks.free(root_task);
            }
        }
    }

    pub unsafe fn run_root_task_with_init(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: Option<ProgramInitFn>,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value {
        if let Some(init) = init_fn {
            // SAFETY: Caller guarantees `init` is a valid `ProgramInitFn`.
            unsafe { self.run_program_init_once(worker, init) };
            if worker.has_exception() {
                return Value::NULL;
            }
        }
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            // SAFETY: Caller guarantees `trampoline` and `args_ptr..arg_count` are valid.
            unsafe { self.run_root_task(worker, trampoline, args_ptr, arg_count) }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                let mut out = Value::NULL;
                unsafe {
                    trampoline(
                        ptr::from_mut(w).cast::<c_void>(),
                        args_ptr,
                        arg_count,
                        &raw mut out,
                        ptr::null(),
                        0,
                    );
                }
                out
            })
        }
    }

    pub fn serve(self: &Arc<Self>, worker: &mut OSWorker) {
        if self.serve_shutdown.load(Ordering::Acquire) {
            self.shutdown_background_workers(worker);
            return;
        }
        self.backend.root_done.store(false, Ordering::SeqCst);
        self.shutdown.store(false, Ordering::SeqCst);
        // Re-check after clearing `shutdown` (Dekker pair with `request_shutdown`)
        // so an early or concurrent shutdown signal is never lost, while still
        // allowing `serve()` to run after `run_root` static init tore down its
        // init-phase workers.
        if self.serve_shutdown.load(Ordering::SeqCst) {
            self.shutdown.store(true, Ordering::SeqCst);
            self.shutdown_background_workers(worker);
            return;
        }
        self.backend.root_done.store(false, Ordering::SeqCst);
        self.ensure_workers_started();
        self.worker_loop(0, worker, false);
        self.shutdown_background_workers(worker);
    }

    pub fn request_shutdown(&self) {
        self.serve_shutdown.store(true, Ordering::SeqCst);
        self.shutdown.store(true, Ordering::SeqCst);
        self.interrupt_all();
    }

    /// Cleanly stops and joins all lazily spawned background `OSWorker` threads,
    /// keeping `preempt_mon` running until AFTER every worker thread has joined so
    /// CPU-bound background workers are guaranteed to yield promptly on shutdown!
    pub fn shutdown_background_workers(&self, worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
        self.interrupt_all();

        let worker_handles: Vec<JoinHandle<()>> = {
            let mut guard = self.backend.bg_workers.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if !worker_handles.is_empty() {
            worker.enter_idle();
            for handle in worker_handles {
                let _ = handle.join();
            }
            worker.exit_idle();
        }

        // Wait for any in-flight `run_pinned_task_step` executions on `OsThread`s to
        // detach before `preempt_mon` stops or `detach()` unregisters GC roots.
        self.wait_for_active_pinned_steps(Some(worker));

        self.backend.preempt_mon.stop();
        let mon_handle = self.backend.preempt_mon_handle.lock().unwrap().take();
        if let Some(handle) = mon_handle {
            worker.enter_idle();
            let _ = handle.join();
            worker.exit_idle();
        }

        self.backend
            .workers_spawned
            .store(self.max_workers <= 1, Ordering::Release);
        self.backend
            .preempt_mon_started
            .store(false, Ordering::Release);
    }

    pub(super) fn poison_active_pinned_stack_limits(&self) {
        self.backend.preempt_mon.watchdog.wake_if_asleep();
        let limits = self
            .backend
            .pinned_stack_limits
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        for &addr in limits.iter() {
            // SAFETY: Each address stays valid until its `PinnedStackLimitGuard` drops
            // and removes it while holding `pinned_stack_limits`.
            let limit = unsafe { &*(addr as *const AtomicUsize) };
            limit.store(usize::MAX, Ordering::SeqCst);
        }
    }

    /// Blocks until every in-flight `run_pinned_task_step` on any `OsThread` has exited.
    ///
    /// Transitions `worker` (if provided) to `SAFEPOINT_IDLE` while waiting so an in-flight
    /// pinned task can still complete a STW GC cycle before exiting.
    pub(super) fn wait_for_active_pinned_steps(&self, worker: Option<&mut OSWorker>) {
        if self.backend.active_pinned_steps.load(Ordering::SeqCst) == 0 {
            return;
        }
        if let Some(w) = worker {
            w.enter_idle();
            let mut guard = self
                .backend
                .pinned_step_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while self.backend.active_pinned_steps.load(Ordering::SeqCst) != 0 {
                guard = self
                    .backend
                    .pinned_step_cv
                    .wait(guard)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            drop(guard);
            w.exit_idle();
        } else {
            let mut guard = self
                .backend
                .pinned_step_lock
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            while self.backend.active_pinned_steps.load(Ordering::SeqCst) != 0 {
                guard = self
                    .backend
                    .pinned_step_cv
                    .wait(guard)
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
            }
        }
    }

    pub fn drain_finalizers_until(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        target_epoch: u64,
        timeout: Duration,
    ) -> bool {
        let fq = self.runtime.heap.finalizer_queue();
        if target_epoch == 0 || fq.completed_epoch() >= target_epoch {
            return true;
        }
        let timeout_ns = u64::try_from(timeout.as_nanos()).unwrap_or(u64::MAX);
        let deadline_ns = monotonic_now_ns().saturating_add(timeout_ns);

        self.shutdown.store(false, Ordering::Release);
        self.finalizers
            .drain_deadline_ns
            .store(deadline_ns, Ordering::Release);
        self.finalizers
            .drain_target_epoch
            .store(target_epoch, Ordering::SeqCst);
        self.backend.preempt_mon.watchdog.wake_if_asleep();

        self.wake_finalizer_task();
        if !self.is_stopping(true) {
            self.worker_loop(0, worker, true);
        }

        self.finalizers
            .drain_target_epoch
            .store(0, Ordering::SeqCst);
        self.finalizers
            .drain_deadline_ns
            .store(u64::MAX, Ordering::Release);

        fq.completed_epoch() >= target_epoch
    }

    pub fn drain_all_finalizers_for_exit(self: &Arc<Self>, worker: &mut OSWorker) {
        if self.runtime.heap.has_cleanup_activity() {
            force_major_gc(worker);
            let target = self
                .runtime
                .heap
                .enqueue_all_remaining_cleanups_for_shutdown();
            if target > self.runtime.heap.finalizer_queue().completed_epoch() {
                let _ = self.drain_finalizers_until(worker, target, finalizer_shutdown_timeout());
            }
        }
        self.shutdown_background_workers(worker);
    }

    fn background_worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker) {
        self.worker_loop(slot, worker, false);
    }

    fn worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, is_main: bool) {
        let _slot_guard = WorkerSlotGuard::enter(ptr::from_ref(self), slot);
        let _active_os_worker = ActiveOsWorkerGuard::enter(ptr::from_ref(worker));

        let ws = &self.workers[slot];
        ws.extra.preempt_stack_limit_ptr.store(
            ptr::from_ref(&*worker.header.stack_limit).cast_mut(),
            Ordering::Release,
        );
        ws.preempt_requested.store(false, Ordering::Release);
        ws.extra.preempt_guard.store(0, Ordering::Release);

        let mut is_searching = false;

        loop {
            if self.is_stopping(is_main) {
                break;
            }

            worker.poll_safepoint();
            self.fire_timers(Some(slot), self.timers.next_deadline_of(slot));

            if let Some(item) = self.find_runnable(slot, &mut is_searching) {
                self.finish_search(&mut is_searching);
                self.execute_run_item(slot, worker, item);
                continue;
            }

            if let Some(item) = self.park_worker(slot, worker, is_main, &mut is_searching) {
                self.finish_search(&mut is_searching);
                self.execute_run_item(slot, worker, item);
            }
        }

        self.finish_search(&mut is_searching);
        ws.preempt_requested.store(false, Ordering::Release);
        ws.extra
            .preempt_guard
            .fetch_or(PREEMPT_EXITING, Ordering::AcqRel);
        while (ws.extra.preempt_guard.load(Ordering::Acquire) & !PREEMPT_EXITING) != 0 {
            core::hint::spin_loop();
        }
        ws.extra
            .preempt_stack_limit_ptr
            .store(ptr::null_mut(), Ordering::Release);
        self.flush_worker_local_caches(slot);
    }

    /// Marks the start of a run on `ws`, whose worker must be the caller.
    #[allow(
        clippy::inline_always,
        reason = "measured: every task step pays for the call"
    )]
    #[inline(always)]
    pub(super) fn begin_run(&self, ws: &WorkerSlot) {
        let run_seq = &ws.extra.run_seq;
        run_seq.store(run_seq.load(Ordering::Relaxed) + 1, Ordering::Release);
        self.backend.preempt_mon.watchdog.wake_if_asleep();
        // `enqueue_run_item` counted on this worker to take the item next.
        if !ws.extra.next_run_item.load(Ordering::Relaxed).is_null() {
            self.maybe_wake_worker();
        }
    }

    #[inline]
    pub(super) fn end_run(ws: &WorkerSlot) {
        let run_seq = &ws.extra.run_seq;
        run_seq.store(run_seq.load(Ordering::Relaxed) + 1, Ordering::Release);
    }

    fn is_running(&self, slot: usize) -> bool {
        self.workers[slot].extra.run_seq.load(Ordering::Acquire) % 2 == 1
    }

    /// Queues `item` to run next on `slot`, whose worker must be the caller, or behind
    /// its deque or in the global queue if those come first. Wakes an idle worker if this
    /// one is running a task: otherwise it gets to the item itself, at once.
    #[inline]
    pub fn enqueue_run_item(&self, slot: usize, item: RunItem) {
        if self.migrate_stress && self.max_workers > 1 {
            self.push_global(item);
            return;
        }
        if let Some(ws) = self.workers.get(slot) {
            let next_seq = ws
                .extra
                .next_run_seq
                .load(Ordering::Relaxed)
                .wrapping_add(1);
            ws.extra.next_run_seq.store(next_seq, Ordering::Relaxed);
            let displaced = ws
                .extra
                .next_run_item
                .swap(item.into_raw(), Ordering::AcqRel);
            if let Some(displaced) = RunItem::from_raw(displaced) {
                self.enqueue_run_item_last(slot, displaced);
            } else if self.is_running(slot) {
                self.maybe_wake_worker();
            }
        } else {
            self.push_global(item);
        }
    }

    /// Enqueues `item` behind everything in `slot`'s deque and notifies an idle
    /// `OSWorker`. Must run on `slot`'s own thread.
    pub(super) fn enqueue_run_item_last(&self, slot: usize, item: RunItem) {
        if self.migrate_stress && self.max_workers > 1 {
            self.push_global(item);
            return;
        }
        let deque = &self.workers[slot].extra.deque;
        if let Err(overflow) = deque.push_bottom(item.into_raw()) {
            let spilled = deque.drain_half().chain([overflow]);
            self.backend
                .global_queue
                .push_batch(spilled.filter_map(RunItem::from_raw));
        }
        self.maybe_wake_worker();
    }

    /// Takes the next item from `slot`'s own `next_run_item` or deque.
    fn take_local(&self, slot: usize) -> Option<RunItem> {
        let ws = &self.workers[slot];
        let streak = &mut ws.local.borrow_mut().extra.next_run_streak;
        if *streak >= NEXT_RUN_MAX_STREAK
            && let Some(item) = ws.extra.deque.pop_bottom().and_then(RunItem::from_raw)
        {
            *streak = 0;
            return Some(item);
        }
        if let Some(item) = RunItem::from_raw(
            ws.extra
                .next_run_item
                .swap(ptr::null_mut(), Ordering::AcqRel),
        ) {
            *streak = streak.saturating_add(1);
            return Some(item);
        }
        *streak = 0;
        ws.extra.deque.pop_bottom().and_then(RunItem::from_raw)
    }

    /// Queues `item` for whichever worker is free first.
    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.backend.global_queue.push(item);
        self.maybe_wake_worker();
    }

    fn park_host(&self, is_main: bool) -> WorkerParkHost<'_> {
        WorkerParkHost {
            sched: self,
            is_main,
            first_item: Cell::new(None),
        }
    }

    /// Creates this scheduler's `IoPollerOps` waker. Returns `false` if that is not
    /// possible now. The caller must hold the poller claim.
    fn create_io_poller_waker(&self, ops: &IoPollerOps, state: *mut c_void) -> bool {
        // SAFETY: `state` belongs to `ops`.
        let raw = unsafe { (ops.waker_new)(state) };
        !raw.is_null()
            && self
                .backend
                .io_poller_waker
                .set(IoPollerWaker {
                    raw,
                    wake: ops.wake,
                    free: ops.waker_free,
                })
                .is_ok()
    }

    /// Makes an idle worker wait in the `IoPollerOps` that was just registered: the one
    /// that only watches timers, or any other.
    pub(super) fn on_io_poller_registered(&self) {
        self.backend.timer_parker.unpark();
        self.backend.park_state.staff_poller(&self.park_host(false));
    }

    #[inline]
    fn maybe_wake_worker(&self) {
        self.backend
            .park_state
            .maybe_wake_worker(&self.park_host(false));
    }

    pub(super) fn wake_all_workers(&self) {
        self.backend
            .park_state
            .wake_all_idle(&self.park_host(false));
    }

    #[inline]
    fn finish_search(&self, is_searching: &mut bool) {
        if std::mem::take(is_searching) {
            self.backend
                .park_state
                .finish_search(&self.park_host(false));
        }
    }

    /// Pops from the global queue, and moves some more items to `dst_deque`.
    fn pop_global(&self, dst_deque: Option<&ChaseLevDeque<u8>>) -> Option<RunItem> {
        let queue = &self.backend.global_queue;
        let Some(deque) = dst_deque.filter(|_| !self.migrate_stress) else {
            return queue.pop_one();
        };
        let max_extra = (queue.outlet_len() / self.max_workers).min(16);
        queue.pop_batch(max_extra, |item| deque.push_bottom(item.into_raw()).is_ok())
    }

    /// Polls for I/O without blocking if tasks wait for it, nobody else polls, and the
    /// last poll was at least `min_interval_ns` ago. Returns the first task that became
    /// ready, unless all of them are to go to the global queue.
    fn poll_io(&self, min_interval_ns: u64, push_to_global: bool) -> Option<RunItem> {
        let (ops, state) = Self::active_io_poller()?;
        // SAFETY: `has_waiters` is a lock-free atomic check.
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return None;
        }
        let now = monotonic_now_ns();
        let is_stale =
            || now.saturating_sub(self.last_netpoll_ns.load(Ordering::Relaxed)) >= min_interval_ns;
        let park_state = &self.backend.park_state;
        if !is_stale() || !park_state.try_claim_poller() {
            return None;
        }
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(self),
            push_to_global,
            first_item: None,
        };
        // Someone else may have polled just before the claim.
        if is_stale() {
            self.last_netpoll_ns.store(now, Ordering::Relaxed);
            // SAFETY: This thread holds the poller claim, and `ctx` outlives the call.
            unsafe {
                (ops.poll_nonblocking)(
                    state,
                    io_poller_wake_callback,
                    (&raw mut ctx).cast::<c_void>(),
                )
            };
        }
        park_state.release_poller(&self.park_host(false));
        ctx.first_item
    }

    /// Polls for I/O on behalf of workers that are all busy.
    pub fn try_poll_io_from_preempt_monitor(&self) {
        let _ = self.poll_io(NETPOLL_PREEMPT_MONITOR_INTERVAL_NS, true);
        // A worker that went idle meanwhile left the poller to this thread.
        self.backend.park_state.staff_poller(&self.park_host(false));
    }

    #[inline]
    fn has_active_io_waiters() -> bool {
        Self::active_io_poller()
            .is_some_and(|(ops, state)| unsafe { (ops.has_waiters)(state) } != 0)
    }

    fn find_runnable(&self, slot: usize, is_searching: &mut bool) -> Option<RunItem> {
        let ws = &self.workers[slot];
        let tick = {
            let mut local = ws.local.borrow_mut();
            local.extra.poll_tick = local.extra.poll_tick.wrapping_add(1);
            local.extra.poll_tick
        };

        if let Some(item) = self.poll_io(NETPOLL_WORKER_INTERVAL_NS, false) {
            return Some(item);
        }

        if tick.is_multiple_of(61) {
            if let Some(item) = self.pop_global(None) {
                return Some(item);
            }
            if let Some(item) = self.poll_io(0, false) {
                return Some(item);
            }
        }

        if let Some(item) = self.take_local(slot) {
            return Some(item);
        }

        // 3. Global queue (batch pull into local deque).
        if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
            return Some(item);
        }

        if let Some(item) = self.poll_io(0, false) {
            return Some(item);
        }

        let n = self.workers.len();
        if n <= 1 {
            self.poll_expired_timers();
            return self.take_local(slot).or_else(|| self.pop_global(None));
        }

        if !*is_searching {
            if self
                .backend
                .park_state
                .try_start_searching(self.backend.max_searching)
            {
                *is_searching = true;
            } else {
                return self.steal_once(slot, true);
            }
        }

        // Searching worker: 4 randomized steal rounds across peer deques.
        // Only steal peer `next_run_item` on the final round (`round == 3`) so a task
        // woken right before its peer parks stays cache-hot on the same OSWorker while
        // CPU-bound single-task spawns are still stolen within ~150-300 ns.
        for round in 0..4usize {
            if let Some(item) = self.steal_once(slot, round == 3) {
                return Some(item);
            }
            // Check the global queue and non-blocking I/O between rounds.
            if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
                return Some(item);
            }
            if let Some(item) = self.poll_io(0, false) {
                return Some(item);
            }
            if round < 3 {
                for _ in 0..(4usize << round) {
                    core::hint::spin_loop();
                }
            }
        }

        None
    }

    fn steal_once(&self, slot: usize, steal_runnext: bool) -> Option<RunItem> {
        let n = self.workers.len();
        if n <= 1 {
            return None;
        }
        // Run the tasks this wakes before stolen work, which may keep this worker busy
        // for a whole time slice.
        self.poll_expired_timers();
        if let Some(item) = self.take_local(slot) {
            return Some(item);
        }
        let ws = &self.workers[slot];
        let start = {
            let mut local = ws.local.borrow_mut();
            local.extra.next_rand() % n
        };

        for offset in 0..n {
            let victim_idx = (start + offset) % n;
            if victim_idx == slot {
                continue;
            }
            let victim = &self.workers[victim_idx];

            if let Some(raw) = victim.extra.deque.steal_half_into(&ws.extra.deque)
                && let Some(item) = RunItem::from_raw(raw)
            {
                return Some(item);
            }
            // On the final steal round, check peer's single-slot `next_run_item`.
            // Wait ~2.5 us without touching shared cache lines, then verify `next_run_seq`
            // is unchanged before stealing: tight channel handoffs / producer-consumer
            // ping-pong stay cache-hot on `victim` (zero ABA), while a genuinely CPU-bound
            // `victim` still yields its untouched `next_run_item` within ~2.5 us.
            if steal_runnext {
                let candidate = victim.extra.next_run_item.load(Ordering::Acquire);
                if !candidate.is_null() {
                    let seq0 = victim.extra.next_run_seq.load(Ordering::Acquire);
                    for _ in 0..256 {
                        core::hint::spin_loop();
                    }
                    if victim.extra.next_run_seq.load(Ordering::Acquire) == seq0
                        && victim
                            .extra
                            .next_run_item
                            .compare_exchange(
                                candidate,
                                ptr::null_mut(),
                                Ordering::AcqRel,
                                Ordering::Relaxed,
                            )
                            .is_ok()
                        && let Some(rn) = RunItem::from_raw(candidate)
                    {
                        return Some(rn);
                    }
                }
            }
        }
        None
    }

    pub(super) fn has_queued_items(&self) -> bool {
        if !self.backend.global_queue.is_empty() {
            return true;
        }
        for ws in &self.workers {
            if !ws.extra.next_run_item.load(Ordering::Acquire).is_null()
                || !ws.extra.deque.is_empty()
            {
                return true;
            }
        }
        false
    }

    /// Parks the worker once it has found nothing to run. Returns the task to run if
    /// the I/O poller handed it one.
    fn park_worker(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        is_main: bool,
        is_searching: &mut bool,
    ) -> Option<RunItem> {
        let host = self.park_host(is_main);
        if !self.backend.park_state.give_up_search(&host, is_searching) {
            return None;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_worker_idle;
            if let Some(f) = hook {
                f(ptr::from_mut(worker));
            }
        }

        // The monitor finds deadlocks; a program that has spawned nothing has not needed it
        // until now.
        if self.deadlock_hook.get().is_some()
            && !self.backend.preempt_mon_started.load(Ordering::Acquire)
            && let Some(sched) = self.backend.self_weak.get().and_then(Weak::upgrade)
        {
            self.start_monitor(&sched);
        }

        // STW GC does not wait for an idle worker.
        worker.enter_idle();
        self.backend.park_state.park(slot, &host);
        *is_searching = true;
        worker.exit_idle();
        // Before running a task from the poller, which may take long.
        self.poll_expired_timers();
        host.first_item.take()
    }

    #[inline]
    fn is_stopping(&self, is_main: bool) -> bool {
        if is_main {
            let drain_target = self.finalizers.drain_target_epoch.load(Ordering::SeqCst);
            if drain_target != 0 {
                if self.runtime.heap.finalizer_queue().completed_epoch() >= drain_target {
                    return true;
                }
                let deadline = self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
                return deadline != u64::MAX && monotonic_now_ns() >= deadline;
            }
            self.backend.root_done.load(Ordering::SeqCst)
        } else {
            self.shutdown.load(Ordering::SeqCst)
        }
    }
}

/// Connects [`SchedulerParkState::park`] to its scheduler.
struct WorkerParkHost<'a> {
    sched: &'a BexScheduler,
    is_main: bool,
    /// The first task that [`ParkHost::poll`] found ready.
    first_item: Cell<Option<RunItem>>,
}

impl ParkHost for WorkerParkHost<'_> {
    fn is_stopping(&self) -> bool {
        self.sched.is_stopping(self.is_main)
    }

    fn has_work(&self) -> bool {
        self.sched.has_queued_items()
    }

    fn has_io_poller(&self) -> bool {
        BexScheduler::active_io_poller().is_some()
    }

    fn needs_poller(&self) -> bool {
        self.sched.next_deadline() != u64::MAX || BexScheduler::has_active_io_waiters()
    }

    fn poll(&self) {
        let sched = self.sched;
        let now = monotonic_now_ns();
        let mut timeout_ns = match sched.next_deadline() {
            u64::MAX => u64::MAX,
            deadline if deadline <= now => return,
            deadline => deadline - now,
        };
        let Some((ops, state)) = BexScheduler::active_io_poller() else {
            sched
                .backend
                .timer_parker
                .park(Some(Duration::from_nanos(timeout_ns)));
            return;
        };
        let waker = if let Some(waker) = sched.backend.io_poller_waker.get() {
            waker.raw
        } else if sched.create_io_poller_waker(ops, state) {
            // A kick before this went to `timer_parker`. Look for work again.
            return;
        } else {
            timeout_ns = timeout_ns.min(NETPOLL_NO_WAKER_TIMEOUT_NS);
            ptr::null_mut()
        };
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(sched),
            push_to_global: false,
            first_item: None,
        };
        sched.last_netpoll_ns.store(now, Ordering::Relaxed);
        // SAFETY: This worker holds the poller claim and is in `SAFEPOINT_IDLE`.
        unsafe {
            (ops.poll_blocking)(
                state,
                waker,
                timeout_ns,
                io_poller_wake_callback,
                (&raw mut ctx).cast::<c_void>(),
            )
        };
        sched
            .last_netpoll_ns
            .store(monotonic_now_ns(), Ordering::Relaxed);
        self.first_item.set(ctx.first_item);
    }

    fn kick_poller(&self) {
        match self.sched.backend.io_poller_waker.get() {
            // SAFETY: `waker` is live, and `IoPollerOps::wake` is thread-safe.
            Some(waker) => unsafe { (waker.wake)(waker.raw) },
            None => self.sched.backend.timer_parker.unpark(),
        }
    }
}
