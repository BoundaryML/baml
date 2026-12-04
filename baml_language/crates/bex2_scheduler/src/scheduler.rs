//! Lazy `N`-[`OSWorker`] work-stealing [`Scheduler`], timer min-heap,
//! `BexTask` lifecycle dispatch, `BAML_MIGRATE_STRESS=1` verification mode,
//! and Phase 3 (`bex2_io` / `bex2_telemetry`) plugin hooks.

use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    ffi::c_void,
    ptr,
    sync::{
        Arc, Condvar, Mutex, OnceLock, RwLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering, fence},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use bex2_heap::{OSWorker, OnGcCompleteHook, RootVisitor, Runtime};
#[cfg(not(target_arch = "aarch64"))]
use bex2_heap_types::object::OSWorkerHeader;
use bex2_heap_types::{
    exports::{ProgramInitFn, TrampolineFn},
    layout::{FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_PENDING, FUTURE_READY},
    object::{
        ArrayObject, ArrayStorageObject, BigintObject, BoundMethodObject, ClosureObject,
        FutureObject, InstanceObject, OwnedObject, RawFunctionObject, RealizedFunctionObject,
        StringObject,
    },
    value::{ObjectHeader, Value, atomic_load_value_relaxed, tag},
};

#[cfg(not(target_arch = "aarch64"))]
use crate::pkg_init::baml_rt_program_init_once;
use crate::{
    deque::ChaseLevDeque,
    future::{
        AwaitAnyGroup, WAITER_KIND_AWAIT_ANY, WAITER_KIND_SINGLE, WaiterPool,
        discard_unregistered_waiter, future_mark_observed, future_read_settled, future_settle,
        future_status, future_try_push_waiter, value_as_future,
    },
    pkg_init::{
        PackageInitTable, RootBootPayload, RustTaskTrampolineFn, program_init_trampoline,
        root_init_and_run_entry,
    },
    service::{ServiceCall, ServiceOutcome},
    stack::StackPool,
    switch::{bex2_task_boot_trampoline, enter_task},
    sync::{
        AtomicLockTable, AtomicWaitTicket, CancelTokenInner, PermitDropGuard, PermitHold,
        SemaphoreCoordinator, SemaphoreInner, snapshot_array_len_and_storage,
    },
    task::{
        ActiveWait, BexTask, BexTaskSlab, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY,
        PARK_OP_AWAIT_SLOW, PARK_OP_COMPLETE, PARK_OP_IO_WAIT, PARK_OP_NONE,
        PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN, PARK_OP_SPAWN_SIMPLE,
        PARK_OP_YIELD, TASK_DEAD, TASK_FREE, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING,
        TASK_RUNNABLE, TASK_RUNNING, pack_state_gen, unpack_task_handle,
    },
};

/// Monotonic nanoseconds since process timer epoch (never called when `next_timer_ns == u64::MAX`).
#[inline]
pub fn monotonic_now_ns() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    #[allow(clippy::cast_possible_truncation)]
    {
        origin.elapsed().as_nanos() as u64
    }
}

/// Optional lifecycle hook table registered by Phase 3's `bex2_telemetry` archive.
///
/// Every hook pointer is null-checked on dispatch so pure-compute programs pay
/// zero telemetry overhead when unregistered.
#[derive(Clone, Copy, Default)]
pub struct TelemetryHooks {
    pub on_worker_idle: Option<fn(worker: *mut OSWorker)>,
    pub on_task_spawn: Option<fn(parent: *mut BexTask, child: *mut BexTask)>,
    pub on_task_park: Option<fn(task: *mut BexTask)>,
    pub on_task_resume: Option<fn(task: *mut BexTask)>,
    pub on_gc_complete: Option<OnGcCompleteHook>,
}

/// Per-`OSWorker` scheduling queue (`runnext` single-slot fast path + 256-slot Chase-Lev deque).
#[repr(C, align(128))]
struct WorkerQueue {
    runnext: AtomicPtr<BexTask>,
    deque: ChaseLevDeque<BexTask>,
    poll_tick: AtomicU64,
}

impl WorkerQueue {
    fn new() -> Self {
        Self {
            runnext: AtomicPtr::new(ptr::null_mut()),
            deque: ChaseLevDeque::new(),
            poll_tick: AtomicU64::new(0),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct TimerEntry {
    deadline_ns: u64,
    seq: u64,
    task: *mut BexTask,
    task_gen: u32,
}

unsafe impl Send for TimerEntry {}

impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.deadline_ns
            .cmp(&other.deadline_ns)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}

impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Lifetime-safe wakeup gate bridging external threads (`bex2_io::WakeHandle`,
/// GC-finalized [`crate::PermitDropGuard`]) to a [`Scheduler`].
///
/// Holds a `RwLock<Option<*const Scheduler>>` that is cleared to `None` inside
/// `Scheduler::drop` while holding the write lock. Any late wakeup firing after
/// the [`Scheduler`] (and its [`BexTaskSlab`]) drops observes `None` under the
/// read lock and cleanly no-ops with zero use-after-free.
pub struct SchedulerWakeGate {
    scheduler: RwLock<Option<*const Scheduler>>,
}

unsafe impl Send for SchedulerWakeGate {}
unsafe impl Sync for SchedulerWakeGate {}

impl SchedulerWakeGate {
    fn new_unlinked() -> Arc<Self> {
        Arc::new(Self {
            scheduler: RwLock::new(None),
        })
    }

    fn bind(&self, sched: *const Scheduler) {
        *self.scheduler.write().unwrap() = Some(sched);
    }

    fn close(&self) {
        *self.scheduler.write().unwrap() = None;
    }

    /// Wakes `(task, expected_gen)` if the owning [`Scheduler`] is still alive.
    pub unsafe fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            sched.wake_task(task, expected_gen);
        }
    }

    /// Marks `task.io_notified = true` (if generation still matches) and wakes
    /// `(task, expected_gen)` if the owning [`Scheduler`] is still alive.
    ///
    /// Safe to invoke from any external thread (e.g. Tokio reactor or
    /// `spawn_blocking`) even after the [`Scheduler`] and [`Runtime`] have dropped.
    pub unsafe fn wake_task_from_io(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            unsafe {
                if (*task).generation(Ordering::Acquire) != expected_gen {
                    return;
                }
                (*task).io_notified.store(true, Ordering::SeqCst);
            }
            sched.wake_task(task, expected_gen);
        }
    }
}

/// Global queue + timer + park/unpark state shared by all `OSWorker`s.
pub struct Scheduler {
    pub runtime: Arc<Runtime>,
    pub tasks: BexTaskSlab,
    pub stacks: StackPool,
    pub waiters: WaiterPool,
    pub semaphores: Arc<SemaphoreCoordinator>,
    pub atomic_locks: AtomicLockTable,
    pub pkg_init: PackageInitTable,
    wake_gate: Arc<SchedulerWakeGate>,

    max_workers: usize,
    migrate_stress: bool,
    workers_spawned: AtomicBool,
    bg_threads: Mutex<Vec<JoinHandle<()>>>,

    queues: Vec<WorkerQueue>,
    global_queue: Mutex<VecDeque<*mut BexTask>>,
    global_len: AtomicUsize,

    timers: Mutex<BinaryHeap<Reverse<TimerEntry>>>,
    next_timer_ns: AtomicU64,
    next_timer_seq: AtomicU64,

    park_lock: Mutex<()>,
    park_cv: Condvar,
    parked_workers: AtomicUsize,

    root_done: AtomicBool,
    shutdown: AtomicBool,
    /// Set by `start_service`: task steps then run under `catch_unwind`.
    service_mode: AtomicBool,
    /// Embedders' root visitors with their contexts (as addresses).
    extra_roots: Mutex<Vec<(ExtraRootsFn, usize)>>,
    telemetry_hooks: Mutex<TelemetryHooks>,
    has_telemetry_hooks: AtomicBool,
    /// Called when a spawned task of a service call ends with an error (see
    /// [`TaskFailedHook`]), with its context (as an address).
    task_failed_hook: Mutex<Option<(TaskFailedHook, usize)>>,
    has_task_failed_hook: AtomicBool,
}

/// Called on the worker, outside any task, right after a spawned task whose
/// `call_tag` is non-zero settled its future with an error: `(ctx, worker,
/// call_tag, future, error)`. It must not allocate on the heap or park; the
/// values stay valid only during the call.
pub type TaskFailedHook = unsafe fn(*const c_void, &mut OSWorker, u64, Value, Value);

unsafe impl Send for Scheduler {}
unsafe impl Sync for Scheduler {}

fn detect_worker_count() -> usize {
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

fn detect_migrate_stress() -> bool {
    std::env::var("BAML_MIGRATE_STRESS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Stop-The-World GC `ExtraRootVisitorFn` registered on `Runtime.safepoint`.
unsafe fn visit_scheduler_roots(context: *const c_void, visitor: &mut dyn RootVisitor) {
    if context.is_null() {
        return;
    }
    let scheduler = unsafe { &*context.cast::<Scheduler>() };
    unsafe {
        scheduler
            .tasks
            .visit_gc_roots(&scheduler.runtime.stack_maps, visitor);
        scheduler.pkg_init.visit_gc_roots(visitor);
    }
    // Roots added by embedders (the library boundary's handle table). Nobody
    // holds this lock across an allocation, so it is free during a collection.
    let extra = scheduler.extra_roots.lock().unwrap();
    for &(f, ctx) in extra.iter() {
        // SAFETY: each visitor's context stays valid until it is removed.
        unsafe { f(ctx as *const c_void, visitor) };
    }
}

/// An embedder's root visitor, called during every collection after the
/// scheduler's own roots (see [`Scheduler::add_extra_roots`]).
pub type ExtraRootsFn = unsafe fn(context: *const c_void, visitor: &mut dyn RootVisitor);

impl Scheduler {
    /// Creates a [`Scheduler`] attached to `runtime` with worker count determined
    /// from `BAML_WORKERS` or `available_parallelism().clamp(1, 64)`.
    pub fn new(runtime: Arc<Runtime>) -> Arc<Self> {
        Self::with_worker_count(runtime, detect_worker_count())
    }

    /// Creates a [`Scheduler`] with an explicit maximum `OSWorker` count (`1..=64`).
    pub fn with_worker_count(runtime: Arc<Runtime>, max_workers: usize) -> Arc<Self> {
        let max_workers = max_workers.clamp(1, 64);
        let migrate_stress = detect_migrate_stress();
        let queues = (0..max_workers).map(|_| WorkerQueue::new()).collect();
        let wake_gate = SchedulerWakeGate::new_unlinked();
        let sched = Arc::new(Self {
            runtime,
            tasks: BexTaskSlab::new(),
            stacks: StackPool::default(),
            waiters: WaiterPool::new(),
            semaphores: SemaphoreCoordinator::new(),
            atomic_locks: AtomicLockTable::new(),
            pkg_init: PackageInitTable::new(),
            wake_gate,
            max_workers,
            migrate_stress,
            workers_spawned: AtomicBool::new(max_workers <= 1),
            bg_threads: Mutex::new(Vec::new()),
            queues,
            global_queue: Mutex::new(VecDeque::new()),
            global_len: AtomicUsize::new(0),
            timers: Mutex::new(BinaryHeap::new()),
            next_timer_ns: AtomicU64::new(u64::MAX),
            next_timer_seq: AtomicU64::new(1),
            park_lock: Mutex::new(()),
            park_cv: Condvar::new(),
            parked_workers: AtomicUsize::new(0),
            root_done: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            service_mode: AtomicBool::new(false),
            extra_roots: Mutex::new(Vec::new()),
            telemetry_hooks: Mutex::new(TelemetryHooks::default()),
            has_telemetry_hooks: AtomicBool::new(false),
            task_failed_hook: Mutex::new(None),
            has_task_failed_hook: AtomicBool::new(false),
        });

        let raw_ptr = Arc::as_ptr(&sched).cast::<c_void>().cast_mut();
        sched.wake_gate.bind(Arc::as_ptr(&sched));
        sched.runtime.scheduler.store(raw_ptr, Ordering::Release);
        unsafe {
            sched
                .runtime
                .safepoint
                .set_extra_root_visitor(Some((visit_scheduler_roots, raw_ptr.cast_const())));
        }
        sched
    }

    /// Returns a cloned lifetime-safe [`SchedulerWakeGate`] for external wakers
    /// (`bex2_io::WakeHandle`) and GC-finalized [`crate::PermitDropGuard`]s.
    #[inline]
    pub fn wake_gate(&self) -> Arc<SchedulerWakeGate> {
        Arc::clone(&self.wake_gate)
    }

    /// Returns a borrowed reference to the [`Scheduler`] attached to `worker.runtime`,
    /// or `None` if no scheduler is attached.
    #[inline]
    pub fn from_worker(worker: &OSWorker) -> Option<&Self> {
        let ptr = worker.runtime.scheduler.load(Ordering::Acquire);
        if ptr.is_null() {
            None
        } else {
            Some(unsafe { &*ptr.cast::<Self>() })
        }
    }

    /// Returns the maximum configured number of `OSWorker` threads.
    #[inline]
    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    /// Returns `true` if background `OSWorker` threads (`1..N`) have been spawned.
    #[inline]
    pub fn workers_spawned(&self) -> bool {
        self.workers_spawned.load(Ordering::Acquire)
    }

    /// Registers optional Phase 3 (`bex2_telemetry`) lifecycle hooks.
    /// Sets (or clears) the hook for failed spawned tasks of service calls.
    ///
    /// # Safety
    /// `ctx` must stay valid until the hook is cleared (or the scheduler
    /// dropped). Clearing waits for a hook that is running; the hook must not
    /// call this.
    pub unsafe fn set_task_failed_hook(&self, hook: Option<(TaskFailedHook, *const c_void)>) {
        *self.task_failed_hook.lock().unwrap() = hook.map(|(f, c)| (f, c as usize));
        self.has_task_failed_hook
            .store(hook.is_some(), Ordering::Release);
    }

    /// Runs the failed-task hook for `task` (a spawned task that settled its
    /// future with `error`).
    fn report_task_failure(&self, worker: &mut OSWorker, task: *mut BexTask, error: Value) {
        if !self.has_task_failed_hook.load(Ordering::Acquire) {
            return;
        }
        let t = unsafe { &*task };
        if t.call_tag == 0 {
            return;
        }
        // Held through the call: `set_task_failed_hook(None)` then cannot
        // return (and its caller free `ctx`) while a hook still runs. A hook
        // must not set the hook itself.
        let hook = self.task_failed_hook.lock().unwrap();
        if let Some((f, ctx)) = *hook {
            unsafe { f(ctx as *const c_void, worker, t.call_tag, t.future, error) };
        }
    }

    pub fn set_telemetry_hooks(&self, hooks: TelemetryHooks) {
        let any = hooks.on_worker_idle.is_some()
            || hooks.on_task_spawn.is_some()
            || hooks.on_task_park.is_some()
            || hooks.on_task_resume.is_some();
        *self.telemetry_hooks.lock().unwrap() = hooks;
        self.has_telemetry_hooks.store(any, Ordering::Release);
        self.runtime
            .safepoint
            .set_on_gc_complete(hooks.on_gc_complete);
    }

    /// Lazily spawns background `OSWorker`s `1..max_workers` on first `spawn`.
    pub fn ensure_workers_started(self: &Arc<Self>) {
        if self.workers_spawned.load(Ordering::Acquire) || self.max_workers <= 1 {
            return;
        }
        let mut guard = self.bg_threads.lock().unwrap();
        if self.workers_spawned.load(Ordering::Acquire) {
            return;
        }
        for slot in 1..self.max_workers {
            let sched_clone = Arc::clone(self);
            let handle = thread::Builder::new()
                .name(format!("bex2-os-worker-{slot}"))
                .spawn(move || {
                    let mut worker = OSWorker::new(Arc::clone(&sched_clone.runtime));
                    sched_clone.background_worker_loop(slot, &mut worker);
                })
                .expect("spawn OSWorker thread");
            guard.push(handle);
        }
        self.workers_spawned.store(true, Ordering::Release);
    }

    /// Executes the root BAML entry function inside a root [`BexTask`] on an
    /// 8 MiB guard-paged [`crate::BexTaskStack`] so the root task itself can
    /// freely `spawn`, `await`, `await_any`, `sleep`, and migrate across `OSWorker`s.
    ///
    /// Returns the entry function's return [`Value`] (or `Value::NULL` with
    /// `worker.has_exception() == true` if an uncaught exception escaped).
    pub unsafe fn run_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        argc: usize,
    ) -> Value {
        self.root_done.store(false, Ordering::Release);
        self.shutdown.store(false, Ordering::Release);

        // Allocate the root BexTask on an 8 MiB guard-paged stack.
        let root_task = self.tasks.allocate();
        let root_stack = self.stacks.allocate_main_stack();
        let root_token = CancelTokenInner::new();
        let root_gen = unsafe { (*root_task).generation(Ordering::Acquire) };
        root_token.register_task(root_task, root_gen);

        unsafe {
            (*root_task).is_root = true;
            (*root_task).cancel_token = Some(root_token);
            (*root_task).boot_fn = trampoline as usize;
            (*root_task).boot_args_ptr = args_ptr as usize;
            (*root_task).boot_argc = argc;
            (*root_task).init_stack(root_stack, bex2_task_boot_trampoline as *const () as usize);
        }

        // Enqueue root task on worker 0 and drive the scheduler loop until root completes.
        self.enqueue_task(0, root_task);
        self.worker_loop(0, worker, true);

        // Shut down any lazily spawned background OSWorkers before inspecting final result.
        self.shutdown_background_workers(worker);

        // Extract final outcome from the still-rooted `TASK_DEAD` root task and free it.
        let (result, thrown_val, thrown_ctx, has_exc) = unsafe {
            (
                (*root_task).boot_out,
                (*root_task).thrown_value,
                (*root_task).thrown_context,
                (*root_task).has_exception,
            )
        };
        unsafe { self.tasks.free(root_task) };

        if has_exc != 0 {
            worker.set_exception_with_context(thrown_val, thrown_ctx);
            Value::NULL
        } else {
            result
        }
    }

    /// Configures the statically compiled package count (`0..static_pkg_count`)
    /// on this [`Scheduler`]'s per-[`Runtime`] [`PackageInitTable`].
    pub fn set_static_pkg_count(&self, count: u32) {
        self.pkg_init.set_static_pkg_count(count);
    }

    /// Allocates a new dynamic package ID (`static_pkg_count + idx`) in `Uninit` state.
    pub fn allocate_dynamic_package_id(&self, has_own_init: bool) -> u32 {
        self.pkg_init.allocate_dynamic_package_id(has_own_init)
    }

    /// Executes static `baml_program_init` at most once per [`Runtime`] inside a
    /// clean root [`BexTask`] with **zero Rust frames** on `BexTaskStack` (so `$init`
    /// can freely `spawn`, `await`, `sleep`, suspend on async I/O, trigger GC, and
    /// migrate across `OSWorker`s).
    ///
    /// Fast path: returns immediately with **zero locks** if static init has
    /// already succeeded on this [`Runtime`]. On failure, leaves the exception on `worker`.
    pub unsafe fn run_program_init_once(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: ProgramInitFn,
    ) {
        if self.pkg_init.is_static_init_done() {
            return;
        }
        #[cfg(target_arch = "aarch64")]
        {
            let Some(root_task) = (unsafe {
                self.pkg_init
                    .claim_static_init_for_root(worker, &self.tasks)
            }) else {
                return;
            };

            self.root_done.store(false, Ordering::Release);
            self.shutdown.store(false, Ordering::Release);

            let root_stack = self.stacks.allocate_main_stack();
            let root_token = CancelTokenInner::new();
            let root_gen = unsafe { (*root_task).generation(Ordering::Acquire) };
            root_token.register_task(root_task, root_gen);

            unsafe {
                (*root_task).is_root = true;
                (*root_task).cancel_token = Some(root_token);
                (*root_task).boot_fn = program_init_trampoline as *const () as usize;
                (*root_task).boot_args_ptr = init_fn as usize;
                (*root_task).boot_argc = 0;
                (*root_task)
                    .init_stack(root_stack, bex2_task_boot_trampoline as *const () as usize);
            }

            self.enqueue_task(0, root_task);
            self.worker_loop(0, worker, true);
            self.shutdown_background_workers(worker);

            let (thrown_val, thrown_ctx, has_exc) = unsafe {
                (
                    (*root_task).thrown_value,
                    (*root_task).thrown_context,
                    (*root_task).has_exception,
                )
            };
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
                worker.set_exception_with_context(thrown_val, thrown_ctx);
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            unsafe {
                baml_rt_program_init_once(
                    ptr::from_mut(worker).cast::<OSWorkerHeader>(),
                    Some(init_fn),
                );
            }
        }
    }

    /// Executes a migration-safe Rust [`RustTaskTrampolineFn`] inside a root [`BexTask`],
    /// guaranteeing the pinned `OSWorker` register is updated on return even if the task
    /// migrated across `OSWorker`s.
    pub unsafe fn run_rust_root_task(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        entry: RustTaskTrampolineFn,
        args_ptr: *const Value,
        argc: usize,
    ) -> Value {
        #[cfg(target_arch = "aarch64")]
        {
            let payload = RootBootPayload {
                entry,
                args_ptr,
                argc,
            };
            unsafe {
                self.run_root_task(
                    worker,
                    root_init_and_run_entry,
                    (&raw const payload).cast::<Value>(),
                    0,
                )
            }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let mut out = Value::NULL;
            let _ = unsafe { entry(ptr::from_mut(worker), args_ptr, argc, &raw mut out) };
            out
        }
    }

    /// Executes optional static `baml_program_init` (through the per-[`Runtime`]
    /// once-guard on its own clean zero-Rust-frame root [`BexTask`]) followed by
    /// `trampoline` on its own clean zero-Rust-frame root [`BexTask`].
    ///
    /// If static `$init` already ran and succeeded, the once-guard hits its
    /// zero-lock `static_init_done` fast path before invoking `trampoline`.
    /// If `$init` throws an exception, `trampoline` is skipped and the exception
    /// is returned on `worker`.
    pub unsafe fn run_root_task_with_init(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        init_fn: Option<ProgramInitFn>,
        trampoline: TrampolineFn,
        args_ptr: *const Value,
        argc: usize,
    ) -> Value {
        if let Some(init) = init_fn {
            unsafe { self.run_program_init_once(worker, init) };
            if worker.has_exception() {
                return Value::NULL;
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            unsafe { self.run_root_task(worker, trampoline, args_ptr, argc) }
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let mut out = Value::NULL;
            unsafe {
                trampoline(
                    ptr::from_mut(worker).cast::<c_void>(),
                    args_ptr,
                    argc,
                    &raw mut out,
                );
            }
            out
        }
    }

    /// Cleanly stops and joins all lazily spawned background `OSWorker` threads.
    ///
    /// Transitions `worker` to `IDLE` around `JoinHandle::join` so an in-flight
    /// Stop-The-World GC initiated by a winding-down background worker can never
    /// deadlock waiting on worker 0.
    pub fn shutdown_background_workers(&self, worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
        {
            let _guard = self.park_lock.lock().unwrap();
            self.park_cv.notify_all();
        }
        let handles: Vec<JoinHandle<()>> = {
            let mut guard = self.bg_threads.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if !handles.is_empty() {
            worker.enter_idle();
            for handle in handles {
                let _ = handle.join();
            }
            worker.exit_idle();
        }
        // Reset lazy-spawn flag in case another root task runs on this Scheduler.
        self.workers_spawned
            .store(self.max_workers <= 1, Ordering::Release);
    }

    /// Detaches this [`Scheduler`] from `Runtime` (unregistering its GC root visitor).
    pub fn detach(&self) {
        unsafe {
            self.runtime.safepoint.set_extra_root_visitor(None);
        }
        self.runtime
            .scheduler
            .store(ptr::null_mut(), Ordering::Release);
    }

    fn background_worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker) {
        self.worker_loop(slot, worker, false);
    }

    /// Core work-stealing loop executed on `worker.scheduler_sp` by worker `slot`.
    fn worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, is_main: bool) {
        loop {
            if is_main {
                if self.root_done.load(Ordering::Acquire) {
                    return;
                }
            } else if self.shutdown.load(Ordering::Acquire) {
                return;
            }

            // Poll safepoint between tasks if a peer requested STW GC.
            worker.poll_safepoint();

            // Check expired timers (0 syscalls when `next_timer_ns == u64::MAX`).
            self.poll_expired_timers();

            if let Some(task) = self.next_runnable_task(slot) {
                self.run_step_guarded(slot, worker, task);
                continue;
            }

            // No work found anywhere: transition `IDLE`, invoke optional telemetry hook,
            // and sleep on `park_cv` with SeqCst lost-wakeup guard.
            self.park_worker(slot, worker, is_main);
        }
    }

    /// Enqueues a runnable `task` onto `slot`'s `runnext` / local deque (or global
    /// queue when `BAML_MIGRATE_STRESS=1` or overflowing), waking an idle worker.
    pub fn enqueue_task(&self, slot: usize, task: *mut BexTask) {
        debug_assert!(!task.is_null());
        if self.migrate_stress && self.max_workers > 1 {
            self.push_global(task);
            self.unpark_one_worker();
            return;
        }
        if let Some(q) = self.queues.get(slot) {
            let displaced = q.runnext.swap(task, Ordering::AcqRel);
            if !displaced.is_null()
                && let Err(overflow) = q.deque.push_bottom(displaced)
            {
                let mut spilled = Vec::with_capacity(130);
                q.deque.spill_half(&mut spilled);
                spilled.push(overflow);
                self.push_global_batch(&spilled);
            }
        } else {
            self.push_global(task);
        }
        self.unpark_one_worker();
    }

    /// Pushes `task` directly onto the global run queue and wakes an idle worker.
    pub fn push_global(&self, task: *mut BexTask) {
        {
            let mut guard = self.global_queue.lock().unwrap();
            guard.push_back(task);
            self.global_len.store(guard.len(), Ordering::Release);
        }
        self.unpark_one_worker();
    }

    fn push_global_batch(&self, tasks: &[*mut BexTask]) {
        if tasks.is_empty() {
            return;
        }
        {
            let mut guard = self.global_queue.lock().unwrap();
            for &t in tasks {
                guard.push_back(t);
            }
            self.global_len.store(guard.len(), Ordering::Release);
        }
        self.unpark_one_worker();
    }

    fn pop_global(&self, dst_deque: Option<&ChaseLevDeque<BexTask>>) -> Option<*mut BexTask> {
        if self.global_len.load(Ordering::Acquire) == 0 {
            return None;
        }
        let mut guard = self.global_queue.lock().unwrap();
        let first = guard.pop_front()?;
        // Opportunistically pull a small batch into the worker's local deque
        // (disabled under BAML_MIGRATE_STRESS to keep tasks bouncing across workers).
        if !self.migrate_stress
            && let Some(deque) = dst_deque
        {
            let batch = (guard.len() / self.max_workers.max(1)).min(16);
            for _ in 0..batch {
                if let Some(t) = guard.pop_front() {
                    if let Err(unpushed) = deque.push_bottom(t) {
                        guard.push_front(unpushed);
                        break;
                    }
                } else {
                    break;
                }
            }
        }
        self.global_len.store(guard.len(), Ordering::Release);
        Some(first)
    }

    #[inline]
    fn unpark_one_worker(&self) {
        fence(Ordering::SeqCst);
        if self.parked_workers.load(Ordering::SeqCst) > 0 {
            let _guard = self.park_lock.lock().unwrap();
            self.park_cv.notify_one();
        }
    }

    /// Finds the next runnable task for worker `slot`:
    /// 1. Every 61st poll, check global queue first for fairness.
    /// 2. Local `runnext` slot.
    /// 3. Local 256-slot Chase-Lev deque (`pop_bottom`).
    /// 4. Global queue.
    /// 5. Batch half-steal from peer workers.
    fn next_runnable_task(&self, slot: usize) -> Option<*mut BexTask> {
        let q = &self.queues[slot];
        let tick = q.poll_tick.fetch_add(1, Ordering::Relaxed).wrapping_add(1);

        // 1. Fairness check: poll global queue 1-in-61 ticks.
        if tick.is_multiple_of(61)
            && let Some(t) = self.pop_global(None)
        {
            return Some(t);
        }

        // 2. Local `runnext` single-slot LIFO fast path.
        let rn = q.runnext.swap(ptr::null_mut(), Ordering::AcqRel);
        if !rn.is_null() {
            return Some(rn);
        }

        // 3. Local Chase-Lev deque.
        if let Some(t) = q.deque.pop_bottom() {
            return Some(t);
        }

        // 4. Global queue.
        if let Some(t) = self.pop_global(Some(&q.deque)) {
            return Some(t);
        }

        // 5. Steal from peer workers (rotating starting victim for load balance).
        let n = self.queues.len();
        if n > 1 {
            #[allow(clippy::cast_possible_truncation)]
            let start = (slot + (tick as usize)) % n;
            for offset in 0..n {
                let victim_idx = (start + offset) % n;
                if victim_idx == slot {
                    continue;
                }
                let victim = &self.queues[victim_idx];
                let mut overflow = Vec::new();
                if let Some(stolen) = victim.deque.steal_half_into(&q.deque, |t| overflow.push(t)) {
                    if !overflow.is_empty() {
                        self.push_global_batch(&overflow);
                    }
                    return Some(stolen);
                }
                let victim_rn = victim.runnext.swap(ptr::null_mut(), Ordering::AcqRel);
                if !victim_rn.is_null() {
                    return Some(victim_rn);
                }
            }
        }

        None
    }

    fn any_queued_work(&self) -> bool {
        if self.global_len.load(Ordering::SeqCst) > 0 {
            return true;
        }
        for q in &self.queues {
            if !q.runnext.load(Ordering::Acquire).is_null() || !q.deque.is_empty() {
                return true;
            }
        }
        false
    }

    fn park_worker(&self, _slot: usize, worker: &mut OSWorker, is_main: bool) {
        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_worker_idle;
            if let Some(f) = hook {
                f(ptr::from_mut(worker));
            }
        }

        worker.enter_idle();
        {
            let guard = self.park_lock.lock().unwrap();
            self.parked_workers.fetch_add(1, Ordering::SeqCst);

            let should_sleep = if is_main {
                !self.root_done.load(Ordering::SeqCst) && !self.any_queued_work()
            } else {
                !self.shutdown.load(Ordering::SeqCst) && !self.any_queued_work()
            };

            if should_sleep {
                let next_ns = self.next_timer_ns.load(Ordering::Acquire);
                if next_ns == u64::MAX {
                    let _g = self.park_cv.wait(guard).unwrap();
                } else {
                    let now = monotonic_now_ns();
                    if next_ns > now {
                        let wait_dur = Duration::from_nanos(next_ns - now);
                        let (_g, _) = self.park_cv.wait_timeout(guard, wait_dur).unwrap();
                    } else {
                        drop(guard);
                    }
                }
            } else {
                drop(guard);
            }

            self.parked_workers.fetch_sub(1, Ordering::SeqCst);
        }
        worker.exit_idle();
    }

    /// Wakes a parked (or parking) [`BexTask`] if its generation still matches `expected_gen`.
    ///
    /// Atomically CASes packed `(state, generation)` on [`BexTask::state_and_gen`] so
    /// slab reuse cannot cause a TOCTOU / ABA wakeup of a recycled task slot.
    ///
    /// Safe to call from ANY thread (worker, timer, `FutureObject` settler, or Phase 3 `BexTaskWaker`).
    pub(crate) fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let t = unsafe { &*task };
        let parked = pack_state_gen(TASK_PARKED, expected_gen);
        let runnable = pack_state_gen(TASK_RUNNABLE, expected_gen);
        let parking = pack_state_gen(TASK_PARKING, expected_gen);
        let notified = pack_state_gen(TASK_NOTIFIED, expected_gen);
        loop {
            // SeqCst load + CAS: pairs with `TASK_PARKING` SeqCst store on the parking worker
            // to form a full ARM64 Dekker fence (`STLR`/`LDAR`), preventing ARMv8.3+ `LDAPR`
            // from reordering the state read before the waker's condition store.
            let cur = t.state_and_gen.load(Ordering::SeqCst);
            if cur == parked {
                if t.state_and_gen
                    .compare_exchange_weak(parked, runnable, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    self.push_global(task);
                    return;
                }
            } else if cur == parking {
                if t.state_and_gen
                    .compare_exchange_weak(parking, notified, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    return;
                }
            } else {
                return;
            }
        }
    }

    /// Fires a [`CancelTokenInner`] and wakes every linked `(task, gen)` pair.
    pub fn fire_cancel_token(&self, token: &Arc<CancelTokenInner>) -> bool {
        let mut to_wake = Vec::new();
        let transitioned = token.fire(&mut to_wake);
        for (task, task_gen) in to_wake {
            self.wake_task(task, task_gen);
        }
        transitioned
    }

    /// Wakes all tasks whose sleep timers have expired.
    ///
    /// Fast path: single atomic load (`next_timer_ns == u64::MAX`) -> **0 `clock_gettime` syscalls**.
    pub fn poll_expired_timers(&self) {
        let next = self.next_timer_ns.load(Ordering::Acquire);
        if next == u64::MAX {
            return;
        }
        let now = monotonic_now_ns();
        if now < next {
            return;
        }
        let mut expired = Vec::new();
        {
            let mut heap = self.timers.lock().unwrap();
            while let Some(&Reverse(top)) = heap.peek() {
                if top.deadline_ns <= now {
                    heap.pop();
                    expired.push((top.task, top.task_gen));
                } else {
                    break;
                }
            }
            let new_next = heap.peek().map_or(u64::MAX, |Reverse(e)| e.deadline_ns);
            self.next_timer_ns.store(new_next, Ordering::Release);
        }
        for (task, task_gen) in expired {
            self.wake_task(task, task_gen);
        }
    }

    fn arm_timer(&self, deadline_ns: u64, task: *mut BexTask, task_gen: u32) {
        let seq = self.next_timer_seq.fetch_add(1, Ordering::Relaxed);
        let notify = {
            let mut heap = self.timers.lock().unwrap();
            let prev_min = heap.peek().map_or(u64::MAX, |Reverse(e)| e.deadline_ns);
            heap.push(Reverse(TimerEntry {
                deadline_ns,
                seq,
                task,
                task_gen,
            }));
            let new_min = heap.peek().map_or(u64::MAX, |Reverse(e)| e.deadline_ns);
            self.next_timer_ns.store(new_min, Ordering::Release);
            deadline_ns < prev_min
        };
        if notify {
            self.unpark_one_worker();
        }
    }

    // ========================================================================
    // Task Execution Step & ParkOp Dispatch
    // ========================================================================

    /// Executes one turn of `task` on `worker`, handling pre-start cancellation,
    /// deferred wakeup completion, `enter_task`, and any resulting `ParkOp`.
    fn run_task_step(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, mut task: *mut BexTask) {
        loop {
            let t = unsafe { &mut *task };

            // 1. If woken from a parked wait, finalize wait cleanup & check if ready to resume.
            if !matches!(t.active_wait, ActiveWait::None) {
                match self.resolve_active_wait(worker, task) {
                    WaitResolution::Resume => {}
                    WaitResolution::ReParked => return,
                    WaitResolution::FinishedCancelled => return,
                }
            }

            // 2. If task has never started yet, check cancellation & lazily prepare stack + boot_fn.
            if !t.has_started {
                if t.is_cancelled() {
                    self.cancel_unstarted_task(worker, task);
                    return;
                }
                if t.service.is_some() {
                    if !self.prepare_service_task(worker, task) {
                        return;
                    }
                } else if !t.is_root {
                    if !self.prepare_spawned_task_boot(worker, task) {
                        return;
                    }
                    // A failed mapping settles the task's future with an error, so
                    // whoever awaits it goes on instead of waiting forever.
                    let Some(stack) = self.stacks.try_acquire_task_stack() else {
                        self.fail_spawned_task(
                            worker,
                            task,
                            "cannot map a stack for the spawned task (out of memory or \
                             out of kernel mappings)",
                        );
                        return;
                    };
                    t.init_stack(stack, bex2_task_boot_trampoline as *const () as usize);
                }
                t.has_started = true;
            }

            // 3. Emit optional `on_task_resume` telemetry hook.
            if self.has_telemetry_hooks.load(Ordering::Acquire) {
                let hook = self.telemetry_hooks.lock().unwrap().on_task_resume;
                if let Some(f) = hook {
                    f(task);
                }
            }

            // 4. Transition `TASK_RUNNABLE -> TASK_RUNNING` and load task state onto `worker`.
            t.set_state(TASK_RUNNING, Ordering::Release);
            t.has_switch_frame = false;
            t.switch_frame_has_result_value = false;
            worker.header.current_task = task.cast::<c_void>();
            t.current_worker = ptr::from_mut(worker).cast::<c_void>();
            worker.header.anchor_head = t.saved_anchor_head;
            worker.header.thrown_value = t.thrown_value;
            worker.header.thrown_context = t.thrown_context;
            worker.header.has_exception = t.has_exception;
            t.thrown_value = Value::NULL;
            t.thrown_context = Value::NULL;
            t.has_exception = 0;
            worker.set_task_stack_limit(t.stack_limit);

            // 5. Switch from `worker.scheduler_sp` to `task.sp` and run compiled BAML code!
            unsafe { enter_task(ptr::from_mut(worker), task) };

            // 6. Returned on `worker.scheduler_sp`! Save task state off `worker`.
            let op = t.park_op;
            t.park_op = PARK_OP_NONE;
            t.saved_anchor_head = worker.header.anchor_head;
            worker.header.anchor_head = ptr::null_mut();
            t.thrown_value = worker.header.thrown_value;
            t.thrown_context = worker.header.thrown_context;
            t.has_exception = worker.header.has_exception;
            worker.header.thrown_value = Value::NULL;
            worker.header.thrown_context = Value::NULL;
            worker.header.has_exception = 0;
            worker.header.current_task = ptr::null_mut();
            t.current_worker = ptr::null_mut();
            worker.set_task_stack_limit(ptr::null_mut());
            if op != PARK_OP_COMPLETE {
                t.has_switch_frame = true;
            }

            // 7. Dispatch `ParkOp` on `worker.scheduler_sp` (zero Rust frames on `task.stack`).
            match self.handle_park_op(slot, worker, task, op) {
                StepNext::ContinueSameTask => {
                    if self.migrate_stress && self.max_workers > 1 {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        self.push_global(task);
                        return;
                    }
                    // Fast inline resume on the same worker. Poll a safepoint
                    // first (one atomic load): a task that resumes itself over
                    // and over (an I/O wait whose flag is already set) must not
                    // keep a collection waiting.
                    worker.poll_safepoint();
                    continue;
                }
                StepNext::RunTask(next_task) => {
                    task = next_task;
                    continue;
                }
                StepNext::YieldToScheduler => return,
            }
        }
    }

    /// Resolves `boot_fn` / `boot_args_ptr` / `boot_argc` from `task.entry` right before
    /// first execution (after any GCs that happened while waiting on semaphores).
    fn prepare_spawned_task_boot(&self, worker: &mut OSWorker, task: *mut BexTask) -> bool {
        let t = unsafe { &mut *task };
        let entry = t.entry;
        match entry.type_id() {
            tag::CLOSURE => {
                let clo = entry.as_ptr_unchecked().cast::<ClosureObject>();
                t.boot_fn = unsafe { (*clo).fn_ptr as usize };
                t.boot_args_ptr = (&raw const t.entry) as usize;
                t.boot_argc = 1;
                true
            }
            tag::BOUND_METHOD => {
                let bm = entry.as_ptr_unchecked().cast::<BoundMethodObject>();
                t.boot_fn = unsafe { (*bm).fn_ptr as usize };
                t.boot_receiver = unsafe { atomic_load_value_relaxed(&raw const (*bm).receiver) };
                t.boot_args_ptr = (&raw const t.boot_receiver) as usize;
                t.boot_argc = 1;
                true
            }
            tag::RAW_FUNCTION => {
                let rf = entry.as_ptr_unchecked().cast::<RawFunctionObject>();
                t.boot_fn = unsafe { (*rf).fn_ptr as usize };
                t.boot_args_ptr = 0;
                t.boot_argc = 0;
                true
            }
            tag::REALIZED_FUNCTION => {
                let rf = entry.as_ptr_unchecked().cast::<RealizedFunctionObject>();
                t.boot_fn = unsafe { (*rf).fn_ptr as usize };
                t.boot_args_ptr = 0;
                t.boot_argc = 0;
                true
            }
            other => {
                self.fail_spawned_task(
                    worker,
                    task,
                    &format!("spawn body is not callable (tag {other})"),
                );
                false
            }
        }
    }

    /// Ends a spawned task that never started: settles its future with the
    /// error `msg` and frees the task.
    fn fail_spawned_task(&self, worker: &mut OSWorker, task: *mut BexTask, msg: &str) {
        let msg = worker.alloc_string(msg);
        let t = unsafe { &mut *task };
        if let Some(fut) = value_as_future(t.future) {
            unsafe {
                future_settle(
                    fut,
                    FUTURE_ERROR,
                    msg,
                    Value::NULL,
                    &self.waiters,
                    |w, g| {
                        self.wake_task(w, g);
                    },
                );
            }
            self.report_task_failure(worker, task, msg);
        }
        self.finish_and_free_spawned_task(task);
    }

    fn cancel_unstarted_task(&self, worker: &mut OSWorker, task: *mut BexTask) {
        let exc = self.alloc_cancelled_exception(worker);
        let t = unsafe { &mut *task };
        if t.service.is_some() {
            t.thrown_value = exc;
            t.thrown_context = Value::NULL;
            t.has_exception = 1;
            self.finish_service_task(worker, task, ServiceOutcome::Completed);
            return;
        }
        if let Some(fut) = value_as_future(t.future) {
            unsafe {
                future_settle(
                    fut,
                    FUTURE_CANCELLED,
                    exc,
                    Value::NULL,
                    &self.waiters,
                    |w, g| self.wake_task(w, g),
                );
            }
        }
        self.finish_and_free_spawned_task(task);
    }

    fn finish_and_free_spawned_task(&self, task: *mut BexTask) {
        let t = unsafe { &mut *task };
        // Serialize `cancel_token.take()` and `TASK_DEAD` transition under `meta_lock`
        // so concurrent `Future.cancel()` never races on `t.cancel_token`.
        let (task_gen, cancel_tok) = {
            let _meta = t.meta_lock.lock().unwrap();
            let g = t.generation(Ordering::Acquire);
            let tok = t.cancel_token.take();
            t.set_state(TASK_DEAD, Ordering::Release);
            (g, tok)
        };
        if let Some(tok) = cancel_tok {
            tok.unregister_task(task, task_gen);
        }
        let held_sems = std::mem::take(&mut t.held_semaphores);
        let sem_wakes = self.semaphores.release_spawn_semaphores(&held_sems);
        let atomic_wakes = self.atomic_locks.release_all_for_task(task);
        if let Some(stack) = t.stack.take() {
            self.stacks.release(stack);
        }
        unsafe { self.tasks.free(task) };

        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        for (w, g) in atomic_wakes {
            self.wake_task(w, g);
        }
    }

    fn resolve_active_wait(&self, worker: &mut OSWorker, task: *mut BexTask) -> WaitResolution {
        let t = unsafe { &mut *task };
        let wait = std::mem::replace(&mut t.active_wait, ActiveWait::None);
        match wait {
            ActiveWait::None => WaitResolution::Resume,
            ActiveWait::SpawnSemaphores {
                semaphores,
                admitted,
            } => {
                let task_gen = t.generation(Ordering::Acquire);
                if t.is_cancelled() {
                    let wakes = self.semaphores.cancel_or_withdraw_spawn(
                        task,
                        task_gen,
                        &semaphores,
                        &admitted,
                    );
                    for (w, g) in wakes {
                        self.wake_task(w, g);
                    }
                    self.cancel_unstarted_task(worker, task);
                    WaitResolution::FinishedCancelled
                } else if admitted.load(Ordering::SeqCst) {
                    // Admitted by SemaphoreCoordinator! Transfer ownership of held slots.
                    t.held_semaphores = semaphores;
                    WaitResolution::Resume
                } else {
                    // Spurious wakeup before admission: re-park without claiming slots!
                    t.set_state(TASK_PARKING, Ordering::SeqCst);
                    t.active_wait = ActiveWait::SpawnSemaphores {
                        semaphores,
                        admitted: Arc::clone(&admitted),
                    };
                    if admitted.load(Ordering::SeqCst) || t.is_cancelled() {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        return self.resolve_active_wait(worker, task);
                    }
                    if self.commit_park(task) {
                        WaitResolution::ReParked
                    } else {
                        self.resolve_active_wait(worker, task)
                    }
                }
            }
            ActiveWait::SingleFuture { node, shielded } => {
                unsafe { self.waiters.release(node) };
                if let Some(fut) = value_as_future(t.park_val0) {
                    let status = unsafe { future_status(fut) };
                    if status != FUTURE_PENDING {
                        t.park_val0 = Value::NULL;
                        self.deliver_settled_future(worker, task, fut);
                        return WaitResolution::Resume;
                    }
                    if !shielded && t.is_cancelled() {
                        t.park_val0 = Value::NULL;
                        self.set_task_cancelled_exception(worker, task);
                        return WaitResolution::Resume;
                    }
                    // Spurious wakeup while still pending: re-park on `fut`.
                    if self.park_on_single_future(worker, task, shielded) {
                        return WaitResolution::ReParked;
                    }
                    return WaitResolution::Resume;
                }
                t.park_val0 = Value::NULL;
                WaitResolution::Resume
            }
            ActiveWait::AwaitAny {
                group,
                nodes,
                shielded,
            } => {
                let winner = unsafe { (*group).winner() };
                if let Some(idx) = winner {
                    for n in nodes {
                        unsafe { self.waiters.release(n) };
                    }
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::int(idx)) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
                    for n in nodes {
                        unsafe { self.waiters.release(n) };
                    }
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    self.set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                // Spurious wakeup while still waiting: keep existing nodes/group and re-park!
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::AwaitAny {
                    group,
                    nodes,
                    shielded,
                };
                if unsafe { (*group).winner().is_some() } || (!shielded && t.is_cancelled()) {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(worker, task)
                }
            }
            ActiveWait::Sleep {
                deadline_ns,
                shielded,
            } => {
                if !shielded && t.is_cancelled() {
                    t.park_val0 = Value::NULL;
                    self.set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                let now = monotonic_now_ns();
                if now >= deadline_ns {
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                // Woken early (e.g. spurious): re-park until deadline or cancellation.
                let task_gen = t.generation(Ordering::Acquire);
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::Sleep {
                    deadline_ns,
                    shielded,
                };
                self.arm_timer(deadline_ns, task, task_gen);
                if (!shielded && t.is_cancelled()) || monotonic_now_ns() >= deadline_ns {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(worker, task)
                }
            }
            ActiveWait::IoWait { shielded } => {
                if !shielded && t.is_cancelled() {
                    self.set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                if t.io_notified.load(Ordering::SeqCst) {
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::IoWait { shielded };
                if t.io_notified.load(Ordering::SeqCst) || (!shielded && t.is_cancelled()) {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(worker, task)
                }
            }
            ActiveWait::AtomicLock { ticket, shielded } => {
                if self.atomic_locks.is_granted(&ticket) {
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
                    let wakes = self.atomic_locks.cancel_ticket(&ticket);
                    for (w, g) in wakes {
                        self.wake_task(w, g);
                    }
                    t.park_val0 = Value::NULL;
                    self.set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::AtomicLock {
                    ticket: Arc::clone(&ticket),
                    shielded,
                };
                if self.atomic_locks.is_granted(&ticket) || (!shielded && t.is_cancelled()) {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(worker, task)
                }
            }
            ActiveWait::SemaphorePermit { hold, shielded } => {
                if hold.is_admitted() {
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
                    t.park_val0 = Value::NULL;
                    self.set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                let task_gen = t.generation(Ordering::Acquire);
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                let already = self
                    .semaphores
                    .register_permit_waiter(&hold, task, task_gen);
                t.active_wait = ActiveWait::SemaphorePermit {
                    hold: Arc::clone(&hold),
                    shielded,
                };
                if already || hold.is_admitted() || (!shielded && t.is_cancelled()) {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(worker, task)
                }
            }
        }
    }

    /// Commits `TASK_PARKING -> TASK_PARKED`. Returns `true` if parked, `false`
    /// if a concurrent wakeup transitioned `TASK_PARKING -> TASK_NOTIFIED`.
    fn commit_park(&self, task: *mut BexTask) -> bool {
        let t = unsafe { &mut *task };
        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            t.parked_at = monotonic_now_ns();
            let hook = self.telemetry_hooks.lock().unwrap().on_task_park;
            if let Some(f) = hook {
                f(task);
            }
        }
        let cur_gen = t.generation(Ordering::Acquire);
        match t.state_and_gen.compare_exchange(
            pack_state_gen(TASK_PARKING, cur_gen),
            pack_state_gen(TASK_PARKED, cur_gen),
            Ordering::SeqCst,
            Ordering::SeqCst,
        ) {
            Ok(_) => true,
            Err(_) => {
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                false
            }
        }
    }

    fn handle_park_op(
        self: &Arc<Self>,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op: u32,
    ) -> StepNext {
        match op {
            PARK_OP_COMPLETE => {
                self.handle_complete(worker, task);
                StepNext::YieldToScheduler
            }
            PARK_OP_SPAWN_PLAN => self.handle_spawn_plan(slot, worker, task),
            PARK_OP_SPAWN_SIMPLE => self.handle_spawn_simple(slot, worker, task),
            PARK_OP_AWAIT_SLOW => self.handle_await_slow(worker, task),
            PARK_OP_AWAIT_ANY => self.handle_await_any(worker, task),
            PARK_OP_SLEEP => self.handle_sleep(worker, task),
            PARK_OP_IO_WAIT => self.handle_io_wait(worker, task),
            PARK_OP_YIELD => {
                let t = unsafe { &mut *task };
                unsafe { t.set_switch_frame_result(Value::NULL) };
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                self.push_global(task);
                StepNext::YieldToScheduler
            }
            PARK_OP_ATOMIC_WAIT => self.handle_atomic_wait(worker, task),
            PARK_OP_SEMAPHORE_WAIT => self.handle_semaphore_wait(worker, task),
            other => panic!("bex2_scheduler: unknown ParkOp {other}"),
        }
    }

    fn handle_complete(&self, worker: &mut OSWorker, task: *mut BexTask) {
        let t = unsafe { &mut *task };
        if t.service.is_some() {
            self.finish_service_task(worker, task, ServiceOutcome::Completed);
            return;
        }
        if t.is_root {
            let (task_gen, cancel_tok) = {
                let _meta = t.meta_lock.lock().unwrap();
                let g = t.generation(Ordering::Acquire);
                let tok = t.cancel_token.take();
                t.set_state(TASK_DEAD, Ordering::Release);
                (g, tok)
            };
            if let Some(tok) = cancel_tok {
                tok.unregister_task(task, task_gen);
            }
            let held_sems = std::mem::take(&mut t.held_semaphores);
            let _ = self.semaphores.release_spawn_semaphores(&held_sems);
            let _ = self.atomic_locks.release_all_for_task(task);
            if let Some(stack) = t.stack.take() {
                self.stacks.release(stack);
            }
            self.root_done.store(true, Ordering::SeqCst);
            let _guard = self.park_lock.lock().unwrap();
            self.park_cv.notify_all();
            return;
        }

        if let Some(fut) = value_as_future(t.future) {
            if t.has_exception != 0 {
                let exc = t.thrown_value;
                let ctx = t.thrown_context;
                let status = if self.is_cancelled_exception(exc) {
                    FUTURE_CANCELLED
                } else {
                    FUTURE_ERROR
                };
                unsafe {
                    future_settle(fut, status, exc, ctx, &self.waiters, |w, g| {
                        self.wake_task(w, g);
                    });
                }
                if status == FUTURE_ERROR {
                    self.report_task_failure(worker, task, exc);
                }
            } else {
                let res = t.boot_out;
                unsafe {
                    future_settle(
                        fut,
                        FUTURE_READY,
                        res,
                        Value::NULL,
                        &self.waiters,
                        |w, g| {
                            self.wake_task(w, g);
                        },
                    );
                }
            }
        }
        self.finish_and_free_spawned_task(task);
    }

    fn handle_spawn_simple(
        self: &Arc<Self>,
        slot: usize,
        worker: &mut OSWorker,
        parent: *mut BexTask,
    ) -> StepNext {
        self.ensure_workers_started();
        self.spawn_child_task(slot, worker, parent, None, &[], &[], false)
    }

    fn handle_spawn_plan(
        self: &Arc<Self>,
        slot: usize,
        worker: &mut OSWorker,
        parent: *mut BexTask,
    ) -> StepNext {
        self.ensure_workers_started();
        let t = unsafe { &*parent };
        let packed = t.park_arg;
        let body_slot = packed & 0xFFFF;
        let sem_slot = (packed >> 16) & 0xFFFF;
        let tok_slot = (packed >> 32) & 0xFFFF;
        let root_slot = (packed >> 48) & 0xFFFF;

        let plan_val = t.park_val0;
        if plan_val.type_id() != tag::INSTANCE || plan_val.as_ptr_unchecked().is_null() {
            let msg = worker.alloc_string("spawn: invalid Plan object");
            let t = unsafe { &mut *parent };
            t.park_val0 = Value::NULL;
            t.thrown_value = msg;
            t.thrown_context = Value::NULL;
            t.has_exception = 1;
            return StepNext::ContinueSameTask;
        }

        let inst = plan_val.as_ptr_unchecked().cast::<InstanceObject>();
        let slots = unsafe { InstanceObject::slots_ptr(inst) };
        let sems_val = unsafe { atomic_load_value_relaxed(slots.add(sem_slot)) };
        let toks_val = unsafe { atomic_load_value_relaxed(slots.add(tok_slot)) };
        let root_val = unsafe { atomic_load_value_relaxed(slots.add(root_slot)) };
        let is_root_spawn = root_val.as_bool().unwrap_or(false);

        let semaphores = extract_semaphores(sems_val);
        let cancel_tokens = extract_cancel_tokens(toks_val);

        self.spawn_child_task(
            slot,
            worker,
            parent,
            Some(body_slot),
            &semaphores,
            &cancel_tokens,
            is_root_spawn,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_child_task(
        self: &Arc<Self>,
        slot: usize,
        worker: &mut OSWorker,
        parent: *mut BexTask,
        plan_body_slot: Option<usize>,
        semaphores: &[Arc<SemaphoreInner>],
        cancel_tokens: &[Arc<CancelTokenInner>],
        is_root_spawn: bool,
    ) -> StepNext {
        let child = self.tasks.allocate();
        let child_gen = unsafe { (*child).generation(Ordering::Acquire) };
        let child_handle = unsafe { (*child).handle() };

        // Wire hierarchical CancelToken DAG before allocating so cancellation is atomic.
        let child_tok = CancelTokenInner::new();
        if !is_root_spawn && let Some(parent_tok) = unsafe { (*parent).cancel_token.as_ref() } {
            for (w, g) in CancelTokenInner::link_child(parent_tok, &child_tok) {
                self.wake_task(w, g);
            }
        }
        for tok in cancel_tokens {
            for (w, g) in CancelTokenInner::link_child(tok, &child_tok) {
                self.wake_task(w, g);
            }
        }
        child_tok.register_task(child, child_gen);
        unsafe { (*child).cancel_token = Some(Arc::clone(&child_tok)) };

        // Allocate FutureObject (may trigger GC; `parent.park_val0` is GC-rooted!).
        let future_val = worker.alloc_future(child_handle);

        // Reload `body` from GC-forwarded `parent.park_val0`.
        let parent_ref = unsafe { &mut *parent };
        let body_val = match plan_body_slot {
            Some(b_slot) => {
                let inst = parent_ref
                    .park_val0
                    .as_ptr_unchecked()
                    .cast::<InstanceObject>();
                let slots = unsafe { InstanceObject::slots_ptr(inst) };
                unsafe { atomic_load_value_relaxed(slots.add(b_slot)) }
            }
            None => parent_ref.park_val0,
        };
        parent_ref.park_val0 = Value::NULL;

        let child_ref = unsafe { &mut *child };
        child_ref.future = future_val;
        child_ref.entry = body_val;
        child_ref.call_tag = parent_ref.call_tag;

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_task_spawn;
            if let Some(f) = hook {
                f(parent, child);
            }
        }

        // Return `future_val` to the spawning parent task via its SwitchFrame.
        unsafe { parent_ref.set_switch_frame_result(future_val) };

        // If already cancelled before starting, settle `Cancelled` immediately without running `body`.
        if child_tok.is_cancelled() {
            self.cancel_unstarted_task(worker, child);
            return StepNext::ContinueSameTask;
        }

        if !semaphores.is_empty() {
            child_ref.set_state(TASK_PARKING, Ordering::SeqCst);
            match self
                .semaphores
                .try_admit_spawn(semaphores, child, child_gen)
            {
                Ok(held) => {
                    child_ref.held_semaphores = held;
                    child_ref.set_state(TASK_RUNNABLE, Ordering::Release);
                    self.enqueue_task(slot, child);
                }
                Err((waiting, admitted)) => {
                    child_ref.active_wait = ActiveWait::SpawnSemaphores {
                        semaphores: waiting,
                        admitted: Arc::clone(&admitted),
                    };
                    if admitted.load(Ordering::SeqCst) || child_tok.is_cancelled() {
                        child_ref.set_state(TASK_RUNNABLE, Ordering::Release);
                        self.enqueue_task(slot, child);
                    } else if !self.commit_park(child) {
                        // Admitted or cancelled concurrently while parking!
                        self.enqueue_task(slot, child);
                    }
                }
            }
        } else {
            self.enqueue_task(slot, child);
        }

        StepNext::ContinueSameTask
    }

    fn handle_await_slow(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(fut) = value_as_future(t.park_val0) else {
            t.park_val0 = Value::NULL;
            let msg = worker.alloc_string("await: expected Future value");
            let t = unsafe { &mut *task };
            t.thrown_value = msg;
            t.thrown_context = Value::NULL;
            t.has_exception = 1;
            return StepNext::ContinueSameTask;
        };

        // Already settled? Read outcome without firing caller's own cancellation.
        if unsafe { future_status(fut) } != FUTURE_PENDING {
            t.park_val0 = Value::NULL;
            self.deliver_settled_future(worker, task, fut);
            return StepNext::ContinueSameTask;
        }

        if !shielded && t.is_cancelled() {
            t.park_val0 = Value::NULL;
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        if self.park_on_single_future(worker, task, shielded) {
            StepNext::YieldToScheduler
        } else {
            StepNext::ContinueSameTask
        }
    }

    /// Attempts to park `task` on `task.park_val0` (`FutureObject`).
    /// Returns `true` if `task` is now parked, `false` if it resolved immediately and should resume.
    fn park_on_single_future(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        shielded: bool,
    ) -> bool {
        let t = unsafe { &mut *task };
        let Some(fut) = value_as_future(t.park_val0) else {
            t.park_val0 = Value::NULL;
            return false;
        };
        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let node = self
            .waiters
            .acquire(WAITER_KIND_SINGLE, task as usize, u64::from(task_gen));
        if unsafe { future_try_push_waiter(fut, node) }.is_err() {
            unsafe { discard_unregistered_waiter(&self.waiters, node) };
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            t.park_val0 = Value::NULL;
            self.deliver_settled_future(worker, task, fut);
            return false;
        }

        t.active_wait = ActiveWait::SingleFuture { node, shielded };
        if (!shielded && t.is_cancelled()) || unsafe { future_status(fut) } != FUTURE_PENDING {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => true,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => false,
            };
        }

        if self.commit_park(task) {
            true
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => true,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => false,
            }
        }
    }

    fn deliver_settled_future(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        fut: *mut FutureObject,
    ) {
        unsafe { future_mark_observed(fut) };
        let (status, val, ctx) = unsafe { future_read_settled(fut) };
        match status {
            FUTURE_READY => {
                let t = unsafe { &mut *task };
                unsafe { t.set_switch_frame_result(val) };
            }
            FUTURE_ERROR => {
                let t = unsafe { &mut *task };
                t.thrown_value = val;
                t.thrown_context = ctx;
                t.has_exception = 1;
                unsafe { t.set_switch_frame_result(Value::NULL) };
            }
            FUTURE_CANCELLED => {
                let (exc, live_ctx) = if val.is_null() {
                    let mark = worker.root_mark();
                    let r_ctx = worker.push_root(ctx);
                    let exc = self.alloc_cancelled_exception(worker);
                    let live_ctx = worker.get_root(r_ctx);
                    worker.pop_roots_to(mark);
                    (exc, live_ctx)
                } else {
                    (val, ctx)
                };
                let t = unsafe { &mut *task };
                t.thrown_value = exc;
                t.thrown_context = live_ctx;
                t.has_exception = 1;
                unsafe { t.set_switch_frame_result(Value::NULL) };
            }
            _ => unreachable!("deliver_settled_future called on pending future"),
        }
    }

    fn handle_await_any(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let futures_val = t.park_val0;

        let mut futs: Vec<(usize, *mut FutureObject)> = Vec::new();
        if futures_val.type_id() == tag::ARRAY && !futures_val.as_ptr_unchecked().is_null() {
            let arr = futures_val.as_ptr_unchecked().cast::<ArrayObject>();
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len > 0 && !storage.is_null() {
                let data = unsafe { ArrayStorageObject::data_ptr(storage) };
                futs.reserve(len);
                for i in 0..len {
                    let elem = unsafe { atomic_load_value_relaxed(data.add(i)) };
                    if let Some(f) = value_as_future(elem) {
                        if unsafe { future_status(f) } != FUTURE_PENDING {
                            t.park_val0 = Value::NULL;
                            #[allow(clippy::cast_possible_wrap)]
                            unsafe {
                                t.set_switch_frame_result(Value::int(i as i64));
                            }
                            return StepNext::ContinueSameTask;
                        }
                        futs.push((i, f));
                    }
                }
            }
        }

        if !shielded && t.is_cancelled() {
            t.park_val0 = Value::NULL;
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let group = AwaitAnyGroup::allocate(task, task_gen);
        let mut nodes = Vec::with_capacity(futs.len());
        for &(orig_idx, fut) in &futs {
            unsafe { (*group).add_ref() };
            let node = self
                .waiters
                .acquire(WAITER_KIND_AWAIT_ANY, group as usize, orig_idx as u64);
            if unsafe { future_try_push_waiter(fut, node) }.is_err() {
                #[allow(clippy::cast_possible_wrap)]
                let _ = unsafe { (*group).try_win(orig_idx as i64) };
                unsafe { discard_unregistered_waiter(&self.waiters, node) };
                break;
            }
            nodes.push(node);
        }

        if let Some(winner) = unsafe { (*group).winner() } {
            for n in nodes {
                unsafe { self.waiters.release(n) };
            }
            unsafe { AwaitAnyGroup::release(group) };
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            t.park_val0 = Value::NULL;
            unsafe { t.set_switch_frame_result(Value::int(winner)) };
            return StepNext::ContinueSameTask;
        }

        t.active_wait = ActiveWait::AwaitAny {
            group,
            nodes,
            shielded,
        };
        if !shielded && t.is_cancelled() {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_sleep(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let delay_ns = extract_delay_nanos(t.park_val0);
        t.park_val0 = Value::NULL;

        if !shielded && t.is_cancelled() {
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }
        if delay_ns == 0 {
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }

        let deadline_ns = monotonic_now_ns().saturating_add(delay_ns);
        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        t.active_wait = ActiveWait::Sleep {
            deadline_ns,
            shielded,
        };
        self.arm_timer(deadline_ns, task, task_gen);

        if (!shielded && t.is_cancelled()) || monotonic_now_ns() >= deadline_ns {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_io_wait(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_extra != 0 || t.shielded_depth > 0;
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        if !shielded && t.is_cancelled() {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }
        if t.io_notified.load(Ordering::SeqCst) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }

        t.active_wait = ActiveWait::IoWait { shielded };
        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_atomic_wait(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(ticket) = extract_owned_arc::<AtomicWaitTicket>(t.park_val0) else {
            t.park_val0 = Value::NULL;
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        };
        t.park_val0 = Value::NULL;

        if self.atomic_locks.is_granted(&ticket) {
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }
        if !shielded && t.is_cancelled() {
            let wakes = self.atomic_locks.cancel_ticket(&ticket);
            for (w, g) in wakes {
                self.wake_task(w, g);
            }
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        t.set_state(TASK_PARKING, Ordering::SeqCst);
        t.active_wait = ActiveWait::AtomicLock {
            ticket: Arc::clone(&ticket),
            shielded,
        };
        if self.atomic_locks.is_granted(&ticket) || (!shielded && t.is_cancelled()) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }
        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_semaphore_wait(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(hold) = extract_permit_hold(t.park_val0) else {
            t.park_val0 = Value::NULL;
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        };
        t.park_val0 = Value::NULL;

        if hold.is_admitted() {
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }
        if !shielded && t.is_cancelled() {
            self.set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        let already = self
            .semaphores
            .register_permit_waiter(&hold, task, task_gen);
        t.active_wait = ActiveWait::SemaphorePermit {
            hold: Arc::clone(&hold),
            shielded,
        };
        if already || hold.is_admitted() || (!shielded && t.is_cancelled()) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }
        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    // ========================================================================
    // Cancellation Exception Helpers
    // ========================================================================

    /// Allocates a `baml.panics.Cancelled` instance (or a `PANIC_BIT`-marked string
    /// fallback if no `Cancelled` class was registered).
    pub fn alloc_cancelled_exception(&self, worker: &mut OSWorker) -> Value {
        let cls = self.runtime.cancelled_class();
        if !cls.is_null() {
            let mark = worker.root_mark();
            let inst_val = unsafe { worker.alloc_instance(cls) };
            let r_inst = worker.push_root(inst_val);
            let msg_val = worker.alloc_string("task cancelled");
            let cur_inst = worker.get_root(r_inst);
            worker.pop_roots_to(mark);

            let inst = cur_inst.as_ptr_unchecked().cast::<InstanceObject>();
            let slots = unsafe { InstanceObject::slots_ptr(inst) };
            unsafe {
                let slot_count = (*(*inst).class).slot_count();
                if slot_count >= 1 {
                    *slots.add(0) = msg_val;
                }
            }
            cur_inst
        } else {
            let val = worker.alloc_string("Cancelled");
            if let Some(ptr) = val.as_ptr() {
                let hdr_ptr = ptr.cast::<ObjectHeader>();
                unsafe { *hdr_ptr = (*hdr_ptr).with_panic() };
            }
            val
        }
    }

    fn set_task_cancelled_exception(&self, worker: &mut OSWorker, task: *mut BexTask) {
        let exc = self.alloc_cancelled_exception(worker);
        let t = unsafe { &mut *task };
        t.thrown_value = exc;
        t.thrown_context = Value::NULL;
        t.has_exception = 1;
        unsafe { t.set_switch_frame_result(Value::NULL) };
    }

    /// Returns `true` if `exc` is an instance of `baml.panics.Cancelled` (or the
    /// `"Cancelled"` panic-marked fallback string when no `Cancelled` class was registered).
    pub fn is_cancelled_exception(&self, exc: Value) -> bool {
        let cls = self.runtime.cancelled_class();
        if !cls.is_null() && exc.type_id() == tag::INSTANCE && !exc.as_ptr_unchecked().is_null() {
            let inst = exc.as_ptr_unchecked().cast::<InstanceObject>();
            return unsafe { (*inst).class == cls };
        }
        if cls.is_null() && exc.type_id() == tag::STRING && !exc.as_ptr_unchecked().is_null() {
            let s = exc.as_ptr_unchecked().cast::<StringObject>();
            let hdr = unsafe { (*s).header };
            if hdr.is_panic() && unsafe { (*s).byte_len } == b"Cancelled".len() {
                let bytes =
                    unsafe { std::slice::from_raw_parts(StringObject::data_ptr(s), (*s).byte_len) };
                return bytes == b"Cancelled";
            }
        }
        false
    }

    /// Cancels the [`BexTask`] settling `future`. Returns `true` iff this call
    /// transitioned the future's cancel token from un-cancelled to cancelled
    /// while `future` was still `FUTURE_PENDING`.
    pub unsafe fn cancel_future(&self, future: *mut FutureObject) -> bool {
        if future.is_null() || unsafe { future_status(future) } != FUTURE_PENDING {
            return false;
        }
        let handle = unsafe { (*future).task_ptr.load(Ordering::Acquire) };
        if handle == 0 {
            return false;
        }
        let (slab_index, expected_gen) = unpack_task_handle(handle);
        let task = self.tasks.get_by_index(slab_index);
        if task.is_null() {
            return false;
        }
        let token = {
            let t = unsafe { &*task };
            let _meta = t.meta_lock.lock().unwrap();
            let (st, gen_now) = t.state_and_gen(Ordering::Acquire);
            if gen_now != expected_gen || st == TASK_DEAD || st == TASK_FREE {
                return false;
            }
            t.cancel_token.clone()
        };
        match token {
            Some(tok) => self.fire_cancel_token(&tok),
            None => false,
        }
    }
}

// ============================================================================
// Service mode (see `crate::service`)
// ============================================================================

/// Stack size of a service-mode worker thread. On targets without task
/// switching, root calls run on this stack directly.
pub const SERVICE_WORKER_STACK: usize = 9 * 1024 * 1024;

/// Slot number used by [`Scheduler::run_service_inline`]: it has no queue, so
/// every task the inline call spawns or wakes goes to the global queue.
#[cfg(target_arch = "aarch64")]
const NO_SLOT: usize = usize::MAX;

impl Scheduler {
    /// Starts all `max_workers` workers on new threads that stay up until
    /// [`Self::stop_service`]. Run static program init before this.
    ///
    /// A service scheduler must never call [`Self::run_root_task`] or
    /// [`Self::shutdown_background_workers`]. Calling this twice is a no-op.
    ///
    /// When the OS refuses a thread, the workers started so far are stopped and
    /// joined again, and the error is returned.
    pub fn start_service(self: &Arc<Self>) -> Result<(), String> {
        let mut guard = self.bg_threads.lock().unwrap();
        if !guard.is_empty() {
            return Ok(());
        }
        self.shutdown.store(false, Ordering::SeqCst);
        self.service_mode.store(true, Ordering::SeqCst);
        // Stops `ensure_workers_started` from spawning a second owner of slots 1..N.
        self.workers_spawned.store(true, Ordering::Release);
        for slot in 0..self.max_workers {
            let sched = Arc::clone(self);
            let spawned = thread::Builder::new()
                .name(format!("bex2-service-{slot}"))
                .stack_size(SERVICE_WORKER_STACK)
                .spawn(move || {
                    let mut worker = OSWorker::new(Arc::clone(&sched.runtime));
                    sched.background_worker_loop(slot, &mut worker);
                });
            match spawned {
                Ok(handle) => guard.push(handle),
                Err(e) => {
                    drop(guard);
                    self.stop_service();
                    return Err(format!("cannot start worker thread {slot}: {e}"));
                }
            }
        }
        Ok(())
    }

    /// Stops and joins the service workers. Workers stop between task steps,
    /// so this waits for any task that computes without parking.
    pub fn stop_service(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        {
            let _guard = self.park_lock.lock().unwrap();
            self.park_cv.notify_all();
        }
        let handles: Vec<JoinHandle<()>> = std::mem::take(&mut *self.bg_threads.lock().unwrap());
        for handle in handles {
            let _ = handle.join();
        }
    }

    /// Adds a root visitor that every collection calls after the scheduler's
    /// own roots. Returns an id for [`Self::remove_extra_roots`].
    ///
    /// # Safety
    /// `context` must stay valid until the visitor is removed, and `f` must not
    /// allocate on the heap.
    pub unsafe fn add_extra_roots(&self, f: ExtraRootsFn, context: *const c_void) -> usize {
        let mut v = self.extra_roots.lock().unwrap();
        v.push((f, context as usize));
        v.len() - 1
    }

    /// Removes the visitor added with this context.
    pub fn remove_extra_roots(&self, context: *const c_void) {
        self.extra_roots
            .lock()
            .unwrap()
            .retain(|&(_, ctx)| ctx != context as usize);
    }

    /// Takes a task slot for `call` and links it to `token`. Touches no heap
    /// memory, so any thread may call it (it writes only fields the GC never reads).
    fn new_service_task(
        &self,
        call: Box<dyn ServiceCall>,
        token: Arc<CancelTokenInner>,
    ) -> *mut BexTask {
        let task = self.tasks.allocate();
        // SAFETY: `allocate` returns a live, RUNNABLE slot that no queue holds yet,
        // so this thread owns it. The GC may visit it concurrently, but reads only
        // its `Value` fields (all null here), never `cancel_token` or `service` (I1).
        let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
        token.register_task(task, task_gen);
        // SAFETY: as above.
        unsafe {
            (*task).cancel_token = Some(token);
            (*task).call_tag = call.call_tag();
            (*task).service = Some(call);
        }
        task
    }

    /// Submits a service-mode root call from any thread (registered or not).
    /// Firing `token` cancels the call where it waits.
    pub fn submit_service_call(&self, call: Box<dyn ServiceCall>, token: Arc<CancelTokenInner>) {
        let task = self.new_service_task(call, token);
        self.push_global(task);
    }

    /// Runs a service-mode root call on the calling thread through `guest`, an
    /// IDLE registered worker, until the call completes or first parks. A
    /// parked call is resumed later by a service worker.
    ///
    /// On targets without task switching this falls back to
    /// [`Self::submit_service_call`].
    ///
    /// # Safety
    /// `guest` must be IDLE and used by no other thread during this call.
    pub unsafe fn run_service_inline(
        self: &Arc<Self>,
        guest: &mut OSWorker,
        call: Box<dyn ServiceCall>,
        token: Arc<CancelTokenInner>,
    ) {
        #[cfg(target_arch = "aarch64")]
        {
            let task = self.new_service_task(call, token);
            // SAFETY: this thread owns the new slot until it is queued.
            let generation = unsafe { (*task).generation(Ordering::Acquire) };
            guest.exit_idle();
            let sched = Arc::clone(self);
            let stepped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                sched.run_task_step(NO_SLOT, guest, task);
            }));
            if stepped.is_err() {
                Self::recover_from_step_panic(guest, task, generation);
            }
            guest.enter_idle();
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            let _ = guest;
            self.submit_service_call(call, token);
        }
    }

    /// First run of a service task: decodes the arguments into `root_args` and
    /// prepares the boot frame. Returns `false` when the call already finished.
    fn prepare_service_task(&self, worker: &mut OSWorker, task: *mut BexTask) -> bool {
        // SAFETY: the worker running a task step owns its slot.
        let t = unsafe { &mut *task };
        let Some(svc) = t.service.as_mut() else {
            return false;
        };
        let (trampoline, argc) = match svc.entry(worker) {
            Ok(e) => e,
            Err(why) => {
                self.finish_service_task(worker, task, ServiceOutcome::Refused(why));
                return false;
            }
        };
        let Some(svc) = t.service.as_mut() else {
            return false;
        };
        // Sized before any allocation; a collection cannot run while this worker
        // is RUNNING_BAML outside a safepoint, so the resize is not observed.
        t.root_args.clear();
        t.root_args.resize(argc, Value::NULL);
        let args = t.root_args.as_mut_ptr();
        // SAFETY: `args` points to `argc` slots of `root_args`, scanned by the GC
        // through the task slot; this worker is RUNNING_BAML outside any task (I2, I3).
        if let Err(why) = unsafe { svc.decode(worker, args, argc) } {
            self.finish_service_task(worker, task, ServiceOutcome::Refused(why));
            return false;
        }
        // SAFETY: still the owner of the slot (re-borrowed after `decode`).
        let t = unsafe { &mut *task };
        #[cfg(target_arch = "aarch64")]
        {
            t.boot_fn = trampoline as usize;
            t.boot_args_ptr = t.root_args.as_ptr() as usize;
            t.boot_argc = argc;
            let Some(stack) = self.stacks.try_acquire_root_stack() else {
                self.finish_service_task(
                    worker,
                    task,
                    ServiceOutcome::Refused(
                        "too many calls in flight: cannot map another call stack".to_string(),
                    ),
                );
                return false;
            };
            t.init_stack(stack, bex2_task_boot_trampoline as *const () as usize);
            true
        }
        #[cfg(not(target_arch = "aarch64"))]
        {
            // No task switching: run the trampoline on this worker's own stack.
            // Reaching any park point aborts the process (as in the CLI).
            let probe = 0u8;
            let here = ptr::addr_of!(probe) as usize;
            let limit = here.saturating_sub(SERVICE_WORKER_STACK - 1024 * 1024);
            worker.set_task_stack_limit(limit as *mut u8);
            let w_ptr = ptr::from_mut(worker).cast::<c_void>();
            // SAFETY: as the CLI does on these targets: `worker` is this thread's
            // registered worker, the arguments and `boot_out` live in the scanned slot.
            unsafe { trampoline(w_ptr, t.root_args.as_ptr(), argc, &raw mut t.boot_out) };
            worker.set_task_stack_limit(ptr::null_mut());
            // SAFETY: still the owner of the slot.
            let t = unsafe { &mut *task };
            if let Some((exc, ctx)) = worker.take_exception() {
                t.thrown_value = exc;
                t.thrown_context = ctx;
                t.has_exception = 1;
            }
            self.finish_service_task(worker, task, ServiceOutcome::Completed);
            false
        }
    }

    /// One task step from a worker loop. In service mode a panic in the step is
    /// caught, so a bug or a failed allocation cannot kill a library worker.
    fn run_step_guarded(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, task: *mut BexTask) {
        if !self.service_mode.load(Ordering::Relaxed) {
            self.run_task_step(slot, worker, task);
            return;
        }
        // SAFETY: the worker stepping a task owns its slot.
        let generation = unsafe { (*task).generation(Ordering::Acquire) };
        let stepped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.run_task_step(slot, worker, task);
        }));
        if stepped.is_err() {
            Self::recover_from_step_panic(worker, task, generation);
        }
    }

    /// After a panic in a task step: resets the worker's per-task state and drops
    /// the call's request (its `Drop` reports a fallback result to the host). The
    /// slot is leaked on purpose: its state is unknown, and a leaked slot is only
    /// kept alive, never freed twice.
    ///
    /// The slot is touched only while it still has the `generation` the step
    /// began with: a panic after the task was freed (a poisoned lock while
    /// waking waiters) must not take the request of a new call that reused it.
    /// (A panic in a later task the same step switched to is not recovered
    /// here; that needs a poisoned scheduler lock first.)
    fn recover_from_step_panic(worker: &mut OSWorker, task: *mut BexTask, generation: u32) {
        worker.header.current_task = ptr::null_mut();
        worker.header.anchor_head = ptr::null_mut();
        worker.header.thrown_value = Value::NULL;
        worker.header.thrown_context = Value::NULL;
        worker.header.has_exception = 0;
        worker.set_task_stack_limit(ptr::null_mut());
        // SAFETY: slots are never unmapped; reading the generation is always valid.
        if unsafe { (*task).generation(Ordering::Acquire) } != generation {
            return;
        }
        // SAFETY: the panicking step owned the slot (same generation); nobody else runs it.
        let svc = unsafe { (*task).service.take() };
        drop(svc);
    }

    /// Runs the call's `finish` hook exactly once, then frees the task.
    fn finish_service_task(
        &self,
        worker: &mut OSWorker,
        task: *mut BexTask,
        outcome: ServiceOutcome,
    ) {
        // SAFETY: the worker finishing a task owns its slot until `tasks.free`.
        let t = unsafe { &mut *task };
        if let Some(svc) = t.service.take() {
            // SAFETY: the slot (boot_out, thrown_value, root_args) stays scanned while the
            // hook runs; this worker is RUNNING_BAML outside any task (I3, I4, I5).
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                svc.finish(worker, task, outcome);
            }));
        }
        // SAFETY: still the owner of the slot.
        let t = unsafe { &mut *task };
        if let Some(stack) = t.stack.take() {
            self.stacks.release_root_stack(stack);
        }
        self.finish_and_free_spawned_task(task);
    }
}

impl Drop for Scheduler {
    fn drop(&mut self) {
        // Clear the wake gate under write lock BEFORE field destructors free `self.tasks`,
        // preventing any late `bex2_io::WakeHandle` or GC-finalized `PermitDropGuard`
        // from dereferencing a dropped `Scheduler` or `BexTaskSlab`.
        self.wake_gate.close();

        // Automatically detach from `Runtime` if still attached to this `Scheduler`.
        let self_ptr = ptr::from_ref(self).cast::<c_void>().cast_mut();
        if self
            .runtime
            .scheduler
            .compare_exchange(
                self_ptr,
                ptr::null_mut(),
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            unsafe {
                self.runtime.safepoint.set_extra_root_visitor(None);
            }
        }
    }
}

enum WaitResolution {
    Resume,
    ReParked,
    FinishedCancelled,
}

enum StepNext {
    ContinueSameTask,
    #[allow(dead_code)]
    RunTask(*mut BexTask),
    YieldToScheduler,
}

// ============================================================================
// Value Extraction Helpers (OwnedObject, Semaphore[], CancelToken[], Bigint)
// ============================================================================

/// Extracts a cloned `Arc<T>` from an [`OwnedObject`] [`Value`].
pub fn extract_owned_arc<T>(val: Value) -> Option<Arc<T>> {
    if val.type_id() != tag::OWNED || val.as_ptr_unchecked().is_null() {
        return None;
    }
    let owned = val.as_ptr_unchecked().cast::<OwnedObject>();
    let raw = unsafe { (*owned).data.cast::<Arc<T>>() };
    if raw.is_null() {
        return None;
    }
    Some(unsafe { Arc::clone(&*raw) })
}

/// Extracts a cloned `Arc<T>` from slot `0` (`_handle`) of a wrapper `InstanceObject`
/// (`CancelToken`, `Semaphore`, or `Permit`).
pub fn extract_instance_handle_arc<T>(val: Value) -> Option<Arc<T>> {
    if val.type_id() != tag::INSTANCE || val.as_ptr_unchecked().is_null() {
        return None;
    }
    let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
    let cls = unsafe { (*inst).class };
    if cls.is_null() || unsafe { (*cls).slot_count() } < 1 {
        return None;
    }
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    let handle_val = unsafe { atomic_load_value_relaxed(slots.add(0)) };
    extract_owned_arc::<T>(handle_val)
}

/// Extracts a cloned `Arc<PermitHold>` from either a `Permit` wrapper `InstanceObject`
/// (slot 0 -> `OwnedObject<PermitDropGuard>`) or a raw `OwnedObject<Arc<PermitHold>>`.
pub fn extract_permit_hold(val: Value) -> Option<Arc<PermitHold>> {
    if val.type_id() == tag::INSTANCE && !val.as_ptr_unchecked().is_null() {
        let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
        let cls = unsafe { (*inst).class };
        if cls.is_null() || unsafe { (*cls).slot_count() } < 1 {
            return None;
        }
        let slots = unsafe { InstanceObject::slots_ptr(inst) };
        let owned_val = unsafe { atomic_load_value_relaxed(slots.add(0)) };
        if owned_val.type_id() != tag::OWNED || owned_val.as_ptr_unchecked().is_null() {
            return None;
        }
        let owned = owned_val.as_ptr_unchecked().cast::<OwnedObject>();
        let raw = unsafe { (*owned).data.cast::<PermitDropGuard>() };
        if raw.is_null() {
            return None;
        }
        return Some(unsafe { Arc::clone(&(*raw).hold) });
    }
    extract_owned_arc::<PermitHold>(val)
}

fn extract_semaphores(arr_val: Value) -> Vec<Arc<SemaphoreInner>> {
    let mut out = Vec::new();
    if arr_val.type_id() != tag::ARRAY || arr_val.as_ptr_unchecked().is_null() {
        return out;
    }
    let arr = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 || storage.is_null() {
        return out;
    }
    let data = unsafe { ArrayStorageObject::data_ptr(storage) };
    out.reserve(len);
    for i in 0..len {
        let elem = unsafe { atomic_load_value_relaxed(data.add(i)) };
        if let Some(sem) = extract_instance_handle_arc::<SemaphoreInner>(elem) {
            out.push(sem);
        }
    }
    out
}

fn extract_cancel_tokens(arr_val: Value) -> Vec<Arc<CancelTokenInner>> {
    let mut out = Vec::new();
    if arr_val.type_id() != tag::ARRAY || arr_val.as_ptr_unchecked().is_null() {
        return out;
    }
    let arr = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 || storage.is_null() {
        return out;
    }
    let data = unsafe { ArrayStorageObject::data_ptr(storage) };
    out.reserve(len);
    for i in 0..len {
        let elem = unsafe { atomic_load_value_relaxed(data.add(i)) };
        if let Some(tok) = extract_instance_handle_arc::<CancelTokenInner>(elem) {
            out.push(tok);
        }
    }
    out
}

/// Converts a BAML `bigint` (or `int`) nanosecond duration into `u64` nanoseconds
/// (negative or zero -> `0`, overflow -> `u64::MAX`).
pub fn extract_delay_nanos(val: Value) -> u64 {
    match val.type_id() {
        tag::INT => {
            let n = val.as_int().unwrap_or(0);
            if n <= 0 { 0 } else { n as u64 }
        }
        tag::BIGINT => {
            let ptr = val.as_ptr_unchecked().cast::<BigintObject>();
            if ptr.is_null() {
                return 0;
            }
            let hdr = unsafe { (*ptr).header };
            let is_neg = hdr.payload_27() != 0;
            if is_neg {
                return 0;
            }
            #[allow(clippy::cast_possible_truncation)]
            let limb_count = unsafe { (*ptr).limb_count as usize };
            if limb_count == 0 {
                return 0;
            }
            if limb_count > 1 {
                return u64::MAX;
            }
            unsafe { *BigintObject::limbs_ptr(ptr) }
        }
        _ => 0,
    }
}

/// Phase 3 (`bex2_io`) wakeup hook invoked by `BexTaskWaker::wake` when an
/// `AsyncOperation` makes progress.
///
/// Sets `task.io_notified = true` (`SeqCst`) and wakes `task` through `runtime.scheduler`.
///
/// # Safety
/// `runtime` must be a valid [`Runtime`] pointer, and `task` must be a non-moving
/// `*mut BexTask` from that runtime's [`Scheduler`].
pub unsafe fn wake_task_from_io(runtime: *const Runtime, task: *mut BexTask, expected_gen: u32) {
    if runtime.is_null() || task.is_null() {
        return;
    }
    let sched_ptr = unsafe { (*runtime).scheduler.load(Ordering::Acquire) };
    if !sched_ptr.is_null() {
        let sched = unsafe { &*sched_ptr.cast::<Scheduler>() };
        unsafe { sched.wake_gate.wake_task_from_io(task, expected_gen) };
    }
}
