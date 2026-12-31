//! Stackful M:N work-stealing backend for [`BexScheduler`].
//!
//! Owns the OS worker threads, Chase-Lev work-stealing deques, Vyukov global
//! inject queue, LIFO worker parking, cooperative `stack_limit` preemption
//! monitor, and blocking root task entry points.

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering, fence},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use bex2_abi::OSWorkerHeader;
use bex2_abi::{OSWorker, ProgramInitFn, TrampolineFn};
use bex2_heap::RootVisitor;
use bex2_heap_types::Value;

use super::{
    ActiveOsWorkerGuard, BexScheduler, IoPollerOps, PollDispatchCtx, PollerClaimGuard, WorkerSlot,
    WorkerSlotGuard, force_major_gc, io_poller_wake_callback,
};
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
use crate::pkg_init::baml_rt_program_init_once;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use crate::pkg_init::{RootBootPayload, root_init_and_run_entry};
pub(super) use crate::stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    deque::ChaseLevDeque,
    park::{
        OSWorkerParker, PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome,
        VyukovMpscQueue,
    },
    pkg_init::{RustTaskTrampolineFn, program_init_trampoline},
    switch::{baml_rt_finalizer_loop_trampoline, baml_rt_task_boot_trampoline, enter_task},
    sync_primitives::Ordering as LoomOrdering,
    task::{BexTask, RunItem},
};

/// Time slice before cooperative preemption poisons `worker.header.stack_limit = usize::MAX` (10 ms).
const PREEMPT_SLICE_NS: u64 = 10_000_000;
/// Polling cadence for the lazy cooperative-preemption watchdog thread (5 ms).
const PREEMPT_POLL_MS: u64 = 5;
/// Maximum staleness before a busy `OSWorker` polls `IoPollerOps::poll_nonblocking` in `find_runnable` (1 ms).
const NETPOLL_WORKER_INTERVAL_NS: u64 = 1_000_000;
/// Maximum staleness before `preempt_monitor_loop` polls `IoPollerOps::poll_nonblocking` (2 ms).
const NETPOLL_PREEMPT_MONITOR_INTERVAL_NS: u64 = 2_000_000;
/// Longest `IoPollerOps::poll_blocking` wait when no waker could be created (out of file
/// descriptors), because nothing can end that wait early (10 ms).
const NETPOLL_NO_WAKER_TIMEOUT_NS: u64 = 10_000_000;
/// Bit set on `WorkerSlotExtra::preempt_guard` when an `OSWorker` is tearing down its loop.
const PREEMPT_EXITING: usize = 1usize << (usize::BITS - 1);
/// Default bounded timeout for draining `baml.Cleanup` finalizers on shutdown (`NB-49`).
const DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS: u64 = 5_000;

fn finalizer_shutdown_timeout() -> Duration {
    let ms = std::env::var("BAML_FINALIZER_SHUTDOWN_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS);
    Duration::from_millis(ms)
}

/// Monotonic nanoseconds since the first call, plus one: the preemption monitor
/// takes a start time of 0 to mean that a worker is idle.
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

#[inline]
#[allow(clippy::cast_possible_truncation)]
pub(super) const fn unpack_net_wait_extra(extra: usize) -> (u32, bool) {
    ((extra & 0xFFFF_FFFF) as u32, (extra >> 32) != 0)
}

pub(super) struct LocalCacheExtra {
    pub(super) poll_tick: u64,
    rng_state: u64,
}

impl LocalCacheExtra {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            poll_tick: 0,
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
    /// Single-slot LIFO fast path holding a tagged [`RunItem`] raw pointer.
    pub(super) next_run_item: AtomicPtr<u8>,
    /// Monotonic counter incremented by the owning worker on every `enqueue_run_item`
    /// into `next_run_item` so stealers can detect active local handoffs without ABA.
    pub(super) next_run_seq: AtomicU64,
    /// 256-slot single-CAS batch work-stealing deque holding tagged [`RunItem`]s.
    pub(super) deque: ChaseLevDeque<u8>,
    /// Pointer to live `OSWorker.header.stack_limit` while `worker_loop` is active.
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

pub(super) struct SchedulerBackend {
    pub(super) self_weak: OnceLock<Weak<BexScheduler>>,
    pub(super) max_searching: u16,
    pub(super) workers_spawned: AtomicBool,
    pub(super) preempt_mon_started: AtomicBool,
    pub(super) bg_workers: Mutex<Vec<JoinHandle<()>>>,
    pub(super) preempt_mon_handle: Mutex<Option<JoinHandle<()>>>,
    pub(super) parkers: Vec<OSWorkerParker>,
    pub(super) park_state: SchedulerParkState,
    /// Wait-free-consumer Treiber batch stack global inject queue (`RunItem`).
    pub(super) global_queue: VyukovMpscQueue,
    /// Sole pure-compute timer sleeper parker (used when `IoPollerOps` is unregistered).
    pub(super) timer_parker: OSWorkerParker,
    /// `true` while an `OSWorker` is parked inside `timer_parker.park_timeout(...)`
    /// holding `poller_claimed`. Checked by `on_io_poller_registered`,
    /// `wake_poller_or_timer_sleeper`, and `try_poll_io_from_preempt_monitor` so
    /// lazy `BexNetPoller::global()` initialization wakes the timer sleeper and
    /// hands `poller_claimed` over to the real OS I/O poller (`SEED-02`).
    pub(super) timer_sleeper_parked: AtomicBool,
    /// Created by the first worker that parks in `IoPollerOps::poll_blocking`.
    io_poller_waker: OnceLock<IoPollerWaker>,
    /// Preemption monitor sleep/wake signal for instant shutdown.
    pub(super) preempt_mon_lock: Mutex<bool>,
    pub(super) preempt_mon_cv: Condvar,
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
        let parkers = (0..max_workers).map(|_| OSWorkerParker::new()).collect();
        Self {
            self_weak: OnceLock::new(),
            max_searching,
            workers_spawned: AtomicBool::new(max_workers <= 1),
            preempt_mon_started: AtomicBool::new(false),
            bg_workers: Mutex::new(Vec::new()),
            preempt_mon_handle: Mutex::new(None),
            parkers,
            park_state: SchedulerParkState::new(),
            global_queue: VyukovMpscQueue::new(),
            timer_parker: OSWorkerParker::new(),
            timer_sleeper_parked: AtomicBool::new(false),
            io_poller_waker: OnceLock::new(),
            preempt_mon_lock: Mutex::new(false),
            preempt_mon_cv: Condvar::new(),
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

/// Zero-sized per-turn state for stackful execution.
pub(super) struct TaskTurn;

impl TaskTurn {
    #[inline]
    pub(super) fn begin(_worker: &mut OSWorker, _ws: Option<&WorkerSlot>) -> Self {
        Self
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn mark_run_start(&self, sched: &BexScheduler, ws: &WorkerSlot) {
        // Record monotonic start timestamp only when watchdog is active (`preempt_mon_started`).
        if sched.backend.preempt_mon_started.load(Ordering::Relaxed) {
            ws.run_start_ns.store(monotonic_now_ns(), Ordering::Release);
        }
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

/// Outcome of a dynamically spawned stackful package `$init` task.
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
            // `spawn_child` short-circuited (parent already cancelled); notify immediately.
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

    /// Releases the GC pin for a cancelled or finished stackful package `$init`.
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
        // SeqCst fence pairs with `park_worker`'s `set_poller_parked()` + post-set
        // `min_global_timer_deadline()` load (Dekker barrier for earlier timer wakeup).
        fence(Ordering::SeqCst);
        // Kick the single polling/timer worker only if our new deadline is earlier!
        if self
            .backend
            .park_state
            .load(LoomOrdering::SeqCst)
            .poller_parked
        {
            self.wake_poller_or_timer_sleeper();
        } else {
            self.maybe_wake_worker();
        }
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
        let (sem_wakes, atomic_wakes) = self.release_task_resources(slot, task);
        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        for (w, g) in atomic_wakes {
            self.wake_task(w, g);
        }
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

    /// Returns `true` if background `OSWorker` threads (`1..N`) have been spawned.
    #[inline]
    pub fn workers_spawned(&self) -> bool {
        self.backend.workers_spawned.load(Ordering::Acquire)
    }

    /// Lazily spawns background `OSWorker`s `1..max_workers` and the non-GC
    /// cooperative-preemption watchdog thread on first `spawn`.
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
        if need_workers {
            let mut guard = self.backend.bg_workers.lock().unwrap();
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
            self.start_monitor(sched_arc);
        }
    }

    fn start_monitor(&self, sched_arc: Arc<Self>) {
        {
            let mut mon_guard = self.backend.preempt_mon_handle.lock().unwrap();
            if !self.backend.preempt_mon_started.load(Ordering::Acquire) {
                {
                    let mut stop = self.backend.preempt_mon_lock.lock().unwrap();
                    *stop = false;
                }
                let mon_handle = thread::Builder::new()
                    .name("bex2-preempt-monitor".to_owned())
                    .spawn(move || {
                        sched_arc.preempt_monitor_loop();
                    })
                    .expect("spawn preemption monitor thread");
                *mon_guard = Some(mon_handle);
                self.backend
                    .preempt_mon_started
                    .store(true, Ordering::Release);
            }
        }
    }

    /// Lightweight non-GC watchdog thread ensuring that even when ALL `N`
    /// `OSWorker`s are simultaneously saturated by infinite CPU-bound loops,
    /// any queued task or expired timer still preempts a spinning worker within
    /// ~10-15 ms via `stack_limit = usize::MAX` poisoning.
    ///
    /// Stays alive during `shutdown_background_workers` until ALL worker threads
    /// have joined (`*stop_guard == true`) so CPU-bound background workers are
    /// reliably preempted during teardown!
    fn preempt_monitor_loop(&self) {
        let quantum = Duration::from_millis(PREEMPT_POLL_MS);
        let mut quiet_ticks = 0;
        let mut stop_guard = self.backend.preempt_mon_lock.lock().unwrap();
        loop {
            if *stop_guard {
                return;
            }
            let (g, _) = self
                .backend
                .preempt_mon_cv
                .wait_timeout(stop_guard, quantum)
                .unwrap();
            stop_guard = g;
            if *stop_guard {
                return;
            }
            drop(stop_guard);

            let drain_timed_out = {
                let d = self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
                d != u64::MAX && monotonic_now_ns() >= d
            };
            if self.shutdown.load(Ordering::Acquire) || drain_timed_out {
                // During shutdown or drain timeout, proactively preempt every still-running
                // worker slot so CPU-bound loops yield and exit `worker_loop` promptly!
                for slot in 0..self.max_workers {
                    if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                        self.request_preempt_slot(slot);
                    }
                }
                self.poison_active_pinned_stack_limits();
                if drain_timed_out {
                    self.wake_all_workers();
                }
            } else if !self.is_stopping(true) {
                // Go `preempt_monitor`-style background netpoll: if all `OSWorker`s are 100%
                // CPU-busy and nobody polled `BexNetPoller` for >= 2 ms, drain ready
                // sockets into the FIFO global queue BEFORE checking preemption so
                // long-running tasks yield promptly to let waiting sockets make progress.
                self.try_poll_io_from_preempt_monitor();
                self.check_and_preempt_long_runners();
                self.look_for_deadlock(&mut quiet_ticks);
            }

            stop_guard = self.backend.preempt_mon_lock.lock().unwrap();
        }
    }

    /// Calls `hook`, on the monitor thread, if the program running on this
    /// scheduler deadlocks (see [`Self::is_deadlocked`]). Only for a process
    /// that runs one program and starts no other call into it: elsewhere the
    /// embedder may still do something that ends the wait.
    pub fn on_deadlock(&self, hook: super::DeadlockHook) {
        let _ = self.deadlock_hook.set(hook);
    }

    /// Looks for a deadlock once no worker has run a task for a few ticks, and
    /// then ever less often, down to once a second.
    fn look_for_deadlock(&self, quiet_ticks: &mut u32) {
        const FIRST_LOOK: u32 = 4;
        const LEAST_OFTEN: u32 = 200;
        let Some(hook) = self.deadlock_hook.get() else {
            return;
        };
        let running = |ws: &super::WorkerSlot| ws.run_start_ns.load(Ordering::Acquire) != 0;
        if self.workers.iter().any(running) || self.has_pending_work() {
            *quiet_ticks = 0;
            return;
        }
        *quiet_ticks += 1;
        if *quiet_ticks < LEAST_OFTEN {
            if *quiet_ticks < FIRST_LOOK || !quiet_ticks.is_power_of_two() {
                return;
            }
        } else if !quiet_ticks.is_multiple_of(LEAST_OFTEN) {
            return;
        }
        let mut worker = OSWorker::new(Arc::clone(&self.runtime));
        if !self.all_tasks_stuck(&mut worker) {
            return;
        }
        // Collecting may let the program go on; then look again soon.
        *quiet_ticks = 0;
        if self.is_deadlocked(&mut worker) {
            hook(&self.task_report(&mut worker));
        }
    }

    /// Checks whether runnable work, a worker that needs the task permit, or an
    /// expired timer is waiting while any `OSWorker` has executed the same
    /// `BexTask` for `>= PREEMPT_SLICE_NS` (10 ms), and cooperatively requests preemption via `stack_limit = usize::MAX`.
    ///
    /// Belt-and-suspenders (`NB-50`): if an expired timer exists and NO worker is
    /// currently running, immediately wakes an idle worker to fire it.
    fn check_and_preempt_long_runners(&self) {
        let mut now_opt: Option<u64> = None;
        let has_expired_timer = {
            let earliest = self.min_global_timer_deadline();
            if earliest == u64::MAX {
                false
            } else {
                let now = monotonic_now_ns();
                now_opt = Some(now);
                earliest <= now
            }
        };
        if !has_expired_timer && !self.has_queued_items() && !self.has_task_waiting_for_turn() {
            return;
        }
        let now = now_opt.unwrap_or_else(monotonic_now_ns);
        let mut any_running = false;
        for slot in 0..self.max_workers {
            let start = self.workers[slot].run_start_ns.load(Ordering::Acquire);
            if start != 0 {
                any_running = true;
                if now.saturating_sub(start) >= PREEMPT_SLICE_NS {
                    self.request_preempt_slot(slot);
                }
            }
        }
        if has_expired_timer && !any_running {
            self.maybe_wake_worker();
        }
    }

    /// Atomically sets `preempt_requested = true` and poisons `worker.header.stack_limit = usize::MAX`
    /// on `slot` without risking use-after-free during `OSWorker` loop exit.
    fn request_preempt_slot(&self, slot: usize) {
        let ws = &self.workers[slot];
        // Increment reader count unless `PREEMPT_EXITING` is set.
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

    /// Returns `true` if the watchdog asked the task running on `slot` to
    /// let other work run.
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

    /// Runs `f` with a fresh `direct_task_id` scope on `worker`, restoring the
    /// prior ID afterwards (used by non-stack-switching direct-call fallbacks).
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

    /// Executes static `baml_program_init` at most once per [`bex2_abi::Runtime`] inside a
    /// clean zero-Rust-frame root [`BexTask`].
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
                self.pkg_init.complete_static_init_for_root(
                    self,
                    has_exc != 0,
                    thrown_val,
                    thrown_ctx,
                );
                self.tasks.free(root_task);
            }
            if has_exc != 0 {
                worker.rethrow_exception(thrown_val, thrown_ctx);
            }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                // SAFETY: Fallback for unsupported architectures.
                unsafe {
                    baml_rt_program_init_once(
                        ptr::from_mut(w).cast::<OSWorkerHeader>(),
                        Some(init_fn),
                    );
                }
            });
        }
    }

    /// Executes a migration-safe Rust [`RustTaskTrampolineFn`] inside a root [`BexTask`].
    pub unsafe fn run_rust_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        entry: RustTaskTrampolineFn,
        args_ptr: *const Value,
        arg_count: usize,
    ) -> Value {
        #[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
        {
            let payload = RootBootPayload {
                entry,
                args_ptr,
                arg_count,
            };
            // SAFETY: `payload` stays pinned on worker 0's stack for the entire `run_root_task`.
            unsafe {
                self.run_root_task(
                    worker,
                    root_init_and_run_entry,
                    (&raw const payload).cast::<Value>(),
                    0,
                )
            }
        }
        #[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
        {
            Self::with_fresh_direct_task_id(worker, |w| {
                let mut out = Value::NULL;
                let _ = unsafe { entry(ptr::from_mut(w), args_ptr, arg_count, &raw mut out) };
                out
            })
        }
    }

    /// Executes optional static `baml_program_init` followed by `trampoline` on
    /// clean zero-Rust-frame root [`BexTask`]s.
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

    /// Runs worker slot `0` serving concurrent calls (e.g. [`Self::spawn_root_call`])
    /// until [`Self::request_shutdown`] is called, then cleanly stops and joins all
    /// background workers and the preemption monitor.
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

    /// Signals a scheduler running [`Self::serve`] (and its background workers)
    /// to stop cleanly. Safe to call from any thread; idempotent.
    pub fn request_shutdown(&self) {
        self.serve_shutdown.store(true, Ordering::SeqCst);
        self.shutdown.store(true, Ordering::SeqCst);
        for slot in 0..self.max_workers {
            if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                self.request_preempt_slot(slot);
            }
        }
        self.poison_active_pinned_stack_limits();
        self.wake_all_workers();
    }

    /// Cleanly stops and joins all lazily spawned background `OSWorker` threads,
    /// keeping `preempt_mon` running until AFTER every worker thread has joined so
    /// CPU-bound background workers are guaranteed to yield promptly on shutdown!
    pub fn shutdown_background_workers(&self, worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Proactively preempt all running slots AND active pinned `OsThread` workers
        // before waking & joining workers.
        for slot in 0..self.max_workers {
            if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                self.request_preempt_slot(slot);
            }
        }
        self.poison_active_pinned_stack_limits();
        self.wake_all_workers();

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

        // Only stop and join `preempt_mon` AFTER all worker threads have exited!
        {
            let mut stop = self.backend.preempt_mon_lock.lock().unwrap();
            *stop = true;
            self.backend.preempt_mon_cv.notify_all();
        }
        let mon_handle = self.backend.preempt_mon_handle.lock().unwrap().take();
        if let Some(handle) = mon_handle {
            worker.enter_idle();
            let _ = handle.join();
            worker.exit_idle();
        }

        // Reset lazy-spawn flags in case another root task runs on this Scheduler.
        self.backend
            .workers_spawned
            .store(self.max_workers <= 1, Ordering::Release);
        self.backend
            .preempt_mon_started
            .store(false, Ordering::Release);
    }

    /// Poisons `header.stack_limit = usize::MAX` on every currently active pinned
    /// `OSWorker` so non-allocating BAML loops on `OsThread`s hit the safepoint poll
    /// and exit promptly on shutdown.
    pub(super) fn poison_active_pinned_stack_limits(&self) {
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

    /// Drains queued finalizers up to `target_epoch` on the live scheduler, bounded by `timeout`.
    ///
    /// Returns `true` if `completed_epoch >= target_epoch`, or `false` if `timeout` elapsed.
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

    /// Forces a final Major GC, enqueues all remaining non-`CLEANED_UP` instances for
    /// process teardown, drains them on the live scheduler within one bounded shutdown
    /// timeout (`NB-49`), and always shuts down background workers cleanly.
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

        // Publish `worker.header.stack_limit` for cooperative preemption poisoning.
        let ws = &self.workers[slot];
        ws.extra.preempt_stack_limit_ptr.store(
            ptr::from_ref(&*worker.header.stack_limit).cast_mut(),
            Ordering::Release,
        );
        ws.preempt_requested.store(false, Ordering::Release);
        ws.run_start_ns.store(0, Ordering::Release);
        // Clear `PREEMPT_EXITING` bit so preemption watchdog can observe this worker.
        ws.extra.preempt_guard.store(0, Ordering::Release);

        let mut is_searching = false;

        loop {
            if self.is_stopping(is_main) {
                break;
            }

            worker.poll_safepoint();

            // Fast local timer check (0 syscalls when local timer heap is empty).
            self.poll_worker_timers(slot);

            if let Some(item) = self.find_runnable(slot, &mut is_searching) {
                // Transition searching -> active BEFORE running task; chain-wake if last searcher!
                if is_searching {
                    is_searching = false;
                    if self.backend.park_state.stop_searching() {
                        self.maybe_wake_worker();
                    }
                }
                self.execute_run_item(slot, worker, item);
                continue;
            }

            // No work found anywhere: Delicate Dance -> park in `IoPollerOps`, sole timer
            // sleeper, or LIFO `idle_head`!
            if let Some(item) = self.park_worker(slot, worker, is_main, &mut is_searching) {
                if is_searching {
                    is_searching = false;
                    if self.backend.park_state.stop_searching() {
                        self.maybe_wake_worker();
                    }
                }
                self.execute_run_item(slot, worker, item);
            }
        }

        // Clean exit: release searching token if still held, fence out preemption watchdog,
        // and flush per-worker caches back to central pools.
        if is_searching {
            let _ = self.backend.park_state.stop_searching();
        }
        ws.run_start_ns.store(0, Ordering::Release);
        ws.preempt_requested.store(false, Ordering::Release);
        // Set `PREEMPT_EXITING` and wait for any in-flight preemption reader to finish.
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

    /// Enqueues a runnable [`RunItem`] onto `slot`'s `next_run_item` / local deque
    /// (or global Vyukov MPSC queue when `BAML_MIGRATE_STRESS=1` or overflowing),
    /// and notifies an idle `OSWorker` via `SchedulerParkState::maybe_wake_worker`.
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
            if let Some(disp_item) = RunItem::from_raw(displaced)
                && let Err(overflow) = ws.extra.deque.push_bottom(disp_item.into_raw())
            {
                let mut spilled_raw = Vec::with_capacity(130);
                ws.extra.deque.spill_half(&mut spilled_raw);
                spilled_raw.push(overflow);
                let spilled: Vec<RunItem> = spilled_raw
                    .into_iter()
                    .filter_map(RunItem::from_raw)
                    .collect();
                self.push_global_batch(&spilled);
                return;
            }
            self.maybe_wake_worker();
        } else {
            self.push_global(item);
        }
    }

    /// Wait-free push onto the global Vyukov MPSC queue + `maybe_wake_worker`.
    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.backend.global_queue.push(item);
        self.maybe_wake_worker();
    }

    #[inline]
    fn push_global_batch(&self, items: &[RunItem]) {
        if items.is_empty() {
            return;
        }
        self.backend.global_queue.push_batch(items);
        self.maybe_wake_worker();
    }

    #[inline]
    fn wake_poller_or_timer_sleeper(&self) {
        if self.active_io_poller().is_some() {
            // With no waker yet, no worker is blocked in `poll_blocking`: `park_worker`
            // creates it before `set_poller_parked`, whose fence pairs with our caller's.
            if let Some(waker) = self.backend.io_poller_waker.get() {
                // SAFETY: `waker` is live, and `IoPollerOps::wake` is thread-safe.
                unsafe { (waker.wake)(waker.raw) };
            }
            // If an `OSWorker` parked in `timer_parker` before `IoPollerOps` was
            // lazily registered, wake it too so it releases `poller_claimed` and
            // hands polling over to `ops.poll_blocking`.
            if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
                self.backend.timer_parker.unpark_plain();
            }
        } else {
            self.backend.timer_parker.unpark_plain();
        }
    }

    /// Returns this scheduler's `IoPollerOps` waker, creating it on first use, or null if
    /// it cannot be created now. The caller must hold `poller_claimed`.
    fn io_poller_waker(&self, ops: &IoPollerOps, state: *mut c_void) -> *mut c_void {
        if let Some(waker) = self.backend.io_poller_waker.get() {
            return waker.raw;
        }
        // SAFETY: `state` belongs to `ops`.
        let raw = unsafe { (ops.waker_new)(state) };
        if raw.is_null() {
            return raw;
        }
        self.backend
            .io_poller_waker
            .get_or_init(|| IoPollerWaker {
                raw,
                wake: ops.wake,
                free: ops.waker_free,
            })
            .raw
    }

    /// Wakes a worker parked in pure-compute `timer_parker.park_timeout(...)`
    /// when `IoPollerOps` is lazily registered so it drops `poller_claimed`
    /// and transitions to `ops.poll_blocking`.
    #[inline]
    pub(super) fn on_io_poller_registered(&self) {
        fence(Ordering::SeqCst);
        if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
            self.backend.timer_parker.unpark_plain();
        }
    }

    #[inline]
    fn maybe_wake_worker(&self) {
        self.backend
            .park_state
            .maybe_wake_worker(&self.backend.parkers, || {
                self.wake_poller_or_timer_sleeper();
            });
    }

    pub(super) fn wake_all_workers(&self) {
        self.backend
            .park_state
            .wake_all_idle(&self.backend.parkers, || {
                self.wake_poller_or_timer_sleeper();
            });
    }

    fn pop_global(&self, dst_deque: Option<&ChaseLevDeque<u8>>) -> Option<RunItem> {
        if !self.backend.global_queue.has_items(Ordering::Acquire) {
            return None;
        }
        let max_extra = if !self.migrate_stress && dst_deque.is_some() {
            (self.backend.global_queue.approx_len() / self.max_workers.max(1)).min(16)
        } else {
            0
        };
        let mut overflow_item: Option<RunItem> = None;
        let first = self.backend.global_queue.pop_batch(max_extra, |extra| {
            if let Some(deque) = dst_deque {
                if let Err(unpushed) = deque.push_bottom(extra.into_raw()) {
                    overflow_item = RunItem::from_raw(unpushed);
                    return false;
                }
                true
            } else {
                false
            }
        });
        if let Some(ov) = overflow_item {
            self.backend.global_queue.push(ov);
        }
        first
    }

    /// Time-bounded non-blocking I/O poll for busy `OSWorker`s in `find_runnable`:
    /// exits in 1 atomic load when no `IoPollerOps` is registered (pure-compute) or
    /// no waiters exist, and polls at most once per `min_interval_ns` (1 ms).
    fn try_poll_io_nonblocking_if_stale(&self, min_interval_ns: u64) -> Option<RunItem> {
        let (ops, state) = self.active_io_poller()?;
        // SAFETY: `has_waiters` is a lock-free atomic check.
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return None;
        }
        let now = monotonic_now_ns();
        let last = self.last_netpoll_ns.load(Ordering::Relaxed);
        if now.saturating_sub(last) < min_interval_ns {
            return None;
        }
        let _guard = PollerClaimGuard::try_claim(&self.poller_claimed)?;
        // Re-check staleness under `poller_claimed` to avoid redundant back-to-back polls.
        if now.saturating_sub(self.last_netpoll_ns.load(Ordering::Relaxed)) < min_interval_ns {
            return None;
        }
        self.last_netpoll_ns.store(now, Ordering::Relaxed);
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(self),
            push_to_global: false,
            first_item: None,
        };
        // SAFETY: Holding `poller_claimed` ensures single-poller access; `ctx` lives across call.
        let _ = unsafe {
            (ops.poll_nonblocking)(
                state,
                io_poller_wake_callback,
                (&raw mut ctx).cast::<c_void>(),
            )
        };
        ctx.first_item
    }

    /// Background `preempt_monitor` non-blocking I/O poll called from `preempt_monitor_loop` when
    /// all `OSWorker`s are CPU-saturated and `>= NETPOLL_PREEMPT_MONITOR_INTERVAL_NS` (2 ms) has
    /// elapsed since the last poll. Pushes all ready items to the FIFO global queue.
    ///
    /// Releases `poller_claimed` with `Ordering::SeqCst` and immediately checks whether
    /// `!is_poller_parked()` with active waiters or timers (`NB-50`) so an `OSWorker`
    /// that bounced off `poller_claimed` into `idle_head` is woken with zero latency!
    pub fn try_poll_io_from_preempt_monitor(&self) {
        let Some((ops, state)) = self.active_io_poller() else {
            return;
        };
        // SAFETY: `has_waiters` is a lock-free atomic check.
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return;
        }
        let now = monotonic_now_ns();
        let last = self.last_netpoll_ns.load(Ordering::Relaxed);
        if now.saturating_sub(last) < NETPOLL_PREEMPT_MONITOR_INTERVAL_NS {
            return;
        }
        let Some(poller_guard) = PollerClaimGuard::try_claim(&self.poller_claimed) else {
            // Belt-and-suspenders for off-worker `BexNetPoller::global()` init:
            // if a worker is still holding `poller_claimed` inside `timer_parker`,
            // wake it so it hands polling over to `ops.poll_blocking`.
            if self.backend.timer_sleeper_parked.load(Ordering::SeqCst) {
                self.backend.timer_parker.unpark_plain();
            }
            return;
        };
        let mut did_poll = false;
        if now.saturating_sub(self.last_netpoll_ns.load(Ordering::Relaxed))
            >= NETPOLL_PREEMPT_MONITOR_INTERVAL_NS
        {
            self.last_netpoll_ns.store(now, Ordering::Relaxed);
            let mut ctx = PollDispatchCtx {
                sched: ptr::from_ref(self),
                push_to_global: true,
                first_item: None,
            };
            // SAFETY: Holding `poller_claimed` ensures single-poller access; `ctx` lives across call.
            let _ = unsafe {
                (ops.poll_nonblocking)(
                    state,
                    io_poller_wake_callback,
                    (&raw mut ctx).cast::<c_void>(),
                )
            };
            did_poll = true;
        }
        // Release `poller_claimed` with `SeqCst` BEFORE checking `is_poller_parked()` (`NB-50`).
        drop(poller_guard);
        let _ = did_poll;
        if !self.backend.park_state.is_poller_parked()
            && (unsafe { (ops.has_waiters)(state) } != 0
                || self.min_global_timer_deadline() != u64::MAX)
        {
            self.maybe_wake_worker();
        }
    }

    #[inline]
    fn has_active_io_waiters(&self) -> bool {
        self.active_io_poller()
            .is_some_and(|(ops, state)| unsafe { (ops.has_waiters)(state) } != 0)
    }

    /// Finds the next runnable [`RunItem`] for `OSWorker` `slot`:
    /// 1. Time-bounded netpoll (`>= 1 ms` stale) + 1-in-61 fairness tick (`global_queue` + netpoll).
    /// 2. Local `next_run_item` slot.
    /// 3. Local 256-slot `ChaseLevDeque::pop_bottom`.
    /// 4. Global Vyukov MPSC batch pop.
    /// 5. Non-blocking `IoPollerOps::poll_nonblocking`.
    /// 6. Adaptive spinning (`<= max(1, N / 2)` searching workers, 4 randomized steal
    ///    rounds across peer deques, peer timers, and peer `next_run_item`).
    fn find_runnable(&self, slot: usize, is_searching: &mut bool) -> Option<RunItem> {
        let ws = &self.workers[slot];
        let tick = {
            let mut local = ws.local.borrow_mut();
            local.extra.poll_tick = local.extra.poll_tick.wrapping_add(1);
            local.extra.poll_tick
        };

        // 1a. Time-bounded non-blocking I/O poll (<= 1 ms staleness under CPU saturation).
        if let Some(item) = self.try_poll_io_nonblocking_if_stale(NETPOLL_WORKER_INTERVAL_NS) {
            return Some(item);
        }

        // 1b. Fairness check every 61st tick: prevent global queue or netpoll starvation.
        if tick.is_multiple_of(61) {
            if let Some(item) = self.pop_global(None) {
                return Some(item);
            }
            if let Some(item) = self.try_poll_io_nonblocking() {
                return Some(item);
            }
        }

        // 2. Local `next_run_item` single-slot LIFO fast path.
        if let Some(rn) = RunItem::from_raw(
            ws.extra
                .next_run_item
                .swap(ptr::null_mut(), Ordering::AcqRel),
        ) {
            return Some(rn);
        }

        // 3. Local 256-slot Chase-Lev deque.
        if let Some(raw) = ws.extra.deque.pop_bottom()
            && let Some(item) = RunItem::from_raw(raw)
        {
            return Some(item);
        }

        // 4. Global Vyukov MPSC queue (batch pull into local deque).
        if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
            return Some(item);
        }

        // 5. Non-blocking I/O poll before entering adaptive steal spinning.
        if let Some(item) = self.try_poll_io_nonblocking() {
            return Some(item);
        }

        // 6. Adaptive spinning & randomized single-CAS batch stealing.
        let n = self.workers.len();
        if n <= 1 {
            // Single-worker mode: still poll external timers before parking.
            self.poll_external_timers();
            return self.pop_global(None);
        }

        if !*is_searching {
            if self
                .backend
                .park_state
                .try_start_searching(self.backend.max_searching)
            {
                *is_searching = true;
            } else {
                // Searching budget (`max(1, N/2)`) is full: do one quick steal pass without spinning.
                return self.steal_once(slot, true);
            }
        }

        // Searching worker: 4 randomized steal rounds across peer deques + timer heaps.
        // Only steal peer `next_run_item` on the final round (`round == 3`) so a task
        // woken right before its peer parks stays cache-hot on the same OSWorker while
        // CPU-bound single-task spawns are still stolen within ~150-300 ns.
        for round in 0..4usize {
            if let Some(item) = self.steal_once(slot, round == 3) {
                return Some(item);
            }
            // Check global queue, external timers, and non-blocking I/O between rounds.
            if let Some(item) = self.pop_global(Some(&ws.extra.deque)) {
                return Some(item);
            }
            self.poll_external_timers();
            if let Some(item) = self.try_poll_io_nonblocking() {
                return Some(item);
            }
            if let Some(rn) = RunItem::from_raw(
                ws.extra
                    .next_run_item
                    .swap(ptr::null_mut(), Ordering::AcqRel),
            ) {
                return Some(rn);
            }
            if let Some(raw) = ws.extra.deque.pop_bottom()
                && let Some(item) = RunItem::from_raw(raw)
            {
                return Some(item);
            }
            if round < 3 {
                // Brief exponential spin backoff before next steal sweep.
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
        let ws = &self.workers[slot];
        let start = {
            let mut local = ws.local.borrow_mut();
            local.extra.next_rand() % n
        };
        let mut now_cached: Option<u64> = None;

        for offset in 0..n {
            let victim_idx = (start + offset) % n;
            if victim_idx == slot {
                continue;
            }
            let victim = &self.workers[victim_idx];

            // Steal expired timers from busy/idle peer timer heaps.
            let peer_next = victim.next_deadline_ns.load(Ordering::Acquire);
            if peer_next != u64::MAX {
                let now = *now_cached.get_or_insert_with(monotonic_now_ns);
                if peer_next <= now {
                    self.poll_worker_timers_with_now(victim_idx, now);
                }
            }

            // Single-CAS batch half-steal from peer deque.
            if let Some(raw) = victim.extra.deque.steal_half_into(&ws.extra.deque, |_| {})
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
        if self.backend.global_queue.has_items(Ordering::SeqCst) {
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

    /// Delicate Dance + Unified Parking:
    /// 1. Transitions searching -> non-searching; if LAST searching worker, performs
    ///    final recheck of global/peer queues and timers before entering idle.
    /// 2. Transitions `worker.enter_idle()` (`SAFEPOINT_IDLE`).
    /// 3. If `IoPollerOps` is registered AND `poller_lock` acquired -> blocks in
    ///    `IoPollerOps::poll_blocking(timeout_ns)` (directly returning first ready item!).
    /// 4. Else if pure-compute timers exist AND `poller_lock` acquired -> sole timer
    ///    sleeper blocks in `timer_parker.park_timeout(earliest - now)`.
    /// 5. Otherwise pushes `slot` onto LIFO `idle_head`, rechecks work/shutdown, and
    ///    parks indefinitely on `parkers[slot].park()`.
    fn park_worker(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        is_main: bool,
        is_searching: &mut bool,
    ) -> Option<RunItem> {
        // Step 1: Exit searching mode before parking.
        if *is_searching {
            *is_searching = false;
            let was_last = self.backend.park_state.stop_searching();
            if was_last {
                // Delicate Dance: SeqCst fence + final recheck of all queues & timers!
                fence(Ordering::SeqCst);
                if self.has_queued_items() || self.has_expired_timers() {
                    return None;
                }
            }
        }

        if self.is_stopping(is_main) || self.has_queued_items() {
            return None;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_worker_idle;
            if let Some(f) = hook {
                f(ptr::from_mut(worker));
            }
        }

        // The monitor thread finds deadlocks; a program that has spawned nothing
        // has not needed it until now.
        if self.deadlock_hook.get().is_some()
            && !self.backend.preempt_mon_started.load(Ordering::Acquire)
            && let Some(sched_arc) = self.backend.self_weak.get().and_then(Weak::upgrade)
        {
            self.start_monitor(sched_arc);
        }

        // Step 2: Enter `SAFEPOINT_IDLE` so STW GC pins this worker without waking it!
        worker.enter_idle();

        // Step 3 & 4: Try to become the single poller / timer sleeper!
        let mut bounced_off_poller_claim = false;
        if let Some(poller_guard) = PollerClaimGuard::try_claim(&self.poller_claimed) {
            if let Some((ops, state)) = self.active_io_poller() {
                let waker = self.io_poller_waker(ops, state);
                match self.backend.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        // Post-set SeqCst recheck (pairs with `maybe_wake_worker` / `wake_all`).
                        if self.is_stopping(is_main) || self.has_queued_items() {
                            self.backend.park_state.clear_poller_parked();
                            drop(poller_guard);
                            worker.exit_idle();
                            return None;
                        }
                        let earliest = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if earliest != u64::MAX && now >= earliest {
                            self.backend.park_state.clear_poller_parked();
                            drop(poller_guard);
                            worker.exit_idle();
                            for s in 0..self.max_workers {
                                self.poll_worker_timers_with_now(s, now);
                            }
                            self.poll_external_timers_with_now(now);
                            return None;
                        }
                        let timeout_ns = if earliest == u64::MAX {
                            u64::MAX
                        } else {
                            earliest.saturating_sub(now)
                        };
                        let timeout_ns = if waker.is_null() {
                            timeout_ns.min(NETPOLL_NO_WAKER_TIMEOUT_NS)
                        } else {
                            timeout_ns
                        };
                        let mut ctx = PollDispatchCtx {
                            sched: ptr::from_ref(self),
                            push_to_global: false,
                            first_item: None,
                        };
                        self.last_netpoll_ns.store(now, Ordering::Relaxed);
                        // SAFETY: Holding `poller_claimed` in `SAFEPOINT_IDLE`.
                        let _ = unsafe {
                            (ops.poll_blocking)(
                                state,
                                waker,
                                timeout_ns,
                                io_poller_wake_callback,
                                (&raw mut ctx).cast::<c_void>(),
                            )
                        };
                        let wake_now = monotonic_now_ns();
                        self.last_netpoll_ns.store(wake_now, Ordering::Relaxed);
                        self.backend.park_state.clear_poller_parked();
                        drop(poller_guard);
                        worker.exit_idle();
                        if earliest != u64::MAX && wake_now >= earliest {
                            for s in 0..self.max_workers {
                                self.poll_worker_timers_with_now(s, wake_now);
                            }
                            self.poll_external_timers_with_now(wake_now);
                        }
                        return ctx.first_item;
                    }
                }
            }
            // Pure-compute binary: claim sole timer sleeper ONLY if a timer is armed!
            let earliest = self.min_global_timer_deadline();
            if earliest != u64::MAX {
                match self.backend.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        // Publish `timer_sleeper_parked` with a `SeqCst` fence BEFORE
                        // checking `active_io_poller().is_none()` and `min_global_timer_deadline()`
                        // to close the Dekker race against both lazy `IoPollerOps`
                        // registration (`on_io_poller_registered`) and `arm_timer_entry`.
                        self.backend
                            .timer_sleeper_parked
                            .store(true, Ordering::SeqCst);
                        fence(Ordering::SeqCst);
                        let earliest_now = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if self.active_io_poller().is_none()
                            && !self.is_stopping(is_main)
                            && !self.has_queued_items()
                            && earliest_now != u64::MAX
                            && earliest_now > now
                        {
                            self.backend
                                .timer_parker
                                .park_timeout(Duration::from_nanos(earliest_now - now));
                        }
                        self.backend
                            .timer_sleeper_parked
                            .store(false, Ordering::SeqCst);
                        self.backend.park_state.clear_poller_parked();
                        drop(poller_guard);
                        worker.exit_idle();
                        // Immediately dispatch any timers that expired while sleeping
                        // (including timers armed on peer worker heaps).
                        let wake_now = monotonic_now_ns();
                        for s in 0..self.max_workers {
                            self.poll_worker_timers_with_now(s, wake_now);
                        }
                        self.poll_external_timers_with_now(wake_now);
                        return None;
                    }
                }
            }
            drop(poller_guard);
        } else {
            bounced_off_poller_claim = true;
        }

        // Step 5: Push `slot` onto LIFO `idle_head` and park indefinitely until popped!
        match self
            .backend
            .park_state
            .push_idle(slot, &self.backend.parkers)
        {
            PushIdleOutcome::BecameSearching => {
                *is_searching = true;
                worker.exit_idle();
                return None;
            }
            PushIdleOutcome::PushedIdle => {}
        }

        // Post-`push_idle` SeqCst recheck closing the final lost-wakeup window
        // (including `NB-50`: transient `poller_claimed` holder like `preempt_monitor` released
        // before `push_idle` while waiters/timers still need a poller).
        if self.is_stopping(is_main) {
            // Drain all idle workers (including `slot`) so `slot` is popped before returning.
            self.wake_all_workers();
            let woke_searching = self.backend.parkers[slot].park();
            *is_searching = woke_searching;
            worker.exit_idle();
            return None;
        }

        let needs_poller_retry = bounced_off_poller_claim
            && !self.backend.park_state.is_poller_parked()
            && !self.poller_claimed.load(Ordering::SeqCst)
            && (self.has_active_io_waiters() || self.min_global_timer_deadline() != u64::MAX);

        if self.has_queued_items() || self.has_expired_timers() || needs_poller_retry {
            if self
                .backend
                .park_state
                .try_pop_self_or_wake_top(slot, &self.backend.parkers)
            {
                // Popped ourselves directly off `idle_head` with a searching token!
                *is_searching = true;
                worker.exit_idle();
                return None;
            }
            // Another worker was woken (or already popped us); park cleanly to preserve
            // the no-cycle invariant on `idle_head`.
        }

        let woke_searching = self.backend.parkers[slot].park();
        *is_searching = woke_searching;
        worker.exit_idle();
        None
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

    #[inline]
    fn has_expired_timers(&self) -> bool {
        let earliest = self.min_global_timer_deadline();
        earliest != u64::MAX && monotonic_now_ns() >= earliest
    }

    fn poll_external_timers(&self) {
        let next = self.external_next_deadline_ns.load(Ordering::Acquire);
        if next == u64::MAX {
            return;
        }
        let now = monotonic_now_ns();
        if now < next {
            return;
        }
        self.poll_external_timers_with_now(now);
    }
}
