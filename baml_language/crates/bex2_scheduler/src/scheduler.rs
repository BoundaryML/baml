use std::{
    collections::VecDeque,
    ffi::c_void,
    future::Future,
    ptr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use backend::{BexStackArenaPool, BexTaskStack, task_stack_usable_bytes};
use bex2_abi::{FUTURE_PENDING, OSWorker, RtPanic, Runtime, value_as_raw_ptr, value_layout};
use bex2_heap::{RootVisitor, StackMaps};
use bex2_heap_types::{
    BoundMethodObject, ClosureObject, FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_READY, FutureObject,
    ObjectLayout, RawFunctionObject, RealizedFunctionObject, Value,
};

use crate::{
    future::{
        FutureCallbackFn, future_register_callback, future_settle, future_status, value_as_future,
    },
    park::{TimerHandle, TimerTarget, Timers},
    pkg_init::PackageInitTable,
    roots::HostTable,
    sync::{AdmissionTable, CancelNode, CancelTokenInner},
    task::{
        ActiveWait, BexTask, BexTaskRef, BexTaskSlab, BootSlots, NativeFutureHandle,
        NativeFutureTask, PARK_OP_COMPLETE, PARK_OP_NONE, RootCallEnd, RunItem, TASK_DEAD,
        TASK_RUNNABLE, TASK_RUNNING, unpack_task_handle,
    },
};

mod finalizers;
pub(crate) mod gate;
pub(crate) mod hooks;
mod spawn;
mod wait;
pub(crate) mod worker;

#[cfg(not(stackless))]
mod stackful;
#[cfg(stackless)]
mod stackless;

#[cfg(stackless)]
pub use backend::DriverStatus;
pub use backend::monotonic_now_ns;
use finalizers::{FinalizerState, on_finalizers_enqueued_cb};
pub use gate::{SchedulerWakeGate, wake_task_from_io};
pub use hooks::{
    CallableFutureTyFn, DiagnosticWriterFn, ExternalPumpFn, IoPollerOps, IoWakeCallbackFn,
    NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, NativeAsyncOps, TelemetryHooks,
    get_or_init_io_poller, io_poller_state, register_callable_future_ty_fn, register_external_pump,
    register_io_poller_raw, register_native_async_ops, set_diagnostic_writer,
};
use hooks::{GLOBAL_NATIVE_ASYNC_OPS, LIVE_SCHEDULERS};
#[cfg(not(stackless))]
use stackful as backend;
#[cfg(stackless)]
use stackless as backend;
use wait::StepNext;
pub use wait::{wait_until, wake_waiting};
#[cfg(not(stackless))]
pub(crate) use worker::current_thread_has_running_pinned_mutator;
use worker::{
    ACTIVE_PINNED_WORKER, ActiveOsWorkerGuard, CURRENT_WORKER_SLOT, WorkerSlot, WorkerSlotGuard,
};
pub use worker::{current_scheduler, with_active_os_worker, with_worker_in_native_if_running};

/// Lets one [`BexTask`] run at a time, in the order they ask: a task that yields
/// goes behind those already waiting, instead of going on at once.
#[derive(Default)]
struct TaskPermit(Mutex<Turns>);

#[derive(Default)]
struct Turns {
    current: Turn,
    /// Runnable tasks that are in no run queue.
    waiting: VecDeque<RunItem>,
}

#[derive(Default, PartialEq)]
enum Turn {
    #[default]
    Free,
    Running,
    /// For this task, which is in a run queue.
    Next(RunItem),
}

impl TaskPermit {
    fn turns(&self) -> MutexGuard<'_, Turns> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `task` can run now. If not, it waits here until [`Self::pass_on`]
    /// returns it.
    #[inline(never)]
    fn take(&self, task: RunItem) -> bool {
        let mut turns = self.turns();
        let can_run = turns.current == Turn::Free || turns.current == Turn::Next(task);
        if can_run {
            turns.current = Turn::Running;
        } else {
            turns.waiting.push_back(task);
        }
        can_run
    }

    /// Whether the next turn is kept for `task`.
    #[cfg(not(stackless))]
    fn is_kept_for(&self, task: RunItem) -> bool {
        self.turns().current == Turn::Next(task)
    }

    /// Ends the current turn. Returns the task whose turn is next, to be queued.
    fn pass_on(&self) -> Option<RunItem> {
        let mut turns = self.turns();
        let next = turns.waiting.pop_front();
        turns.current = next.map_or(Turn::Free, Turn::Next);
        next
    }
}

/// The turn of a running task ([`BexScheduler::one_task_at_a_time`]).
struct TaskTurnGuard<'a>(&'a BexScheduler, &'a TaskPermit);

impl Drop for TaskTurnGuard<'_> {
    #[inline(never)]
    fn drop(&mut self) {
        if let Some(next) = self.1.pass_on() {
            self.0.wake_run_item(next);
        }
    }
}

pub struct BexScheduler {
    pub runtime: Arc<Runtime>,
    pub tasks: BexTaskSlab,
    pub stacks: BexStackArenaPool,
    pub admissions: Arc<AdmissionTable>,
    pub pkg_init: PackageInitTable,
    pub(crate) hosted: crate::sync_primitives::Mutex<HostTable>,
    wake_gate: Arc<SchedulerWakeGate>,
    backend: backend::SchedulerBackend,

    #[cfg(not(stackless))]
    max_workers: usize,
    migrate_stress: bool,
    workers: Vec<WorkerSlot>,
    /// Set when at most one [`BexTask`] may run at a time
    /// ([`Self::one_task_at_a_time`]).
    task_permit: Option<TaskPermit>,

    timers: Timers,
    /// Monotonic timestamp (ns) of the most recent `poll_nonblocking` or `poll_blocking`
    /// call; used to prevent I/O poller starvation when all `OSWorker`s are 100% CPU-busy.
    #[cfg(not(stackless))]
    last_netpoll_ns: AtomicU64,

    shutdown: AtomicBool,
    /// Latched by [`Self::request_shutdown`] so an early shutdown signal is
    /// never cleared when [`Self::serve`] starts after `run_root` init.
    #[cfg(not(stackless))]
    serve_shutdown: AtomicBool,
    finalizers: FinalizerState,
    telemetry_hooks: Mutex<TelemetryHooks>,
    has_telemetry_hooks: AtomicBool,
    task_failed_hook: Mutex<Option<(TaskFailedHook, usize)>>,
    has_task_failed_hook: AtomicBool,
    /// See `BexScheduler::on_deadlock`.
    #[cfg(not(stackless))]
    deadlock_hook: std::sync::OnceLock<DeadlockHook>,
}

/// Called with the tasks of a deadlocked program (see [`BexScheduler::on_deadlock`]).
#[cfg(not(stackless))]
pub type DeadlockHook = fn(&crate::TaskReport);

/// Embedder hook fired when a spawned task under an embedder call (`embedder_data != 0`)
/// settles its future with an error: `(ctx, worker, call_id, future, error, context)`.
pub type TaskFailedHook = unsafe fn(*const c_void, &mut OSWorker, u64, Value, Value, Value);

pub type Scheduler = BexScheduler;

// SAFETY: All interior state is atomic, mutex-protected, or slot-owner exclusive.
unsafe impl Send for BexScheduler {}
// SAFETY: Concurrent access is synchronized via atomics and locks.
unsafe impl Sync for BexScheduler {}

unsafe fn visit_scheduler_roots(
    context: *const c_void,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    if context.is_null() {
        return;
    }
    // SAFETY: Registered by `BexScheduler::with_worker_count` and removed before drop.
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    // SAFETY: Called exclusively during Stop-The-World GC while all `OSWorker`s are paused.
    // Uses the coordinator's live `stack_maps` so suspended tasks inside dynamically grafted
    // Native Scions are traced with the exact same table as running workers.
    unsafe {
        scheduler.tasks.visit_gc_roots(stack_maps, visitor);
        scheduler.pkg_init.visit_gc_roots(visitor);
        scheduler.hosted.lock().visit_gc_roots(visitor);
    }
}

impl BexScheduler {
    /// Creates a [`BexScheduler`] attached to `runtime` with worker count determined
    /// from `BAML_WORKERS` or `available_parallelism().clamp(1, 64)`.
    pub fn new(runtime: Arc<Runtime>) -> Arc<Self> {
        Self::with_worker_count(runtime, backend::default_worker_count())
    }

    pub fn with_worker_count(runtime: Arc<Runtime>, max_workers: usize) -> Arc<Self> {
        Self::build(runtime, max_workers, None)
    }

    /// Like [`Self::new`], but never runs two [`BexTask`]s at once, for code
    /// compiled without heap synchronization. Native futures, which cannot
    /// touch the heap, still run on every worker.
    pub fn one_task_at_a_time(runtime: Arc<Runtime>) -> Arc<Self> {
        Self::one_task_at_a_time_with_worker_count(runtime, backend::default_worker_count())
    }

    pub fn one_task_at_a_time_with_worker_count(
        runtime: Arc<Runtime>,
        max_workers: usize,
    ) -> Arc<Self> {
        Self::build(runtime, max_workers, Some(TaskPermit::default()))
    }

    /// Whether a task may not run until another one gives up its turn
    /// ([`Self::one_task_at_a_time`]). Such a task is in no run queue.
    pub fn has_task_waiting_for_turn(&self) -> bool {
        self.task_permit
            .as_ref()
            .is_some_and(|permit| !permit.turns().waiting.is_empty())
    }

    fn build(
        runtime: Arc<Runtime>,
        max_workers: usize,
        task_permit: Option<TaskPermit>,
    ) -> Arc<Self> {
        let max_workers = backend::normalize_worker_count(max_workers);
        let migrate_stress = backend::detect_migrate_stress();
        let workers = (0..max_workers).map(WorkerSlot::new).collect();
        let wake_gate = SchedulerWakeGate::new_unlinked();
        let sched = Arc::new(Self {
            runtime,
            tasks: BexTaskSlab::new(),
            stacks: BexStackArenaPool::new(task_stack_usable_bytes(), max_workers),
            admissions: Arc::default(),
            pkg_init: PackageInitTable::new(),
            hosted: crate::sync_primitives::Mutex::default(),
            wake_gate,
            backend: backend::SchedulerBackend::new(max_workers),
            #[cfg(not(stackless))]
            max_workers,
            migrate_stress,
            workers,
            task_permit,
            timers: Timers::new(max_workers),
            #[cfg(not(stackless))]
            last_netpoll_ns: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            #[cfg(not(stackless))]
            serve_shutdown: AtomicBool::new(false),
            finalizers: FinalizerState::new(),
            telemetry_hooks: Mutex::new(TelemetryHooks::default()),
            has_telemetry_hooks: AtomicBool::new(false),
            task_failed_hook: Mutex::new(None),
            has_task_failed_hook: AtomicBool::new(false),
            #[cfg(not(stackless))]
            deadlock_hook: std::sync::OnceLock::new(),
        });

        let raw_ptr = Arc::as_ptr(&sched).cast::<c_void>().cast_mut();
        sched.backend.bind_self(&sched);
        sched.wake_gate.bind(Arc::as_ptr(&sched));
        {
            let mut live = LIVE_SCHEDULERS.lock().unwrap();
            live.retain(|gate| gate.strong_count() > 0);
            live.push(Arc::downgrade(&sched.wake_gate));
        }
        sched.runtime.scheduler.store(raw_ptr, Ordering::Release);
        // SAFETY: `raw_ptr` stays valid until `detach()` or `Drop` removes the hooks.
        unsafe {
            sched
                .runtime
                .safepoint
                .add_extra_stack_map_root_visitor(visit_scheduler_roots, raw_ptr.cast_const());
            sched.runtime.safepoint.set_on_finalizers_enqueued(Some((
                on_finalizers_enqueued_cb,
                raw_ptr.cast_const(),
            )));
        }
        sched
    }

    #[inline]
    pub fn wake_gate(&self) -> Arc<SchedulerWakeGate> {
        Arc::clone(&self.wake_gate)
    }

    /// Returns the monotonic `baml.spawn.TaskId` for `task`, lazily assigning one
    /// from [`Runtime::alloc_task_id`] on first access (zero overhead on `spawn`
    /// when unused; never reused across slab recycling or scheduler replacement).
    ///
    /// # Safety
    /// If non-null, `task` must point to a live `BexTask` slot owned by this scheduler.
    #[inline]
    pub unsafe fn current_task_id(&self, task: *mut BexTask) -> u64 {
        if task.is_null() {
            return self.runtime.alloc_task_id();
        }
        // SAFETY: `task` is the currently executing non-moving `BexTask`.
        let atom = unsafe { &(*task).task_id };
        let existing = atom.load(Ordering::Relaxed);
        if existing != 0 {
            return existing;
        }
        let fresh = self.runtime.alloc_task_id();
        match atom.compare_exchange(0, fresh, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => fresh,
            Err(observed) => observed,
        }
    }

    #[inline]
    pub fn from_worker(worker: &OSWorker) -> Option<&Self> {
        let ptr = worker.runtime().scheduler.load(Ordering::Acquire);
        if ptr.is_null() {
            None
        } else {
            // SAFETY: `runtime.scheduler` is cleared before `BexScheduler::drop`.
            Some(unsafe { &*ptr.cast::<Self>() })
        }
    }

    #[inline]
    pub fn current_worker_slot(&self) -> Option<usize> {
        let self_ptr = ptr::from_ref(self);
        CURRENT_WORKER_SLOT.with(|c| match c.get() {
            Some((s, Some(slot))) if s == self_ptr => Some(slot),
            _ => None,
        })
    }

    pub unsafe fn set_task_failed_hook(&self, hook: Option<(TaskFailedHook, *const c_void)>) {
        with_worker_in_native_if_running(&self.runtime.safepoint, || {
            *self.task_failed_hook.lock().unwrap() = hook.map(|(f, c)| (f, c as usize));
            self.has_task_failed_hook
                .store(hook.is_some(), Ordering::Release);
        });
    }

    fn report_task_failure(&self, worker: &mut OSWorker, task: *mut BexTask, error: Value) {
        if !self.has_task_failed_hook.load(Ordering::Acquire) {
            return;
        }
        // SAFETY: `task` is non-moving and exclusively owned during completion.
        let t = unsafe { &*task };
        let call_id = t.embedder_data();
        if call_id == 0 {
            return;
        }
        // Root `error` across `in_native` so a moving GC during contended lock
        // acquisition updates it rather than leaving a stale pointer.
        let mark = worker.root_mark();
        let r_error = worker.push_root(error);
        let hook = worker.in_native(|| self.task_failed_hook.lock().unwrap());
        let error = worker.get_root(r_error);
        worker.pop_roots_to(mark);
        // Reload `t.future` and `t.thrown_context` after `in_native` in case GC moved them.
        let future = unsafe { (*task).future };
        let thrown_context = unsafe { (*task).thrown_context };
        if let Some((f, ctx)) = *hook {
            // SAFETY: Caller contract of `set_task_failed_hook`; lock held across call.
            unsafe {
                f(
                    ctx as *const c_void,
                    worker,
                    call_id,
                    future,
                    error,
                    thrown_context,
                );
            };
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

    #[inline]
    fn try_allocate_task_fast(&self, slot: Option<usize>) -> Option<*mut BexTask> {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            self.tasks.try_allocate(Some(&mut local.local_free_tasks))
        } else {
            self.tasks.try_allocate(None)
        }
    }

    #[inline]
    unsafe fn free_task_fast(&self, slot: Option<usize>, task: *mut BexTask) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            // SAFETY: Caller holds exclusive ownership of `TASK_DEAD` slot `task`.
            unsafe {
                self.tasks
                    .free_for_worker(&mut local.local_free_tasks, task);
            };
        } else {
            // SAFETY: Caller holds exclusive ownership of `TASK_DEAD` slot `task`.
            unsafe { self.tasks.free(task) };
        }
    }

    #[inline]
    fn try_acquire_stack_fast(&self, slot: Option<usize>) -> std::io::Result<BexTaskStack> {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            self.stacks
                .try_acquire_for_worker(&mut local.local_free_stacks)
        } else {
            self.stacks.try_acquire_task_stack()
        }
    }

    #[inline]
    fn release_stack_fast(&self, slot: Option<usize>, stack: BexTaskStack) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            self.stacks
                .release_for_worker(&mut local.local_free_stacks, stack);
        } else {
            self.stacks.release(stack);
        }
        self.on_stack_released();
    }

    /// Settles `future` and wakes the tasks waiting for it.
    #[inline]
    unsafe fn settle_and_wake(
        &self,
        future: *mut FutureObject,
        new_status: u64,
        value: Value,
        context: Value,
    ) -> bool {
        let wake = |task, generation| self.wake_task(task, generation);
        // SAFETY: Caller guarantees `future` is a valid `FutureObject`.
        unsafe { future_settle(&self.runtime.heap, future, new_status, value, context, wake) }
    }

    fn flush_worker_local_caches(&self, slot: usize) {
        let mut local = self.workers[slot].local.borrow_mut();
        let t_len = local.local_free_tasks.len();
        if t_len > 0 {
            self.tasks
                .spill_worker_cache(&mut local.local_free_tasks, t_len);
        }
        let s_len = local.local_free_stacks.len();
        if s_len > 0 {
            self.stacks
                .spill_worker_cache(&mut local.local_free_stacks, s_len);
        }
    }

    /// Checks and clears a pending cooperative preemption request from inside
    /// an anchored compiled-BAML safepoint helper (`baml_rt_safepoint_poll` or
    /// `baml_rt_safepoint_or_overflow`).
    ///
    /// Why `rust_depth <= 1` is exact:
    /// `build_anchor_stub` (`baml_cranelift/src/trampoline.rs`) increments
    /// `worker.ext.rust_depth` by `1` immediately before calling the anchored
    /// safepoint helper and restores `prev_depth` immediately upon return —
    /// BEFORE the compiled cold path invokes naked `baml_rt_yield()`.
    /// - `rust_depth == 1` inside the safepoint helper means `prev_depth == 0`
    ///   (zero Rust frames above the compiled BAML caller), so yielding right
    ///   after returning from the anchor stub suspends a pure-BAML stack.
    /// - `rust_depth >= 2` means the compiled BAML code is nested under a real
    ///   Rust frame (`prev_depth >= 1`), so preemption is still refused to
    ///   preserve `NB-01`/`NB-93` (never park with Rust frames on `BexTaskStack`).
    #[cfg(not(stackless))]
    #[inline]
    pub fn take_preempt_request_from_anchor(&self, worker: &OSWorker) -> bool {
        if worker.ext.rust_depth > 1 || worker.ext.current_task.is_null() {
            return false;
        }
        if self.shutdown.load(Ordering::Acquire) {
            return true;
        }
        let Some(slot) = self.current_worker_slot() else {
            return false;
        };
        self.workers[slot]
            .extra
            .preempt_requested
            .swap(false, Ordering::AcqRel)
    }

    /// Returns `true` if the task running on `worker` should let other work run.
    /// Leaves the request in place for the scheduler to act on.
    #[inline]
    pub fn worker_should_yield(&self, worker: &OSWorker) -> bool {
        !worker.ext.current_task.is_null()
            && self
                .current_worker_slot()
                .is_some_and(|slot| self.should_yield(slot))
    }

    /// Spawns a stackless Rust `Future` ([`NativeFutureTask`]) onto this scheduler.
    ///
    /// Polled directly on `OSWorker.scheduler_sp` inside `worker.in_native(...)`
    /// (zero `BexTaskStack`, zero STW GC delay!).
    pub fn spawn_native_future<F>(&self, fut: F) -> NativeFutureHandle
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.ensure_workers_started();
        let task = NativeFutureTask::allocate(fut, self.wake_gate());
        self.wake_run_item(Arc::clone(&task).into_run_item());
        NativeFutureHandle(task)
    }

    /// Registers a one-shot callback `cb(ctx)` to be invoked when `future` settles
    /// (or immediately if `future` is already settled). Returns `true` if `future`
    /// was still pending, `false` if already settled.
    ///
    /// # Safety
    /// `future` must be a valid `FutureObject` pointer.
    pub unsafe fn register_future_callback(
        &self,
        future: *const FutureObject,
        cb: FutureCallbackFn,
        ctx: *mut c_void,
    ) -> bool {
        // SAFETY: Forwarded to `future_register_callback`.
        unsafe { future_register_callback(future, cb, ctx) }
    }

    /// Arms a cancellable timer that calls `cb(ctx)` at monotonic `deadline_ns`.
    pub fn arm_native_timer_cancellable(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> TimerHandle {
        self.arm_timer(
            self.current_worker_slot(),
            deadline_ns,
            TimerTarget::NativeCallback { cb, ctx },
        )
    }

    /// Cancels an armed timer. Returns `true` iff it was still armed, and then it
    /// never fires.
    pub fn cancel_timer(&self, handle: TimerHandle) -> bool {
        self.timers.cancel(handle)
    }

    pub fn detach(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        #[cfg(not(stackless))]
        {
            self.poison_active_pinned_stack_limits();
            self.wait_for_active_pinned_steps(None);
        }
        let self_ptr = ptr::from_ref(self).cast::<c_void>();
        self.runtime
            .safepoint
            .clear_on_finalizers_enqueued(self_ptr);
        self.runtime
            .safepoint
            .remove_extra_stack_map_root_visitor(visit_scheduler_roots, self_ptr);
        self.runtime
            .scheduler
            .store(ptr::null_mut(), Ordering::Release);
    }

    #[inline]
    fn execute_run_item(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, item: RunItem) {
        if let Some(task) = item.as_bex_task() {
            self.run_task_step(Some(slot), worker, task);
        } else if let Some(nf_ptr) = item.as_native_future() {
            self.run_native_future_step(slot, worker, nf_ptr);
        }
        if !self.runtime.heap.user_drops.is_empty() {
            self.run_in_native(Some(slot), worker, || self.runtime.heap.user_drops.run());
        }
    }

    /// Runs `f`, which may run code of the user for any length of time, outside of a task.
    /// On worker `slot` that counts as a run: the monitor stays awake and watches the I/O
    /// and the timers that this worker does not get to.
    fn run_in_native<R>(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        f: impl FnOnce() -> R,
    ) -> R {
        let ws = slot.map(|slot| &self.workers[slot]);
        if let Some(ws) = ws {
            self.begin_run(ws);
        }
        let result = worker.in_native(f);
        if let Some(ws) = ws {
            Self::end_run(ws);
        }
        result
    }

    /// Executes one turn of a [`BexTask`] pinned to an `OsThread` (`spawn with thread { ... }`).
    ///
    /// Enters a scoped [`OSWorker`] mutator registration ONLY for the duration of this BAML
    /// slice and drops (detaches) it immediately when the task yields or completes, so STW GC
    /// never waits on an idle, Rust-busy, or event-loop-blocked `OsThread`.
    #[cfg(not(stackless))]
    pub(crate) fn run_pinned_task_step(self: &Arc<Self>, task: *mut BexTask) {
        struct PinnedStepGuard<'a>(&'a BexScheduler);
        impl Drop for PinnedStepGuard<'_> {
            fn drop(&mut self) {
                if self
                    .0
                    .backend
                    .active_pinned_steps
                    .fetch_sub(1, Ordering::SeqCst)
                    == 1
                {
                    let _g = self
                        .0
                        .backend
                        .pinned_step_lock
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    self.0.backend.pinned_step_cv.notify_all();
                }
            }
        }
        struct PinnedStackLimitGuard<'a> {
            sched: &'a BexScheduler,
            addr: usize,
        }
        impl Drop for PinnedStackLimitGuard<'_> {
            fn drop(&mut self) {
                let mut limits = self
                    .sched
                    .backend
                    .pinned_stack_limits
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some(pos) = limits.iter().position(|&a| a == self.addr) {
                    limits.swap_remove(pos);
                }
            }
        }
        struct ActivePinnedWorkerGuard(*const OSWorker);
        impl Drop for ActivePinnedWorkerGuard {
            fn drop(&mut self) {
                ACTIVE_PINNED_WORKER.with(|c| c.set(self.0));
            }
        }

        // Fence with `shutdown_background_workers` / `detach` so we never execute
        // a BAML slice after GC root visitors or `runtime.scheduler` are torn down.
        self.backend
            .active_pinned_steps
            .fetch_add(1, Ordering::SeqCst);
        let _step_guard = PinnedStepGuard(self);
        if self.shutdown.load(Ordering::SeqCst)
            || self.runtime.scheduler.load(Ordering::Acquire).is_null()
        {
            self.give_up_turn(RunItem::from_bex_task(task));
            return;
        }

        let _slot_guard = WorkerSlotGuard::enter_pinned(ptr::from_ref(&**self));
        let mut worker = OSWorker::new(Arc::clone(&self.runtime));
        // Register `worker.stack_limit()` BEFORE running so `shutdown_background_workers`
        // can interrupt tight non-allocating loops; dropped BEFORE `worker` (reverse order).
        let limit_addr = ptr::from_ref(worker.stack_limit()) as usize;
        let _limit_guard = {
            let mut limits = self
                .backend
                .pinned_stack_limits
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            limits.push(limit_addr);
            if self.shutdown.load(Ordering::SeqCst) {
                worker.stack_limit().store(usize::MAX, Ordering::SeqCst);
            }
            PinnedStackLimitGuard {
                sched: self,
                addr: limit_addr,
            }
        };
        let prev_worker = ACTIVE_PINNED_WORKER.with(|c| c.replace(ptr::from_ref(&*worker)));
        let _active_worker_guard = ActivePinnedWorkerGuard(prev_worker);
        let _active_os_worker = ActiveOsWorkerGuard::enter(ptr::from_ref(&*worker));

        self.run_task_step(None, &mut worker, task);
        if !self.runtime.heap.user_drops.is_empty() {
            worker.in_native(|| self.runtime.heap.user_drops.run());
        }
    }

    fn run_native_future_step(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        nf_ptr: *mut NativeFutureTask,
    ) {
        let re_enqueue = self.run_in_native(Some(slot), worker, || {
            // SAFETY: `nf_ptr` was popped from a scheduler queue, transferring its queue ref.
            unsafe { NativeFutureTask::poll_on_scheduler_stack(nf_ptr) }
        });
        if let Some(item) = re_enqueue {
            // It woke itself: let everything queued here run first.
            self.enqueue_run_item_last(slot, item);
        }
    }

    /// See [`wake_waiting`].
    #[inline]
    pub(crate) fn try_claim_parked_task(task: *mut BexTask, expected_gen: u32) -> bool {
        // SAFETY: `task` is a non-moving slab entry valid for scheduler lifetime.
        !task.is_null() && wake_waiting(unsafe { &(*task).state_and_gen }, expected_gen)
    }

    pub(crate) fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if Self::try_claim_parked_task(task, expected_gen) {
            self.wake_run_item(RunItem::from_bex_task(task));
        }
    }

    pub(crate) fn wake_tasks(&self, tasks: impl IntoIterator<Item = (*mut BexTask, u32)>) {
        for (task, task_gen) in tasks {
            self.wake_task(task, task_gen);
        }
    }

    #[inline]
    pub(crate) fn wake_run_item(&self, item: RunItem) {
        #[cfg(not(stackless))]
        if let Some(task) = item.as_bex_task()
            && let Some(os_thread) = unsafe { (*task).os_thread.as_ref() }
            && let Some(weak) = self.backend.self_weak.get()
        {
            if unsafe { os_thread.enqueue_baml_task(weak.clone(), task) } {
                return;
            }
            // The owning `OsThread` has already stopped; cancel the task so awaiters
            // don't hang forever if the scheduler itself is still running.
            self.cancel_task(unsafe { (*task).handle() });
            if self.shutdown.load(Ordering::Acquire) {
                self.give_up_turn(item);
                return;
            }
        }
        if let Some(slot) = self.current_worker_slot() {
            self.enqueue_run_item(slot, item);
        } else {
            self.push_global(item);
        }
    }

    /// Lets the next task run if it was the turn of `item`, which never will.
    #[cfg(not(stackless))]
    fn give_up_turn(&self, item: RunItem) {
        if let Some(permit) = &self.task_permit
            && permit.is_kept_for(item)
        {
            drop(TaskTurnGuard(self, permit));
        }
    }

    /// Re-enqueues a yielding [`RunItem`] fairly at the back of its queue:
    /// pinned `OsThread` tasks go to the back of their FIFO mailbox, while normal
    /// pool tasks go to the global queue (bypassing the local LIFO slot so other
    /// tasks on the same worker get a turn).
    #[inline]
    fn yield_run_item(&self, item: RunItem) {
        #[cfg(not(stackless))]
        if let Some(task) = item.as_bex_task()
            && let Some(os_thread) = unsafe { (*task).os_thread.as_ref() }
            && let Some(weak) = self.backend.self_weak.get()
        {
            if unsafe { os_thread.enqueue_baml_task(weak.clone(), task) } {
                return;
            }
            self.cancel_task(unsafe { (*task).handle() });
            if self.shutdown.load(Ordering::Acquire) {
                return;
            }
        }
        self.push_global(item);
    }

    pub fn fire_cancel_token(&self, token: &Arc<CancelTokenInner>) -> bool {
        let mut direct_tasks = Vec::new();
        let transitioned = token.fire(&mut direct_tasks);
        let mut to_wake = Vec::new();
        for (task, task_gen) in direct_tasks {
            if !task.is_null() {
                // SAFETY: `task` is a non-moving slab entry.
                let node = unsafe { &raw mut (*task).cancel };
                // SAFETY: Valid `CancelNode` pointer.
                unsafe { CancelNode::cancel_subtree(node, task_gen, &mut to_wake) };
            }
        }
        self.wake_tasks(to_wake);
        transitioned
    }

    /// Whether something other than a parked task's waker is due to run: an armed
    /// timer, a queued item, a native future, a `Drop` or a finalizer.
    pub(crate) fn has_pending_work(&self) -> bool {
        self.next_deadline() != u64::MAX
            || self.has_queued_items()
            || self.wake_gate.has_live_native_futures()
            || !self.runtime.heap.user_drops.is_empty()
            || !self.runtime.heap.finalizer_queue().is_empty()
    }

    /// The next time at which a timer or the finalizer drain is due (`u64::MAX`: never).
    #[inline]
    fn next_deadline(&self) -> u64 {
        self.timers
            .next_deadline()
            .min(self.finalizers.drain_deadline_ns.load(Ordering::Acquire))
    }

    /// Fires all timers that are due.
    pub fn poll_expired_timers(&self) {
        self.fire_timers(None, self.timers.next_deadline());
    }

    /// Fires the due timers of `worker`, or of all workers, whose earliest is `deadline_ns`.
    fn fire_timers(&self, worker: Option<usize>, deadline_ns: u64) {
        if deadline_ns == u64::MAX {
            return;
        }
        let now = monotonic_now_ns();
        if deadline_ns > now {
            return;
        }
        for target in self.timers.take_expired(worker, now) {
            match target {
                TimerTarget::BexTask { task, task_gen } => self.wake_task(task, task_gen),
                TimerTarget::NativeCallback { cb, ctx } => {
                    // SAFETY: Callback registered via `arm_native_timer_cancellable`.
                    unsafe { cb(ctx) };
                }
            }
        }
    }

    fn arm_timer(&self, slot: Option<usize>, deadline_ns: u64, target: TimerTarget) -> TimerHandle {
        let (handle, is_earliest) = self.timers.arm(slot.unwrap_or(0), deadline_ns, target);
        if is_earliest {
            self.on_earlier_timer_armed();
        }
        handle
    }

    /// Cancels the task referenced by `task_ref` (generation-checked) and wakes
    /// every task in its subtree. Returns `true` if the task was still live.
    ///
    /// # Safety
    /// `task_ref` must have been produced by `self` (its raw pointer must point
    /// into `self.tasks` slab memory that remains alive for this call).
    pub unsafe fn cancel_task_ref(&self, task_ref: BexTaskRef) -> bool {
        if task_ref.ptr.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees `task_ref.ptr` belongs to `self`'s live non-moving
        // slab; `task_ref.generation` validates the current slot occupant.
        let node = unsafe { &raw mut (*task_ref.ptr).cancel };
        let mut wakes = Vec::new();
        let cancelled =
            unsafe { CancelNode::cancel_subtree(node, task_ref.generation, &mut wakes) };
        self.wake_tasks(wakes);
        cancelled
    }

    /// Attaches an external `CancelTokenInner` to `task_ref` (generation-checked).
    /// Returns `true` if the task was still live (if the token was already fired,
    /// cancels the task immediately).
    ///
    /// # Safety
    /// `task_ref` must have been produced by `self` (its raw pointer must point
    /// into `self.tasks` slab memory that remains alive for this call).
    pub unsafe fn attach_cancel_token_to_task_ref(
        &self,
        task_ref: BexTaskRef,
        token: &Arc<CancelTokenInner>,
    ) -> bool {
        if task_ref.ptr.is_null() {
            return false;
        }
        // SAFETY: Caller guarantees `task_ref.ptr` belongs to `self`'s live non-moving
        // slab; `task_ref.generation` validates the current slot occupant.
        let node = unsafe { &raw mut (*task_ref.ptr).cancel };
        let mut wakes = Vec::new();
        let live =
            unsafe { CancelNode::attach_ext_token(node, task_ref.generation, token, &mut wakes) };
        self.wake_tasks(wakes);
        live
    }

    /// Drops any unfinished [`RootCall`] boxes still stored in task slots after
    /// all workers have stopped (e.g. during embedder shutdown).
    ///
    /// # Safety
    /// No scheduler worker may be executing tasks concurrently.
    pub unsafe fn drop_pending_root_calls(&self) {
        unsafe { self.tasks.drop_pending_root_calls() };
    }

    #[allow(
        clippy::inline_always,
        reason = "measured: every task step pays for the call"
    )]
    #[inline(always)]
    fn run_task_step(
        self: &Arc<Self>,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) {
        let _turn = match &self.task_permit {
            Some(permit) if !permit.take(RunItem::from_bex_task(task)) => return,
            permit => permit.as_ref().map(|permit| TaskTurnGuard(self, permit)),
        };
        let ws = slot.map(|s| &self.workers[s]);
        let turn = backend::TaskTurn::begin(worker, ws);
        loop {
            // SAFETY: Exclusive runnable ownership of `task`.
            let t = unsafe { &mut *task };

            if !matches!(t.active_wait, ActiveWait::None) {
                match self.resume_wait(slot, worker, task) {
                    StepNext::ContinueSameTask => {}
                    StepNext::YieldToScheduler => return,
                }
            }

            if !t.has_started {
                match self.start_task(slot, worker, task) {
                    StepNext::ContinueSameTask => continue,
                    StepNext::YieldToScheduler => return,
                }
            }

            if self.has_telemetry_hooks.load(Ordering::Acquire) {
                let hook = self.telemetry_hooks.lock().unwrap().on_task_resume;
                if let Some(f) = hook {
                    f(task);
                }
            }

            t.set_state(TASK_RUNNING, Ordering::Release);
            t.has_switch_frame = false;
            t.switch_frame_has_result_value = false;
            t.gc_nursery_dirty.store(2, Ordering::Relaxed);
            *worker.ext.current_task = task.cast::<c_void>();
            t.current_worker = ptr::from_mut(worker).cast::<c_void>();
            *worker.header.anchor_head = t.saved_anchor_head;
            t.load_exception_state(&mut worker.ext);
            if let Some(ws) = ws {
                turn.mark_run_start(self, ws);
            }
            worker.set_task_stack_limit(t.stack_limit);

            // Enter compiled BAML code via the active execution backend.
            // SAFETY: `task` is prepared and installed on `worker`.
            unsafe {
                self.execute_task_frames(worker, task);
            }
            // Compiled code and parking entry points may update `task` through
            // `worker.current_task`; reborrow freshly after execution returns.
            // SAFETY: `task` is non-moving and still exclusively ours.
            let t = unsafe { &mut *task };

            if let Some(ws) = ws {
                Self::end_run(ws);
            }

            let op = t.park_op;
            t.park_op = PARK_OP_NONE;
            t.saved_anchor_head = worker.header.anchor_head.get();
            *worker.header.anchor_head = ptr::null_mut();
            t.save_exception_state(&mut worker.ext);
            *worker.ext.current_task = ptr::null_mut();
            t.current_worker = ptr::null_mut();
            worker.set_task_stack_limit(ptr::null_mut());
            t.gc_nursery_dirty.store(2, Ordering::Relaxed);
            if op != PARK_OP_COMPLETE {
                t.has_switch_frame = true;
            }

            match self.handle_park_op(slot, worker, task, op) {
                StepNext::ContinueSameTask => {
                    if turn.should_yield_continuation(self, worker) {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        self.yield_run_item(RunItem::from_bex_task(task));
                        return;
                    }
                    continue;
                }
                StepNext::YieldToScheduler => return,
            }
        }
    }

    /// Prepares `task` for its first run: it gets its entry point and its stack. A
    /// task that cannot run ends here instead. Out of line, because it is rare next
    /// to resuming a task and slows that down inside [`Self::run_task_step`].
    #[inline(never)]
    fn start_task(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        /// How long the finalizer task waits for memory before it tries again.
        const FINALIZER_RETRY_NS: u64 = 10_000_000;

        // SAFETY: Exclusive ownership of `task`, which does not move.
        let t = unsafe { &mut *task };
        if t.is_cancelled() {
            self.cancel_unstarted_task(slot, worker, task);
            return StepNext::YieldToScheduler;
        }
        if !self.prepare_spawned_task_boot(slot, worker, task) {
            return StepNext::YieldToScheduler;
        }
        let stack = if t.is_root {
            self.stacks.allocate_main_stack()
        } else {
            self.try_acquire_stack_fast(slot)
        };
        match stack {
            Ok(stack) => {
                backend::init_task_stack(t, stack);
                t.has_started = true;
            }
            // Finalizers stay queued, and tasks may be waiting for them.
            Err(_) if t.is_finalizer => {
                t.active_wait = ActiveWait::Sleep {
                    deadline_ns: monotonic_now_ns().saturating_add(FINALIZER_RETRY_NS),
                    timer: None,
                };
            }
            Err(err) => {
                let message = format!("failed to allocate task stack: {err}");
                let (exc, ctx) =
                    worker.build_panic_with_cause(RtPanic::UserPanic(&message), Value::NULL);
                t.thrown_value = exc;
                t.thrown_context = ctx;
                t.has_exception = 1;
                self.handle_complete(slot, worker, task);
                return StepNext::YieldToScheduler;
            }
        }
        StepNext::ContinueSameTask
    }

    /// Resolves `boot_fn` / `boot_args_ptr` / `boot_arg_count` from `task.entry` right before
    /// first execution (after any GCs that happened while waiting on semaphores).
    fn prepare_spawned_task_boot(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        if t.boot_fn != 0 || t.is_finalizer {
            return true;
        }
        if let Some(mut call) = t.root_call.take() {
            // The collector visits both, so what `prepare` puts there survives the
            // allocations it makes.
            let mut boot = BootSlots {
                args: &mut t.boot_args,
                type_args: &mut t.boot_type_args,
            };
            let Some(trampoline) = call.prepare(worker, &mut boot) else {
                call.complete(worker, RootCallEnd::NotStarted);
                self.finish_and_free_spawned_task(slot, task);
                return false;
            };
            t.root_call = Some(call);
            t.set_boot(trampoline as usize);
            return true;
        }
        let entry = t.entry;
        match unsafe { value_layout(entry) } {
            Some(ObjectLayout::Closure) => {
                // SAFETY: Verified `ObjectLayout::Closure`.
                let clo = unsafe { entry.as_object().cast::<ClosureObject>().as_ref() };
                t.boot_fn = clo.entry().as_ptr().as_ptr() as usize;
                t.boot_args_ptr = (&raw const t.entry) as usize;
                t.boot_arg_count = 1;
                true
            }
            Some(ObjectLayout::BoundMethod) => {
                // SAFETY: Verified `ObjectLayout::BoundMethod`.
                let bm = unsafe { entry.as_object().cast::<BoundMethodObject>().as_ref() };
                t.boot_fn = bm.entry().as_ptr().as_ptr() as usize;
                t.boot_receiver = *bm.receiver();
                t.boot_args_ptr = (&raw const t.boot_receiver) as usize;
                t.boot_arg_count = 1;
                true
            }
            Some(ObjectLayout::RawFunction) => {
                let rf = value_as_raw_ptr(entry).cast::<RawFunctionObject>();
                // SAFETY: Verified `ObjectLayout::RawFunction`.
                t.boot_fn = unsafe { (*rf).entry.as_ptr().as_ptr() as usize };
                t.boot_args_ptr = 0;
                t.boot_arg_count = 0;
                true
            }
            Some(ObjectLayout::RealizedFunction) => {
                // SAFETY: Verified `ObjectLayout::RealizedFunction`.
                let rf = unsafe { entry.as_object().cast::<RealizedFunctionObject>().as_ref() };
                t.boot_fn = rf.entry().as_ptr().as_ptr() as usize;
                t.boot_args_ptr = 0;
                t.boot_arg_count = 0;
                true
            }
            other => {
                let (exc, ctx) = worker.build_panic_with_cause(
                    RtPanic::UserPanic(&format!("spawn body is not callable ({other:?})")),
                    Value::NULL,
                );
                self.settle_and_free_spawned_task(slot, worker, task, FUTURE_ERROR, exc, ctx);
                false
            }
        }
    }

    fn cancel_unstarted_task(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) {
        let t = unsafe { &mut *task };
        if let Some(call) = t.root_call.take() {
            call.complete(worker, RootCallEnd::CancelledBeforeStart);
            self.finish_and_free_spawned_task(slot, task);
            return;
        }
        // Null payload/context defers exception allocation to `deliver_settled_future`
        // so each awaiting task gets a fresh `Cancelled`.
        self.settle_and_free_spawned_task(
            slot,
            worker,
            task,
            FUTURE_CANCELLED,
            Value::NULL,
            Value::NULL,
        );
    }

    /// Releases what a finished task still holds and wakes the tasks that can now
    /// go on. Its children move to its parent in the cancellation tree.
    fn release_task_resources(&self, slot: Option<usize>, task: *mut BexTask) {
        // SAFETY: Exclusive completion ownership of `task`.
        let t = unsafe { &mut *task };
        t.set_state(TASK_DEAD, Ordering::SeqCst);
        let mut cancelled = Vec::new();
        // SAFETY: slab tasks never move.
        unsafe { CancelNode::finish(&raw mut (*task).cancel, &mut cancelled) };
        self.wake_tasks(cancelled);
        if let Some(ticket) = t.admission.take() {
            self.wake_tasks(self.admissions.release(&ticket));
        }
        self.release_atomic_keys(t);
        if let Some(stack) = t.stack.take() {
            self.release_stack_fast(slot, stack);
        }
    }

    /// Releases the `baml.sync.atomic` keys an aborted body left behind. Tasks
    /// that hold none skip the lock.
    fn release_atomic_keys(&self, t: &mut BexTask) {
        if std::mem::take(&mut t.atomic_lock_depth) > 0 {
            let task_gen = t.generation(Ordering::Acquire);
            self.wake_tasks(self.admissions.release_keys_of(t, task_gen));
        }
    }

    fn finish_and_free_spawned_task(&self, slot: Option<usize>, task: *mut BexTask) {
        self.release_task_resources(slot, task);
        self.free_spawned_task(slot, task);
    }

    /// Completes a spawned task that settles a future. Its semaphores, locks and
    /// stack are released first, so whoever sees the settled future also sees
    /// them free. The slot is freed last: until then it roots the future and the
    /// result.
    fn settle_and_free_spawned_task(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        status: u64,
        value: Value,
        context: Value,
    ) {
        self.release_task_resources(slot, task);
        // SAFETY: `task` is non-moving and exclusively ours until freed below.
        if let Some(fut) = value_as_future(unsafe { (*task).future }) {
            // SAFETY: Valid `FutureObject`.
            unsafe { self.settle_and_wake(fut, status, value, context) };
            if status == FUTURE_ERROR {
                self.report_task_failure(worker, task, value);
            }
        }
        self.free_spawned_task(slot, task);
    }

    fn free_spawned_task(&self, slot: Option<usize>, task: *mut BexTask) {
        // SAFETY: `task` is `TASK_DEAD`, stack released, cancel node finished.
        let on_done = unsafe {
            let on_done = (*task).on_done.take();
            self.free_task_fast(slot, task);
            on_done
        };
        if let Some(cb) = on_done {
            cb();
        }
    }

    fn handle_complete(&self, slot: Option<usize>, worker: &mut OSWorker, task: *mut BexTask) {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        if let Some(call) = t.root_call.take() {
            let end = if t.has_exception != 0 {
                let exc = t.thrown_value;
                let context = t.thrown_context;
                let cancelled = self.is_cancelled_exception(exc);
                RootCallEnd::Threw {
                    value: exc,
                    context,
                    cancelled,
                }
            } else {
                RootCallEnd::Returned(t.boot_out)
            };
            call.complete(worker, end);
            self.finish_and_free_spawned_task(slot, task);
            return;
        }

        let (status, value, context) = if t.has_exception == 0 {
            (FUTURE_READY, t.boot_out, Value::NULL)
        } else if self.is_cancelled_exception(t.thrown_value) {
            (FUTURE_CANCELLED, t.thrown_value, t.thrown_context)
        } else {
            (FUTURE_ERROR, t.thrown_value, t.thrown_context)
        };
        self.settle_and_free_spawned_task(slot, worker, task, status, value, context);
    }

    pub unsafe fn cancel_future(&self, future: *mut FutureObject) -> bool {
        if future.is_null() || unsafe { future_status(future) } != FUTURE_PENDING {
            return false;
        }
        self.cancel_task(unsafe { (*future).task.load(Ordering::Acquire) })
    }

    pub fn cancel_task(&self, handle: u64) -> bool {
        if handle == 0 {
            return false;
        }
        let (slab_index, expected_gen) = unpack_task_handle(handle);
        let task = self.tasks.get_by_index(slab_index);
        if task.is_null() {
            return false;
        }
        let mut to_wake = Vec::new();
        // SAFETY: `task` is a non-moving slab entry; `cancel_subtree` checks `expected_gen`
        // and `DEAD` under `task.cancel.lock`.
        let transitioned = unsafe {
            CancelNode::cancel_subtree(&raw mut (*task).cancel, expected_gen, &mut to_wake)
        };
        self.wake_tasks(to_wake);
        transitioned
    }
}

impl Drop for BexScheduler {
    fn drop(&mut self) {
        self.wake_gate.close();

        self.drain_backend_queues_on_drop();
        for slot in 0..self.workers.len() {
            self.flush_worker_local_caches(slot);
        }

        // Cancel & drop any remaining idle/self-waking `NativeFutureTask`s so their
        // embedded `Waker` clones cannot form permanent reference cycles across shutdown.
        for task in self.wake_gate.close_and_drain_native_futures() {
            task.cancel_on_shutdown();
        }

        let self_ptr = ptr::from_ref(self).cast::<c_void>().cast_mut();
        self.runtime
            .safepoint
            .clear_on_finalizers_enqueued(self_ptr.cast_const());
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
            self.runtime
                .safepoint
                .remove_extra_stack_map_root_visitor(visit_scheduler_roots, self_ptr.cast_const());
        }

        // Tear down any BEP-092 `active_async_op` chains still parked on live slab
        // tasks (e.g. when a stackless embedder drops the scheduler while idle with
        // an in-flight Rust future) so their boxed futures run their destructors.
        let native_ops = GLOBAL_NATIVE_ASYNC_OPS.load(Ordering::Acquire);
        if !native_ops.is_null() {
            // SAFETY: `wake_gate` is closed, all workers have stopped, and the GC
            // root visitor has been removed.
            unsafe {
                self.tasks.drain_active_async_ops((*native_ops).drop_op);
            }
        }
    }
}
