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
    BexScheduler, EXTERNAL_PUMPS, ExternalPumpFn, HAS_EXTERNAL_PUMPS, Ordering, WorkerSlot,
    WorkerSlotGuard,
};
pub(super) use crate::task_stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
use crate::{
    stackless::{
        ActiveWorkerGuard, call_resume_thunk, fuel_refill, max_tick_polls, max_turn_polls,
        time_slice_ns,
    },
    task::{
        BexTask, NativeFutureTask, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, RunItem, TASK_DEAD,
        TASK_RUNNABLE,
    },
};

#[inline]
pub fn monotonic_now_ns() -> u64 {
    bex2_heap::monotonic_ns()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ExternalPumpStatus {
    Idle = 0,
    Progressed = 1,
    MoreWork = 2,
}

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
            status = fold(status, unsafe { pump() });
        }
    } else {
        for pump in inline[..inline_len].iter().flatten() {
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

pub(super) struct LocalCacheExtra;

impl LocalCacheExtra {
    #[inline]
    pub(super) const fn new(_slot: usize) -> Self {
        Self
    }
}

pub(super) struct WorkerSlotExtra {
    pub(super) turn_polls: AtomicU32,
    pub(super) tick_polls: AtomicU32,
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

pub(super) struct TaskTurn {
    start_ns: u64,
}

impl TaskTurn {
    #[inline]
    pub(super) fn begin(worker: &mut OSWorker, ws: &WorkerSlot) -> Self {
        let start_ns = monotonic_now_ns();
        worker.set_fuel(fuel_refill());
        ws.extra.turn_polls.store(0, Ordering::Relaxed);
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
        let remaining = worker.fuel().saturating_sub(1);
        worker.set_fuel(remaining);
        remaining <= 0 || monotonic_now_ns().saturating_sub(self.start_ns) >= time_slice_ns()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriverStatus {
    Idle {
        next_deadline_ns: Option<u64>,
    },
    Yielded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RootTaskId(pub u64);

#[derive(Debug, Clone, Copy)]
pub enum RootTaskOutcome {
    Pending,
    Returned(Value),
    Threw {
        value: Value,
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
    args: Box<[Value]>,
    type_args: Box<[Value]>,
    outcome: RootTaskOutcome,
    on_done: Option<Box<dyn FnOnce() + Send>>,
    cancelled: bool,
}

#[derive(Default)]
pub(super) struct RootTable {
    next_id: u64,
    entries: HashMap<u64, RootEntry>,
    task_to_root: HashMap<usize, u64>,
    pins: HashMap<u64, Vec<Value>>,
}

unsafe impl Send for RootTable {}

impl RootTable {
    unsafe fn visit(&mut self, visitor: &mut dyn RootVisitor) {
        for values in self.pins.values_mut() {
            for v in values {
                unsafe { visitor.visit_value(v, false) };
            }
        }
        for e in self.entries.values_mut() {
            for v in e.args.iter_mut().chain(e.type_args.iter_mut()) {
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

unsafe fn running_stack(ext_ptr: *mut c_void) -> RunningStack {
    let ext = unsafe { &*ext_ptr.cast::<WorkerRuntimeHeader>() };
    let task = ext.current_task.get().cast::<BexTask>();
    let top_fp = ext.top_fp.get();
    if task.is_null() || top_fp == 0 {
        return RunningStack::default();
    }
    let stack_base = unsafe { (*task).boot_fp };
    if top_fp > stack_base {
        return RunningStack::default();
    }
    RunningStack { top_fp, stack_base }
}

static REGISTER_RUNNING_STACK: Once = Once::new();

unsafe extern "C" fn program_init_trampoline(
    worker: *mut c_void,
    init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    let init_fn: ProgramInitFn = unsafe { std::mem::transmute(init_fn_as_args) };
    unsafe { init_fn(worker) };
}

impl BexScheduler {

    pub(super) unsafe fn visit_backend_gc_roots(&self, visitor: &mut dyn RootVisitor) {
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
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        let t = unsafe { &mut *task };
        if t.is_root && t.stack.is_none() {
            match self.try_acquire_stack_fast(Some(slot)) {
                Ok(stack) => t.init_stack(stack),
                Err(err) => {
                    let (exc, ctx) = worker.build_panic_with_cause(
                        RtPanic::UserPanic(&format!("failed to allocate task stack: {err}")),
                        Value::NULL,
                    );
                    let t = unsafe { &mut *task };
                    t.thrown_value = exc;
                    t.thrown_context = ctx;
                    t.has_exception = 1;
                    self.complete_stackless_root(slot, task);
                    return false;
                }
            }
        }
        true
    }

    #[inline]
    pub(super) fn is_root_abandoned(&self, task: *mut BexTask) -> bool {
        let is_root = unsafe { (*task).is_root };
        is_root && self.is_root_cancelled(task)
    }

    #[inline]
    pub(super) unsafe fn execute_task_frames(&self, worker: &mut OSWorker, task: *mut BexTask) {
        unsafe {
            self.stackless_run_frames(worker, task);
        }
    }

    #[inline]
    pub(super) fn complete_root_task(&self, slot: usize, task: *mut BexTask) {
        self.complete_stackless_root(slot, task);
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

    fn has_ready_items(&self) -> bool {
        !self
            .backend
            .run_queue
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_empty()
    }

    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "same signature as the native scheduler's"
    )]
    pub(super) fn wake_all_workers(&self) {}

    #[inline]
    pub fn ensure_workers_started(&self) {}

    pub fn force_preempt_slot(&self, slot: usize) {
        if let Some(ws) = self.workers.get(slot) {
            ws.preempt_requested.store(true, Ordering::Release);
        }
    }

    pub fn shutdown_background_workers(&self, _worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
    }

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
        let start = ws.run_start_ns.load(Ordering::Acquire);
        monotonic_now_ns().saturating_sub(start) >= slice
    }

    pub fn run_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        self.run_until_idle_or_stop(worker, budget_ns, &|| false)
    }

    pub fn run_until_idle_or_stop(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
        stop: &dyn Fn() -> bool,
    ) -> DriverStatus {
        const BUDGET_CHECK_STRIDE: u32 = 16;

        REGISTER_RUNNING_STACK.call_once(|| set_running_stack_fn(running_stack));
        let _active = ActiveWorkerGuard::enter(ptr::from_mut(worker));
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
            while let Some(item) = self.try_poll_io_nonblocking() {
                self.push_global(item);
            }
            let Some(item) = self.pop_run_item() else {
                let pump_status = pump_external_runtimes();
                if pump_status != ExternalPumpStatus::Idle {
                    self.poll_expired_timers();
                    while let Some(io_item) = self.try_poll_io_nonblocking() {
                        self.push_global(io_item);
                    }
                    if self.has_ready_items() || pump_status == ExternalPumpStatus::MoreWork {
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
            if budget_exhausted(items_run) && (self.has_ready_items() || pump_more) {
                return DriverStatus::Yielded;
            }
        }
        let next = self.min_global_timer_deadline();
        DriverStatus::Idle {
            next_deadline_ns: (next != u64::MAX).then_some(next),
        }
    }

    pub fn run_cancelled_until_idle(
        self: &Arc<Self>,
        worker: &mut OSWorker,
        budget_ns: Option<u64>,
    ) -> DriverStatus {
        REGISTER_RUNNING_STACK.call_once(|| set_running_stack_fn(running_stack));
        let _active = ActiveWorkerGuard::enter(ptr::from_mut(worker));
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

    pub fn next_timer_deadline(&self) -> Option<u64> {
        let next = self.min_global_timer_deadline();
        (next != u64::MAX).then_some(next)
    }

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
        let _ = wp.expose_provenance();
        let _active = ActiveWorkerGuard::enter(wp);
        let worker_ptr = wp.cast::<c_void>();
        let base = unsafe { (*task).boot_fp };

        if unsafe { (*task).sp } == 0 {
            unsafe {
                (*wp).set_top_fp(base);
                (*wp).set_resume_value(Value::NULL);
            }
            if unsafe { (*task).is_finalizer } {
                let cleanup = unsafe { (*task).resume.take_raw() };
                if cleanup != 0 {
                    let cleanup: bex2_abi::CleanupFn = unsafe { std::mem::transmute(cleanup) };
                    let (_, instance) = value_to_parts(unsafe { (*task).boot_receiver });
                    #[allow(clippy::cast_possible_truncation)]
                    unsafe {
                        cleanup(worker_ptr, instance as usize as *mut u8);
                    }
                    if unsafe { (*wp).is_suspending() } {
                        unsafe {
                            (*wp).clear_suspending();
                            (*wp).set_resume_value(Value::NULL);
                        }
                        return;
                    }
                }
                unsafe { (*task).park_op = PARK_OP_FINALIZER_NEXT };
                return;
            }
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
            if unsafe { (*wp).is_suspending() } {
                unsafe {
                    (*wp).clear_suspending();
                    (*wp).set_resume_value(Value::NULL);
                }
                debug_assert!(
                    unsafe { (*task).sp != 0 && (*task).sp <= base },
                    "suspended without a frame"
                );
                return;
            }
            unsafe { (*task).park_op = PARK_OP_COMPLETE };
            return;
        }

        unsafe {
            let val = (*task).resume.take_value();
            (*wp).set_resume_value(val);
        }
        loop {
            let sp = unsafe { (*task).sp };
            if sp == base {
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
            let site_id = unsafe { ptr::read((sp + FRAME_SITE_OFFSET) as *const u32) };
            let Some(site) = lookup_site(site_id) else {
                panic!("stackless: frame at {sp:#x} has unregistered site {site_id}");
            };
            let frame_size = site.frame_size as usize;
            let thunk = site.resume_thunk;
            assert!(thunk != 0, "stackless: site {site_id} has no resume thunk");
            unsafe { (*wp).set_top_fp(sp) };
            unsafe { call_resume_thunk(worker_ptr, thunk, sp) };
            if unsafe { (*wp).is_suspending() } {
                unsafe {
                    (*wp).clear_suspending();
                    (*wp).set_resume_value(Value::NULL);
                }
                return;
            }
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

    pub unsafe fn spawn_program_init(
        &self,
        worker: &mut OSWorker,
        init: ProgramInitFn,
    ) -> Option<RootTaskId> {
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

    pub unsafe fn spawn_program_init_trampoline(
        &self,
        worker: &mut OSWorker,
        init: TrampolineFn,
    ) -> Option<RootTaskId> {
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
        unsafe {
            let t = &mut *task;
            t.is_root = true;
            t.boot_fn = boot_fn;
            t.boot_args_ptr = args_override.unwrap_or(args.as_ptr() as usize);
            t.boot_arg_count = args.len();
            t.boot_type_args_ptr = type_args.as_ptr() as usize;
            t.boot_type_arg_count = type_args.len();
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
            (!entry.task.is_null()).then_some((entry.task, entry.task_gen))
        };
        if let Some((task, expected_gen)) = cancel_target {
            let mut to_wake = Vec::new();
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

    pub(super) fn complete_stackless_root(&self, slot: usize, task: *mut BexTask) {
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

    pub fn pinned_values(&self, id: u64) -> Vec<Value> {
        let table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.pins.get(&id).cloned().unwrap_or_default()
    }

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

    pub fn unpin_values(&self, id: u64) -> Vec<Value> {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        table.pins.remove(&id).unwrap_or_default()
    }

    pub(super) unsafe fn visit_root_table(&self, visitor: &mut dyn RootVisitor) {
        let mut table = self
            .backend
            .roots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        unsafe { table.visit(visitor) };
    }

    pub fn stackless_unsupported(worker: &mut OSWorker, op: &'static str) {
        worker.throw_panic(RtPanic::UserPanic(op));
    }
}
