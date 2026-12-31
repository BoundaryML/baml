//! The driver loop and root tasks of the stackless execution model.
//!
//! The driver runs on the host's call stack. It pops ready items from the
//! single run queue and runs each task until the task suspends or completes,
//! then returns to the host when nothing is ready, with the next timer
//! deadline. It never blocks: the host calls it again when a timer is due or
//! an I/O completion arrives. See `WASM_BACKEND.md`, "Runtime port >
//! Scheduler".
//!
//! Running a task (`stackless_run_frames`):
//!
//! 1. First run: set `worker.top_fp` to the stack base and call the task's
//!    boot function (a `TrampolineFn`). If it returns without suspending, the
//!    task completed with the value in its boot out-slot.
//! 2. Resume: the task's saved stack pointer is its top frame. Load
//!    `worker.resume_value` with the delivered result, look up the frame's
//!    site, and call the site's resume thunk with `fp | 1`.
//! 3. After every call: if the suspending byte is set, clear it; the entry
//!    point that suspended has already recorded the park operation and the
//!    stack pointer. Otherwise the frame finished with its boxed result in
//!    `worker.resume_value` (and possibly an exception pending): pop it by its
//!    site's frame size and resume the next frame the same way. When no frames
//!    remain, the task completed with `worker.resume_value`.
//!
//! Each call in 1 and 2 starts with an empty host call stack and may push
//! `ENGINE_STACK_BUDGET` bytes of frames. A function that needs more suspends
//! with `PARK_OP_STACK`, and step 2 continues with it at once. The depth of
//! recursion is thus limited by the task's own stack only, which grows here.

use std::{
    collections::{HashMap, VecDeque},
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicU32},
    },
};

use bex2_abi::{
    OSWorker, ProgramInitFn, RtPanic, TrampolineFn, WorkerRuntimeHeader, value_to_parts,
};
use bex2_heap::{FRAME_SITE_OFFSET, RootVisitor, RunningStack, lookup_site, set_running_stack_fn};
use bex2_heap_types::Value;

use super::{
    ActiveOsWorkerGuard, BexScheduler, EXTERNAL_PUMPS, ExternalPumpFn, HAS_EXTERNAL_PUMPS,
    Ordering, WorkerSlot, WorkerSlotGuard,
};
pub(super) use crate::task_stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    stackless::{
        ActiveWorkerGuard, ENGINE_STACK_BUDGET, call_resume_thunk, fuel_refill, max_tick_polls,
        max_turn_polls, safepoint_or_overflow, time_slice_ns,
    },
    task::{
        BexTask, NativeFutureTask, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_STACK,
        RunItem, TASK_DEAD, TASK_RUNNABLE,
    },
    task_stack::max_stack_usable_bytes,
};

/// Monotonic nanoseconds from the clock registered with
/// [`bex2_heap::set_monotonic_clock`] (the host clock on wasm).
#[inline]
pub fn monotonic_now_ns() -> u64 {
    bex2_heap::monotonic_ns()
}

/// Cooperative pump callback status returned by [`ExternalPumpFn`]:
/// - `0`: no work ran and no runnable work remains (`Idle`).
/// - `1`: work ran and may have woken BEX tasks/timers/I/O, with none left runnable (`Progressed`).
/// - `>= 2`: runnable work still remains in the external runtime (`MoreWork`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ExternalPumpStatus {
    Idle = 0,
    Progressed = 1,
    MoreWork = 2,
}

/// Invokes all registered external runtime pumps once. Returns the highest
/// [`ExternalPumpStatus`] reported across all pumps. Zero-allocation fast path
/// when 0–4 pumps are registered.
pub(crate) fn pump_external_runtimes() -> ExternalPumpStatus {
    if !HAS_EXTERNAL_PUMPS.load(Ordering::Acquire) {
        return ExternalPumpStatus::Idle;
    }
    let mut inline: [Option<ExternalPumpFn>; 4] = [None; 4];
    let mut inline_len = 0usize;
    let overflow: Option<Vec<ExternalPumpFn>> = {
        let list = EXTERNAL_PUMPS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if list.len() <= inline.len() {
            for (slot, &p) in inline.iter_mut().zip(list.iter()) {
                *slot = Some(p);
            }
            inline_len = list.len();
            None
        } else {
            Some(list.clone())
        }
    };
    let mut status = ExternalPumpStatus::Idle;
    let fold = |cur: ExternalPumpStatus, rc: u8| match rc {
        0 => cur,
        1 => cur.max(ExternalPumpStatus::Progressed),
        _ => ExternalPumpStatus::MoreWork,
    };
    if let Some(extra) = overflow {
        for pump in extra {
            // SAFETY: Registered external pump function pointer is `'static`.
            status = fold(status, unsafe { pump() });
        }
    } else {
        for pump in inline[..inline_len].iter().flatten() {
            // SAFETY: Registered external pump function pointer is `'static`.
            status = fold(status, unsafe { pump() });
        }
    }
    status
}

#[inline]
pub(super) const fn default_worker_count() -> usize {
    1
}

#[inline]
pub(super) const fn normalize_worker_count(_max_workers: usize) -> usize {
    1
}

#[inline]
pub(super) const fn detect_migrate_stress() -> bool {
    false
}

#[inline]
pub(super) fn init_task_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(stack);
}

#[inline]
pub(super) fn init_finalizer_stack(task: &mut BexTask, stack: BexTaskStack) {
    task.init_stack(stack);
}

#[inline]
pub(super) fn unpack_net_wait_extra(extra: usize) -> (u32, bool) {
    crate::stackless::unpack_net_wait_extra(extra)
}

/// Zero-sized per-worker local-cache extension (stackless uses one worker and no work-stealing RNG).
pub(super) struct LocalCacheExtra;

impl LocalCacheExtra {
    #[inline]
    pub(super) const fn new(_slot: usize) -> Self {
        Self
    }
}

/// Per-worker stackless preemption counters (fuel-poll fallback for hosts
/// whose monotonic clock stays frozen during synchronous CPU work, such as
/// Cloudflare Workers).
pub(super) struct WorkerSlotExtra {
    /// Number of `safepoint_poll` calls during the current task turn.
    pub(super) turn_polls: AtomicU32,
    /// Number of `safepoint_poll` calls during the current host driver tick.
    pub(super) tick_polls: AtomicU32,
    /// Whether the active host driver tick has a finite non-zero budget.
    pub(super) tick_budget_bounded: AtomicBool,
}

impl WorkerSlotExtra {
    #[inline]
    pub(super) const fn new() -> Self {
        Self {
            turn_polls: AtomicU32::new(0),
            tick_polls: AtomicU32::new(0),
            tick_budget_bounded: AtomicBool::new(false),
        }
    }
}

struct TickPollGuard<'a>(&'a WorkerSlotExtra);

impl<'a> TickPollGuard<'a> {
    #[inline]
    fn enter(extra: &'a WorkerSlotExtra, bounded: bool) -> Self {
        extra.tick_polls.store(0, Ordering::Relaxed);
        extra.tick_budget_bounded.store(bounded, Ordering::Relaxed);
        Self(extra)
    }
}

impl Drop for TickPollGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.tick_budget_bounded.store(false, Ordering::Relaxed);
    }
}

/// Stackless scheduler backend state: single FIFO run queue and rooted embedder tasks.
pub(super) struct SchedulerBackend {
    pub(super) run_queue: Mutex<VecDeque<RunItem>>,
    pub(super) roots: Mutex<RootTable>,
}

impl SchedulerBackend {
    pub(super) fn new(_max_workers: usize) -> Self {
        Self {
            run_queue: Mutex::new(VecDeque::new()),
            roots: Mutex::new(RootTable::default()),
        }
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn bind_self(&self, _sched: &Arc<BexScheduler>) {}
}

/// Per-turn preemption budget for stackless execution.
///
/// Measures the entire turn (including immediate `ContinueSameTask`
/// continuations) against the configured fuel and time slice.
pub(super) struct TaskTurn {
    start_ns: u64,
}

impl TaskTurn {
    #[inline]
    pub(super) fn begin(worker: &mut OSWorker, ws: Option<&WorkerSlot>) -> Self {
        let start_ns = monotonic_now_ns();
        worker.set_fuel(fuel_refill());
        if let Some(ws) = ws {
            ws.extra.turn_polls.store(0, Ordering::Relaxed);
        }
        Self { start_ns }
    }

    #[inline]
    pub(super) fn mark_run_start(&self, _sched: &BexScheduler, ws: &WorkerSlot) {
        ws.run_start_ns.store(self.start_ns, Ordering::Release);
    }

    #[inline]
    pub(super) fn should_yield_continuation(
        &self,
        _sched: &BexScheduler,
        worker: &mut OSWorker,
    ) -> bool {
        // Preserve preemption budget across immediate continuations (e.g. tight
        // `sleep(0ns)` loops): charge fuel and yield back to the driver once fuel
        // or the turn time slice is exhausted.
        let remaining = worker.fuel().saturating_sub(1);
        worker.set_fuel(remaining);
        remaining <= 0 || monotonic_now_ns().saturating_sub(self.start_ns) >= time_slice_ns()
    }
}

/// Result of one [`BexScheduler::run_until_idle`] call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverStatus {
    /// No task is ready. Call the driver again at `next_deadline_ns` (monotonic
    /// clock), or earlier when the host delivers a wake-up; `None` means no
    /// timer is armed.
    Idle {
        /// Earliest armed timer deadline.
        next_deadline_ns: Option<u64>,
    },
    /// The host time budget ran out while tasks were still ready. Call the
    /// driver again after giving the host event loop a turn.
    Yielded,
}

/// Identifies a root task started with [`BexScheduler::spawn_root_task`] or
/// [`BexScheduler::spawn_program_init`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RootTaskId(pub u64);

/// The outcome of a root task.
#[derive(Debug, Clone, Copy)]
pub enum RootTaskOutcome {
    /// The task has not finished.
    Pending,
    /// The task returned `Value`.
    Returned(Value),
    /// The task finished with an uncaught exception.
    Threw {
        /// The thrown value.
        value: Value,
        /// Its `baml.errors.Context`.
        context: Value,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Function,
    ProgramInit,
}

struct RootEntry {
    kind: RootKind,
    task: *mut BexTask,
    task_gen: u32,
    /// Arguments and type arguments of the boot call; the task's boot pointers
    /// point into these boxes, and the collector updates them in place.
    args: Box<[Value]>,
    type_args: Box<[Value]>,
    outcome: RootTaskOutcome,
    /// Called once when the task finishes, after `outcome` is recorded.
    on_done: Option<Box<dyn FnOnce() + Send>>,
    /// True once [`BexScheduler::cancel_root_task`] has abandoned this root.
    cancelled: bool,
}

/// Root tasks started by the embedder, with their arguments and outcomes. All
/// values in it are GC roots.
#[derive(Default)]
pub(super) struct RootTable {
    next_id: u64,
    entries: HashMap<u64, RootEntry>,
    /// Reverse index `task_ptr as usize -> root_id` for O(1) completion lookup.
    task_to_root: HashMap<usize, u64>,
    /// Values the embedder keeps alive between driver runs (see
    /// [`BexScheduler::pin_values`]).
    pins: HashMap<u64, Vec<Value>>,
}

// SAFETY: the table is only touched by the single stackless worker.
unsafe impl Send for RootTable {}

impl RootTable {
    unsafe fn visit(&mut self, visitor: &mut dyn RootVisitor) {
        for values in self.pins.values_mut() {
            for v in values {
                // SAFETY: rooted values owned by the table.
                unsafe { visitor.visit_value(v, false) };
            }
        }
        for e in self.entries.values_mut() {
            for v in e.args.iter_mut().chain(e.type_args.iter_mut()) {
                // SAFETY: rooted values owned by the table.
                unsafe { visitor.visit_value(v, false) };
            }
            match &mut e.outcome {
                RootTaskOutcome::Pending => {}
                RootTaskOutcome::Returned(v) => unsafe { visitor.visit_value(v, false) },
                RootTaskOutcome::Threw { value, context } => unsafe {
                    visitor.visit_value(value, false);
                    visitor.visit_value(context, false);
                },
            }
        }
    }
}

/// The collector's view of the running task's frames: from `worker.top_fp` to
/// the running task's stack base. Suspended tasks are scanned from their saved
/// stack pointers by the scheduler's root visitor instead.
unsafe fn running_stack(ext_ptr: *mut c_void) -> RunningStack {
    // SAFETY: the collector passes the worker's extension header.
    let ext = unsafe { &*ext_ptr.cast::<WorkerRuntimeHeader>() };
    let task = ext.current_task.get().cast::<BexTask>();
    let top_fp = ext.top_fp.get();
    if task.is_null() || top_fp == 0 {
        return RunningStack::default();
    }
    // SAFETY: the running task is a live slab entry.
    let stack_base = unsafe { (*task).boot_fp };
    if top_fp > stack_base {
        return RunningStack::default();
    }
    RunningStack { top_fp, stack_base }
}

/// Free bytes below which a task's stack is replaced by a larger one, or 0 once
/// it has its final size. Functions that recursion cannot go through do not
/// suspend, so this much must be left for them.
fn growth_reserve(t: &BexTask) -> usize {
    let size = t.stack.as_ref().map_or(0, BexTaskStack::usable_size);
    if size < max_stack_usable_bytes(t.is_root) {
        ENGINE_STACK_BUDGET.min(size / 2)
    } else {
        0
    }
}

/// Sets the worker's stack limits for a call into compiled code whose frames
/// start below `fp`.
///
/// # Safety
/// `task` is running on the worker, and no reference to either is live.
unsafe fn set_stack_limits(wp: *mut OSWorker, task: *mut BexTask, fp: usize) {
    // SAFETY: forwarded from the caller.
    let (worker, t) = unsafe { (&mut *wp, &*task) };
    let floor = t.stack_limit.addr();
    let limit = fp
        .saturating_sub(ENGINE_STACK_BUDGET)
        .max(floor + growth_reserve(t));
    *worker.ext.stack_floor = floor;
    worker.set_task_stack_limit(limit as *mut u8);
}

static REGISTER_RUNNING_STACK: Once = Once::new();

/// `TrampolineFn` adapter that runs a `ProgramInitFn` passed in place of the
/// argument pointer. It does nothing after the init function returns, so it is
/// correct whether or not the init function suspended.
unsafe extern "C" fn program_init_trampoline(
    worker: *mut c_void,
    init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: `spawn_program_init` passes a `ProgramInitFn` here.
    let init_fn: ProgramInitFn = unsafe { std::mem::transmute(init_fn_as_args) };
    // SAFETY: `worker` is the running worker.
    unsafe { init_fn(worker) };
}

impl BexScheduler {
    // ========================================================================
    // Backend hooks shared with `scheduler.rs`
    // ========================================================================

    pub(super) unsafe fn visit_backend_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        // SAFETY: called during STW GC.
        unsafe { self.visit_root_table(visitor) };
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn on_earlier_timer_armed(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn on_io_poller_registered(&self) {}

    pub(super) fn ensure_root_stack(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        // SAFETY: `task` is exclusively owned by this turn.
        let t = unsafe { &mut *task };
        // Stackless root tasks also get their stack on first run, so
        // roots that have not started hold no stack.
        if t.is_root && t.stack.is_none() {
            match self.try_acquire_stack_fast(slot) {
                Ok(stack) => t.init_stack(stack),
                Err(err) => {
                    let (exc, ctx) = worker.build_panic_with_cause(
                        RtPanic::UserPanic(&format!("failed to allocate task stack: {err}")),
                        Value::NULL,
                    );
                    // SAFETY: `task` is non-moving.
                    let t = unsafe { &mut *task };
                    t.thrown_value = exc;
                    t.thrown_context = ctx;
                    t.has_exception = 1;
                    self.complete_stackless_root(slot.unwrap_or(0), task);
                    return false;
                }
            }
        }
        true
    }

    #[inline]
    pub(super) fn is_root_abandoned(&self, task: *mut BexTask) -> bool {
        // SAFETY: `task` is exclusively owned by the scheduler step.
        let is_root = unsafe { (*task).is_root };
        is_root && self.is_root_cancelled(task)
    }

    #[inline]
    pub(super) unsafe fn execute_task_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        // SAFETY: `task` is running on `worker`, with its state installed in `worker`.
        unsafe {
            self.stackless_run_frames(worker, task);
        }
    }

    #[inline]
    pub(super) fn complete_root_task(&self, slot: Option<usize>, task: *mut BexTask) {
        self.complete_stackless_root(slot.unwrap_or(0), task);
    }

    pub(super) fn drain_backend_queues_on_drop(&self) {
        for item in std::mem::take(
            &mut *self
                .backend
                .run_queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        ) {
            if let Some(nf) = item.as_native_future() {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
    }

    // ========================================================================
    // Run queue (replaces the native deques, global queue, and parkers)
    // ========================================================================

    /// Enqueues a runnable item on the single run queue.
    #[inline]
    pub fn enqueue_run_item(&self, _slot: usize, item: RunItem) {
        self.push_global(item);
    }

    /// Enqueues a runnable item on the single run queue.
    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.backend
            .run_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_back(item);
    }

    fn push_front_run_item(&self, item: RunItem) {
        self.backend
            .run_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push_front(item);
    }

    fn pop_run_item(&self) -> Option<RunItem> {
        self.backend
            .run_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .pop_front()
    }

    pub fn has_queued_items(&self) -> bool {
        !self
            .backend
            .run_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    /// Nothing to wake: the host calls the driver.
    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "same signature as the native scheduler's"
    )]
    pub(super) fn wake_all_workers(&self) {}

    /// There are no worker threads or monitor in the stackless model.
    #[inline]
    pub fn ensure_workers_started(&self) {}

    /// Returns `true` if the task running on `slot` should let other work run:
    /// its turn has lasted a time slice, its fuel-poll cap ran out (protecting
    /// hosts with frozen clocks like Cloudflare Workers), or a yield was requested.
    pub(super) fn should_yield(&self, slot: usize) -> bool {
        let ws = &self.workers[slot];
        let turn = ws
            .extra
            .turn_polls
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        let tick = ws
            .extra
            .tick_polls
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        if ws.preempt_requested.load(Ordering::Acquire) {
            return true;
        }
        let slice = time_slice_ns();
        let turn_cap = max_turn_polls();
        if slice != u64::MAX && turn_cap > 0 && turn >= turn_cap {
            return true;
        }
        let tick_cap = max_tick_polls();
        if ws.extra.tick_budget_bounded.load(Ordering::Relaxed) && tick_cap > 0 && tick >= tick_cap
        {
            return true;
        }
        // Only called while a task runs, so `run_start_ns` holds its start
        // time; 0 is a valid clock reading, not "not running".
        let start = ws.run_start_ns.load(Ordering::Acquire);
        monotonic_now_ns().saturating_sub(start) >= slice
    }

    // ========================================================================
    // Driver
    // ========================================================================

    /// Runs ready tasks until none is ready, then returns the next timer
    /// deadline. With `budget_ns`, returns [`DriverStatus::Yielded`] once that
    /// much time has passed and tasks are still ready; a single task turn is
    /// bounded by the time slice (see `StacklessConfig`).
    ///
    /// Each pass first fires expired timers and drains completions from the
    /// registered I/O poller (`IoPollerOps::poll_nonblocking`), which is how
    /// host wake-ups reach tasks.
    pub fn run_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        self.run_until_idle_or_stop(worker, budget_ns, &|| false)
    }

    /// Runs ready tasks until idle, the time budget expires, or `stop()`
    /// returns `true` (checked before every dequeued item and immediately
    /// after each item completes so synchronous host callbacks that request
    /// close stop the tick immediately).
    pub fn run_until_idle_or_stop(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
        stop: &dyn Fn() -> bool,
    ) -> DriverStatus {
        const BUDGET_CHECK_STRIDE: u32 = 16;

        REGISTER_RUNNING_STACK.call_once(|| set_running_stack_fn(running_stack));
        let _active = ActiveWorkerGuard::enter(ptr::from_mut(worker));
        let _active_os_worker = ActiveOsWorkerGuard::enter(ptr::from_ref(worker));
        let _slot = WorkerSlotGuard::enter(ptr::from_ref(&**self), 0);
        let _tick_polls = TickPollGuard::enter(
            &self.workers[0].extra,
            matches!(budget_ns, Some(b) if b > 0),
        );
        let start = match budget_ns {
            Some(b) if b > 0 => monotonic_now_ns(),
            _ => 0,
        };
        let budget_exhausted = |items_run: u32| -> bool {
            match budget_ns {
                None => false,
                Some(0) => items_run > 0,
                Some(b) => {
                    let tick_cap = max_tick_polls();
                    (tick_cap > 0
                        && self.workers[0].extra.tick_polls.load(Ordering::Relaxed) >= tick_cap)
                        || monotonic_now_ns().saturating_sub(start) >= b
                }
            }
        };
        let mut items_run: u32 = 0;
        loop {
            if stop() {
                return DriverStatus::Yielded;
            }
            worker.poll_safepoint();
            self.poll_expired_timers();
            // Drain all ready I/O completions so bursty completions don't wait
            // behind full task turns.
            while let Some(item) = self.try_poll_io_nonblocking() {
                self.push_global(item);
            }
            let Some(item) = self.pop_run_item() else {
                // Before declaring idle, pump any registered cooperative external
                // runtimes (e.g. `bex2_tokio_compat` / `bex2_blocking` on wasm32)
                // and re-check timers/I/O.
                let pump_status = pump_external_runtimes();
                if pump_status != ExternalPumpStatus::Idle {
                    self.poll_expired_timers();
                    while let Some(io_item) = self.try_poll_io_nonblocking() {
                        self.push_global(io_item);
                    }
                    if self.has_queued_items() || pump_status == ExternalPumpStatus::MoreWork {
                        if budget_exhausted(items_run) {
                            return DriverStatus::Yielded;
                        }
                        continue;
                    }
                }
                break;
            };
            if budget_exhausted(items_run) {
                self.push_front_run_item(item);
                return DriverStatus::Yielded;
            }
            self.execute_run_item(0, worker, item);
            if stop() {
                return DriverStatus::Yielded;
            }
            items_run = items_run.wrapping_add(1);
            let pump_more = if items_run.is_multiple_of(BUDGET_CHECK_STRIDE) {
                pump_external_runtimes() == ExternalPumpStatus::MoreWork
            } else {
                false
            };
            if budget_exhausted(items_run) && (self.has_queued_items() || pump_more) {
                return DriverStatus::Yielded;
            }
        }
        let next = self.min_global_timer_deadline();
        DriverStatus::Idle {
            next_deadline_ns: (next != u64::MAX).then_some(next),
        }
    }

    /// Drains ready cancelled tasks without polling timers, I/O, or external
    /// runtimes, and without executing uncancelled or detached work (such as
    /// tasks spawned under a separate `baml.spawn.Root`). Any non-cancelled
    /// items encountered are preserved and restored to the run queue on return.
    ///
    /// Used during teardown (`close()`) so parked ops (e.g.
    /// `reflect.Package._finish`) run their cancellation cleanup while detached
    /// tasks cannot execute guest code or host callbacks after close.
    pub fn run_cancelled_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        REGISTER_RUNNING_STACK.call_once(|| set_running_stack_fn(running_stack));
        let _active = ActiveWorkerGuard::enter(ptr::from_mut(worker));
        let _active_os_worker = ActiveOsWorkerGuard::enter(ptr::from_ref(worker));
        let _slot = WorkerSlotGuard::enter(ptr::from_ref(&**self), 0);
        let _tick_polls = TickPollGuard::enter(
            &self.workers[0].extra,
            matches!(budget_ns, Some(b) if b > 0),
        );
        let start = match budget_ns {
            Some(b) if b > 0 => monotonic_now_ns(),
            _ => 0,
        };
        let budget_exhausted = |items_run: u32| -> bool {
            match budget_ns {
                None => false,
                Some(0) => items_run > 0,
                Some(b) => {
                    let tick_cap = max_tick_polls();
                    (tick_cap > 0
                        && self.workers[0].extra.tick_polls.load(Ordering::Relaxed) >= tick_cap)
                        || monotonic_now_ns().saturating_sub(start) >= b
                }
            }
        };
        let is_cancelled_bex = |item: RunItem| {
            item.as_bex_task().is_some_and(|task| {
                // SAFETY: `item` transfers exclusive runnable ownership of `task`.
                let cancelled = unsafe { (*task).is_cancelled() };
                cancelled || self.is_root_abandoned(task)
            })
        };
        let mut items_run: u32 = 0;
        let mut deferred = Vec::new();
        let mut yielded = false;
        loop {
            while let Some(item) = self.pop_run_item() {
                if !is_cancelled_bex(item) {
                    deferred.push(item);
                    continue;
                }
                if budget_exhausted(items_run) {
                    self.push_front_run_item(item);
                    yielded = true;
                    break;
                }
                worker.poll_safepoint();
                self.execute_run_item(0, worker, item);
                items_run = items_run.wrapping_add(1);
            }
            if yielded {
                break;
            }
            // Recheck deferred items: cancelling a caller (e.g. dropping
            // `FinishOp`) may have cancelled an earlier-deferred `$init` root
            // in the same pass. Re-queue any newly cancelled items rather than
            // returning `Idle` while cancelled cleanup remains queued.
            let mut still_deferred = Vec::new();
            let mut any_newly_cancelled = false;
            for item in deferred.drain(..) {
                if is_cancelled_bex(item) {
                    self.push_global(item);
                    any_newly_cancelled = true;
                } else {
                    still_deferred.push(item);
                }
            }
            deferred = still_deferred;
            if !any_newly_cancelled {
                break;
            }
            if budget_exhausted(items_run) {
                yielded = true;
                break;
            }
        }
        for item in deferred {
            self.push_global(item);
        }
        if yielded {
            return DriverStatus::Yielded;
        }
        let next = self.min_global_timer_deadline();
        DriverStatus::Idle {
            next_deadline_ns: (next != u64::MAX).then_some(next),
        }
    }

    /// The earliest armed timer deadline, if any.
    pub fn next_timer_deadline(&self) -> Option<u64> {
        let next = self.min_global_timer_deadline();
        (next != u64::MAX).then_some(next)
    }

    /// Runs one turn of `task`: boots or resumes it and resumes frames until it
    /// suspends or completes. Leaves the park operation in `task.park_op`.
    ///
    /// Compiled code reaches the worker through the `BAML_WASM_WORKER`
    /// global and the task through `worker.current_task`, not through the
    /// references this function was given. So that those accesses are
    /// accesses through pointers derived from `worker`, the worker pointer is
    /// exposed (`expose_provenance`) and installed as the active worker
    /// before any compiled code runs, and this function touches the worker and
    /// the task only through raw pointers, re-reading every field after each
    /// call into compiled code. No Rust reference to either is live across
    /// such a call.
    ///
    /// # Safety
    /// `task` is running on `worker`, with its state installed in the worker.
    pub(super) unsafe fn stackless_run_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        if unsafe { (*task).is_root } && self.is_root_cancelled(task) {
            unsafe {
                (*task).sp = 0;
                (*task).resume.reset();
                (*task).has_exception = 0;
                (*task).thrown_value = Value::NULL;
                (*task).thrown_context = Value::NULL;
                (*task).boot_out = Value::NULL;
                (*task).park_op = PARK_OP_COMPLETE;
            }
            return;
        }
        let wp: *mut OSWorker = ptr::from_mut(worker);
        // Foreign code may use this provenance: compiled code's accesses
        // through the worker global are accesses through `wp`.
        let _ = wp.expose_provenance();
        let _active = ActiveWorkerGuard::enter(wp);
        let worker_ptr = wp.cast::<c_void>();
        // SAFETY (all raw accesses below): the caller owns the running task;
        // slab tasks never move, and the worker outlives the turn. Fuel is
        // refilled once per turn by `run_task_step` (and by
        // `baml_rt_safepoint_poll` when a turn continues), so immediate
        // `ContinueSameTask` continuations preserve remaining fuel.
        let mut base = unsafe { (*task).boot_fp };

        if unsafe { (*task).sp } == 0 {
            unsafe {
                set_stack_limits(wp, task, base);
                (*wp).set_top_fp(base);
                (*wp).set_resume_value(Value::NULL);
            }
            if unsafe { (*task).is_finalizer } {
                // The finalizer task has no boot function: between cleanups it
                // parks on `PARK_OP_FINALIZER_NEXT`, which delivers the next
                // cleanup function as a raw result.
                let cleanup = unsafe { (*task).resume.take_raw() };
                if cleanup != 0 {
                    // SAFETY: `dispatch_or_park_finalizer` stored a `CleanupFn`.
                    let cleanup: bex2_abi::CleanupFn = unsafe { std::mem::transmute(cleanup) };
                    let (_, instance) = value_to_parts(unsafe { (*task).boot_receiver });
                    #[allow(clippy::cast_possible_truncation)]
                    unsafe {
                        cleanup(worker_ptr, instance as usize as *mut u8);
                    }
                }
            } else {
                // SAFETY: `boot_fn` was set from a `TrampolineFn` (entry closure,
                // bound method, raw function, or a root task's trampoline).
                let boot: TrampolineFn = unsafe { std::mem::transmute((*task).boot_fn) };
                unsafe {
                    boot(
                        worker_ptr,
                        (*task).boot_args_ptr as *const Value,
                        (*task).boot_arg_count,
                        &raw mut (*task).boot_out,
                        (*task).boot_type_args_ptr as *const Value,
                        (*task).boot_type_arg_count,
                    );
                }
            }
            if unsafe { !(*wp).is_suspending() } {
                unsafe {
                    (*task).park_op = if (*task).is_finalizer {
                        PARK_OP_FINALIZER_NEXT
                    } else {
                        PARK_OP_COMPLETE
                    };
                }
                return;
            }
            debug_assert!(
                unsafe { (*task).sp != 0 && (*task).sp <= base },
                "suspended without a frame"
            );
            if !self.continue_after_suspension(wp, task) {
                return;
            }
            base = unsafe { (*task).boot_fp };
        } else {
            // Resume: deliver the parked call's result to the top frame.
            unsafe {
                let val = (*task).resume.take_value();
                (*wp).set_resume_value(val);
            }
        }
        loop {
            let sp = unsafe { (*task).sp };
            if sp == base {
                // Every frame has returned: the task's result is the last
                // frame's boxed result.
                unsafe {
                    (*task).sp = 0;
                    if (*task).is_finalizer {
                        (*task).park_op = PARK_OP_FINALIZER_NEXT;
                    } else {
                        (*task).boot_out = (*wp).resume_value();
                        (*task).park_op = PARK_OP_COMPLETE;
                    }
                    (*wp).set_resume_value(Value::NULL);
                }
                return;
            }
            debug_assert!(
                sp < base && sp.is_multiple_of(16),
                "bad frame pointer {sp:#x}"
            );
            // SAFETY: `sp` is the top frame of this task's stack.
            let site_id = unsafe { ptr::read((sp + FRAME_SITE_OFFSET) as *const u32) };
            let Some(site) = lookup_site(site_id) else {
                panic!("stackless: frame at {sp:#x} has unregistered site {site_id}");
            };
            // Read the frame size before resuming: the frame is gone afterwards.
            let frame_size = site.frame_size as usize;
            let thunk = site.resume_thunk;
            assert!(thunk != 0, "stackless: site {site_id} has no resume thunk");
            unsafe {
                (*wp).set_top_fp(sp);
                set_stack_limits(wp, task, sp);
            }
            // SAFETY: the site table maps this site to its function's thunk.
            unsafe { call_resume_thunk(worker_ptr, thunk, sp) };
            if unsafe { (*wp).is_suspending() } {
                if !self.continue_after_suspension(wp, task) {
                    return;
                }
                base = unsafe { (*task).boot_fp };
                continue;
            }
            // The frame finished (possibly with an exception pending, which the
            // caller's status check sees); its result is in `resume_value`.
            unsafe { (*task).sp = sp + frame_size };
            if unsafe { (*task).is_root } && self.is_root_cancelled(task) {
                unsafe {
                    (*task).sp = 0;
                    (*task).resume.reset();
                    (*task).has_exception = 0;
                    (*task).thrown_value = Value::NULL;
                    (*task).thrown_context = Value::NULL;
                    (*task).boot_out = Value::NULL;
                    (*task).park_op = PARK_OP_COMPLETE;
                    (*wp).set_resume_value(Value::NULL);
                }
                return;
            }
        }
    }

    /// Clears the suspending byte after `task` unwound to the driver. Returns
    /// `true` if it only ran out of stack: it then has room again, or a pending
    /// `StackOverflow`, and its top frame is to be resumed at once.
    fn continue_after_suspension(&self, wp: *mut OSWorker, task: *mut BexTask) -> bool {
        // SAFETY: no compiled code or other reference to the worker or the task
        // is active; both outlive the turn.
        let (worker, t) = unsafe { (&mut *wp, &mut *task) };
        worker.clear_suspending();
        worker.set_resume_value(Value::NULL);
        if t.park_op != PARK_OP_STACK {
            return false;
        }
        if !self.ensure_stack_room(t) {
            safepoint_or_overflow(worker);
        }
        true
    }

    /// Moves a suspended task to a larger stack if it has reached the reserve of
    /// its current one. Returns `false` if there is no memory for that.
    fn ensure_stack_room(&self, t: &mut BexTask) -> bool {
        while t.sp - t.stack_limit.addr() < growth_reserve(t) {
            let stack = t.stack.as_ref().expect("a suspended task has a stack");
            let size = (stack.usable_size() * 2).min(max_stack_usable_bytes(t.is_root));
            let Ok(new) = BexTaskStack::try_allocate(size) else {
                return false;
            };
            let used = t.boot_fp - t.sp;
            let sp = new.stack_hi().wrapping_sub(used);
            // SAFETY: the frames occupy `sp..boot_fp` of the old stack, and
            // `size` is larger than that stack. Frames hold no addresses of
            // stack memory.
            unsafe { ptr::copy_nonoverlapping(t.sp as *const u8, sp, used) };
            t.sp = sp.expose_provenance();
            t.boot_fp = new.stack_hi().expose_provenance();
            t.stack_limit = new.stack_limit();
            if let Some(old) = t.stack.replace(new) {
                self.stacks.release(old);
            }
        }
        true
    }

    // ========================================================================
    // Root tasks
    // ========================================================================

    /// Starts `trampoline(args, type_args)` as a root task. It runs when the
    /// driver runs; read its outcome with [`Self::root_outcome`].
    ///
    /// # Safety
    /// `trampoline` must be a valid `TrampolineFn` of a registered program.
    pub unsafe fn spawn_root_task(
        &self,
        trampoline: TrampolineFn,
        args: Vec<Value>,
        type_args: Vec<Value>,
    ) -> RootTaskId {
        unsafe {
            self.spawn_root_entry(
                RootKind::Function,
                trampoline as *const () as usize,
                args.into_boxed_slice(),
                type_args.into_boxed_slice(),
                None,
                None,
            )
        }
    }

    /// Starts the init function of a package loaded at run time as a root
    /// task. `on_done` runs once the task has finished and its outcome is
    /// readable with [`Self::take_root_outcome`]; a caller waiting on it uses
    /// it to wake itself. The static-init state is not involved.
    ///
    /// # Safety
    /// `init` must be the `ProgramInitFn` of a registered module.
    pub unsafe fn spawn_package_init(
        &self,
        init: ProgramInitFn,
        on_done: Box<dyn FnOnce() + Send>,
    ) -> RootTaskId {
        let id = unsafe {
            self.spawn_root_entry(
                RootKind::Function,
                program_init_trampoline as *const () as usize,
                Box::new([]),
                Box::new([]),
                Some(init as usize),
                None,
            )
        };
        self.set_root_on_done(id, on_done);
        id
    }

    /// Like [`Self::spawn_package_init`] for an `init` that is a
    /// `TrampolineFn` with no arguments (the init entry point of a wasm
    /// program module).
    ///
    /// # Safety
    /// `init` must be the init entry point of a loaded program module.
    pub unsafe fn spawn_package_init_trampoline(
        &self,
        init: TrampolineFn,
        on_done: Box<dyn FnOnce() + Send>,
    ) -> RootTaskId {
        let id = unsafe {
            self.spawn_root_entry(
                RootKind::Function,
                init as *const () as usize,
                Box::new([]),
                Box::new([]),
                None,
                None,
            )
        };
        self.set_root_on_done(id, on_done);
        id
    }

    fn set_root_on_done(&self, id: RootTaskId, on_done: Box<dyn FnOnce() + Send>) {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = table.entries.get_mut(&id.0) {
            entry.on_done = Some(on_done);
        }
    }

    /// Starts static program initialization as a root task, unless it already
    /// ran. Returns `None` when initialization is already done; if it failed
    /// earlier, the failure is set on `worker` and `None` is returned.
    ///
    /// # Safety
    /// `init` must be the registered program's init function.
    pub unsafe fn spawn_program_init(
        &self,
        worker: &mut OSWorker,
        init: ProgramInitFn,
    ) -> Option<RootTaskId> {
        // SAFETY: claims the static-init slot for a fresh root task.
        let task = unsafe {
            self.pkg_init
                .claim_static_init_for_root(worker, &self.tasks)?
        };
        Some(unsafe {
            self.spawn_root_entry(
                RootKind::ProgramInit,
                program_init_trampoline as *const () as usize,
                Box::new([]),
                Box::new([]),
                Some(init as usize),
                Some(task),
            )
        })
    }

    /// Starts static program initialization as a root task that runs `init`,
    /// a `TrampolineFn` with no arguments (the init entry point of a wasm
    /// program module). Otherwise like [`Self::spawn_program_init`].
    ///
    /// # Safety
    /// `init` must be the registered program's init trampoline.
    pub unsafe fn spawn_program_init_trampoline(
        &self,
        worker: &mut OSWorker,
        init: TrampolineFn,
    ) -> Option<RootTaskId> {
        // SAFETY: claims the static-init slot for a fresh root task.
        let task = unsafe {
            self.pkg_init
                .claim_static_init_for_root(worker, &self.tasks)?
        };
        Some(unsafe {
            self.spawn_root_entry(
                RootKind::ProgramInit,
                init as *const () as usize,
                Box::new([]),
                Box::new([]),
                None,
                Some(task),
            )
        })
    }

    unsafe fn spawn_root_entry(
        &self,
        kind: RootKind,
        boot_fn: usize,
        args: Box<[Value]>,
        type_args: Box<[Value]>,
        args_override: Option<usize>,
        task: Option<*mut BexTask>,
    ) -> RootTaskId {
        self.shutdown.store(false, Ordering::Release);
        let task = task.unwrap_or_else(|| self.tasks.allocate());
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.next_id += 1;
        let id = table.next_id;
        // SAFETY: `task` is exclusively ours until it is enqueued.
        unsafe {
            let t = &mut *task;
            t.is_root = true;
            t.boot_fn = boot_fn;
            t.boot_args_ptr = args_override.unwrap_or(args.as_ptr() as usize);
            t.boot_arg_count = args.len();
            t.boot_type_args_ptr = type_args.as_ptr() as usize;
            t.boot_type_arg_count = type_args.len();
            // The stack is acquired when the task first runs.
            t.has_started = false;
            t.set_state(TASK_RUNNABLE, Ordering::Release);
        }
        let task_gen = unsafe { (*task).generation(Ordering::Acquire) };
        table.task_to_root.insert(task as usize, id);
        table.entries.insert(
            id,
            RootEntry {
                kind,
                task,
                task_gen,
                args,
                type_args,
                outcome: RootTaskOutcome::Pending,
                on_done: None,
                cancelled: false,
            },
        );
        drop(table);
        self.push_global(RunItem::from_bex_task(task));
        RootTaskId(id)
    }

    /// The outcome of root task `id` (`Pending` also for unknown ids).
    pub fn root_outcome(&self, id: RootTaskId) -> RootTaskOutcome {
        let table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table
            .entries
            .get(&id.0)
            .map_or(RootTaskOutcome::Pending, |e| e.outcome)
    }

    /// Removes a finished root task's record and returns its outcome; returns
    /// `None` while it is still running.
    pub fn take_root_outcome(&self, id: RootTaskId) -> Option<RootTaskOutcome> {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if matches!(table.entries.get(&id.0)?.outcome, RootTaskOutcome::Pending) {
            return None;
        }
        table.entries.remove(&id.0).map(|e| e.outcome)
    }

    /// Cancels an ordinary or dynamic-package root task so it cannot execute
    /// any more frames, clears its completion callback, and wakes its parked
    /// task/subtree through the scheduler's cancellation path so its wait and
    /// stack are released without waiting for another host event.
    ///
    /// Static `RootKind::ProgramInit` roots are never cancelled by this method.
    pub fn cancel_root_task(&self, id: RootTaskId) {
        let cancel_target = {
            let mut table = self
                .backend
                .roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let Some(entry) = table.entries.get_mut(&id.0) else {
                return;
            };
            if entry.kind == RootKind::ProgramInit {
                return;
            }
            if !matches!(entry.outcome, RootTaskOutcome::Pending) {
                table.entries.remove(&id.0);
                return;
            }
            entry.cancelled = true;
            entry.on_done = None;
            // Retain `entry.args` / `entry.type_args` until
            // `complete_stackless_root` removes the record so a concurrent boot
            // call can never dereference freed argument boxes.
            (!entry.task.is_null()).then_some((entry.task, entry.task_gen))
        };
        if let Some((task, expected_gen)) = cancel_target {
            let mut to_wake = Vec::new();
            // SAFETY: `task` is a non-moving slab entry; `cancel_subtree` checks
            // `expected_gen` and `DEAD` under `task.cancel.lock`.
            unsafe {
                crate::CancelNode::cancel_subtree(
                    &raw mut (*task).cancel,
                    expected_gen,
                    &mut to_wake,
                );
            }
            for (w, g) in to_wake {
                self.wake_task(w, g);
            }
        }
    }

    fn is_root_cancelled(&self, task: *mut BexTask) -> bool {
        let table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table
            .task_to_root
            .get(&(task as usize))
            .and_then(|id| table.entries.get(id))
            .is_some_and(|e| e.cancelled)
    }

    /// `PARK_OP_COMPLETE` for a root task: records the outcome, finishes
    /// program init if this was the init task, and frees the task.
    pub(super) fn complete_stackless_root(&self, slot: usize, task: *mut BexTask) {
        // SAFETY: the completed task is exclusively ours.
        let t = unsafe { &mut *task };
        let has_exc = t.has_exception != 0;
        let outcome = if has_exc {
            RootTaskOutcome::Threw {
                value: t.thrown_value,
                context: t.thrown_context,
            }
        } else {
            RootTaskOutcome::Returned(t.boot_out)
        };
        let (kind, on_done, was_cancelled) = {
            let mut table = self
                .backend
                .roots
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let root_id = table.task_to_root.remove(&(task as usize));
            if let Some(id) = root_id {
                if table.entries.get(&id).is_some_and(|e| e.cancelled) {
                    let _ = table.entries.remove(&id);
                    (None, None, true)
                } else {
                    table.entries.get_mut(&id).map_or((None, None, false), |e| {
                        e.outcome = outcome;
                        e.task = ptr::null_mut();
                        e.args = Box::new([]);
                        e.type_args = Box::new([]);
                        (Some(e.kind), e.on_done.take(), false)
                    })
                }
            } else {
                (None, None, false)
            }
        };
        if was_cancelled {
            let expected_gen = t.generation(Ordering::Acquire);
            let mut to_wake = Vec::new();
            // Coordinate abandonment with root teardown: if `cancel_root_task`
            // set `entry.cancelled = true` concurrently and has not yet
            // entered `cancel_subtree`, claim and cancel all linked children
            // here before `finish_and_free_spawned_task` tears down and
            // detaches them. `cancel_subtree` is idempotent under `cancel.lock`
            // and checks `expected_gen`.
            // SAFETY: `task` is still alive and non-moving until freed below.
            unsafe {
                crate::CancelNode::cancel_subtree(
                    &raw mut (*task).cancel,
                    expected_gen,
                    &mut to_wake,
                );
            }
            for (w, g) in to_wake {
                if w != task {
                    self.wake_task(w, g);
                }
            }
        }
        if kind == Some(RootKind::ProgramInit) {
            let (error, context) = match outcome {
                RootTaskOutcome::Threw { value, context } => (value, context),
                _ => (Value::NULL, Value::NULL),
            };
            // SAFETY: this task claimed static init in `spawn_program_init`.
            unsafe {
                self.pkg_init
                    .complete_static_init_for_root(self, has_exc, error, context);
            }
        }
        t.thrown_value = Value::NULL;
        t.thrown_context = Value::NULL;
        t.has_exception = 0;
        t.set_state(TASK_DEAD, Ordering::Release);
        self.finish_and_free_spawned_task(Some(slot), task);
        if let Some(on_done) = on_done {
            on_done();
        }
    }

    /// Keeps `values` alive (and updated by moving collections) until
    /// [`Self::unpin_values`]. Returns the pin's id.
    pub fn pin_values(&self, values: Vec<Value>) -> u64 {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.next_id += 1;
        let id = table.next_id;
        table.pins.insert(id, values);
        id
    }

    /// The current values of pin `id` (empty for an unknown id).
    pub fn pinned_values(&self, id: u64) -> Vec<Value> {
        let table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.pins.get(&id).cloned().unwrap_or_default()
    }

    /// Replaces value `index` of pin `id`.
    pub fn set_pinned_value(&self, id: u64, index: usize, value: Value) {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(values) = table.pins.get_mut(&id)
            && let Some(slot) = values.get_mut(index)
        {
            *slot = value;
        }
    }

    /// Releases pin `id`, returning its current values.
    pub fn unpin_values(&self, id: u64) -> Vec<Value> {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.pins.remove(&id).unwrap_or_default()
    }

    /// Visits the root table's values (arguments and outcomes).
    pub(super) unsafe fn visit_root_table(&self, visitor: &mut dyn RootVisitor) {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // SAFETY: the table owns these values.
        unsafe { table.visit(visitor) };
    }
}
