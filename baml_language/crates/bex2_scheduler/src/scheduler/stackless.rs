//! The driver loop and root tasks of the stackless execution model.
//!
//! The driver runs on the host's call stack. It pops ready items from the
//! single run queue and runs each task until the task suspends or completes,
//! then returns to the host when nothing is ready, with the next timer
//! deadline. It never blocks: the host calls it again when a timer is due or
//! an I/O completion arrives. See `WASM_BACKEND.md`, "Runtime port >
//! Scheduler".
//!
//! Running a task (`execute_task_frames`):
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
    cell::Cell,
    collections::VecDeque,
    ffi::c_void,
    ptr,
    sync::{Arc, Once, PoisonError},
};

use bex2_abi::{CleanupFn, OSWorker, TrampolineFn, WorkerRuntimeHeader, value_to_parts};
use bex2_heap::{FRAME_SITE_OFFSET, RunningStack, lookup_site, set_running_stack_fn};
use bex2_heap_types::Value;

use super::{
    BexScheduler,
    hooks::{EXTERNAL_PUMPS, PollDispatchCtx, io_poller_wake_callback},
    worker::{ActiveOsWorkerGuard, WorkerSlot, WorkerSlotGuard},
};
pub(super) use crate::task_stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    stackless::{
        ActiveWorkerGuard, ENGINE_STACK_BUDGET, call_resume_thunk, fuel_refill, max_tick_polls,
        max_turn_polls, safepoint_or_overflow, time_slice_ns,
    },
    sync_primitives::{Mutex, MutexGuard},
    task::{
        BexTask, NativeFutureTask, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_STACK, RunItem,
    },
    task_stack::max_stack_usable_bytes,
};

#[inline]
pub fn monotonic_now_ns() -> u64 {
    bex2_heap::monotonic_ns()
}

/// What a pass over the external runtimes found, from the return codes of the
/// [`super::ExternalPumpFn`]s: `0`, `1`, and `2` or more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ExternalPumpStatus {
    /// No work ran, and none can.
    Idle,
    /// Work ran, which may have woken tasks, and no more can.
    Progressed,
    /// More work can run.
    MoreWork,
}

fn pump_external_runtimes() -> ExternalPumpStatus {
    let mut status = ExternalPumpStatus::Idle;
    for i in 0.. {
        // Not locked while the pump runs.
        let pump = (EXTERNAL_PUMPS
            .lock()
            .unwrap_or_else(PoisonError::into_inner))
        .get(i)
        .copied();
        let Some(pump) = pump else {
            break;
        };
        // SAFETY: `register_external_pump` requires that it can be called here.
        status = status.max(match unsafe { pump() } {
            0 => ExternalPumpStatus::Idle,
            1 => ExternalPumpStatus::Progressed,
            _ => ExternalPumpStatus::MoreWork,
        });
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

pub(super) struct LocalCacheExtra;

impl LocalCacheExtra {
    #[inline]
    pub(super) const fn new(_slot: usize) -> Self {
        Self
    }
}

/// How much work a safepoint poll stands for. A poll comes after 10,000 back-edges,
/// and a driver step costs about as much as 100.
const WORK_PER_POLL: u64 = 100;

/// Limits of the running turn and tick that do not depend on the clock, which stands
/// still on some hosts while code runs.
pub(super) struct WorkerSlotExtra {
    /// When the current run started (monotonic ns).
    run_start_ns: Cell<u64>,
    turn_polls: Cell<u32>,
    /// What the tick has done: 1 for every turn, immediate continuation and pump pass,
    /// and [`WORK_PER_POLL`] for every safepoint poll.
    tick_work: Cell<u64>,
    /// When a tick with a time budget must end. `u64::MAX` for other ticks.
    tick_work_limit: Cell<u64>,
}

impl WorkerSlotExtra {
    #[inline]
    pub(super) const fn new() -> Self {
        Self {
            run_start_ns: Cell::new(0),
            turn_polls: Cell::new(0),
            tick_work: Cell::new(0),
            tick_work_limit: Cell::new(u64::MAX),
        }
    }

    fn charge(&self, work: u64) {
        self.tick_work.set(self.tick_work.get() + work);
    }

    fn is_tick_used_up(&self) -> bool {
        self.tick_work.get() >= self.tick_work_limit.get()
    }
}

pub(super) struct SchedulerBackend {
    run_queue: Mutex<VecDeque<RunItem>>,
}

impl SchedulerBackend {
    pub(super) fn new(_max_workers: usize) -> Self {
        Self {
            run_queue: Mutex::new(VecDeque::new()),
        }
    }

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn bind_self(&self, _sched: &Arc<BexScheduler>) {}
}

pub(super) struct TaskTurn {
    start_ns: u64,
}

impl TaskTurn {
    #[inline]
    pub(super) fn begin(worker: &mut OSWorker, ws: Option<&WorkerSlot>) -> Self {
        let start_ns = monotonic_now_ns();
        worker.set_fuel(fuel_refill());
        if let Some(ws) = ws {
            ws.extra.turn_polls.set(0);
        }
        Self { start_ns }
    }

    #[inline]
    pub(super) fn mark_run_start(&self, _sched: &BexScheduler, ws: &WorkerSlot) {
        ws.extra.run_start_ns.set(self.start_ns);
    }

    #[inline]
    pub(super) fn should_yield_continuation(
        &self,
        sched: &BexScheduler,
        worker: &mut OSWorker,
    ) -> bool {
        let extra = &sched.workers[0].extra;
        extra.charge(1);
        // Preserve preemption budget across immediate continuations (e.g. tight
        // `sleep(0ns)` loops): charge fuel and yield back to the driver once fuel
        // or the turn time slice is exhausted.
        let remaining = worker.fuel().saturating_sub(1);
        worker.set_fuel(remaining);
        remaining <= 0
            || extra.is_tick_used_up()
            || monotonic_now_ns().saturating_sub(self.start_ns) >= time_slice_ns()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverStatus {
    /// No task is ready. Call the driver again at `next_deadline_ns` (monotonic
    /// clock), or earlier when the host delivers a wake-up; `None` means no
    /// timer is armed.
    Idle {
        next_deadline_ns: Option<u64>,
    },
    Yielded,
}

/// One call of the driver by the host.
struct Tick<'a> {
    sched: &'a Arc<BexScheduler>,
    /// `None` runs until idle, and 0 runs one item.
    budget_ns: Option<u64>,
    start_ns: u64,
    items_run: u32,
    _guards: (ActiveWorkerGuard, ActiveOsWorkerGuard, WorkerSlotGuard),
}

impl<'a> Tick<'a> {
    fn begin(sched: &'a Arc<BexScheduler>, worker: &mut OSWorker, budget_ns: Option<u64>) -> Self {
        static REGISTER_RUNNING_STACK: Once = Once::new();
        REGISTER_RUNNING_STACK.call_once(|| set_running_stack_fn(running_stack));

        let extra = &sched.workers[0].extra;
        let has_time_budget = budget_ns.is_some_and(|budget| budget > 0);
        extra.tick_work.set(0);
        extra.tick_work_limit.set(match max_tick_polls() {
            polls if has_time_budget && polls > 0 => u64::from(polls) * WORK_PER_POLL,
            _ => u64::MAX,
        });
        Self {
            sched,
            budget_ns,
            start_ns: if has_time_budget {
                monotonic_now_ns()
            } else {
                0
            },
            items_run: 0,
            _guards: (
                ActiveWorkerGuard::enter(ptr::from_mut(worker)),
                ActiveOsWorkerGuard::enter(ptr::from_ref(worker)),
                WorkerSlotGuard::enter(ptr::from_ref(&**sched), 0),
            ),
        }
    }

    fn is_over(&self) -> bool {
        match self.budget_ns {
            None => false,
            Some(0) => self.items_run > 0,
            Some(budget) => {
                self.sched.workers[0].extra.is_tick_used_up()
                    || monotonic_now_ns().saturating_sub(self.start_ns) >= budget
            }
        }
    }

    /// Counts something that takes as long as running an item.
    fn count_item(&mut self) {
        self.sched.workers[0].extra.charge(1);
        self.items_run = self.items_run.wrapping_add(1);
    }

    fn run(&mut self, worker: &mut OSWorker, item: RunItem) {
        self.count_item();
        self.sched.execute_run_item(0, worker, item);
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

/// The size `t`'s stack may grow to. A package's initializer gets as much as a program's.
fn max_stack(t: &BexTask) -> usize {
    max_stack_usable_bytes(t.is_root || t.is_package_init)
}

/// Free bytes below which a task's stack is replaced by a larger one, or 0 once
/// it has its final size. Functions that recursion cannot go through do not
/// suspend, so this much must be left for them.
fn growth_reserve(t: &BexTask) -> usize {
    let size = t.stack.as_ref().map_or(0, BexTaskStack::usable_size);
    if size < max_stack(t) {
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

/// Whether the compiled code that just returned did so to suspend its task. Clears
/// that state of the worker.
///
/// # Safety
/// `worker` must be the running worker.
unsafe fn take_suspending(worker: *mut OSWorker) -> bool {
    // SAFETY: Forwarded from the caller.
    unsafe {
        let is_suspending = (*worker).is_suspending();
        if is_suspending {
            (*worker).clear_suspending();
            (*worker).set_resume_value(Value::NULL);
        }
        is_suspending
    }
}

impl BexScheduler {
    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn begin_run(&self, ws: &WorkerSlot) {
        ws.extra.run_start_ns.set(monotonic_now_ns());
    }

    #[inline]
    pub(super) fn end_run(_ws: &WorkerSlot) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn on_stack_released(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn on_earlier_timer_armed(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn on_io_poller_registered(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(crate) fn on_root_ended(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub(super) fn wake_all_workers(&self) {}

    #[inline]
    #[allow(clippy::unused_self)]
    pub fn ensure_workers_started(&self) {}

    fn run_queue(&self) -> MutexGuard<'_, VecDeque<RunItem>> {
        self.backend.run_queue.lock()
    }

    pub fn has_queued_items(&self) -> bool {
        !self.run_queue().is_empty()
    }

    pub(super) fn drain_backend_queues_on_drop(&self) {
        for item in std::mem::take(&mut *self.run_queue()) {
            if let Some(nf) = item.as_native_future() {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
    }

    #[inline]
    pub fn enqueue_run_item(&self, _slot: usize, item: RunItem) {
        self.push_global(item);
    }

    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.run_queue().push_back(item);
    }

    /// Same as [`Self::enqueue_run_item`]: the single run queue is a FIFO.
    #[inline]
    pub(super) fn enqueue_run_item_last(&self, _slot: usize, item: RunItem) {
        self.push_global(item);
    }

    /// Fires due timers and queues every ready I/O completion, in the order the
    /// poller reports them. This is how host wake-ups reach tasks.
    fn queue_due_work(&self) {
        self.poll_expired_timers();
        let Some((ops, state)) = Self::active_io_poller() else {
            return;
        };
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(self),
            push_to_global: true,
            first_item: None,
        };
        // SAFETY: `ops` and `state` are registered for the process lifetime, and only
        // the driver thread polls. `ctx` outlives each call.
        while unsafe { (ops.has_waiters)(state) } != 0
            && unsafe {
                (ops.poll_nonblocking)(
                    state,
                    io_poller_wake_callback,
                    (&raw mut ctx).cast::<c_void>(),
                )
            } != 0
        {}
    }

    pub(super) fn should_yield(&self, slot: usize) -> bool {
        let extra = &self.workers[slot].extra;
        let polls = extra.turn_polls.get().saturating_add(1);
        extra.turn_polls.set(polls);
        extra.charge(WORK_PER_POLL);
        let slice = time_slice_ns();
        let max_polls = max_turn_polls();
        (slice != u64::MAX && max_polls > 0 && polls >= max_polls)
            || extra.is_tick_used_up()
            // Only called while a task runs, so `run_start_ns` holds its start
            // time; 0 is a valid clock reading, not "not running".
            || monotonic_now_ns().saturating_sub(extra.run_start_ns.get()) >= slice
    }

    /// Runs ready tasks until none is ready, then returns the next timer
    /// deadline. With `budget_ns`, returns [`DriverStatus::Yielded`] once that
    /// much time has passed and tasks are still ready; a single task turn is
    /// bounded by the time slice (see `StacklessConfig`).
    pub fn run_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        self.run_until_idle_or_stop(worker, budget_ns, &|| false)
    }

    /// Like [`Self::run_until_idle`], but also ends once `stop()` returns `true`. It is
    /// called before every item and right after it, so that a host callback that asks
    /// to close takes effect at once.
    pub fn run_until_idle_or_stop(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
        stop: &dyn Fn() -> bool,
    ) -> DriverStatus {
        /// How often external runtimes get a turn while tasks are ready.
        const PUMP_STRIDE: u32 = 16;

        let mut tick = Tick::begin(self, worker, budget_ns);
        loop {
            if stop() {
                return DriverStatus::Yielded;
            }
            worker.poll_safepoint();
            self.queue_due_work();
            let next = self.run_queue().pop_front();
            if let Some(item) = next {
                if tick.is_over() {
                    self.run_queue().push_front(item);
                    return DriverStatus::Yielded;
                }
                tick.run(worker, item);
                if tick.items_run.is_multiple_of(PUMP_STRIDE) && !stop() {
                    pump_external_runtimes();
                }
                continue;
            }
            let pumped = pump_external_runtimes();
            if pumped != ExternalPumpStatus::Idle {
                self.queue_due_work();
            }
            if !self.has_queued_items() {
                if pumped != ExternalPumpStatus::MoreWork {
                    return self.idle();
                }
                tick.count_item();
                if tick.is_over() {
                    return DriverStatus::Yielded;
                }
            }
        }
    }

    /// Runs the ready tasks that are cancelled, and leaves everything else queued, such
    /// as tasks spawned under a separate `baml.spawn.Root`. Does not poll timers, I/O
    /// or external runtimes.
    ///
    /// Used during teardown (`close()`), so that parked operations (e.g.
    /// `reflect.Package._finish`) clean up while no other task can execute guest code
    /// or host callbacks any more.
    pub fn run_cancelled_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        let is_cancelled = |item: &RunItem| {
            // SAFETY: slab tasks never move.
            (item.as_bex_task()).is_some_and(|task| unsafe { (*task).is_cancelled() })
        };
        let mut tick = Tick::begin(self, worker, budget_ns);
        // The items before this one were not cancelled when last looked at.
        let mut from = 0;
        let mut ran_any = false;
        loop {
            let found = self.run_queue().iter().skip(from).position(is_cancelled);
            if let Some(offset) = found {
                if tick.is_over() {
                    return DriverStatus::Yielded;
                }
                from += offset;
                let item = self.run_queue().remove(from).expect("found above");
                worker.poll_safepoint();
                tick.run(worker, item);
                ran_any = true;
            } else if std::mem::take(&mut ran_any) {
                // What ran may have cancelled tasks that were passed over, such as the
                // `$init` of a package whose load it dropped.
                from = 0;
            } else {
                return self.idle();
            }
        }
    }

    fn idle(&self) -> DriverStatus {
        DriverStatus::Idle {
            next_deadline_ns: self.next_timer_deadline(),
        }
    }

    pub fn next_timer_deadline(&self) -> Option<u64> {
        let next = self.next_deadline();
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
    #[allow(clippy::unused_self)]
    pub(super) unsafe fn execute_task_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        let wp: *mut OSWorker = ptr::from_mut(worker);
        let _ = wp.expose_provenance();
        let _active = ActiveWorkerGuard::enter(wp);
        let worker_ptr = wp.cast::<c_void>();
        // SAFETY (all raw accesses below): the caller owns the running task;
        // slab tasks never move, and the worker outlives the turn. Fuel is
        // refilled once per turn by `run_task_step` (and by
        // `baml_rt_safepoint_poll` when a turn continues), so immediate
        // `ContinueSameTask` continuations preserve remaining fuel.
        if unsafe { (*task).sp } == 0 {
            let base = unsafe { (*task).boot_fp };
            unsafe {
                set_stack_limits(wp, task, base);
                (*wp).set_top_fp(base);
                (*wp).set_resume_value(Value::NULL);
            }
            let end = if unsafe { (*task).is_finalizer } {
                // The finalizer task has no boot function: between cleanups it
                // parks on `PARK_OP_FINALIZER_NEXT`, which delivers the next
                // cleanup function as a raw result.
                let cleanup = unsafe { (*task).resume.take_raw() };
                if cleanup != 0 {
                    // SAFETY: `next_cleanup` returned a `CleanupFn`.
                    let cleanup: CleanupFn = unsafe { std::mem::transmute(cleanup) };
                    let (_, instance) = value_to_parts(unsafe { (*task).boot_receiver });
                    #[allow(clippy::cast_possible_truncation)]
                    unsafe {
                        cleanup(worker_ptr, instance as usize as *mut u8);
                    }
                }
                PARK_OP_FINALIZER_NEXT
            } else {
                // SAFETY: `boot_fn` was set from a `TrampolineFn` (entry closure,
                // bound method, raw function, or a root task's trampoline).
                unsafe {
                    let boot: TrampolineFn = std::mem::transmute((*task).boot_fn);
                    boot(
                        worker_ptr,
                        (*task).boot_args_ptr as *const Value,
                        (*task).boot_arg_count,
                        &raw mut (*task).boot_out,
                        (*task).boot_type_args_ptr as *const Value,
                        (*task).boot_type_arg_count,
                    );
                }
                PARK_OP_COMPLETE
            };
            unsafe {
                if !take_suspending(wp) {
                    (*task).park_op = end;
                    return;
                }
                debug_assert!(
                    (*task).sp != 0 && (*task).sp <= base,
                    "suspended without a frame"
                );
                if (*task).park_op != PARK_OP_STACK {
                    return;
                }
                self.make_stack_room(wp, task);
            }
        } else {
            unsafe { (*wp).set_resume_value((*task).resume.take_value()) };
        }
        loop {
            // The stack may have moved.
            let (base, sp) = unsafe { ((*task).boot_fp, (*task).sp) };
            if sp == base || unsafe { (*task).abandoned } {
                unsafe {
                    (*task).sp = 0;
                    (*task).park_op = if (*task).is_finalizer {
                        PARK_OP_FINALIZER_NEXT
                    } else {
                        (*task).boot_out = (*wp).resume_value();
                        PARK_OP_COMPLETE
                    };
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
            if unsafe { take_suspending(wp) } {
                if unsafe { (*task).park_op } != PARK_OP_STACK {
                    return;
                }
                unsafe { self.make_stack_room(wp, task) };
                continue;
            }
            unsafe { (*task).sp = sp + frame_size };
        }
    }

    /// Moves a task that ran out of stack to a larger one if it has reached the
    /// reserve of its current one. If there is no memory for that, the task gets a
    /// pending `StackOverflow`. Either way its top frame is to be resumed at once.
    ///
    /// # Safety
    /// `task` is suspended with `PARK_OP_STACK` and owned by the caller, and no
    /// reference to it or the worker is live.
    unsafe fn make_stack_room(&self, wp: *mut OSWorker, task: *mut BexTask) {
        // SAFETY: forwarded from the caller.
        let t = unsafe { &mut *task };
        while t.sp - t.stack_limit.addr() < growth_reserve(t) {
            let stack = t.stack.as_ref().expect("a suspended task has a stack");
            let size = (stack.usable_size() * 2).min(max_stack(t));
            let Ok(new) = BexTaskStack::try_allocate(size) else {
                // SAFETY: forwarded from the caller.
                safepoint_or_overflow(unsafe { &mut *wp });
                return;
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
    }
}
