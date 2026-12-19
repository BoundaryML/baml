use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr::{self, NonNull},
    sync::{
        Arc, Mutex, RwLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering},
    },
    task::{Context, Poll},
};

#[cfg(not(stackless))]
pub use backend::StackfulInitOutcome;
use backend::{BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes};
use bex2_abi::{
    FUTURE_PENDING, OSWorker, RtPanic, Runtime, WellKnownClass, array_storage_data_ptr,
    instance_slots_ptr, lookup_class_cleanup, value_as_raw_ptr, value_layout,
};
use bex2_heap::{OnGcCompleteHook, RootVisitor, StackMaps, instance_to_value};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BoundMethodObject, ClosureObject, FUTURE_CANCELLED, FUTURE_ERROR,
    FUTURE_READY, FutureObject, InstanceObject, Object, ObjectHeaderFlags, ObjectLayout,
    RawFunctionObject, RealizedFunctionObject, RustInstanceObject, ThinPtr, Value,
};

use crate::{
    future::{
        AwaitAnyGroup, FutureCallbackFn, LOCAL_WAITER_CACHE_CAP, WAITER_KIND_AWAIT_ANY,
        WAITER_KIND_SINGLE, WaiterNode, WaiterPool, discard_unregistered_waiter,
        discard_unregistered_waiter_for_worker, future_mark_observed, future_read_settled,
        future_register_callback, future_settle_with_release, future_status,
        future_try_push_waiter, value_as_future,
    },
    park::{TIMER_SLOT_EXTERNAL, TimerEntry, TimerHandle, TimerHeap, TimerTarget},
    pkg_init::PackageInitTable,
    sync::{
        AtomicLockTable, AtomicWaitTicket, CancelNode, CancelTokenInner, ChannelInner,
        ChannelWaiter, PermitHandle, PermitHold, SemaphoreCoordinator, SemaphoreInner,
        TryRecvOutcome, TrySendOutcome, WaiterPollResult, snapshot_array_len_and_storage,
    },
    task::{
        ActiveWait, BexTask, BexTaskSlab, CHANNEL_WAIT_CLOSED, CHANNEL_WAIT_OK,
        CHANNEL_WAIT_TIMED_OUT, LOCAL_TASK_CACHE_CAP, NET_WAIT_CLOSED, NET_WAIT_READY,
        NET_WAIT_TIMED_OUT, NativeFutureHandle, NativeFutureTask, PARK_OP_ASYNC_AWAIT,
        PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_CHANNEL_WAIT,
        PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_IO_WAIT,
        PARK_OP_NET_WAIT, PARK_OP_NONE, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_YIELD,
        RunItem, TASK_DEAD, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE, TASK_RUNNING,
        catch_unwind_swallow, pack_state_gen, unpack_task_handle,
    },
};

#[cfg(not(stackless))]
#[path = "scheduler_stackful.rs"]
mod backend;
#[cfg(stackless)]
#[path = "stackless_driver.rs"]
mod backend;

pub use backend::monotonic_now_ns;
#[cfg(stackless)]
pub use backend::{DriverStatus, RootTaskId, RootTaskOutcome};

fn force_major_gc(worker: &mut OSWorker) {
    let heap = Arc::clone(worker.heap());
    let before_major = heap.major_collections();
    loop {
        let report = worker.collect_major(0);
        if (report.ran_collection && report.stats.is_major)
            || heap.major_collections() > before_major
        {
            break;
        }
    }
}

struct FinalizerEpochWaiter {
    target_epoch: u64,
    task: *mut BexTask,
    expected_gen: u32,
}

unsafe impl Send for FinalizerEpochWaiter {}

struct FinalizerState {
    task: AtomicPtr<BexTask>,
    init_lock: Mutex<()>,
    parked_on_queue: AtomicBool,
    waiters: Mutex<Vec<FinalizerEpochWaiter>>,
    drain_target_epoch: AtomicU64,
    drain_deadline_ns: AtomicU64,
}

impl FinalizerState {
    fn new() -> Self {
        Self {
            task: AtomicPtr::new(ptr::null_mut()),
            init_lock: Mutex::new(()),
            parked_on_queue: AtomicBool::new(false),
            waiters: Mutex::new(Vec::new()),
            drain_target_epoch: AtomicU64::new(0),
            drain_deadline_ns: AtomicU64::new(u64::MAX),
        }
    }
}

pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

pub type WakeGateWakeFn =
    unsafe extern "C" fn(gate: *const c_void, task: *mut c_void, expected_gen: u32);

pub type WakeGateDropFn = unsafe extern "C" fn(gate: *const c_void);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoPollerOps {
    pub poll_nonblocking: unsafe extern "C" fn(
        state: *mut c_void,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub poll_blocking: unsafe extern "C" fn(
        state: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    pub wake: unsafe extern "C" fn(state: *mut c_void),
    pub has_waiters: unsafe extern "C" fn(state: *mut c_void) -> u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetWaitOps {
    pub try_arm: unsafe extern "C" fn(
        poll_desc: *mut c_void,
        mode: u32,
        task: *mut BexTask,
        task_gen: u32,
        wake_gate: *const c_void,
        gate_wake: WakeGateWakeFn,
        gate_drop: WakeGateDropFn,
    ) -> i64,
    pub cancel_wait:
        unsafe extern "C" fn(poll_desc: *mut c_void, mode: u32, task: *mut BexTask, task_gen: u32),
}

pub const NATIVE_ASYNC_DONE: u64 = 0;
pub const NATIVE_ASYNC_WAIT: u64 = 1;
pub const NATIVE_ASYNC_THREW: u64 = 2;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct NativeAsyncOps {
    pub poll: unsafe extern "C" fn(
        worker: *mut OSWorker,
        op_ptr: *mut c_void,
        out_value: *mut Value,
    ) -> u64,
    pub drop_op: unsafe extern "C" fn(worker: *mut OSWorker, op_ptr: *mut c_void),
}

static GLOBAL_IO_POLLER_OPS: AtomicPtr<IoPollerOps> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_IO_POLLER_STATE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_IO_POLLER_INIT_LOCK: Mutex<()> = Mutex::new(());

static GLOBAL_NET_WAIT_OPS: AtomicPtr<NetWaitOps> = AtomicPtr::new(ptr::null_mut());
static GLOBAL_NATIVE_ASYNC_OPS: AtomicPtr<NativeAsyncOps> = AtomicPtr::new(ptr::null_mut());

pub type ExternalPumpFn = unsafe extern "C" fn() -> u8;

static HAS_EXTERNAL_PUMPS: AtomicBool = AtomicBool::new(false);
static EXTERNAL_PUMPS: Mutex<Vec<ExternalPumpFn>> = Mutex::new(Vec::new());

pub unsafe fn register_external_pump(pump: ExternalPumpFn) {
    let mut list = EXTERNAL_PUMPS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let addr = pump as usize;
    if !list.iter().any(|&p| p as usize == addr) {
        list.push(pump);
        HAS_EXTERNAL_PUMPS.store(true, Ordering::Release);
    }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_register_external_pump(pump: Option<ExternalPumpFn>) {
    if let Some(pump) = pump {
        unsafe { register_external_pump(pump) };
    }
}

pub type DiagnosticWriterFn = fn(line: &str);

static DIAGNOSTIC_WRITER: RwLock<Option<DiagnosticWriterFn>> = RwLock::new(None);

pub fn set_diagnostic_writer(writer: Option<DiagnosticWriterFn>) {
    *DIAGNOSTIC_WRITER
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = writer;
}

fn write_diagnostic(line: &str) {
    let writer = *DIAGNOSTIC_WRITER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match writer {
        Some(writer) => writer(line),
        #[allow(clippy::print_stderr)]
        None => eprintln!("{line}"),
    }
}

#[inline]
pub fn current_scheduler() -> Option<*const BexScheduler> {
    CURRENT_WORKER_SLOT.with(|c| c.get().map(|(sched, _)| sched))
}

pub unsafe fn wake_bex_task_global(task: *mut BexTask, expected_gen: u32) {
    if task.is_null() {
        return;
    }
    if let Some(sched_ptr) = current_scheduler() {
        let sched = unsafe { &*sched_ptr };
        sched.wake_task(task, expected_gen);
    }
}

unsafe extern "C" fn c_wake_gate_wake(gate: *const c_void, task: *mut c_void, expected_gen: u32) {
    if gate.is_null() || task.is_null() {
        return;
    }
    let gate_ref = unsafe { &*gate.cast::<SchedulerWakeGate>() };
    unsafe { gate_ref.wake_task(task.cast::<BexTask>(), expected_gen) };
}

unsafe extern "C" fn c_wake_gate_drop(gate: *const c_void) {
    if !gate.is_null() {
        unsafe { drop(Arc::from_raw(gate.cast::<SchedulerWakeGate>())) };
    }
}

pub fn register_io_poller(ops: &'static IoPollerOps, state: *mut c_void) -> bool {
    let _g = GLOBAL_IO_POLLER_INIT_LOCK.lock().unwrap();
    if !GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire).is_null() {
        return false;
    }
    GLOBAL_IO_POLLER_STATE.store(state, Ordering::Release);
    GLOBAL_IO_POLLER_OPS.store(ptr::from_ref(ops).cast_mut(), Ordering::SeqCst);
    if let Some(sched) = current_scheduler() {
        unsafe { (*sched).on_io_poller_registered() };
    }
    true
}

pub unsafe fn register_io_poller_raw(ops: *const IoPollerOps, state: *mut c_void) -> bool {
    if ops.is_null() {
        return false;
    }
    let _g = GLOBAL_IO_POLLER_INIT_LOCK.lock().unwrap();
    if !GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire).is_null() {
        return false;
    }
    GLOBAL_IO_POLLER_STATE.store(state, Ordering::Release);
    GLOBAL_IO_POLLER_OPS.store(ops.cast_mut(), Ordering::SeqCst);
    if let Some(sched) = current_scheduler() {
        unsafe { (*sched).on_io_poller_registered() };
    }
    true
}

#[inline]
pub fn io_poller_state() -> *mut c_void {
    GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire)
}

pub unsafe fn get_or_init_io_poller(
    init_fn: unsafe extern "C" fn() -> *mut c_void,
    ops: *const IoPollerOps,
) -> *mut c_void {
    let existing = GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let _g = GLOBAL_IO_POLLER_INIT_LOCK.lock().unwrap();
    let existing = GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire);
    if !existing.is_null() {
        return existing;
    }
    let state = unsafe { init_fn() };
    GLOBAL_IO_POLLER_STATE.store(state, Ordering::Release);
    if !ops.is_null() {
        GLOBAL_IO_POLLER_OPS.store(ops.cast_mut(), Ordering::SeqCst);
        if let Some(sched) = current_scheduler() {
            unsafe { (*sched).on_io_poller_registered() };
        }
    }
    state
}

pub unsafe fn register_net_wait_ops(ops: *const NetWaitOps) {
    if !ops.is_null() {
        GLOBAL_NET_WAIT_OPS.store(ops.cast_mut(), Ordering::Release);
    }
}

pub unsafe fn register_native_async_ops(ops: *const NativeAsyncOps) {
    if !ops.is_null() {
        GLOBAL_NATIVE_ASYNC_OPS.store(ops.cast_mut(), Ordering::Release);
    }
}

#[derive(Clone, Copy, Default)]
pub struct TelemetryHooks {
    pub on_worker_idle: Option<fn(worker: *mut OSWorker)>,
    pub on_task_spawn: Option<fn(parent: *mut BexTask, child: *mut BexTask)>,
    pub on_task_park: Option<fn(task: *mut BexTask)>,
    pub on_task_resume: Option<fn(task: *mut BexTask)>,
    pub on_gc_complete: Option<OnGcCompleteHook>,
}

thread_local! {
    static CURRENT_WORKER_SLOT: Cell<Option<(*const BexScheduler, usize)>> = const { Cell::new(None) };
}

struct WorkerSlotGuard {
    prev: Option<(*const BexScheduler, usize)>,
}

impl WorkerSlotGuard {
    fn enter(sched: *const BexScheduler, slot: usize) -> Self {
        let prev = CURRENT_WORKER_SLOT.with(|c| c.replace(Some((sched, slot))));
        Self { prev }
    }
}

impl Drop for WorkerSlotGuard {
    fn drop(&mut self) {
        CURRENT_WORKER_SLOT.with(|c| c.set(self.prev));
    }
}

struct WorkerLocalCaches {
    local_free_tasks: Vec<*mut BexTask>,
    local_free_waiters: Vec<*mut WaiterNode>,
    local_free_stacks: Vec<BexTaskStack>,
    #[allow(dead_code)]
    extra: backend::LocalCacheExtra,
}

impl WorkerLocalCaches {
    fn new(slot: usize) -> Self {
        Self {
            local_free_tasks: Vec::with_capacity(LOCAL_TASK_CACHE_CAP),
            local_free_waiters: Vec::with_capacity(LOCAL_WAITER_CACHE_CAP),
            local_free_stacks: Vec::with_capacity(LOCAL_STACK_CACHE_CAP),
            extra: backend::LocalCacheExtra::new(slot),
        }
    }
}

#[repr(C, align(128))]
struct WorkerSlot {
    #[allow(dead_code)]
    extra: backend::WorkerSlotExtra,
    timers: Mutex<TimerHeap>,
    next_deadline_ns: AtomicU64,
    run_start_ns: AtomicU64,
    preempt_requested: AtomicBool,
    local: RefCell<WorkerLocalCaches>,
}

unsafe impl Send for WorkerSlot {}
unsafe impl Sync for WorkerSlot {}

impl WorkerSlot {
    fn new(slot: usize) -> Self {
        Self {
            extra: backend::WorkerSlotExtra::new(),
            timers: Mutex::new(TimerHeap::new()),
            next_deadline_ns: AtomicU64::new(u64::MAX),
            run_start_ns: AtomicU64::new(0),
            preempt_requested: AtomicBool::new(false),
            local: RefCell::new(WorkerLocalCaches::new(slot)),
        }
    }
}

struct LiveNativeFutures {
    closed: bool,
    tasks: std::collections::HashSet<usize>,
}

pub struct SchedulerWakeGate {
    scheduler: RwLock<Option<*const BexScheduler>>,
    live_native_futures: Mutex<LiveNativeFutures>,
}

unsafe impl Send for SchedulerWakeGate {}
unsafe impl Sync for SchedulerWakeGate {}

impl SchedulerWakeGate {
    fn new_unlinked() -> Arc<Self> {
        Arc::new(Self {
            scheduler: RwLock::new(None),
            live_native_futures: Mutex::new(LiveNativeFutures {
                closed: false,
                tasks: std::collections::HashSet::new(),
            }),
        })
    }

    fn bind(&self, sched: *const BexScheduler) {
        *self.scheduler.write().unwrap() = Some(sched);
    }

    fn close(&self) {
        *self.scheduler.write().unwrap() = None;
    }

    pub(crate) fn register_native_future(&self, ptr: *mut NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        if !state.closed {
            state.tasks.insert(ptr as usize);
        }
    }

    pub(crate) fn unregister_native_future(&self, ptr: *mut NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        state.tasks.remove(&(ptr as usize));
    }

    fn close_and_drain_native_futures(&self) -> Vec<*mut NativeFutureTask> {
        let mut state = self.live_native_futures.lock().unwrap();
        state.closed = true;
        let tasks = std::mem::take(&mut state.tasks);
        let mut upgraded = Vec::with_capacity(tasks.len());
        for addr in tasks {
            let ptr = ptr::with_exposed_provenance_mut::<NativeFutureTask>(addr);
            if unsafe { NativeFutureTask::try_add_ref(ptr) } {
                upgraded.push(ptr);
            }
        }
        upgraded
    }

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

    pub unsafe fn wake_run_item(&self, item: RunItem) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            sched.wake_run_item(item);
            true
        } else {
            false
        }
    }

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

    pub unsafe fn arm_native_timer_cancellable(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> TimerHandle {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            sched.arm_native_timer_cancellable(deadline_ns, cb, ctx)
        } else {
            TimerHandle::NONE
        }
    }

    pub fn cancel_timer(&self, handle: TimerHandle) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            sched.cancel_timer(handle)
        } else {
            false
        }
    }

    pub unsafe fn spawn_native_future_cabi(
        &self,
        data: *mut c_void,
        poll_fn: CAbiNativeFuturePollFn,
        drop_fn: CAbiNativeFutureDropFn,
    ) -> *mut c_void {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            let sched = unsafe { &*sched_ptr };
            let handle = sched.spawn_native_future_ref(CAbiNativeFuture {
                data,
                poll_fn,
                drop_fn,
            });
            handle.into_raw()
        } else {
            let _ = catch_unwind_swallow(|| unsafe {
                drop_fn(data);
            });
            ptr::null_mut()
        }
    }
}

struct PollerClaimGuard<'a>(&'a AtomicBool);

impl<'a> PollerClaimGuard<'a> {
    #[inline]
    fn try_claim(flag: &'a AtomicBool) -> Option<Self> {
        flag.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()
            .map(|_| Self(flag))
    }
}

impl Drop for PollerClaimGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

pub struct BexScheduler {
    pub runtime: Arc<Runtime>,
    pub tasks: BexTaskSlab,
    pub stacks: BexStackArenaPool,
    pub waiters: WaiterPool,
    pub semaphores: Arc<SemaphoreCoordinator>,
    pub atomic_locks: AtomicLockTable,
    pub pkg_init: PackageInitTable,
    wake_gate: Arc<SchedulerWakeGate>,
    backend: backend::SchedulerBackend,

    max_workers: usize,
    migrate_stress: bool,
    workers: Vec<WorkerSlot>,

    external_timers: Mutex<TimerHeap>,
    external_next_deadline_ns: AtomicU64,
    next_timer_seq: AtomicU64,

    poller_claimed: AtomicBool,
    last_netpoll_ns: AtomicU64,

    local_io_poller_ops: AtomicPtr<IoPollerOps>,
    local_io_poller_state: AtomicPtr<c_void>,
    local_net_wait_ops: AtomicPtr<NetWaitOps>,

    shutdown: AtomicBool,
    finalizers: FinalizerState,
    telemetry_hooks: Mutex<TelemetryHooks>,
    has_telemetry_hooks: AtomicBool,
}

#[inline]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
const fn net_wait_status_word(code: i64) -> usize {
    code as usize
}

pub type Scheduler = BexScheduler;

unsafe impl Send for BexScheduler {}
unsafe impl Sync for BexScheduler {}

fn on_finalizers_enqueued_cb(context: *const c_void) {
    if context.is_null() {
        return;
    }
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    scheduler.wake_finalizer_task();
}

unsafe fn visit_scheduler_roots(
    context: *const c_void,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    if context.is_null() {
        return;
    }
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    unsafe {
        scheduler.tasks.visit_gc_roots(stack_maps, visitor);
        scheduler.pkg_init.visit_gc_roots(visitor);
        scheduler.visit_backend_gc_roots(visitor);
    }
}

struct PollDispatchCtx {
    sched: *const BexScheduler,
    push_to_global: bool,
    first_item: Option<RunItem>,
}

unsafe extern "C" fn io_poller_wake_callback(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
) {
    if sched_ctx.is_null() || item_raw.is_null() {
        return;
    }
    let ctx = unsafe { &mut *sched_ctx.cast::<PollDispatchCtx>() };
    let sched = unsafe { &*ctx.sched };
    let Some(item) = RunItem::from_raw(item_raw) else {
        return;
    };

    if let Some(task) = item.as_bex_task() {
        let self_gate = Arc::as_ptr(&sched.wake_gate).cast::<c_void>();
        if !owner_gate.is_null() && owner_gate != self_gate {
            let remote_gate = unsafe { &*owner_gate.cast::<SchedulerWakeGate>() };
            unsafe { remote_gate.wake_task(task, expected_gen) };
            return;
        }
        if !BexScheduler::try_claim_parked_task(task, expected_gen) {
            return;
        }
    }

    if !ctx.push_to_global && ctx.first_item.is_none() && !sched.migrate_stress {
        ctx.first_item = Some(item);
    } else {
        sched.push_global(item);
    }
}

impl BexScheduler {
    pub fn new(runtime: Arc<Runtime>) -> Arc<Self> {
        Self::with_worker_count(runtime, backend::default_worker_count())
    }

    pub fn with_worker_count(runtime: Arc<Runtime>, max_workers: usize) -> Arc<Self> {
        let max_workers = backend::normalize_worker_count(max_workers);
        let migrate_stress = backend::detect_migrate_stress();
        let workers = (0..max_workers).map(WorkerSlot::new).collect();
        let wake_gate = SchedulerWakeGate::new_unlinked();
        let sched = Arc::new(Self {
            runtime,
            tasks: BexTaskSlab::new(),
            stacks: BexStackArenaPool::new(task_stack_usable_bytes(), max_workers),
            waiters: WaiterPool::new(),
            semaphores: SemaphoreCoordinator::new(),
            atomic_locks: AtomicLockTable::new(),
            pkg_init: PackageInitTable::new(),
            wake_gate,
            backend: backend::SchedulerBackend::new(max_workers),
            max_workers,
            migrate_stress,
            workers,
            external_timers: Mutex::new(TimerHeap::new()),
            external_next_deadline_ns: AtomicU64::new(u64::MAX),
            next_timer_seq: AtomicU64::new(1),
            poller_claimed: AtomicBool::new(false),
            last_netpoll_ns: AtomicU64::new(0),
            local_io_poller_ops: AtomicPtr::new(ptr::null_mut()),
            local_io_poller_state: AtomicPtr::new(ptr::null_mut()),
            local_net_wait_ops: AtomicPtr::new(ptr::null_mut()),
            shutdown: AtomicBool::new(false),
            finalizers: FinalizerState::new(),
            telemetry_hooks: Mutex::new(TelemetryHooks::default()),
            has_telemetry_hooks: AtomicBool::new(false),
        });

        let raw_ptr = Arc::as_ptr(&sched).cast::<c_void>().cast_mut();
        sched.backend.bind_self(&sched);
        sched.wake_gate.bind(Arc::as_ptr(&sched));
        sched.runtime.scheduler.store(raw_ptr, Ordering::Release);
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

    #[inline]
    pub unsafe fn current_task_id(&self, task: *mut BexTask) -> u64 {
        if task.is_null() {
            return self.runtime.alloc_task_id();
        }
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
            Some(unsafe { &*ptr.cast::<Self>() })
        }
    }

    #[inline]
    pub fn current_worker_slot(&self) -> Option<usize> {
        let self_ptr = ptr::from_ref(self);
        CURRENT_WORKER_SLOT.with(|c| match c.get() {
            Some((s, slot)) if s == self_ptr => Some(slot),
            _ => None,
        })
    }

    #[inline]
    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    pub unsafe fn set_local_io_poller(&self, ops: *const IoPollerOps, state: *mut c_void) {
        self.local_io_poller_state.store(state, Ordering::Release);
        self.local_io_poller_ops
            .store(ops.cast_mut(), Ordering::SeqCst);
        self.on_io_poller_registered();
    }

    pub unsafe fn set_local_net_wait_ops(&self, ops: *const NetWaitOps) {
        self.local_net_wait_ops
            .store(ops.cast_mut(), Ordering::Release);
    }

    #[inline]
    fn active_io_poller(&self) -> Option<(&IoPollerOps, *mut c_void)> {
        let local_ops = self.local_io_poller_ops.load(Ordering::Acquire);
        if !local_ops.is_null() {
            let st = self.local_io_poller_state.load(Ordering::Acquire);
            return Some((unsafe { &*local_ops }, st));
        }
        let global_ops = GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire);
        if !global_ops.is_null() {
            let st = GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire);
            return Some((unsafe { &*global_ops }, st));
        }
        None
    }

    #[inline]
    fn active_net_wait_ops(&self) -> Option<&NetWaitOps> {
        let local = self.local_net_wait_ops.load(Ordering::Acquire);
        if !local.is_null() {
            return Some(unsafe { &*local });
        }
        let global = GLOBAL_NET_WAIT_OPS.load(Ordering::Acquire);
        if !global.is_null() {
            return Some(unsafe { &*global });
        }
        None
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
            self.tasks
                .try_allocate_for_worker(&mut local.local_free_tasks)
        } else {
            self.tasks.try_allocate()
        }
    }

    #[inline]
    unsafe fn free_task_fast(&self, slot: Option<usize>, task: *mut BexTask) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            unsafe {
                self.tasks
                    .free_for_worker(&mut local.local_free_tasks, task);
            };
        } else {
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
    }

    #[inline]
    fn acquire_waiter_fast(
        &self,
        slot: Option<usize>,
        kind: u32,
        target: usize,
        index_or_gen: u64,
    ) -> *mut WaiterNode {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            self.waiters.acquire_for_worker(
                &mut local.local_free_waiters,
                kind,
                target,
                index_or_gen,
            )
        } else {
            self.waiters.acquire(kind, target, index_or_gen)
        }
    }

    #[inline]
    unsafe fn release_waiter_fast(&self, slot: Option<usize>, node: *mut WaiterNode) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            unsafe {
                self.waiters
                    .release_for_worker(&mut local.local_free_waiters, node);
            }
        } else {
            unsafe { self.waiters.release(node) };
        }
    }

    #[inline]
    unsafe fn discard_unregistered_waiter_fast(&self, slot: Option<usize>, node: *mut WaiterNode) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            unsafe {
                discard_unregistered_waiter_for_worker(
                    &self.waiters,
                    &mut local.local_free_waiters,
                    node,
                );
            }
        } else {
            unsafe { discard_unregistered_waiter(&self.waiters, node) };
        }
    }

    #[inline]
    unsafe fn settle_future_fast(
        &self,
        slot: Option<usize>,
        future: *mut FutureObject,
        new_status: u64,
        value: Value,
        context: Value,
    ) -> bool {
        unsafe {
            future_settle_with_release(
                &self.runtime.heap,
                future,
                new_status,
                value,
                context,
                |w, g| self.wake_task(w, g),
                |node| self.release_waiter_fast(slot, node),
            )
        }
    }

    fn flush_worker_local_caches(&self, slot: usize) {
        let mut local = self.workers[slot].local.borrow_mut();
        let t_len = local.local_free_tasks.len();
        if t_len > 0 {
            self.tasks
                .spill_worker_cache(&mut local.local_free_tasks, t_len);
        }
        let w_len = local.local_free_waiters.len();
        if w_len > 0 {
            self.waiters
                .spill_worker_cache(&mut local.local_free_waiters, w_len);
        }
        let s_len = local.local_free_stacks.len();
        if s_len > 0 {
            self.stacks
                .spill_worker_cache(&mut local.local_free_stacks, s_len);
        }
    }

    #[inline]
    pub fn take_preempt_request(&self, worker: &OSWorker) -> bool {
        self.take_preempt_request_inner(worker, 0)
    }

    #[inline]
    pub fn take_preempt_request_from_anchor(&self, worker: &OSWorker) -> bool {
        self.take_preempt_request_inner(worker, 1)
    }

    #[inline]
    pub fn worker_should_yield(&self, worker: &OSWorker) -> bool {
        !worker.ext.current_task.is_null()
            && self
                .current_worker_slot()
                .is_some_and(|slot| self.should_yield(slot))
    }

    #[inline]
    fn take_preempt_request_inner(&self, worker: &OSWorker, max_rust_depth: u32) -> bool {
        if worker.ext.rust_depth > max_rust_depth || worker.ext.current_task.is_null() {
            return false;
        }
        let Some(slot) = self.current_worker_slot() else {
            return false;
        };
        let requested = self.workers[slot]
            .preempt_requested
            .swap(false, Ordering::AcqRel);
        requested || self.shutdown.load(Ordering::Acquire)
    }

    pub fn spawn_native_future<F>(self: &Arc<Self>, fut: F) -> NativeFutureHandle
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.ensure_workers_started();
        let (nf_ptr, handle) = NativeFutureTask::allocate(fut, self.wake_gate());
        self.wake_run_item(RunItem::from_native_future(nf_ptr));
        handle
    }

    pub fn spawn_native_future_ref<F>(&self, fut: F) -> NativeFutureHandle
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.ensure_workers_started();
        let (nf_ptr, handle) = NativeFutureTask::allocate(fut, self.wake_gate());
        self.wake_run_item(RunItem::from_native_future(nf_ptr));
        handle
    }

    pub unsafe fn register_future_callback(
        &self,
        future: *const FutureObject,
        cb: FutureCallbackFn,
        ctx: *mut c_void,
    ) -> bool {
        unsafe { future_register_callback(&self.waiters, future, cb, ctx) }
    }

    pub fn arm_native_timer(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) {
        let _ = self.arm_native_timer_cancellable(deadline_ns, cb, ctx);
    }

    pub fn arm_native_timer_cancellable(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> TimerHandle {
        let seq = self.next_timer_seq.fetch_add(1, Ordering::Relaxed);
        let entry = TimerEntry {
            deadline_ns,
            seq,
            target: TimerTarget::NativeCallback { cb, ctx },
        };
        self.arm_timer_entry(self.current_worker_slot(), entry)
    }

    pub fn cancel_timer(&self, handle: TimerHandle) -> bool {
        if !handle.is_valid() {
            return false;
        }
        let (worker_slot, slab_idx, expected_gen) = handle.unpack();
        if worker_slot == TIMER_SLOT_EXTERNAL {
            let mut heap = self.external_timers.lock().unwrap();
            let removed = heap.cancel(slab_idx, expected_gen).is_some();
            if removed {
                self.external_next_deadline_ns
                    .store(heap.peek_deadline(), Ordering::Release);
            }
            removed
        } else if let Some(ws) = self.workers.get(usize::from(worker_slot)) {
            let mut heap = ws.timers.lock().unwrap();
            let removed = heap.cancel(slab_idx, expected_gen).is_some();
            if removed {
                ws.next_deadline_ns
                    .store(heap.peek_deadline(), Ordering::Release);
            }
            removed
        } else {
            false
        }
    }

    pub fn set_static_pkg_count(&self, count: u32) {
        self.pkg_init.set_static_pkg_count(count);
    }

    pub fn allocate_dynamic_package_id(&self, has_own_init: bool) -> u32 {
        self.pkg_init.allocate_dynamic_package_id(has_own_init)
    }

    #[inline]
    pub(crate) fn apply_try_send_outcome(
        heap: &bex2_heap::Heap,
        channel: &ChannelInner,
        val: Value,
        outcome: TrySendOutcome,
    ) -> (u8, Option<(*mut BexTask, u32)>) {
        match outcome {
            TrySendOutcome::Sent {
                wake,
                stored_in_channel,
            } => {
                if stored_in_channel && val.is_object() {
                    unsafe { heap.mark_traced_payload_ref_dirty_if_nursery(channel, val) };
                }
                (CHANNEL_WAIT_OK, wake)
            }
            TrySendOutcome::Full => (CHANNEL_WAIT_TIMED_OUT, None),
            TrySendOutcome::Closed => (CHANNEL_WAIT_CLOSED, None),
        }
    }

    #[inline]
    pub(crate) fn apply_try_recv_outcome(
        heap: &bex2_heap::Heap,
        channel: &ChannelInner,
        outcome: TryRecvOutcome,
    ) -> (u8, Value, Option<(*mut BexTask, u32)>) {
        match outcome {
            TryRecvOutcome::Received {
                value,
                wake,
                refilled_val,
            } => {
                if let Some(rv) = refilled_val
                    && rv.is_object()
                {
                    unsafe { heap.mark_traced_payload_ref_dirty_if_nursery(channel, rv) };
                }
                (CHANNEL_WAIT_OK, value, wake)
            }
            TryRecvOutcome::Empty => (CHANNEL_WAIT_TIMED_OUT, Value::NULL, None),
            TryRecvOutcome::Closed => (CHANNEL_WAIT_CLOSED, Value::NULL, None),
        }
    }

    pub fn wake_finalizer_task(&self) {
        if !self.shutdown.load(Ordering::Acquire) {
            self.ensure_workers_started();
        }
        let mut run_finalizer_queue = self.finalizers.task.load(Ordering::Acquire);
        if run_finalizer_queue.is_null() {
            let guard = self.finalizers.init_lock.lock().unwrap();
            run_finalizer_queue = self.finalizers.task.load(Ordering::Acquire);
            if run_finalizer_queue.is_null() {
                let task = self.tasks.allocate();
                let stack = self.stacks.acquire_task_stack();
                unsafe {
                    (*task).is_finalizer = true;
                    (*task).in_finalizer_scope = true;
                    (*task).has_started = true;
                    backend::init_finalizer_stack(&mut *task, stack);
                }
                self.finalizers.task.store(task, Ordering::Release);
                drop(guard);
                self.wake_run_item(RunItem::from_bex_task(task));
                return;
            }
        }
        if self
            .finalizers
            .parked_on_queue
            .swap(false, Ordering::SeqCst)
        {
            let task_gen = unsafe { (*run_finalizer_queue).generation(Ordering::Acquire) };
            self.wake_task(run_finalizer_queue, task_gen);
        }
    }

    pub fn detach(&self) {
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
            self.run_task_step(slot, worker, task);
        } else if let Some(nf_ptr) = item.as_native_future() {
            self.run_native_future_step(slot, worker, nf_ptr);
        }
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
        let re_enqueue = worker.in_native(|| {
            unsafe { NativeFutureTask::poll_on_scheduler_stack(nf_ptr) }
        });
        if let Some(item) = re_enqueue {
            self.enqueue_run_item(slot, item);
        }
    }

    #[inline]
    pub fn enqueue_task(&self, slot: usize, task: *mut BexTask) {
        self.enqueue_run_item(slot, RunItem::from_bex_task(task));
    }

    fn try_poll_io_nonblocking(&self) -> Option<RunItem> {
        let (ops, state) = self.active_io_poller()?;
        if unsafe { (ops.has_waiters)(state) } == 0 {
            return None;
        }
        let _guard = PollerClaimGuard::try_claim(&self.poller_claimed)?;
        self.last_netpoll_ns
            .store(monotonic_now_ns(), Ordering::Relaxed);
        let mut ctx = PollDispatchCtx {
            sched: ptr::from_ref(self),
            push_to_global: false,
            first_item: None,
        };
        let _ = unsafe {
            (ops.poll_nonblocking)(
                state,
                io_poller_wake_callback,
                (&raw mut ctx).cast::<c_void>(),
            )
        };
        ctx.first_item
    }

    #[inline]
    pub(crate) fn try_claim_parked_task(task: *mut BexTask, expected_gen: u32) -> bool {
        if task.is_null() {
            return false;
        }
        let t = unsafe { &*task };
        let parked = pack_state_gen(TASK_PARKED, expected_gen);
        let runnable = pack_state_gen(TASK_RUNNABLE, expected_gen);
        let parking = pack_state_gen(TASK_PARKING, expected_gen);
        let notified = pack_state_gen(TASK_NOTIFIED, expected_gen);
        loop {
            let cur = t.state_and_gen.load(Ordering::SeqCst);
            if cur == parked {
                if t.state_and_gen
                    .compare_exchange_weak(parked, runnable, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    return true;
                }
            } else if cur == parking {
                if t.state_and_gen
                    .compare_exchange_weak(parking, notified, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    return false;
                }
            } else {
                return false;
            }
        }
    }

    pub(crate) fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if Self::try_claim_parked_task(task, expected_gen) {
            self.wake_run_item(RunItem::from_bex_task(task));
        }
    }

    #[inline]
    pub(crate) fn wake_run_item(&self, item: RunItem) {
        if let Some(slot) = self.current_worker_slot() {
            self.enqueue_run_item(slot, item);
        } else {
            self.push_global(item);
        }
    }

    pub fn fire_cancel_token(&self, token: &Arc<CancelTokenInner>) -> bool {
        let mut direct_tasks = Vec::new();
        let transitioned = token.fire(&mut direct_tasks);
        let mut to_wake = Vec::new();
        for (task, task_gen) in direct_tasks {
            if !task.is_null() {
                let node = unsafe { &raw mut (*task).cancel };
                unsafe { CancelNode::cancel_subtree(node, task_gen, &mut to_wake) };
            }
        }
        for (task, task_gen) in to_wake {
            self.wake_task(task, task_gen);
        }
        transitioned
    }

    #[inline]
    fn min_global_timer_deadline(&self) -> u64 {
        let mut min_ns = self.external_next_deadline_ns.load(Ordering::Acquire);
        let drain_deadline = self.finalizers.drain_deadline_ns.load(Ordering::Acquire);
        if drain_deadline < min_ns {
            min_ns = drain_deadline;
        }
        for ws in &self.workers {
            let d = ws.next_deadline_ns.load(Ordering::Acquire);
            if d < min_ns {
                min_ns = d;
            }
        }
        min_ns
    }

    pub fn poll_expired_timers(&self) {
        if let Some(slot) = self.current_worker_slot() {
            self.poll_worker_timers(slot);
        } else {
            let earliest = self.min_global_timer_deadline();
            if earliest == u64::MAX {
                return;
            }
            let now = monotonic_now_ns();
            if now < earliest {
                return;
            }
            for s in 0..self.max_workers {
                self.poll_worker_timers_with_now(s, now);
            }
            self.poll_external_timers_with_now(now);
        }
    }

    #[inline]
    fn poll_worker_timers(&self, slot: usize) {
        let next = self.workers[slot].next_deadline_ns.load(Ordering::Acquire);
        if next == u64::MAX {
            return;
        }
        let now = monotonic_now_ns();
        if now < next {
            return;
        }
        self.poll_worker_timers_with_now(slot, now);
    }

    fn poll_worker_timers_with_now(&self, slot: usize, now: u64) {
        let ws = &self.workers[slot];
        let next = ws.next_deadline_ns.load(Ordering::Acquire);
        if next == u64::MAX || now < next {
            return;
        }
        let mut expired = Vec::new();
        {
            let mut heap = ws.timers.lock().unwrap();
            let new_next = heap.drain_expired(now, &mut expired);
            ws.next_deadline_ns.store(new_next, Ordering::Release);
        }
        self.dispatch_expired_timers(&expired);
    }

    fn poll_external_timers_with_now(&self, now: u64) {
        let mut expired = Vec::new();
        {
            let mut heap = self.external_timers.lock().unwrap();
            let new_next = heap.drain_expired(now, &mut expired);
            self.external_next_deadline_ns
                .store(new_next, Ordering::Release);
        }
        self.dispatch_expired_timers(&expired);
    }

    fn dispatch_expired_timers(&self, expired: &[TimerTarget]) {
        for &target in expired {
            match target {
                TimerTarget::BexTask { task, task_gen } => self.wake_task(task, task_gen),
                TimerTarget::NativeCallback { cb, ctx } => {
                    unsafe { cb(ctx) };
                }
            }
        }
    }

    fn arm_timer_for_task(
        &self,
        slot: Option<usize>,
        deadline_ns: u64,
        task: *mut BexTask,
        task_gen: u32,
    ) -> TimerHandle {
        let seq = self.next_timer_seq.fetch_add(1, Ordering::Relaxed);
        let entry = TimerEntry {
            deadline_ns,
            seq,
            target: TimerTarget::BexTask { task, task_gen },
        };
        self.arm_timer_entry(slot, entry)
    }

    fn arm_timer_entry(&self, slot: Option<usize>, entry: TimerEntry) -> TimerHandle {
        let deadline_ns = entry.deadline_ns;
        let prev_global = self.min_global_timer_deadline();
        let (handle, became_earlier) = if let Some(s) = slot {
            let ws = &self.workers[s];
            let mut heap = ws.timers.lock().unwrap();
            let prev_local = heap.peek_deadline();
            let (slab_idx, generation) = heap.push(entry);
            let new_min = heap.peek_deadline();
            ws.next_deadline_ns.store(new_min, Ordering::Release);
            #[allow(clippy::cast_possible_truncation)]
            let handle = TimerHandle::pack(s as u8, slab_idx, generation);
            (
                handle,
                deadline_ns < prev_local && deadline_ns < prev_global,
            )
        } else {
            let mut heap = self.external_timers.lock().unwrap();
            let prev_ext = heap.peek_deadline();
            let (slab_idx, generation) = heap.push(entry);
            let new_min = heap.peek_deadline();
            self.external_next_deadline_ns
                .store(new_min, Ordering::Release);
            let handle = TimerHandle::pack(TIMER_SLOT_EXTERNAL, slab_idx, generation);
            (handle, deadline_ns < prev_ext && deadline_ns < prev_global)
        };
        if became_earlier {
            self.on_earlier_timer_armed();
        }
        handle
    }

    fn finish_pre_cancelled_future(&self, slot: Option<usize>, future_val: Value) -> Value {
        if let Some(fut) = value_as_future(future_val) {
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        future_val
    }

    pub unsafe fn spawn_closure_direct(
        &self,
        worker: &mut OSWorker,
        entry_val: Value,
        future_ty_val: Value,
    ) -> Value {
        let mark = worker.root_mark();
        let r_entry = worker.push_root(entry_val);
        let future = unsafe {
            self.spawn_child(worker, future_ty_val, |worker, child| {
                child.entry = worker.get_root(r_entry);
            })
        };
        worker.pop_roots_to(mark);
        future
    }

    pub unsafe fn spawn_call(
        &self,
        worker: &mut OSWorker,
        entry: *const u8,
        args: &[Value],
        type_args: &[Value],
    ) -> Value {
        let mark = worker.root_mark();
        for &arg in args.iter().chain(type_args) {
            worker.push_root(arg);
        }
        let (argc, total) = (args.len(), args.len() + type_args.len());
        let future = unsafe {
            self.spawn_child(worker, Value::NULL, |worker, child| {
                child.boot_args = (0..total).map(|i| worker.get_root(mark + i)).collect();
                child.boot_fn = entry as usize;
                child.boot_args_ptr = child.boot_args.as_ptr() as usize;
                child.boot_arg_count = argc;
                child.boot_type_args_ptr = child.boot_args[argc..].as_ptr() as usize;
                child.boot_type_arg_count = total - argc;
            })
        };
        worker.pop_roots_to(mark);
        future
    }

    unsafe fn spawn_child(
        &self,
        worker: &mut OSWorker,
        future_ty_val: Value,
        install: impl FnOnce(&OSWorker, &mut BexTask),
    ) -> Value {
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();

        if !parent.is_null() && unsafe { (*parent).shielded_depth == 0 && (*parent).is_cancelled() }
        {
            let ty_opt = extract_type_ptr(future_ty_val);
            let future_val = worker.alloc_future_val_typed(0, ty_opt);
            return self.finish_pre_cancelled_future(slot, future_val);
        }

        self.ensure_workers_started();

        let mark = worker.root_mark();
        let r_ty = worker.push_root(future_ty_val);

        let Some(child) = self.try_allocate_task_fast(slot) else {
            worker.pop_roots_to(mark);
            worker.throw_panic(RtPanic::AllocFailure("spawn failed: BexTaskSlab exhausted"));
            return Value::NULL;
        };
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        if !parent.is_null() && unsafe { (*parent).shielded_depth == 0 } {
            let parent_gen = unsafe { (*parent).generation(Ordering::Acquire) };
            let parent_node = unsafe { &raw mut (*parent).cancel };
            let child_node = unsafe { &raw mut (*child).cancel };
            already_cancelled = unsafe {
                CancelNode::link_child(
                    parent_node,
                    parent_gen,
                    child_node,
                    child_gen,
                    slot.unwrap_or(0),
                    &mut cancel_wakes,
                )
            };
        }
        for (w, g) in cancel_wakes {
            self.wake_task(w, g);
        }

        let ty_opt = extract_type_ptr(worker.get_root(r_ty));
        let future_val = worker.alloc_future_val_typed(child_handle, ty_opt);
        worker.pop_roots_to(mark);

        unsafe {
            (*child).future = future_val;
            install(worker, &mut *child);
            if !parent.is_null() && (*parent).in_finalizer_scope {
                (*child).in_finalizer_scope = true;
            }
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_task_spawn;
            if let Some(f) = hook {
                f(parent, child);
            }
        }

        if already_cancelled || unsafe { (*child).is_cancelled() } {
            let r_fut = worker.push_root(future_val);
            self.cancel_unstarted_task(slot, worker, child);
            let live_fut = worker.get_root(r_fut);
            worker.pop_roots_to(mark);
            return live_fut;
        }

        self.wake_run_item(RunItem::from_bex_task(child));
        future_val
    }

    pub unsafe fn spawn_plan_direct(
        &self,
        worker: &mut OSWorker,
        plan_val: Value,
        packed_slots: u64,
    ) -> Value {
        self.ensure_workers_started();
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();

        if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
            worker.throw_panic(RtPanic::UserPanic("spawn: invalid Plan object"));
            return Value::NULL;
        }

        let body_slot = (packed_slots & 0xFFFF) as usize;
        let sem_slot = ((packed_slots >> 16) & 0xFFFF) as usize;
        let tok_slot = ((packed_slots >> 32) & 0xFFFF) as usize;
        let root_slot = ((packed_slots >> 48) & 0xFFFF) as usize;

        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(plan_val)) };
        let sems_val = unsafe { (*slots.add(sem_slot)).get_relaxed() };
        let toks_val = unsafe { (*slots.add(tok_slot)).get_relaxed() };
        let root_val = unsafe { (*slots.add(root_slot)).get_relaxed() };
        let is_root_spawn = root_val.as_boolean().unwrap_or(false);

        let semaphores = extract_semaphores(sems_val);
        let cancel_tokens = extract_cancel_tokens(toks_val);

        let mark = worker.root_mark();
        let r_plan = worker.push_root(plan_val);

        let parent_already_cancelled = !is_root_spawn
            && !parent.is_null()
            && unsafe { (*parent).shielded_depth == 0 && (*parent).is_cancelled() };
        let token_already_cancelled = cancel_tokens.iter().any(|tok| tok.is_cancelled());
        if parent_already_cancelled || token_already_cancelled {
            let fut_ty = synthesize_future_ty_from_plan(worker, worker.get_root(r_plan));
            worker.pop_roots_to(mark);
            let future_val = worker.alloc_future_val_typed(0, fut_ty);
            return self.finish_pre_cancelled_future(slot, future_val);
        }

        let Some(child) = self.try_allocate_task_fast(slot) else {
            worker.pop_roots_to(mark);
            worker.throw_panic(RtPanic::AllocFailure("spawn failed: BexTaskSlab exhausted"));
            return Value::NULL;
        };
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        let child_node = unsafe { &raw mut (*child).cancel };
        if !is_root_spawn && !parent.is_null() && unsafe { (*parent).shielded_depth == 0 } {
            let parent_gen = unsafe { (*parent).generation(Ordering::Acquire) };
            let parent_node = unsafe { &raw mut (*parent).cancel };
            if unsafe {
                CancelNode::link_child(
                    parent_node,
                    parent_gen,
                    child_node,
                    child_gen,
                    slot.unwrap_or(0),
                    &mut cancel_wakes,
                )
            } {
                already_cancelled = true;
            }
        }
        for tok in &cancel_tokens {
            if unsafe {
                CancelNode::attach_ext_token(child_node, child_gen, tok, &mut cancel_wakes)
            } {
                already_cancelled = true;
            }
        }
        for (w, g) in cancel_wakes {
            self.wake_task(w, g);
        }

        let fut_ty = synthesize_future_ty_from_plan(worker, worker.get_root(r_plan));
        let future_val = worker.alloc_future_val_typed(child_handle, fut_ty);
        let live_plan = worker.get_root(r_plan);
        worker.pop_roots_to(mark);

        let live_slots = unsafe { instance_slots_ptr(value_as_raw_ptr(live_plan)) };
        let body_val = unsafe { (*live_slots.add(body_slot)).get_relaxed() };

        let child_ref = unsafe { &mut *child };
        child_ref.future = future_val;
        child_ref.entry = body_val;
        if !parent.is_null() && unsafe { (*parent).in_finalizer_scope } {
            child_ref.in_finalizer_scope = true;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_task_spawn;
            if let Some(f) = hook {
                f(parent, child);
            }
        }

        if already_cancelled || child_ref.is_cancelled() {
            let r_fut = worker.push_root(future_val);
            self.cancel_unstarted_task(slot, worker, child);
            let live_fut = worker.get_root(r_fut);
            worker.pop_roots_to(mark);
            return live_fut;
        }

        if !semaphores.is_empty() {
            child_ref.set_state(TASK_PARKING, Ordering::SeqCst);
            match self
                .semaphores
                .try_admit_spawn(&semaphores, child, child_gen)
            {
                Ok(held) => {
                    child_ref.held_semaphores = held;
                    child_ref.set_state(TASK_RUNNABLE, Ordering::Release);
                    self.wake_run_item(RunItem::from_bex_task(child));
                }
                Err((waiting, admitted)) => {
                    child_ref.active_wait = ActiveWait::SpawnSemaphores {
                        semaphores: waiting,
                        admitted: Arc::clone(&admitted),
                    };
                    if admitted.load(Ordering::SeqCst) || child_ref.is_cancelled() {
                        child_ref.set_state(TASK_RUNNABLE, Ordering::Release);
                        self.wake_run_item(RunItem::from_bex_task(child));
                    } else if !self.commit_park(child) {
                        self.wake_run_item(RunItem::from_bex_task(child));
                    }
                }
            }
        } else {
            self.wake_run_item(RunItem::from_bex_task(child));
        }

        future_val
    }

    fn run_task_step(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, task: *mut BexTask) {
        let ws = &self.workers[slot];
        let turn = backend::TaskTurn::begin(worker, ws);
        loop {
            let t = unsafe { &mut *task };

            if !matches!(t.active_wait, ActiveWait::None) {
                match self.resolve_active_wait(slot, worker, task) {
                    WaitResolution::Resume => {}
                    WaitResolution::ReParked | WaitResolution::FinishedCancelled => return,
                }
            }

            if !t.has_started {
                if t.is_cancelled() {
                    self.cancel_unstarted_task(Some(slot), worker, task);
                    return;
                }
                if !t.is_root {
                    if !self.prepare_spawned_task_boot(slot, worker, task) {
                        return;
                    }
                    match self.try_acquire_stack_fast(Some(slot)) {
                        Ok(stack) => backend::init_task_stack(t, stack),
                        Err(err) => {
                            let msg = worker
                                .alloc_string_val(&format!("failed to allocate task stack: {err}"));
                            let t = unsafe { &mut *task };
                            if let Some(fut) = value_as_future(t.future) {
                                unsafe {
                                    self.settle_future_fast(
                                        Some(slot),
                                        fut,
                                        FUTURE_ERROR,
                                        msg,
                                        Value::NULL,
                                    );
                                }
                            }
                            self.finish_and_free_spawned_task(Some(slot), task);
                            return;
                        }
                    }
                }
                if !self.ensure_root_stack(slot, worker, task) {
                    return;
                }
                unsafe { (*task).has_started = true };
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
            worker.ext.thrown_value = t.thrown_value;
            worker.ext.thrown_context = t.thrown_context;
            worker.ext.has_exception = t.has_exception;
            worker.ext.handling_ctx = t.handling_ctx;
            worker.ext.transfer_target = t.transfer_target;
            worker.ext.transfer_ctx = t.transfer_ctx;
            t.thrown_value = Value::NULL;
            t.thrown_context = Value::NULL;
            t.has_exception = 0;
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;
            ws.preempt_requested.store(false, Ordering::Relaxed);
            turn.mark_run_start(self, ws);
            worker.set_task_stack_limit(t.stack_limit);

            unsafe {
                self.execute_task_frames(worker, task);
            }
            let t = unsafe { &mut *task };

            ws.run_start_ns.store(0, Ordering::Release);
            ws.preempt_requested.store(false, Ordering::Relaxed);

            let op = t.park_op;
            t.park_op = PARK_OP_NONE;
            t.saved_anchor_head = worker.header.anchor_head.get();
            *worker.header.anchor_head = ptr::null_mut();
            t.thrown_value = worker.ext.thrown_value;
            t.thrown_context = worker.ext.thrown_context;
            t.has_exception = worker.ext.has_exception;
            t.handling_ctx = worker.ext.handling_ctx;
            t.transfer_target = worker.ext.transfer_target;
            t.transfer_ctx = worker.ext.transfer_ctx;
            worker.ext.thrown_value = Value::NULL;
            worker.ext.thrown_context = Value::NULL;
            worker.ext.has_exception = 0;
            worker.ext.handling_ctx = Value::NULL;
            worker.ext.transfer_target = Value::NULL;
            worker.ext.transfer_ctx = Value::NULL;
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
                        self.push_global(RunItem::from_bex_task(task));
                        return;
                    }
                    continue;
                }
                StepNext::YieldToScheduler => return,
            }
        }
    }

    fn prepare_spawned_task_boot(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        let t = unsafe { &mut *task };
        if t.boot_fn != 0 {
            return true;
        }
        let entry = t.entry;
        match unsafe { value_layout(entry) } {
            Some(ObjectLayout::Closure) => {
                let clo = unsafe { entry.as_object().cast::<ClosureObject>().as_ref() };
                t.boot_fn = clo.entry().as_ptr().as_ptr() as usize;
                t.boot_args_ptr = (&raw const t.entry) as usize;
                t.boot_arg_count = 1;
                true
            }
            Some(ObjectLayout::BoundMethod) => {
                let bm = unsafe { entry.as_object().cast::<BoundMethodObject>().as_ref() };
                t.boot_fn = bm.entry().as_ptr().as_ptr() as usize;
                t.boot_receiver = *bm.receiver();
                t.boot_args_ptr = (&raw const t.boot_receiver) as usize;
                t.boot_arg_count = 1;
                true
            }
            Some(ObjectLayout::RawFunction) => {
                let rf = value_as_raw_ptr(entry).cast::<RawFunctionObject>();
                t.boot_fn = unsafe { (*rf).entry.as_ptr().as_ptr() as usize };
                t.boot_args_ptr = 0;
                t.boot_arg_count = 0;
                true
            }
            Some(ObjectLayout::RealizedFunction) => {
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
                let t = unsafe { &mut *task };
                if let Some(fut) = value_as_future(t.future) {
                    unsafe {
                        self.settle_future_fast(Some(slot), fut, FUTURE_ERROR, exc, ctx);
                    }
                }
                self.finish_and_free_spawned_task(Some(slot), task);
                false
            }
        }
    }

    fn cancel_unstarted_task(
        &self,
        slot: Option<usize>,
        _worker: &mut OSWorker,
        task: *mut BexTask,
    ) {
        let t = unsafe { &mut *task };
        #[cfg(stackless)]
        if t.is_root {
            self.complete_stackless_root(slot.unwrap_or(0), task);
            return;
        }
        if let Some(fut) = value_as_future(t.future) {
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        self.finish_and_free_spawned_task(slot, task);
    }

    fn finish_task_cancel_node(&self, slot: Option<usize>, task: *mut BexTask) {
        let t = unsafe { &*task };
        let task_gen = t.generation(Ordering::Acquire);
        let node_ptr = (&raw const t.cancel).cast_mut();

        let outcome = unsafe {
            CancelNode::finish_node(node_ptr, || {
                t.set_state(TASK_DEAD, Ordering::SeqCst);
            })
        };

        for tok in &outcome.ext_tokens {
            tok.unregister_task(task, task_gen);
        }

        if !outcome.escaped_children.is_empty() && !outcome.was_cancelled {
            let mut wakes = Vec::new();
            let (gp, gp_gen) = outcome.grandparent;
            let worker_slot = slot.unwrap_or(0);
            for (child_node, child_gen) in outcome.escaped_children {
                if !gp.is_null() {
                    let _ = unsafe {
                        CancelNode::link_child(
                            gp,
                            gp_gen,
                            child_node,
                            child_gen,
                            worker_slot,
                            &mut wakes,
                        )
                    };
                }
                for tok in &outcome.ext_tokens {
                    let _ = unsafe {
                        CancelNode::attach_ext_token(child_node, child_gen, tok, &mut wakes)
                    };
                }
            }
            for (w, g) in wakes {
                self.wake_task(w, g);
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn release_task_resources(
        &self,
        slot: Option<usize>,
        task: *mut BexTask,
    ) -> (Vec<(*mut BexTask, u32)>, Vec<(*mut BexTask, u32)>) {
        self.finish_task_cancel_node(slot, task);

        let t = unsafe { &mut *task };
        let task_gen = t.generation(Ordering::Acquire);
        let sem_wakes = if !t.held_semaphores.is_empty() {
            let held_sems = std::mem::take(&mut t.held_semaphores);
            self.semaphores.release_spawn_semaphores(&held_sems)
        } else {
            Vec::new()
        };

        let atomic_wakes = if t.atomic_lock_depth > 0 {
            t.atomic_lock_depth = 0;
            self.atomic_locks.release_all_for_task(task, task_gen)
        } else {
            Vec::new()
        };

        if let Some(stack) = t.stack.take() {
            self.release_stack_fast(slot, stack);
        }
        (sem_wakes, atomic_wakes)
    }

    fn finish_and_free_spawned_task(&self, slot: Option<usize>, task: *mut BexTask) {
        let on_done = unsafe { (*task).on_done.take() };
        let (sem_wakes, atomic_wakes) = self.release_task_resources(slot, task);
        unsafe { self.free_task_fast(slot, task) };

        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        for (w, g) in atomic_wakes {
            self.wake_task(w, g);
        }
        if let Some(cb) = on_done {
            cb();
        }
    }

    fn resolve_active_wait(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> WaitResolution {
        let t = unsafe { &mut *task };
        let abandoned = self.is_root_abandoned(task);
        let wait = std::mem::replace(&mut t.active_wait, ActiveWait::None);
        match wait {
            ActiveWait::None => WaitResolution::Resume,
            ActiveWait::SpawnSemaphores {
                semaphores,
                admitted,
            } => {
                let task_gen = t.generation(Ordering::Acquire);
                if abandoned || t.is_cancelled() {
                    let wakes = self.semaphores.cancel_or_withdraw_spawn(
                        task,
                        task_gen,
                        &semaphores,
                        &admitted,
                    );
                    for (w, g) in wakes {
                        self.wake_task(w, g);
                    }
                    self.cancel_unstarted_task(Some(slot), worker, task);
                    WaitResolution::FinishedCancelled
                } else if admitted.load(Ordering::SeqCst) {
                    t.held_semaphores = semaphores;
                    WaitResolution::Resume
                } else {
                    t.set_state(TASK_PARKING, Ordering::SeqCst);
                    t.active_wait = ActiveWait::SpawnSemaphores {
                        semaphores,
                        admitted: Arc::clone(&admitted),
                    };
                    if admitted.load(Ordering::SeqCst) || abandoned || t.is_cancelled() {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        return self.resolve_active_wait(slot, worker, task);
                    }
                    if self.commit_park(task) {
                        WaitResolution::ReParked
                    } else {
                        self.resolve_active_wait(slot, worker, task)
                    }
                }
            }
            ActiveWait::SingleFuture { node, shielded } => {
                let shielded = shielded && !abandoned;
                unsafe { self.release_waiter_fast(Some(slot), node) };
                if let Some(fut) = value_as_future(t.park_val0) {
                    let status = unsafe { future_status(fut) };
                    if status != FUTURE_PENDING {
                        t.park_val0 = Value::NULL;
                        self.deliver_settled_future(worker, task, fut);
                        return WaitResolution::Resume;
                    }
                    if abandoned || (!shielded && t.is_cancelled()) {
                        t.park_val0 = Value::NULL;
                        Self::set_task_cancelled_exception(worker, task);
                        return WaitResolution::Resume;
                    }
                    if self.park_on_single_future(slot, worker, task, shielded) {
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
                let shielded = shielded && !abandoned;
                let winner = unsafe { (*group).winner() };
                if let Some(idx) = winner {
                    for n in nodes {
                        unsafe { self.release_waiter_fast(Some(slot), n) };
                    }
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::int(idx)) };
                    return WaitResolution::Resume;
                }
                if abandoned || (!shielded && t.is_cancelled()) {
                    for n in nodes {
                        unsafe { self.release_waiter_fast(Some(slot), n) };
                    }
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::AwaitAny {
                    group,
                    nodes,
                    shielded,
                };
                if unsafe { (*group).winner().is_some() }
                    || abandoned
                    || (!shielded && t.is_cancelled())
                {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(slot, worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(slot, worker, task)
                }
            }
            ActiveWait::Sleep {
                deadline_ns,
                timer,
                shielded,
            } => {
                let shielded = shielded && !abandoned;
                if abandoned || (!shielded && t.is_cancelled()) {
                    if let Some(h) = timer {
                        let _ = self.cancel_timer(h);
                    }
                    t.park_val0 = Value::NULL;
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                let now = monotonic_now_ns();
                if now >= deadline_ns {
                    if let Some(h) = timer {
                        let _ = self.cancel_timer(h);
                    }
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                let task_gen = t.generation(Ordering::Acquire);
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                let armed_timer = match timer {
                    Some(h) if h.is_valid() => Some(h),
                    _ => Some(self.arm_timer_for_task(Some(slot), deadline_ns, task, task_gen)),
                };
                t.active_wait = ActiveWait::Sleep {
                    deadline_ns,
                    timer: armed_timer,
                    shielded,
                };
                if abandoned || (!shielded && t.is_cancelled()) || monotonic_now_ns() >= deadline_ns
                {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(slot, worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(slot, worker, task)
                }
            }
            ActiveWait::IoWait { shielded } => {
                let shielded = shielded && !abandoned;
                if abandoned || (!shielded && t.is_cancelled()) {
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                if t.io_notified.load(Ordering::SeqCst) {
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::IoWait { shielded };
                if t.io_notified.load(Ordering::SeqCst)
                    || abandoned
                    || (!shielded && t.is_cancelled())
                {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(slot, worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(slot, worker, task)
                }
            }
            ActiveWait::AsyncOp { op_ptr, shielded } => {
                let shielded = shielded && !abandoned;
                match self.poll_async_op_on_scheduler_sp(slot, worker, task, op_ptr, shielded) {
                    StepNext::ContinueSameTask => WaitResolution::Resume,
                    StepNext::YieldToScheduler => WaitResolution::ReParked,
                }
            }
            ActiveWait::NetWait {
                poll_desc,
                mode,
                deadline_ns,
                timer,
                shielded,
            } => {
                let shielded = shielded && !abandoned;
                if let Some(h) = timer {
                    let _ = self.cancel_timer(h);
                }
                let task_gen = t.generation(Ordering::Acquire);
                if abandoned || (!shielded && t.is_cancelled()) {
                    if let Some(ops) = self.active_net_wait_ops() {
                        unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                    }
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                if deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns
                {
                    if let Some(ops) = self.active_net_wait_ops() {
                        unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                    }
                    unsafe {
                        t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_TIMED_OUT), 0);
                    }
                    return WaitResolution::Resume;
                }
                if let Some(ops) = self.active_net_wait_ops() {
                    unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                }
                unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_READY), 0) };
                WaitResolution::Resume
            }
            ActiveWait::AtomicLock { ticket, shielded } => {
                let shielded = shielded && !abandoned;
                if self.atomic_locks.is_granted(&ticket) {
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if abandoned || (!shielded && t.is_cancelled()) {
                    let wakes = self.atomic_locks.cancel_ticket(&ticket);
                    for (w, g) in wakes {
                        self.wake_task(w, g);
                    }
                    t.park_val0 = Value::NULL;
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::AtomicLock {
                    ticket: Arc::clone(&ticket),
                    shielded,
                };
                if self.atomic_locks.is_granted(&ticket)
                    || abandoned
                    || (!shielded && t.is_cancelled())
                {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(slot, worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(slot, worker, task)
                }
            }
            ActiveWait::SemaphorePermit { hold, shielded } => {
                let shielded = shielded && !abandoned;
                if hold.is_admitted() {
                    t.park_val0 = Value::NULL;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if abandoned || (!shielded && t.is_cancelled()) {
                    t.park_val0 = Value::NULL;
                    Self::set_task_cancelled_exception(worker, task);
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
                if already || hold.is_admitted() || abandoned || (!shielded && t.is_cancelled()) {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    return self.resolve_active_wait(slot, worker, task);
                }
                if self.commit_park(task) {
                    WaitResolution::ReParked
                } else {
                    self.resolve_active_wait(slot, worker, task)
                }
            }
            ActiveWait::FinalizerQueue => {
                self.finalizers
                    .parked_on_queue
                    .store(false, Ordering::SeqCst);
                match self.dispatch_or_park_finalizer(task) {
                    StepNext::ContinueSameTask => WaitResolution::Resume,
                    StepNext::YieldToScheduler => WaitResolution::ReParked,
                }
            }
            ActiveWait::FinalizerEpoch {
                target_epoch,
                shielded,
            } => {
                let shielded = shielded && !abandoned;
                let fq = self.runtime.heap.finalizer_queue();
                if fq.completed_epoch() >= target_epoch {
                    let task_gen = t.generation(Ordering::Acquire);
                    self.finalizers
                        .waiters
                        .lock()
                        .unwrap()
                        .retain(|w| !(w.task == task && w.expected_gen == task_gen));
                    unsafe { t.set_switch_frame_raw_result(0, 0) };
                    return WaitResolution::Resume;
                }
                if abandoned || (!shielded && t.is_cancelled()) {
                    let task_gen = t.generation(Ordering::Acquire);
                    self.finalizers
                        .waiters
                        .lock()
                        .unwrap()
                        .retain(|w| !(w.task == task && w.expected_gen == task_gen));
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                match self.park_on_finalizer_epoch(slot, worker, task, target_epoch, shielded) {
                    StepNext::ContinueSameTask => WaitResolution::Resume,
                    StepNext::YieldToScheduler => WaitResolution::ReParked,
                }
            }
            ActiveWait::ChannelWait {
                channel,
                waiter,
                is_send,
                deadline_ns,
                timer,
                shielded,
            } => {
                let shielded = shielded && !abandoned;
                let cancelled = abandoned || (!shielded && t.is_cancelled());
                let timed_out = deadline_ns != 0
                    && deadline_ns != u64::MAX
                    && monotonic_now_ns() >= deadline_ns;
                let poll =
                    unsafe { channel.poll_or_withdraw_waiter(&waiter, cancelled, timed_out) };
                if matches!(poll, WaiterPollResult::StillWaiting) {
                    return self.park_channel_waiter(
                        slot,
                        worker,
                        task,
                        channel,
                        waiter,
                        is_send,
                        deadline_ns,
                        timer,
                        shielded,
                    );
                }
                if let Some(h) = timer {
                    let _ = self.cancel_timer(h);
                }
                t.cached_channel_waiter = Some(waiter);
                match poll {
                    WaiterPollResult::Completed { value } => {
                        Self::finish_channel_wait(t, is_send, CHANNEL_WAIT_OK, value);
                    }
                    WaiterPollResult::Closed => {
                        Self::finish_channel_wait(t, is_send, CHANNEL_WAIT_CLOSED, Value::NULL);
                    }
                    WaiterPollResult::TimedOut => {
                        Self::finish_channel_wait(t, is_send, CHANNEL_WAIT_TIMED_OUT, Value::NULL);
                    }
                    WaiterPollResult::Cancelled => {
                        t.park_arg = usize::from(CHANNEL_WAIT_OK);
                        Self::set_task_cancelled_exception(worker, task);
                    }
                    WaiterPollResult::StillWaiting => unreachable!(),
                }
                WaitResolution::Resume
            }
        }
    }

    fn commit_park(&self, task: *mut BexTask) -> bool {
        let t = unsafe { &mut *task };
        if self.is_root_abandoned(task) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return false;
        }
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
                self.handle_complete(slot, worker, task);
                StepNext::YieldToScheduler
            }
            PARK_OP_AWAIT_SLOW => self.handle_await_slow(slot, worker, task),
            PARK_OP_AWAIT_ANY => self.handle_await_any(slot, worker, task),
            PARK_OP_SLEEP => self.handle_sleep(slot, worker, task),
            PARK_OP_IO_WAIT => self.handle_io_wait(slot, worker, task),
            PARK_OP_ASYNC_AWAIT => self.handle_async_await(slot, worker, task),
            PARK_OP_NET_WAIT => self.handle_net_wait(slot, worker, task),
            PARK_OP_YIELD => {
                let t = unsafe { &mut *task };
                unsafe { t.set_switch_frame_result(Value::NULL) };
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                self.push_global(RunItem::from_bex_task(task));
                StepNext::YieldToScheduler
            }
            PARK_OP_ATOMIC_WAIT => self.handle_atomic_wait(slot, worker, task),
            PARK_OP_SEMAPHORE_WAIT => self.handle_semaphore_wait(slot, worker, task),
            PARK_OP_FINALIZER_NEXT => self.handle_finalizer_next(task),
            PARK_OP_COLLECT_GARBAGE => self.handle_collect_garbage(slot, worker, task),
            PARK_OP_CHANNEL_WAIT => self.handle_channel_wait(slot, worker, task),
            other => panic!("bex2_scheduler: unknown ParkOp {other}"),
        }
    }

    fn handle_finalizer_next(&self, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        debug_assert!(t.is_finalizer);

        if t.active_finalizer_epoch != 0 {
            let swallowed_exc = t.has_exception != 0;
            if swallowed_exc {
                t.thrown_value = Value::NULL;
                t.thrown_context = Value::NULL;
                t.has_exception = 0;
            }
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;

            if t.atomic_lock_depth > 0 {
                let task_gen = t.generation(Ordering::Acquire);
                t.atomic_lock_depth = 0;
                let atomic_wakes = self.atomic_locks.release_all_for_task(task, task_gen);
                for (w, g) in atomic_wakes {
                    self.wake_task(w, g);
                }
            }

            t.boot_receiver = Value::NULL;
            let done_epoch = t.active_finalizer_epoch;
            t.active_finalizer_epoch = 0;
            self.complete_finalizer_epoch(done_epoch);

            if swallowed_exc {
                let _ = catch_unwind_swallow(|| {
                    write_diagnostic(
                        "baml: uncaught exception inside baml.Cleanup hook (swallowed)",
                    );
                });
            }
        }

        self.dispatch_or_park_finalizer(task)
    }

    fn complete_finalizer_epoch(&self, epoch: u64) {
        let completed = self.runtime.heap.finalizer_queue().mark_completed(epoch);
        let ready_waiters: Vec<(*mut BexTask, u32)> = {
            let mut waiters = self.finalizers.waiters.lock().unwrap();
            let mut ready = Vec::new();
            waiters.retain(|w| {
                if w.target_epoch <= completed {
                    ready.push((w.task, w.expected_gen));
                    false
                } else {
                    true
                }
            });
            ready
        };
        for (w, g) in ready_waiters {
            self.wake_task(w, g);
        }

        let drain_target = self.finalizers.drain_target_epoch.load(Ordering::SeqCst);
        if drain_target != 0 && completed >= drain_target {
            self.wake_all_workers();
        }
    }

    fn dispatch_or_park_finalizer(&self, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let fq = self.runtime.heap.finalizer_queue();

        loop {
            while let Some(item) = fq.pop() {
                let already_cleaned = unsafe { item.instance.cast::<Object>().as_ref() }
                    .flags()
                    .contains(ObjectHeaderFlags::CLEANED_UP);
                if already_cleaned {
                    self.complete_finalizer_epoch(item.epoch);
                    continue;
                }
                let cls_ref = unsafe { item.instance.as_ref().class().as_ref() };
                let Some(cleanup_fn) =
                    (unsafe { lookup_class_cleanup(cls_ref, item.cleanup_method_index) })
                else {
                    self.complete_finalizer_epoch(item.epoch);
                    continue;
                };

                t.boot_receiver = unsafe { instance_to_value(item.instance) };
                t.active_finalizer_epoch = item.epoch;
                unsafe { t.set_switch_frame_raw_result(cleanup_fn as usize, 0) };
                return StepNext::ContinueSameTask;
            }

            t.set_state(TASK_PARKING, Ordering::SeqCst);
            self.finalizers
                .parked_on_queue
                .store(true, Ordering::SeqCst);

            if !fq.is_empty() {
                self.finalizers
                    .parked_on_queue
                    .store(false, Ordering::SeqCst);
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                continue;
            }

            t.active_wait = ActiveWait::FinalizerQueue;
            if self.commit_park(task) {
                return StepNext::YieldToScheduler;
            }
            t.active_wait = ActiveWait::None;
            self.finalizers
                .parked_on_queue
                .store(false, Ordering::SeqCst);
        }
    }

    fn handle_collect_garbage(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let in_finalizer_scope = t.in_finalizer_scope;
        t.park_arg = 0;

        force_major_gc(worker);
        worker.in_native(|| self.runtime.heap.user_drops.finish());

        if in_finalizer_scope {
            unsafe { t.set_switch_frame_raw_result(0, 0) };
            return StepNext::ContinueSameTask;
        }

        let fq = self.runtime.heap.finalizer_queue();
        let target_epoch = fq.enqueued_epoch();
        if fq.completed_epoch() >= target_epoch {
            unsafe { t.set_switch_frame_raw_result(0, 0) };
            return StepNext::ContinueSameTask;
        }

        self.wake_finalizer_task();
        self.park_on_finalizer_epoch(slot, worker, task, target_epoch, shielded)
    }

    fn park_on_finalizer_epoch(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
        target_epoch: u64,
        shielded: bool,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let fq = self.runtime.heap.finalizer_queue();

        if fq.completed_epoch() >= target_epoch {
            unsafe { t.set_switch_frame_raw_result(0, 0) };
            return StepNext::ContinueSameTask;
        }
        if !shielded && t.is_cancelled() {
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        {
            let mut waiters = self.finalizers.waiters.lock().unwrap();
            if fq.completed_epoch() >= target_epoch {
                drop(waiters);
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                unsafe { t.set_switch_frame_raw_result(0, 0) };
                return StepNext::ContinueSameTask;
            }
            if !shielded && t.is_cancelled() {
                drop(waiters);
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                Self::set_task_cancelled_exception(worker, task);
                return StepNext::ContinueSameTask;
            }
            if !waiters
                .iter()
                .any(|w| w.task == task && w.expected_gen == task_gen)
            {
                waiters.push(FinalizerEpochWaiter {
                    target_epoch,
                    task,
                    expected_gen: task_gen,
                });
            }
        }
        t.active_wait = ActiveWait::FinalizerEpoch {
            target_epoch,
            shielded,
        };

        if fq.completed_epoch() >= target_epoch || (!shielded && t.is_cancelled()) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_complete(&self, slot: usize, _worker: &mut OSWorker, task: *mut BexTask) {
        let t = unsafe { &mut *task };
        if t.is_root {
            self.complete_root_task(slot, task);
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
                    self.settle_future_fast(Some(slot), fut, status, exc, ctx);
                }
            } else {
                let res = t.boot_out;
                unsafe {
                    self.settle_future_fast(Some(slot), fut, FUTURE_READY, res, Value::NULL);
                }
            }
        }
        self.finish_and_free_spawned_task(Some(slot), task);
    }

    fn handle_await_slow(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(fut) = value_as_future(t.park_val0) else {
            let cause = t.handling_ctx;
            t.park_val0 = Value::NULL;
            let (exc, ctx) = worker
                .build_panic_with_cause(RtPanic::UserPanic("await: expected Future value"), cause);
            let t = unsafe { &mut *task };
            t.thrown_value = exc;
            t.thrown_context = ctx;
            t.has_exception = 1;
            return StepNext::ContinueSameTask;
        };

        if unsafe { future_status(fut) } != FUTURE_PENDING {
            t.park_val0 = Value::NULL;
            self.deliver_settled_future(worker, task, fut);
            return StepNext::ContinueSameTask;
        }

        if !shielded && t.is_cancelled() {
            t.park_val0 = Value::NULL;
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        if self.park_on_single_future(slot, worker, task, shielded) {
            StepNext::YieldToScheduler
        } else {
            StepNext::ContinueSameTask
        }
    }

    fn park_on_single_future(
        &self,
        slot: usize,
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

        let node = self.acquire_waiter_fast(
            Some(slot),
            WAITER_KIND_SINGLE,
            task as usize,
            u64::from(task_gen),
        );
        if unsafe { future_try_push_waiter(fut, node) }.is_err() {
            unsafe { self.discard_unregistered_waiter_fast(Some(slot), node) };
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            t.park_val0 = Value::NULL;
            self.deliver_settled_future(worker, task, fut);
            return false;
        }

        t.active_wait = ActiveWait::SingleFuture { node, shielded };
        if (!shielded && t.is_cancelled()) || unsafe { future_status(fut) } != FUTURE_PENDING {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => true,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => false,
            };
        }

        if self.commit_park(task) {
            true
        } else {
            match self.resolve_active_wait(slot, worker, task) {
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
                let (exc, live_ctx) = if ctx.is_null() {
                    let cause = unsafe { (*task).handling_ctx };
                    let mark = worker.root_mark();
                    let r_val = worker.push_root(val);
                    let built_ctx = worker.build_error_context(val, cause);
                    let live_val = worker.get_root(r_val);
                    worker.pop_roots_to(mark);
                    (live_val, built_ctx)
                } else {
                    (val, ctx)
                };
                let t = unsafe { &mut *task };
                t.thrown_value = exc;
                t.thrown_context = live_ctx;
                t.has_exception = 1;
                unsafe { t.set_switch_frame_result(Value::NULL) };
            }
            FUTURE_CANCELLED => {
                let cause = unsafe { (*task).handling_ctx };
                let (exc, live_ctx) = if val.is_null() {
                    if ctx.is_null() {
                        worker.build_panic_with_cause(RtPanic::Cancelled("task cancelled"), cause)
                    } else {
                        let mark = worker.root_mark();
                        let r_ctx = worker.push_root(ctx);
                        let exc = self.alloc_cancelled_exception(worker);
                        let live_ctx = worker.get_root(r_ctx);
                        worker.pop_roots_to(mark);
                        (exc, live_ctx)
                    }
                } else if ctx.is_null() {
                    let mark = worker.root_mark();
                    let r_val = worker.push_root(val);
                    let built_ctx = worker.build_error_context(val, cause);
                    let live_val = worker.get_root(r_val);
                    worker.pop_roots_to(mark);
                    (live_val, built_ctx)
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

    fn handle_await_any(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let futures_val = t.park_val0;

        let mut futs: Vec<(usize, *mut FutureObject)> = Vec::new();
        if unsafe { value_layout(futures_val) } == Some(ObjectLayout::Array) {
            let arr = value_as_raw_ptr(futures_val).cast::<ArrayObject>();
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len > 0 {
                let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
                futs.reserve(len);
                let mut first_settled: Option<(u64, usize)> = None;
                for i in 0..len {
                    let elem = unsafe { (*data.add(i)).get_relaxed() };
                    if let Some(f) = value_as_future(elem) {
                        if unsafe { future_status(f) } != FUTURE_PENDING {
                            let seq = unsafe { crate::future::future_settle_seq(f) };
                            if first_settled.is_none_or(|(best, _)| seq < best) {
                                first_settled = Some((seq, i));
                            }
                            continue;
                        }
                        futs.push((i, f));
                    }
                }
                if let Some((_, i)) = first_settled {
                    t.park_val0 = Value::NULL;
                    #[allow(clippy::cast_possible_wrap)]
                    unsafe {
                        t.set_switch_frame_result(Value::int(i as i64));
                    }
                    return StepNext::ContinueSameTask;
                }
            }
        }

        if !shielded && t.is_cancelled() {
            t.park_val0 = Value::NULL;
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let group = AwaitAnyGroup::allocate(task, task_gen);
        let mut nodes = Vec::with_capacity(futs.len());
        for &(orig_idx, fut) in &futs {
            unsafe { (*group).add_ref() };
            let node = self.acquire_waiter_fast(
                Some(slot),
                WAITER_KIND_AWAIT_ANY,
                group as usize,
                orig_idx as u64,
            );
            if unsafe { future_try_push_waiter(fut, node) }.is_err() {
                #[allow(clippy::cast_possible_wrap)]
                let _ = unsafe { (*group).try_win(orig_idx as i64) };
                unsafe { self.discard_unregistered_waiter_fast(Some(slot), node) };
                break;
            }
            nodes.push(node);
        }

        if let Some(winner) = unsafe { (*group).winner() } {
            for n in nodes {
                unsafe { self.release_waiter_fast(Some(slot), n) };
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
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_sleep(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let delay_ns = extract_delay_nanos(t.park_val0);
        t.park_val0 = Value::NULL;

        if !shielded && t.is_cancelled() {
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }
        if delay_ns == 0 {
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }

        let deadline_ns = monotonic_now_ns().saturating_add(delay_ns);
        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        let timer = self.arm_timer_for_task(Some(slot), deadline_ns, task, task_gen);
        t.active_wait = ActiveWait::Sleep {
            deadline_ns,
            timer: Some(timer),
            shielded,
        };

        if (!shielded && t.is_cancelled()) || monotonic_now_ns() >= deadline_ns {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_io_wait(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_extra != 0 || t.shielded_depth > 0;
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        if !shielded && t.is_cancelled() {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            Self::set_task_cancelled_exception(worker, task);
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
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_async_await(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let op_ptr = t.park_arg as *mut c_void;
        let shielded = t.park_extra != 0 || t.shielded_depth > 0;
        t.park_arg = 0;
        t.park_extra = 0;
        self.poll_async_op_on_scheduler_sp(slot, worker, task, op_ptr, shielded)
    }

    fn poll_async_op_on_scheduler_sp(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op_ptr: *mut c_void,
        shielded: bool,
    ) -> StepNext {
        let ws = &self.workers[slot];
        *worker.ext.current_task = task.cast::<c_void>();
        ws.preempt_requested.store(false, Ordering::Relaxed);
        ws.run_start_ns.store(monotonic_now_ns(), Ordering::Release);

        let step = self.drive_async_op(slot, worker, task, op_ptr, shielded);

        ws.run_start_ns.store(0, Ordering::Release);
        ws.preempt_requested.store(false, Ordering::Relaxed);
        *worker.ext.current_task = ptr::null_mut();
        worker.set_task_stack_limit(ptr::null_mut());
        step
    }

    fn drive_async_op(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op_ptr: *mut c_void,
        shielded: bool,
    ) -> StepNext {
        if op_ptr.is_null() {
            let t = unsafe { &mut *task };
            unsafe { t.set_switch_frame_result(Value::NULL) };
            return StepNext::ContinueSameTask;
        }
        let ops_ptr = GLOBAL_NATIVE_ASYNC_OPS.load(Ordering::Acquire);
        assert!(
            !ops_ptr.is_null(),
            "baml_rt_async_await invoked before NativeAsyncOps were registered"
        );
        let ops = unsafe { &*ops_ptr };

        loop {
            let t = unsafe { &mut *task };
            if self.is_root_abandoned(task) || (!shielded && t.is_cancelled()) {
                unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
                Self::set_task_cancelled_exception(worker, task);
                return StepNext::ContinueSameTask;
            }

            t.io_notified.store(false, Ordering::SeqCst);

            let mut out_val = Value::NULL;
            worker.ext.handling_ctx = t.handling_ctx;
            t.handling_ctx = Value::NULL;
            let status = unsafe { (ops.poll)(ptr::from_mut(worker), op_ptr, &raw mut out_val) };
            unsafe { (*task).handling_ctx = worker.ext.handling_ctx };
            worker.ext.handling_ctx = Value::NULL;

            match status {
                NATIVE_ASYNC_DONE => {
                    let t = unsafe { &mut *task };
                    unsafe { t.set_switch_frame_result(out_val) };
                    return StepNext::ContinueSameTask;
                }
                NATIVE_ASYNC_THREW => {
                    let t = unsafe { &mut *task };
                    t.thrown_value = worker.ext.thrown_value;
                    t.thrown_context = worker.ext.thrown_context;
                    t.has_exception = worker.ext.has_exception;
                    worker.ext.thrown_value = Value::NULL;
                    worker.ext.thrown_context = Value::NULL;
                    worker.ext.has_exception = 0;
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return StepNext::ContinueSameTask;
                }
                _ => {
                    let t = unsafe { &mut *task };
                    if self.is_root_abandoned(task) || (!shielded && t.is_cancelled()) {
                        unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
                        Self::set_task_cancelled_exception(worker, task);
                        return StepNext::ContinueSameTask;
                    }
                    if t.io_notified.load(Ordering::SeqCst) {
                        if self.should_yield(slot) {
                            t.active_wait = ActiveWait::AsyncOp { op_ptr, shielded };
                            t.set_state(TASK_RUNNABLE, Ordering::Release);
                            self.push_global(RunItem::from_bex_task(task));
                            return StepNext::YieldToScheduler;
                        }
                        continue;
                    }

                    t.set_state(TASK_PARKING, Ordering::SeqCst);
                    if self.is_root_abandoned(task)
                        || (!shielded && t.is_cancelled())
                        || t.io_notified.load(Ordering::SeqCst)
                    {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        continue;
                    }
                    t.active_wait = ActiveWait::AsyncOp { op_ptr, shielded };
                    if self.commit_park(task) {
                        return StepNext::YieldToScheduler;
                    }
                    t.active_wait = ActiveWait::None;
                }
            }
        }
    }

    fn handle_net_wait(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        let t = unsafe { &mut *task };
        let poll_desc = t.park_arg as *mut c_void;
        let (mode, shielded) = backend::unpack_net_wait_extra(t.park_extra);
        let shielded = shielded || t.shielded_depth > 0;
        let deadline_ns = t.park_deadline_ns;
        t.park_arg = 0;
        t.park_extra = 0;
        t.park_deadline_ns = 0;

        if !shielded && t.is_cancelled() {
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }
        if deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns {
            unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_TIMED_OUT), 0) };
            return StepNext::ContinueSameTask;
        }
        let Some(ops) = self.active_net_wait_ops() else {
            unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_CLOSED), 0) };
            return StepNext::ContinueSameTask;
        };

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let wake_gate_raw = Arc::into_raw(self.wake_gate()).cast::<c_void>();
        let arm_rc = unsafe {
            (ops.try_arm)(
                poll_desc,
                mode,
                task,
                task_gen,
                wake_gate_raw,
                c_wake_gate_wake,
                c_wake_gate_drop,
            )
        };
        if arm_rc > 0 {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_READY), 0) };
            return StepNext::ContinueSameTask;
        }
        if arm_rc < 0 {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_CLOSED), 0) };
            return StepNext::ContinueSameTask;
        }

        let timer = if deadline_ns != 0 && deadline_ns != u64::MAX {
            Some(self.arm_timer_for_task(Some(slot), deadline_ns, task, task_gen))
        } else {
            None
        };

        t.active_wait = ActiveWait::NetWait {
            poll_desc,
            mode,
            deadline_ns,
            timer,
            shielded,
        };
        if (!shielded && t.is_cancelled())
            || (deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns)
        {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }

        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_atomic_wait(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(ticket) = extract_rust_handle_arc::<AtomicWaitTicket>(t.park_val0) else {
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
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        t.set_state(TASK_PARKING, Ordering::SeqCst);
        t.active_wait = ActiveWait::AtomicLock {
            ticket: Arc::clone(&ticket),
            shielded,
        };
        if self.atomic_locks.is_granted(&ticket) || (!shielded && t.is_cancelled()) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }
        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    fn handle_semaphore_wait(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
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
            Self::set_task_cancelled_exception(worker, task);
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
            return match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            };
        }
        if self.commit_park(task) {
            StepNext::YieldToScheduler
        } else {
            match self.resolve_active_wait(slot, worker, task) {
                WaitResolution::ReParked => StepNext::YieldToScheduler,
                WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                    StepNext::ContinueSameTask
                }
            }
        }
    }

    #[inline]
    fn finish_channel_wait(t: &mut BexTask, is_send: bool, status: u8, recv_val: Value) {
        t.park_arg = usize::from(status);
        unsafe {
            t.set_switch_frame_result(if is_send {
                Value::int(i64::from(status))
            } else {
                recv_val
            });
        }
    }

    #[inline]
    fn wake_channel_tasks(
        &self,
        wake: Option<(*mut BexTask, u32)>,
        skipped_wakes: Vec<(*mut BexTask, u32)>,
    ) {
        if let Some((wt, wg)) = wake {
            self.wake_task(wt, wg);
        }
        for (wt, wg) in skipped_wakes {
            self.wake_task(wt, wg);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn park_channel_waiter(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
        channel: Arc<ChannelInner>,
        waiter: Arc<ChannelWaiter>,
        is_send: bool,
        deadline_ns: u64,
        existing_timer: Option<TimerHandle>,
        shielded: bool,
    ) -> WaitResolution {
        let t = unsafe { &mut *task };
        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        let timer = if deadline_ns != 0 && deadline_ns != u64::MAX {
            match existing_timer {
                Some(h) if h.is_valid() => Some(h),
                _ => Some(self.arm_timer_for_task(Some(slot), deadline_ns, task, task_gen)),
            }
        } else {
            None
        };
        let waiter_ptr = Arc::as_ptr(&waiter);
        t.active_wait = ActiveWait::ChannelWait {
            channel,
            waiter,
            is_send,
            deadline_ns,
            timer,
            shielded,
        };
        if unsafe { (*waiter_ptr).is_done() }
            || (!shielded && t.is_cancelled())
            || (deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns)
        {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return self.resolve_active_wait(slot, worker, task);
        }
        if self.commit_park(task) {
            WaitResolution::ReParked
        } else {
            self.resolve_active_wait(slot, worker, task)
        }
    }

    fn handle_channel_wait(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        let t = unsafe { &mut *task };
        let ch_raw = t.park_arg;
        let flags = t.park_extra;
        let is_send = (flags & 1) != 0;
        let shielded = ((flags >> 1) & 1) != 0 || t.shielded_depth > 0;
        let deadline_ns = t.park_deadline_ns;
        let send_val = t.park_val0;
        t.park_val0 = Value::NULL;
        t.park_arg = 0;
        t.park_extra = 0;
        t.park_deadline_ns = 0;

        let Some(channel) = (unsafe { extract_channel_from_raw(ch_raw) }) else {
            Self::finish_channel_wait(t, is_send, CHANNEL_WAIT_CLOSED, Value::NULL);
            return StepNext::ContinueSameTask;
        };

        let already_expired =
            deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns;
        if !already_expired && !shielded && t.is_cancelled() {
            t.park_arg = usize::from(CHANNEL_WAIT_OK);
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let mut skipped_wakes = Vec::new();
        let waiter = if is_send {
            match channel.begin_send_wait(
                send_val,
                task,
                task_gen,
                deadline_ns,
                shielded,
                &mut t.cached_channel_waiter,
                &mut skipped_wakes,
            ) {
                Ok(outcome) => {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    let (st, wake) = Self::apply_try_send_outcome(
                        &self.runtime.heap,
                        &channel,
                        send_val,
                        outcome,
                    );
                    self.wake_channel_tasks(wake, skipped_wakes);
                    Self::finish_channel_wait(t, true, st, Value::NULL);
                    return StepNext::ContinueSameTask;
                }
                Err(w) => {
                    self.runtime
                        .heap
                        .mark_traced_arc_dirty_if_nursery(&channel, send_val);
                    self.wake_channel_tasks(None, skipped_wakes);
                    w
                }
            }
        } else {
            match channel.begin_recv_wait(
                task,
                task_gen,
                deadline_ns,
                shielded,
                &mut t.cached_channel_waiter,
                &mut skipped_wakes,
            ) {
                Ok(outcome) => {
                    t.set_state(TASK_RUNNABLE, Ordering::Release);
                    let (st, val, wake) =
                        Self::apply_try_recv_outcome(&self.runtime.heap, &channel, outcome);
                    self.wake_channel_tasks(wake, skipped_wakes);
                    Self::finish_channel_wait(t, false, st, val);
                    return StepNext::ContinueSameTask;
                }
                Err(w) => {
                    self.wake_channel_tasks(None, skipped_wakes);
                    w
                }
            }
        };

        match self.park_channel_waiter(
            slot,
            worker,
            task,
            channel,
            waiter,
            is_send,
            deadline_ns,
            None,
            shielded,
        ) {
            WaitResolution::ReParked => StepNext::YieldToScheduler,
            WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                StepNext::ContinueSameTask
            }
        }
    }

    pub fn alloc_cancelled_exception(&self, worker: &mut OSWorker) -> Value {
        worker.alloc_panic(RtPanic::Cancelled("task cancelled"))
    }

    fn set_task_cancelled_exception(worker: &mut OSWorker, task: *mut BexTask) {
        let cause = unsafe { (*task).handling_ctx };
        let (exc, ctx) = worker.build_panic_with_cause(RtPanic::Cancelled("task cancelled"), cause);
        let t = unsafe { &mut *task };
        t.thrown_value = exc;
        t.thrown_context = ctx;
        t.has_exception = 1;
        unsafe { t.set_switch_frame_result(Value::NULL) };
    }

    pub fn is_cancelled_exception(&self, exc: Value) -> bool {
        let Some(cls) = self.runtime.well_known_class(WellKnownClass::Cancelled) else {
            return false;
        };
        if unsafe { value_layout(exc) } == Some(ObjectLayout::Instance)
            && let Some(obj) = exc.as_ptr()
        {
            let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
            return *inst.class() == cls;
        }
        false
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
        let transitioned = unsafe {
            CancelNode::cancel_subtree(&raw mut (*task).cancel, expected_gen, &mut to_wake)
        };
        for (w, g) in to_wake {
            self.wake_task(w, g);
        }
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

        for nf in self.wake_gate.close_and_drain_native_futures() {
            unsafe {
                NativeFutureTask::cancel_on_shutdown(nf);
                NativeFutureTask::release_ref(nf);
            }
        }

        let run_finalizer_queue = self.finalizers.task.swap(ptr::null_mut(), Ordering::AcqRel);
        if !run_finalizer_queue.is_null() {
            if let Some(stack) = unsafe { (*run_finalizer_queue).stack.take() } {
                self.stacks.release(stack);
            }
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

        let native_ops = GLOBAL_NATIVE_ASYNC_OPS.load(Ordering::Acquire);
        if !native_ops.is_null() {
            unsafe {
                self.tasks.drain_active_async_ops((*native_ops).drop_op);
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
    YieldToScheduler,
}

pub type CAbiNativeFuturePollFn =
    unsafe extern "C" fn(data: *mut c_void, waker_data: *const c_void) -> u8;

pub type CAbiNativeFutureDropFn = unsafe extern "C" fn(data: *mut c_void);

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_clone(data: *const c_void) -> *const c_void {
    unsafe { NativeFutureTask::waker_clone_raw(data) }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_wake(data: *const c_void) {
    unsafe { NativeFutureTask::waker_wake_raw(data) };
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_wake_by_ref(data: *const c_void) {
    unsafe { NativeFutureTask::waker_wake_by_ref_raw(data) };
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_drop(data: *const c_void) {
    unsafe { NativeFutureTask::waker_drop_raw(data) };
}

struct CAbiNativeFuture {
    data: *mut c_void,
    poll_fn: CAbiNativeFuturePollFn,
    drop_fn: CAbiNativeFutureDropFn,
}

unsafe impl Send for CAbiNativeFuture {}

impl Future for CAbiNativeFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let waker = cx.waker();
        assert!(
            ptr::eq(waker.vtable(), NativeFutureTask::waker_vtable()),
            "CAbiNativeFuture must be polled by NativeFutureTask"
        );
        let waker_data = waker.data().cast::<c_void>();
        if unsafe { (self.poll_fn)(self.data, waker_data) } == 0 {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Drop for CAbiNativeFuture {
    fn drop(&mut self) {
        if !self.data.is_null() {
            let d = std::mem::replace(&mut self.data, ptr::null_mut());
            let drop_fn = self.drop_fn;
            let _ = catch_unwind_swallow(|| unsafe {
                drop_fn(d);
            });
        }
    }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_native_future(
    worker: *mut OSWorker,
    data: *mut c_void,
    poll_fn: CAbiNativeFuturePollFn,
    drop_fn: CAbiNativeFutureDropFn,
) -> *mut c_void {
    let sched_opt = if !worker.is_null() {
        BexScheduler::from_worker(unsafe { &*worker })
    } else {
        current_scheduler().map(|p| unsafe { &*p })
    };
    let Some(sched) = sched_opt else {
        let _ = catch_unwind_swallow(|| unsafe {
            drop_fn(data);
        });
        return ptr::null_mut();
    };
    let handle = sched.spawn_native_future_ref(CAbiNativeFuture {
        data,
        poll_fn,
        drop_fn,
    });
    handle.into_raw()
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_native_future_on_gate(
    gate: *const c_void,
    data: *mut c_void,
    poll_fn: CAbiNativeFuturePollFn,
    drop_fn: CAbiNativeFutureDropFn,
) -> *mut c_void {
    if let Some(sched_ptr) = current_scheduler() {
        let sched = unsafe { &*sched_ptr };
        let handle = sched.spawn_native_future_ref(CAbiNativeFuture {
            data,
            poll_fn,
            drop_fn,
        });
        return handle.into_raw();
    }
    if !gate.is_null() {
        let wake_gate = unsafe { &*gate.cast::<SchedulerWakeGate>() };
        return unsafe { wake_gate.spawn_native_future_cabi(data, poll_fn, drop_fn) };
    }
    let _ = catch_unwind_swallow(|| unsafe {
        drop_fn(data);
    });
    ptr::null_mut()
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_current_wake_gate() -> *const c_void {
    let Some(sched_ptr) = current_scheduler() else {
        return ptr::null();
    };
    let sched = unsafe { &*sched_ptr };
    Arc::into_raw(sched.wake_gate()).cast::<c_void>()
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_clone_wake_gate(gate: *const c_void) -> *const c_void {
    if gate.is_null() {
        return ptr::null();
    }
    let ptr = gate.cast::<SchedulerWakeGate>();
    unsafe { Arc::increment_strong_count(ptr) };
    gate
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_wake_gate(gate: *const c_void) {
    if !gate.is_null() {
        unsafe { drop(Arc::from_raw(gate.cast::<SchedulerWakeGate>())) };
    }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_arm_native_timer_cancellable(
    worker: *mut OSWorker,
    wake_gate: *const c_void,
    deadline_ns: u64,
    cb: unsafe extern "C" fn(*mut c_void),
    ctx: *mut c_void,
) -> u64 {
    if !worker.is_null()
        && let Some(sched) = BexScheduler::from_worker(unsafe { &*worker })
    {
        return sched.arm_native_timer_cancellable(deadline_ns, cb, ctx).0;
    }
    if let Some(sched_ptr) = current_scheduler() {
        let sched = unsafe { &*sched_ptr };
        return sched.arm_native_timer_cancellable(deadline_ns, cb, ctx).0;
    }
    if !wake_gate.is_null() {
        let gate = unsafe { &*wake_gate.cast::<SchedulerWakeGate>() };
        return unsafe { gate.arm_native_timer_cancellable(deadline_ns, cb, ctx) }.0;
    }
    0
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_native_timer(
    worker: *mut OSWorker,
    wake_gate: *const c_void,
    handle: u64,
) -> u8 {
    let h = TimerHandle(handle);
    if !h.is_valid() {
        return 0;
    }
    if !worker.is_null()
        && let Some(sched) = BexScheduler::from_worker(unsafe { &*worker })
    {
        return u8::from(sched.cancel_timer(h));
    }
    if let Some(sched_ptr) = current_scheduler() {
        let sched = unsafe { &*sched_ptr };
        return u8::from(sched.cancel_timer(h));
    }
    if !wake_gate.is_null() {
        let gate = unsafe { &*wake_gate.cast::<SchedulerWakeGate>() };
        return u8::from(gate.cancel_timer(h));
    }
    0
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_native_future(handle: *mut c_void) {
    if !handle.is_null() {
        unsafe { NativeFutureTask::cancel_raw(handle.cast::<NativeFutureTask>()) };
    }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_native_future_handle(handle: *mut c_void) {
    if !handle.is_null() {
        unsafe { drop(NativeFutureHandle::from_raw(handle)) };
    }
}

#[inline]
unsafe fn extract_rust_payload_ptr<T: Send + Sync + 'static>(
    obj: ThinPtr<Object>,
    expected_vtable: &'static bex2_heap_types::RustPayloadVTable,
) -> Option<*const T> {
    if unsafe { obj.as_ref() }.layout() != ObjectLayout::RustInstance {
        return None;
    }
    let payload = unsafe { obj.cast::<RustInstanceObject>().as_ref() }.payload();
    let vtable = payload.vtable()?;
    if !ptr::eq(vtable, expected_vtable) && (vtable.type_id)() != std::any::TypeId::of::<T>() {
        return None;
    }
    let raw = payload.data().cast::<T>().cast_const();
    (!raw.is_null()).then_some(raw)
}

#[inline]
pub unsafe fn extract_rust_handle_ref<'a, T: Send + Sync + 'static>(
    val: Value,
    expected_vtable: &'static bex2_heap_types::RustPayloadVTable,
) -> Option<&'a T> {
    let raw = unsafe { extract_rust_payload_ptr::<T>(val.as_ptr()?, expected_vtable)? };
    Some(unsafe { &*raw })
}

pub fn extract_rust_handle_arc<T: Send + Sync + 'static>(val: Value) -> Option<Arc<T>> {
    let raw = unsafe {
        extract_rust_payload_ptr::<T>(val.as_ptr()?, bex2_heap_types::arc_payload_vtable::<T>())?
    };
    unsafe {
        Arc::increment_strong_count(raw);
        Some(Arc::from_raw(raw))
    }
}

pub(crate) unsafe fn extract_channel_from_raw(raw: usize) -> Option<Arc<ChannelInner>> {
    let obj = unsafe { ThinPtr::<Object>::from_addr(NonNull::new(raw as *mut ())?) };
    let data = unsafe {
        extract_rust_payload_ptr::<ChannelInner>(
            obj,
            bex2_heap_types::arc_payload_vtable_traced::<ChannelInner>(),
        )?
    };
    unsafe {
        Arc::increment_strong_count(data);
        Some(Arc::from_raw(data))
    }
}

pub fn extract_permit_hold(val: Value) -> Option<Arc<PermitHold>> {
    let handle = extract_rust_handle_arc::<PermitHandle>(val)?;
    Some(Arc::clone(handle.hold()))
}

fn extract_semaphores(arr_val: Value) -> Vec<Arc<SemaphoreInner>> {
    let mut out = Vec::new();
    if unsafe { value_layout(arr_val) } != Some(ObjectLayout::Array) {
        return out;
    }
    let arr = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 {
        return out;
    }
    let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
    out.reserve(len);
    for i in 0..len {
        let elem = unsafe { (*data.add(i)).get_relaxed() };
        if let Some(sem) = extract_rust_handle_arc::<SemaphoreInner>(elem) {
            out.push(sem);
        }
    }
    out
}

fn extract_cancel_tokens(arr_val: Value) -> Vec<Arc<CancelTokenInner>> {
    let mut out = Vec::new();
    if unsafe { value_layout(arr_val) } != Some(ObjectLayout::Array) {
        return out;
    }
    let arr = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
    let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
    if len == 0 {
        return out;
    }
    let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
    out.reserve(len);
    for i in 0..len {
        let elem = unsafe { (*data.add(i)).get_relaxed() };
        if let Some(tok) = extract_rust_handle_arc::<CancelTokenInner>(elem) {
            out.push(tok);
        }
    }
    out
}

pub fn extract_delay_nanos(val: Value) -> u64 {
    if let Some(n) = val.as_int() {
        return if n <= 0 { 0 } else { n as u64 };
    }
    if unsafe { value_layout(val) } == Some(ObjectLayout::BigInt)
        && let Some(obj) = val.as_ptr()
    {
        let bi = unsafe { obj.cast::<BigIntObject>().as_ref() };
        let limbs = bi.limbs();
        if limbs.is_empty() {
            return 0;
        }
        if (limbs[limbs.len() - 1] >> 63) != 0 {
            return 0;
        }
        return match limbs {
            [lo] => *lo,
            [lo, 0] => *lo,
            _ => u64::MAX,
        };
    }
    0
}

pub unsafe fn wake_task_from_io(runtime: *const Runtime, task: *mut BexTask, expected_gen: u32) {
    if runtime.is_null() || task.is_null() {
        return;
    }
    let sched_ptr = unsafe { (*runtime).scheduler.load(Ordering::Acquire) };
    if !sched_ptr.is_null() {
        let sched = unsafe { &*sched_ptr.cast::<BexScheduler>() };
        unsafe { sched.wake_gate.wake_task_from_io(task, expected_gen) };
    }
}

#[inline]
fn extract_type_ptr(val: Value) -> Option<ThinPtr<bex2_heap_types::TypeObject>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Type) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    NonNull::new(raw.cast()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

fn synthesize_future_ty_from_plan(
    worker: &mut OSWorker,
    plan_val: Value,
) -> Option<ThinPtr<bex2_heap_types::TypeObject>> {
    if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let raw = value_as_raw_ptr(plan_val);
    let inst = unsafe {
        ThinPtr::<bex2_heap_types::InstanceObject>::from_addr(NonNull::new_unchecked(raw.cast()))
    };
    if usize::from(unsafe { *inst.as_ref().type_args() }) < 2 {
        return None;
    }
    let slots = unsafe { instance_slots_ptr(raw) };
    let ok_ty = extract_type_ptr(unsafe { (*slots.add(0)).get_relaxed() })?;
    let err_ty = extract_type_ptr(unsafe { (*slots.add(1)).get_relaxed() })?;
    Some(worker.alloc_future_ty_from_parts(ok_ty, err_ty))
}

#[cfg(test)]
mod diagnostic_tests {
    use std::sync::Mutex;

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn record(line: &str) {
        LINES.lock().unwrap().push(line.to_owned());
    }

    #[test]
    fn diagnostics_go_to_the_registered_writer() {
        super::set_diagnostic_writer(Some(record));
        super::write_diagnostic("first");
        super::set_diagnostic_writer(None);
        super::write_diagnostic("second");
        assert_eq!(*LINES.lock().unwrap(), ["first"]);
    }
}
