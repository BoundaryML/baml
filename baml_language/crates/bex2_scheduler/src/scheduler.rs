use std::{
    cell::{Cell, RefCell},
    ffi::c_void,
    future::Future,
    pin::Pin,
    ptr::{self, NonNull},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, Poll},
};

#[cfg(not(stackless))]
pub use backend::StackfulInitOutcome;
use backend::{BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes};
use bex2_abi::{
    FUTURE_PENDING, OSWorker, RtPanic, Runtime, TAG_OBJ_TYPE, WellKnownClass,
    array_storage_data_ptr, instance_slots_ptr, lookup_class_drop_hook, value_as_raw_ptr,
    value_layout,
};
use bex2_heap::{OnGcCompleteHook, RootVisitor, StackMaps, instance_to_value};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BoundMethodObject, ClosureObject, FUTURE_CANCELLED, FUTURE_ERROR,
    FUTURE_READY, FutureObject, HostClosureObject, InstanceObject, Object, ObjectHeaderFlags,
    ObjectLayout, RawFunctionObject, RealizedFunctionObject, RustInstanceObject, ThinPtr,
    TypeObject, Value,
};

use crate::{
    future::{
        AwaitAnyGroup, FutureCallbackFn, LOCAL_WAITER_CACHE_CAP, WAITER_KIND_AWAIT_ANY,
        WAITER_KIND_SINGLE, WaiterNode, WaiterPool, discard_unregistered_waiter,
        discard_unregistered_waiter_for_worker, future_is_observed, future_mark_observed,
        future_read_settled, future_register_callback, future_settle_with_release, future_status,
        future_take_dropped_handle_payload, future_try_push_waiter, value_as_future,
    },
    park::{TIMER_SLOT_EXTERNAL, TimerEntry, TimerHandle, TimerHeap, TimerTarget},
    pkg_init::PackageInitTable,
    sync::{
        CancelNode, CancelTokenInner, ChannelInner, ChannelWaiter, MutexError, MutexInner,
        MutexWaitPoll, MutexWaiter, PermitHandle, PermitHold, SemaphoreCoordinator, SemaphoreInner,
        TryRecvOutcome, TrySendOutcome, WaiterPollResult, snapshot_array_len_and_storage,
    },
    task::{
        ActiveWait, BexTask, BexTaskRef, BexTaskSlab, BootSlots, CHANNEL_WAIT_CLOSED,
        CHANNEL_WAIT_OK, CHANNEL_WAIT_TIMED_OUT, LOCAL_TASK_CACHE_CAP, NET_WAIT_CLOSED,
        NET_WAIT_READY, NET_WAIT_TIMED_OUT, NativeFutureHandle, NativeFutureTask,
        PARK_OP_ASYNC_AWAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_CHANNEL_WAIT,
        PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_IO_WAIT,
        PARK_OP_MUTEX_WAIT, PARK_OP_NET_WAIT, PARK_OP_NONE, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
        PARK_OP_YIELD, RootCall, RootCallEnd, RunItem, TASK_DEAD, TASK_NOTIFIED, TASK_PARKED,
        TASK_PARKING, TASK_RUNNABLE, TASK_RUNNING, catch_unwind_swallow, pack_state_gen,
        unpack_task_handle,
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

#[inline]
#[cfg(not(stackless))]
fn capture_spawn_site(worker: &OSWorker) -> usize {
    let seg = worker.header.anchor_head.get();
    if seg.is_null() {
        0
    } else {
        // SAFETY: `worker` is anchored at this `Anchored` runtime call.
        unsafe { (*seg).anchor_pc.get() }
    }
}

#[inline]
#[cfg(stackless)]
fn capture_spawn_site(worker: &OSWorker) -> usize {
    let top_fp = worker.ext.top_fp.get();
    let task = worker.ext.current_task.get().cast::<BexTask>();
    if top_fp != 0
        && !task.is_null()
        && top_fp < unsafe { (*task).boot_fp }
        && top_fp.is_multiple_of(bex2_heap::FRAME_ALIGN)
    {
        // SAFETY: `top_fp` points to the active compiled frame with a site ID at offset 0.
        unsafe { ((top_fp + bex2_heap::FRAME_SITE_OFFSET) as *const u32).read() as usize }
    } else {
        0
    }
}

#[inline]
fn is_potentially_droppable_orphan(val: Value) -> bool {
    if val.is_borrowed() || !val.is_object() {
        return false;
    }
    // SAFETY: `val.is_object()` guarantees a valid object header.
    matches!(
        unsafe { value_layout(val) },
        Some(
            ObjectLayout::Instance
                | ObjectLayout::RustInstance
                | ObjectLayout::Array
                | ObjectLayout::Map
                | ObjectLayout::Tuple
                | ObjectLayout::Closure
                | ObjectLayout::BoundMethod
                | ObjectLayout::Future
                | ObjectLayout::SlotRef
        )
    )
}

/// Forces at least one complete Major GC cycle after entry, retrying if a peer
/// concurrently won the STW race with a Minor GC.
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

// SAFETY: `task` is a non-moving `BexTaskSlab` pointer validated by `expected_gen`.
unsafe impl Send for FinalizerEpochWaiter {}

struct FinalizerState {
    /// Lazily allocated single persistent `run_finalizer_queue` task (`null` until first finalizer).
    task: AtomicPtr<BexTask>,
    init_lock: Mutex<()>,
    /// `true` ONLY while `run_finalizer_queue` is parking/parked on `ActiveWait::FinalizerQueue`,
    /// preventing spurious wakeups while `run_finalizer_queue` is suspended inside a `drop()` body.
    parked_on_queue: AtomicBool,
    /// Tasks parked in `baml.sys.collect_garbage()` waiting for `completed_epoch >= target_epoch`.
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

/// Callback invoked by [`IoPollerOps::poll_nonblocking`] / [`IoPollerOps::poll_blocking`]
/// to wake each ready [`RunItem`] on its owning `BexScheduler` (routing cross-scheduler
/// wakes through `owner_gate`).
pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

pub type WakeGateWakeFn =
    unsafe extern "C" fn(gate: *const c_void, task: *mut c_void, expected_gen: u32);

pub type WakeGateDropFn = unsafe extern "C" fn(gate: *const c_void);

/// Null-default capability vtable registered at runtime by
/// `bex2_netpoll`. Pure-compute binaries never register an `IoPollerOps` and
/// link **zero** OS socket/poller symbols.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoPollerOps {
    pub poll_nonblocking: unsafe extern "C" fn(
        state: *mut c_void,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    /// Blocking poll up to `timeout_ns` (`u64::MAX` = indefinite) inside `SAFEPOINT_IDLE`,
    /// ended early by `wake(waker)`. `waker` may be null, and then nothing can wake it.
    pub poll_blocking: unsafe extern "C" fn(
        state: *mut c_void,
        waker: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    /// Creates a waker for one `BexScheduler`, or returns null on failure. All schedulers
    /// in a process share `state`, so a wake must name the scheduler it is for.
    pub waker_new: unsafe extern "C" fn(state: *mut c_void) -> *mut c_void,
    /// Frees a waker returned by `waker_new`.
    pub waker_free: unsafe extern "C" fn(waker: *mut c_void),
    /// Lock-free coalesced wakeup of the `poll_blocking` call that uses `waker`, or of the
    /// next one if none is running.
    pub wake: unsafe extern "C" fn(waker: *mut c_void),
    pub has_waiters: unsafe extern "C" fn(state: *mut c_void) -> u8,
}

/// Null-default 2-function-pointer capability vtable registered by `bex2_netpoll`
/// for naked [`crate::baml_rt_net_wait`] parking on `PollDescriptor`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NetWaitOps {
    /// Atomically arms `(task, task_gen, wake_gate)` on `poll_desc` (`mode`: `0` = read, `1` = write).
    /// Takes ownership of one `Arc<SchedulerWakeGate>` ref in `wake_gate` (releasing it via
    /// `gate_drop` if not armed or upon wake/cancel/close).
    /// Returns `0` = armed (caller must park), `1` = already ready, `-1` = closed/error.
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

/// Return codes shared with `bex2_runtime::native_abi` for `NativeAsyncOps::poll`.
pub const NATIVE_ASYNC_DONE: u64 = 0;
pub const NATIVE_ASYNC_WAIT: u64 = 1;
pub const NATIVE_ASYNC_THREW: u64 = 2;

/// Null-default 2-function-pointer hook registered by `bex2_runtime::native_abi`
/// so naked [`crate::baml_rt_async_await`] polls and drops `NativeAsyncOp`s
/// exclusively on `OSWorker.scheduler_sp` (8 MiB OS stack).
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

/// Runtime hook resolving a BAML callable `Value` into a `TypeObject` holding
/// `RealizedTy::Future(ret, throws)`. Registered by `bex2_runtime` so every
/// spawned closure or call populates `FutureObject.ty` even when the caller did
/// not pass an explicit `TypeObject`.
pub type CallableFutureTyFn =
    fn(worker: &mut OSWorker, callable: Value) -> Option<ThinPtr<TypeObject>>;

static GLOBAL_CALLABLE_FUTURE_TY_FN: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Registers the process-wide [`CallableFutureTyFn`] used to synthesize
/// `FutureObject.ty` from a spawned callable when no explicit `TypeObject` was
/// provided.
pub fn register_callable_future_ty_fn(f: CallableFutureTyFn) {
    GLOBAL_CALLABLE_FUTURE_TY_FN.store(f as *mut (), Ordering::Release);
}

/// Drops a pending `NativeAsyncOp` created by an inline-rejected async closure
/// (`PARK_FLAG_INLINE_PARKED`) so its boxed `OpState` is not leaked.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
pub(crate) unsafe extern "C" fn cleanup_rejected_inline_async_op(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
) -> *mut OSWorker {
    if !worker.is_null() && !op_ptr.is_null() {
        // SAFETY: `worker` is the running guest worker on this thread.
        let w = unsafe { &mut *worker };
        if (w.ext.park_flags & bex2_abi::PARK_FLAG_INLINE_PARKED) != 0 {
            let ops = GLOBAL_NATIVE_ASYNC_OPS.load(Ordering::Acquire);
            if !ops.is_null() {
                // SAFETY: `ops` was registered by `bex2_runtime::native_abi`.
                // `drop_op` (`baml_native_rt_async_drop_on_worker`) must start
                // in `SAFEPOINT_RUNNING` while unlinking the worker-owned op
                // chain and clearing its roots, and enters `IN_NATIVE` itself
                // before destroying host state.
                unsafe { ((*ops).drop_op)(worker, op_ptr) };
            }
        }
    }
    worker
}

/// Cooperative external runtime pump callback (e.g. `bex2_tokio_compat` on wasm32).
///
/// Called by the stackless driver loop (`run_until_idle`) to drive external executors
/// without nested `block_on`. Returns non-zero if it performed work or woke tasks.
pub type ExternalPumpFn = unsafe extern "C" fn() -> u8;

static HAS_EXTERNAL_PUMPS: AtomicBool = AtomicBool::new(false);
static EXTERNAL_PUMPS: Mutex<Vec<ExternalPumpFn>> = Mutex::new(Vec::new());

/// Registers a cooperative external runtime pump called by the stackless driver loop.
/// Duplicate registrations of the same function pointer are ignored.
///
/// # Safety
/// `pump` must remain valid for the lifetime of the process and be safe to
/// invoke from any stackless driver loop turn without violating thread-affinity,
/// reentrancy, or aliasing invariants.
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

/// C-ABI registration hook for external cooperative runtime pumps (e.g.
/// `bex2_tokio_compat` on wasm32).
///
/// # Safety
/// If `pump` is `Some(f)`, `f` must satisfy the same safety contract as
/// [`register_external_pump`].
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_register_external_pump(pump: Option<ExternalPumpFn>) {
    if let Some(pump) = pump {
        // SAFETY: Caller upholds `register_external_pump`'s safety contract.
        unsafe { register_external_pump(pump) };
    }
}

/// Receives one line of scheduler diagnostics, without a trailing newline.
pub type DiagnosticWriterFn = fn(line: &str);

static DIAGNOSTIC_WRITER: RwLock<Option<DiagnosticWriterFn>> = RwLock::new(None);

/// Routes scheduler diagnostics (an uncaught exception swallowed in a
/// `baml.Drop` hook) to `writer`, or to the process's standard error with
/// `None`, the default. `bex2_runtime` registers its output writer here, so
/// on wasm the message reaches the embedder's stderr stream.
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

/// Wakes a parked (or parking) [`BexTask`] when executing on an active `OSWorker` thread.
/// Cross-scheduler and off-worker wakes route directly through each waiter's owned
/// [`SchedulerWakeGate`] rather than a process-global singleton.
///
/// # Safety
/// `task` must be a non-moving slab pointer from the calling `OSWorker`'s [`BexScheduler`].
pub unsafe fn wake_bex_task_global(task: *mut BexTask, expected_gen: u32) {
    if task.is_null() {
        return;
    }
    if let Some(sched_ptr) = current_scheduler() {
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is alive on this thread.
        let sched = unsafe { &*sched_ptr };
        sched.wake_task(task, expected_gen);
    }
}

unsafe extern "C" fn c_wake_gate_wake(gate: *const c_void, task: *mut c_void, expected_gen: u32) {
    if gate.is_null() || task.is_null() {
        return;
    }
    // SAFETY: Caller holds a live `Arc<SchedulerWakeGate>` ref across this call.
    let gate_ref = unsafe { &*gate.cast::<SchedulerWakeGate>() };
    // SAFETY: `task` is a non-moving slab pointer owned by this gate's scheduler.
    unsafe { gate_ref.wake_task(task.cast::<BexTask>(), expected_gen) };
}

unsafe extern "C" fn c_wake_gate_drop(gate: *const c_void) {
    if !gate.is_null() {
        // SAFETY: Consumes one `Arc<SchedulerWakeGate>` reference created by `Arc::into_raw`.
        unsafe { drop(Arc::from_raw(gate.cast::<SchedulerWakeGate>())) };
    }
}

/// Registers the process-wide [`IoPollerOps`] from a raw static pointer (for `extern "C"` hooks).
///
/// # Safety
/// `ops` must remain valid for the lifetime of the process (`'static`).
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
        // SAFETY: `current_scheduler()` returns a live `BexScheduler` on this worker thread.
        unsafe { (*sched).on_io_poller_registered() };
    }
    true
}

#[inline]
pub fn io_poller_state() -> *mut c_void {
    GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire)
}

/// Atomically gets or initializes the process-wide singleton `IoPollerOps` state so
/// multiple `libstd_*.a` staticlibs share exactly ONE `BexNetPoller` instance.
///
/// # Safety
/// `ops` must be `'static`, and `init_fn` must return a valid singleton state pointer.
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
    // SAFETY: Caller guarantees `init_fn` returns a valid singleton state pointer.
    let state = unsafe { init_fn() };
    GLOBAL_IO_POLLER_STATE.store(state, Ordering::Release);
    if !ops.is_null() {
        GLOBAL_IO_POLLER_OPS.store(ops.cast_mut(), Ordering::SeqCst);
        if let Some(sched) = current_scheduler() {
            // SAFETY: `current_scheduler()` returns a live `BexScheduler` on this worker thread.
            unsafe { (*sched).on_io_poller_registered() };
        }
    }
    state
}

/// Registers the process-wide [`NetWaitOps`] hooks used by naked `baml_rt_net_wait`.
///
/// # Safety
/// `ops` must remain valid for the lifetime of the process.
pub unsafe fn register_net_wait_ops(ops: *const NetWaitOps) {
    if !ops.is_null() {
        GLOBAL_NET_WAIT_OPS.store(ops.cast_mut(), Ordering::Release);
    }
}

/// Registers the process-wide [`NativeAsyncOps`] hooks used by naked `baml_rt_async_await`.
///
/// # Safety
/// `ops` must remain valid for the lifetime of the process.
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
    /// Active `(scheduler_ptr, optional_worker_slot)` for the current OS thread while inside
    /// `worker_loop` (`Some(slot)`) or `run_pinned_task_step` (`None`).
    ///
    /// `current_scheduler()` sees both pool workers and pinned `OsThread`s, while
    /// `current_worker_slot()` returns `Some(slot)` only on pool `OSWorker`s.
    static CURRENT_WORKER_SLOT: Cell<Option<(*const BexScheduler, Option<usize>)>> = const { Cell::new(None) };
    /// Active `OSWorker` registered on the current OS thread by `run_pinned_task_step`.
    /// Used by `os_thread::drain_pending()` to avoid registering a nested `OSWorker` while
    /// an outer `OSWorker` on this same OS thread is in `SAFEPOINT_RUNNING` (STW self-deadlock).
    static ACTIVE_PINNED_WORKER: Cell<*const OSWorker> = const { Cell::new(ptr::null()) };
    /// Active `OSWorker` owned by the current OS thread (pool worker, pinned worker,
    /// or stackless driver). Used by [`with_worker_in_native_if_running`] so blocking
    /// coordinator operations on a `RUNNING` worker cannot deadlock STW GC.
    static ACTIVE_OS_WORKER: Cell<*const OSWorker> = const { Cell::new(ptr::null()) };
}

/// Runs `f` while temporarily transitioning the current thread's active
/// [`OSWorker`] into `IN_NATIVE` if it belongs to `safepoint` and is currently
/// `RUNNING`. On non-worker threads (or workers already in `IN_NATIVE`/`IDLE`),
/// runs `f` directly.
pub fn with_worker_in_native_if_running<R>(
    safepoint: &bex2_heap::SafepointCoordinator,
    f: impl FnOnce() -> R,
) -> R {
    let ptr = ACTIVE_OS_WORKER.with(Cell::get);
    if ptr.is_null() {
        return f();
    }
    // SAFETY: `WorkerSlotGuard` / `ActiveOsWorkerGuard` keeps `ptr` live on this OS thread.
    unsafe { safepoint.with_running_mutator_in_native(&*ptr, f) }
}

/// Runs `f` with `worker` registered as the current OS thread's active
/// [`OSWorker`] so [`with_worker_in_native_if_running`] transitions it into
/// `IN_NATIVE` before blocking coordinator operations (such as
/// `register_roots`, `RootsRegistration::drop`, or `set_task_failed_hook`).
pub fn with_active_os_worker<R>(worker: &OSWorker, f: impl FnOnce() -> R) -> R {
    let _guard = ActiveOsWorkerGuard::enter(ptr::from_ref(worker));
    f()
}

pub(super) struct ActiveOsWorkerGuard {
    prev: *const OSWorker,
}

impl ActiveOsWorkerGuard {
    pub(super) fn enter(worker: *const OSWorker) -> Self {
        let prev = ACTIVE_OS_WORKER.with(|c| c.replace(worker));
        Self { prev }
    }
}

impl Drop for ActiveOsWorkerGuard {
    fn drop(&mut self) {
        ACTIVE_OS_WORKER.with(|c| c.set(self.prev));
    }
}

/// Returns `true` if the calling OS thread currently has a `run_pinned_task_step`
/// `OSWorker` registered in a non-native safepoint state (e.g. `SAFEPOINT_RUNNING`),
/// in which case registering a second `OSWorker` on the same stack could self-deadlock STW GC.
#[cfg(not(stackless))]
#[inline]
pub(crate) fn current_thread_has_running_pinned_mutator() -> bool {
    ACTIVE_PINNED_WORKER.with(|c| {
        let ptr = c.get();
        if ptr.is_null() {
            return false;
        }
        // SAFETY: `ActivePinnedWorkerGuard` keeps `ptr` live for the entire scope it is installed.
        !unsafe { (*ptr).is_in_native_or_idle() }
    })
}

struct WorkerSlotGuard {
    prev: Option<(*const BexScheduler, Option<usize>)>,
}

impl WorkerSlotGuard {
    fn enter(sched: *const BexScheduler, slot: usize) -> Self {
        let prev = CURRENT_WORKER_SLOT.with(|c| c.replace(Some((sched, Some(slot)))));
        Self { prev }
    }

    #[cfg(not(stackless))]
    fn enter_pinned(sched: *const BexScheduler) -> Self {
        let prev = CURRENT_WORKER_SLOT.with(|c| c.replace(Some((sched, None))));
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
    /// Cached earliest local timer deadline (`u64::MAX` when empty -> 0 syscalls!).
    next_deadline_ns: AtomicU64,
    run_start_ns: AtomicU64,
    preempt_requested: AtomicBool,
    /// Owner-only local caches (accessed strictly when `CURRENT_WORKER_SLOT == Some((sched, slot))`).
    local: RefCell<WorkerLocalCaches>,
}

// SAFETY: `local` is accessed strictly by the single OS thread bound to this `slot`
// (and drained only in `Scheduler::drop` after all worker threads have joined).
unsafe impl Send for WorkerSlot {}
// SAFETY: Shared fields are atomic or mutex-protected; `local` is slot-owner exclusive.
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
    live_native_future_count: AtomicUsize,
}

// SAFETY: Access to the raw scheduler pointer is synchronized by `RwLock`; cleared in `Drop`.
unsafe impl Send for SchedulerWakeGate {}
// SAFETY: Concurrent readers take shared `RwLock::read` while `Drop` takes exclusive `write`.
unsafe impl Sync for SchedulerWakeGate {}

impl SchedulerWakeGate {
    fn new_unlinked() -> Arc<Self> {
        Arc::new(Self {
            scheduler: RwLock::new(None),
            live_native_futures: Mutex::new(LiveNativeFutures {
                closed: false,
                tasks: std::collections::HashSet::new(),
            }),
            live_native_future_count: AtomicUsize::new(0),
        })
    }

    #[inline]
    pub(crate) fn has_live_native_futures(&self) -> bool {
        self.live_native_future_count.load(Ordering::Acquire) != 0
    }

    fn bind(&self, sched: *const BexScheduler) {
        *self.scheduler.write().unwrap() = Some(sched);
    }

    fn close(&self) {
        *self.scheduler.write().unwrap() = None;
    }

    /// Registers a non-owning pointer to a live [`NativeFutureTask`] so
    /// [`BexScheduler::drop`] can cancel idle self-waking futures without keeping
    /// unreachable non-self-waking futures alive.
    pub(crate) fn register_native_future(&self, ptr: *mut NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        if !state.closed && state.tasks.insert(ptr as usize) {
            self.live_native_future_count
                .fetch_add(1, Ordering::Release);
        }
    }

    pub(crate) fn unregister_native_future(&self, ptr: *mut NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        if state.tasks.remove(&(ptr as usize)) {
            self.live_native_future_count
                .fetch_sub(1, Ordering::Release);
        }
    }

    /// Marks the registry closed and upgrades every still-live [`NativeFutureTask`]
    /// via [`NativeFutureTask::try_add_ref`] while holding the registry lock (preventing
    /// any concurrent `release_ref` from freeing a task mid-upgrade).
    fn close_and_drain_native_futures(&self) -> Vec<*mut NativeFutureTask> {
        let mut state = self.live_native_futures.lock().unwrap();
        state.closed = true;
        let tasks = std::mem::take(&mut state.tasks);
        self.live_native_future_count.store(0, Ordering::Release);
        let mut upgraded = Vec::with_capacity(tasks.len());
        for addr in tasks {
            let ptr = ptr::with_exposed_provenance_mut::<NativeFutureTask>(addr);
            // SAFETY: While `live_native_futures` lock is held, `release_ref` cannot free `ptr`
            // because it must acquire this lock to unregister before `Box::from_raw`.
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
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.wake_task(task, expected_gen);
        }
    }

    pub unsafe fn wake_run_item(&self, item: RunItem) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.wake_run_item(item);
            true
        } else {
            false
        }
    }

    /// Marks `task.io_notified = true` (if generation still matches) and wakes
    /// `(task, expected_gen)` if the owning [`BexScheduler`] is still alive.
    pub unsafe fn wake_task_from_io(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            // SAFETY: `task` is a non-moving slab pointer alive while `sched` is alive.
            unsafe {
                if (*task).generation(Ordering::Acquire) != expected_gen {
                    return;
                }
                // SeqCst pairs with `handle_async_await` / `handle_io_wait` SeqCst check after TASK_PARKING.
                (*task).io_notified.store(true, Ordering::SeqCst);
            }
            sched.wake_task(task, expected_gen);
        }
    }

    /// Arms a cancellable native callback timer on the owning [`BexScheduler`] (routing
    /// off-worker calls to `external_timers`). Returns [`TimerHandle::NONE`] if closed.
    pub unsafe fn arm_native_timer_cancellable(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> TimerHandle {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.arm_native_timer_cancellable(deadline_ns, cb, ctx)
        } else {
            TimerHandle::NONE
        }
    }

    /// Cancels a previously armed timer handle on the owning [`BexScheduler`].
    /// Returns `true` iff the timer was removed BEFORE firing.
    pub fn cancel_timer(&self, handle: TimerHandle) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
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
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            let handle = sched.spawn_native_future_ref(CAbiNativeFuture {
                data,
                poll_fn,
                drop_fn,
            });
            handle.into_raw()
        } else {
            // SAFETY: Scheduler dropped; free unscheduled payload safely without unwinding.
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

/// The right to run a [`BexTask`], held by one worker at a time and handed over
/// in the order workers asked for it: a task that yields goes behind those
/// already waiting, instead of taking the permit straight back.
#[derive(Default)]
struct TaskPermit {
    tickets: Mutex<Tickets>,
    released: Condvar,
}

#[derive(Default)]
struct Tickets {
    next: u64,
    serving: u64,
}

struct TaskPermitGuard<'a>(&'a TaskPermit);

impl TaskPermit {
    fn tickets(&self) -> MutexGuard<'_, Tickets> {
        self.tickets.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Waits for the permit, as native code so a collection need not wait for
    /// `worker`.
    fn acquire(&self, worker: &mut OSWorker) -> TaskPermitGuard<'_> {
        let mut tickets = self.tickets();
        let ticket = tickets.next;
        tickets.next += 1;
        let free = tickets.serving == ticket;
        drop(tickets);
        if !free {
            worker.in_native(|| {
                drop(
                    self.released
                        .wait_while(self.tickets(), |tickets| tickets.serving != ticket)
                        .unwrap_or_else(PoisonError::into_inner),
                );
            });
        }
        TaskPermitGuard(self)
    }

    fn has_waiters(&self) -> bool {
        let tickets = self.tickets();
        tickets.next - tickets.serving > 1
    }
}

impl Drop for TaskPermitGuard<'_> {
    fn drop(&mut self) {
        self.0.tickets().serving += 1;
        self.0.released.notify_all();
    }
}

pub struct BexScheduler {
    pub runtime: Arc<Runtime>,
    pub tasks: BexTaskSlab,
    pub stacks: BexStackArenaPool,
    pub waiters: WaiterPool,
    pub semaphores: Arc<SemaphoreCoordinator>,
    pub pkg_init: PackageInitTable,
    wake_gate: Arc<SchedulerWakeGate>,
    backend: backend::SchedulerBackend,

    max_workers: usize,
    migrate_stress: bool,
    workers: Vec<WorkerSlot>,
    /// Held while a worker runs a [`BexTask`], when at most one may run at a
    /// time ([`Self::one_task_at_a_time`]).
    task_permit: Option<TaskPermit>,

    external_timers: Mutex<TimerHeap>,
    external_next_deadline_ns: AtomicU64,
    next_timer_seq: AtomicU64,

    /// Single-poller ownership flag ensuring at most 1 thread polls `IoPollerOps`
    /// (or `timer_parker.park_timeout` when pure-compute) at a time.
    poller_claimed: AtomicBool,
    /// Monotonic timestamp (ns) of the most recent `poll_nonblocking` or `poll_blocking`
    /// call; used to prevent I/O poller starvation when all `OSWorker`s are 100% CPU-busy.
    last_netpoll_ns: AtomicU64,

    local_io_poller_ops: AtomicPtr<IoPollerOps>,
    local_io_poller_state: AtomicPtr<c_void>,
    local_net_wait_ops: AtomicPtr<NetWaitOps>,

    shutdown: AtomicBool,
    /// Latched by [`Self::request_shutdown`] so an early shutdown signal is
    /// never cleared when [`Self::serve`] starts after `run_root` init.
    #[cfg(not(target_family = "wasm"))]
    serve_shutdown: AtomicBool,
    finalizers: FinalizerState,
    telemetry_hooks: Mutex<TelemetryHooks>,
    has_telemetry_hooks: AtomicBool,
    task_failed_hook: Mutex<Option<(TaskFailedHook, usize)>>,
    has_task_failed_hook: AtomicBool,
    /// Number of currently live process-scope background tasks started via `global_spawn`.
    pub(crate) live_global_tasks: AtomicUsize,
    /// Unobserved errors from completed process-scope background tasks, printed at exit.
    pub(crate) global_task_errors: Mutex<Vec<String>>,
    /// `true` while static package initialization (`$init` / `pkg_init`) is running.
    ///
    /// Any `global_spawn` invoked while `true` is queued in `deferred_global_tasks`
    /// instead of starting immediately so background tasks never observe partially
    /// initialized globals.
    pub(crate) static_init_in_progress: AtomicBool,
    /// Process-scope `global_spawn` tasks queued during static `$init` until
    /// initialization completes.
    ///
    /// # GC Safety
    /// Every queued `BexTask` is allocated from `self.tasks` with state `TASK_RUNNABLE`
    /// (non-`TASK_FREE`), so `BexTaskSlab::visit_gc_roots` already traces and forwards
    /// all of its heap `Value` fields (`future`, `entry`, `boot_args`, etc.) once
    /// during STW GC with zero lock acquisition and zero double-visiting.
    ///
    /// # Lock Discipline
    /// Short-lived mutex NEVER held across heap allocation, GC safepoints, or task
    /// suspension.
    deferred_global_tasks: Mutex<Vec<DeferredGlobalTask>>,
    /// See `BexScheduler::on_deadlock`.
    #[cfg(not(stackless))]
    deadlock_hook: std::sync::OnceLock<DeadlockHook>,
}

/// Called with the tasks of a deadlocked program (see [`BexScheduler::on_deadlock`]).
#[cfg(not(stackless))]
pub type DeadlockHook = fn(&crate::TaskReport);

#[cfg(not(stackless))]
pub(crate) struct StaticInitPanicGuard<'a>(pub(crate) &'a BexScheduler);

#[cfg(not(stackless))]
impl Drop for StaticInitPanicGuard<'_> {
    fn drop(&mut self) {
        if self.0.is_static_init_in_progress() {
            self.0.finish_static_init(false);
        }
    }
}

struct DeferredGlobalTask {
    task: *mut BexTask,
    generation: u32,
    semaphores: Vec<Arc<SemaphoreInner>>,
}

// SAFETY: `task` points into `BexScheduler::tasks` non-moving slab memory and is
// owned exclusively by the deferred queue until released or cancelled when `$init` ends.
unsafe impl Send for DeferredGlobalTask {}

/// Embedder hook fired when a spawned task under an embedder call (`embedder_data != 0`)
/// settles its future with an error: `(ctx, worker, call_id, future, error, context)`.
pub type TaskFailedHook = unsafe fn(*const c_void, &mut OSWorker, u64, Value, Value, Value);

#[inline]
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
const fn net_wait_status_word(code: i64) -> usize {
    code as usize
}

pub type Scheduler = BexScheduler;

// SAFETY: All interior state is atomic, mutex-protected, or slot-owner exclusive.
unsafe impl Send for BexScheduler {}
// SAFETY: Concurrent access is synchronized via atomics and locks.
unsafe impl Sync for BexScheduler {}

/// Lock-free post-STW notification registered on `Runtime.safepoint` to wake `run_finalizer_queue`.
fn on_finalizers_enqueued_cb(context: *const c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: Registered by `BexScheduler::with_worker_count` and cleared in `detach`/`Drop`.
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
    // SAFETY: Registered by `BexScheduler::with_worker_count` and removed before drop.
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    // SAFETY: Called exclusively during Stop-The-World GC while all `OSWorker`s are paused.
    // Uses the coordinator's live `stack_maps` so suspended tasks inside dynamically grafted
    // Native Scions are traced with the exact same table as running workers.
    unsafe {
        // Note: deferred `global_spawn` tasks waiting in `deferred_global_tasks` are
        // allocated in `scheduler.tasks` with state `TASK_RUNNABLE` (`!= TASK_FREE`),
        // so `scheduler.tasks.visit_gc_roots` already visits their roots exactly once.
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

/// Callback invoked by `IoPollerOps::poll_nonblocking` / `poll_blocking` for each
/// ready I/O event. Routes cross-scheduler `BexTask` wakes through `owner_gate` so
/// one scheduler never pushes another scheduler's `BexTask` into its own queues!
/// For same-scheduler events on an `OSWorker`, captures the first ready item directly
/// and pushes remaining ready items to the FIFO global queue.
unsafe extern "C" fn io_poller_wake_callback(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
) {
    if sched_ctx.is_null() || item_raw.is_null() {
        return;
    }
    // SAFETY: Stack-allocated `PollDispatchCtx` owned by the polling thread.
    let ctx = unsafe { &mut *sched_ctx.cast::<PollDispatchCtx>() };
    // SAFETY: `ctx.sched` is valid for the duration of the poll call.
    let sched = unsafe { &*ctx.sched };
    let Some(item) = RunItem::from_raw(item_raw) else {
        return;
    };

    if let Some(task) = item.as_bex_task() {
        let self_gate = Arc::as_ptr(&sched.wake_gate).cast::<c_void>();
        if !owner_gate.is_null() && owner_gate != self_gate {
            // SAFETY: `bex2_netpoll` keeps `owner_gate` alive for the duration of `wake_cb`.
            let remote_gate = unsafe { &*owner_gate.cast::<SchedulerWakeGate>() };
            // SAFETY: `task` belongs to `remote_gate`'s scheduler.
            unsafe { remote_gate.wake_task(task, expected_gen) };
            return;
        }
        if !BexScheduler::try_claim_parked_task(task, expected_gen) {
            return;
        }
        #[cfg(not(stackless))]
        if unsafe { (*task).os_thread.is_some() } {
            sched.wake_run_item(item);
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

    /// Whether a worker holds a task it may not run until another worker's task
    /// gives up its turn ([`Self::one_task_at_a_time`]). Such a task is in no
    /// run queue.
    pub fn has_task_waiting_for_turn(&self) -> bool {
        self.task_permit
            .as_ref()
            .is_some_and(TaskPermit::has_waiters)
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
            waiters: WaiterPool::new(),
            semaphores: SemaphoreCoordinator::new(),
            pkg_init: PackageInitTable::new(),
            wake_gate,
            backend: backend::SchedulerBackend::new(max_workers),
            max_workers,
            migrate_stress,
            workers,
            task_permit,
            external_timers: Mutex::new(TimerHeap::new()),
            external_next_deadline_ns: AtomicU64::new(u64::MAX),
            next_timer_seq: AtomicU64::new(1),
            poller_claimed: AtomicBool::new(false),
            last_netpoll_ns: AtomicU64::new(0),
            local_io_poller_ops: AtomicPtr::new(ptr::null_mut()),
            local_io_poller_state: AtomicPtr::new(ptr::null_mut()),
            local_net_wait_ops: AtomicPtr::new(ptr::null_mut()),
            shutdown: AtomicBool::new(false),
            #[cfg(not(target_family = "wasm"))]
            serve_shutdown: AtomicBool::new(false),
            finalizers: FinalizerState::new(),
            telemetry_hooks: Mutex::new(TelemetryHooks::default()),
            has_telemetry_hooks: AtomicBool::new(false),
            task_failed_hook: Mutex::new(None),
            has_task_failed_hook: AtomicBool::new(false),
            live_global_tasks: AtomicUsize::new(0),
            global_task_errors: Mutex::new(Vec::new()),
            static_init_in_progress: AtomicBool::new(false),
            deferred_global_tasks: Mutex::new(Vec::new()),
            #[cfg(not(stackless))]
            deadlock_hook: std::sync::OnceLock::new(),
        });

        let raw_ptr = Arc::as_ptr(&sched).cast::<c_void>().cast_mut();
        sched.backend.bind_self(&sched);
        sched.wake_gate.bind(Arc::as_ptr(&sched));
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

    /// Installs a per-scheduler [`IoPollerOps`] override (primarily for isolated tests).
    ///
    /// # Safety
    /// `ops` and `state` must remain valid for the lifetime of this [`BexScheduler`], and
    /// this must be called before its workers start ([`Self::ensure_workers_started`] or the
    /// first task): a worker keeps the waker of the poller it first parks in.
    pub unsafe fn set_local_io_poller(&self, ops: *const IoPollerOps, state: *mut c_void) {
        self.local_io_poller_state.store(state, Ordering::Release);
        self.local_io_poller_ops
            .store(ops.cast_mut(), Ordering::SeqCst);
        self.on_io_poller_registered();
    }

    /// Installs a per-scheduler [`NetWaitOps`] override (primarily for isolated tests).
    ///
    /// # Safety
    /// `ops` must remain valid for the lifetime of this [`BexScheduler`].
    pub unsafe fn set_local_net_wait_ops(&self, ops: *const NetWaitOps) {
        self.local_net_wait_ops
            .store(ops.cast_mut(), Ordering::Release);
    }

    #[inline]
    fn active_io_poller(&self) -> Option<(&IoPollerOps, *mut c_void)> {
        let local_ops = self.local_io_poller_ops.load(Ordering::Acquire);
        if !local_ops.is_null() {
            let st = self.local_io_poller_state.load(Ordering::Acquire);
            // SAFETY: Installed via `set_local_io_poller` for scheduler lifetime.
            return Some((unsafe { &*local_ops }, st));
        }
        let global_ops = GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire);
        if !global_ops.is_null() {
            let st = GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire);
            // SAFETY: Registered `'static` process-wide `IoPollerOps`.
            return Some((unsafe { &*global_ops }, st));
        }
        None
    }

    #[inline]
    pub(super) fn has_active_io_waiters(&self) -> bool {
        self.active_io_poller()
            .is_some_and(|(ops, state)| unsafe { (ops.has_waiters)(state) } != 0)
    }

    #[inline]
    fn active_net_wait_ops(&self) -> Option<&NetWaitOps> {
        let local = self.local_net_wait_ops.load(Ordering::Acquire);
        if !local.is_null() {
            // SAFETY: Installed via `set_local_net_wait_ops` for scheduler lifetime.
            return Some(unsafe { &*local });
        }
        let global = GLOBAL_NET_WAIT_OPS.load(Ordering::Acquire);
        if !global.is_null() {
            // SAFETY: Registered `'static` process-wide `NetWaitOps`.
            return Some(unsafe { &*global });
        }
        None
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
            // SAFETY: Caller transfers one live reference to `node`.
            unsafe {
                self.waiters
                    .release_for_worker(&mut local.local_free_waiters, node);
            }
        } else {
            // SAFETY: Caller transfers one live reference to `node`.
            unsafe { self.waiters.release(node) };
        }
    }

    #[inline]
    unsafe fn discard_unregistered_waiter_fast(&self, slot: Option<usize>, node: *mut WaiterNode) {
        if let Some(s) = slot {
            let mut local = self.workers[s].local.borrow_mut();
            // SAFETY: Caller owns both references of unregistered `node`.
            unsafe {
                discard_unregistered_waiter_for_worker(
                    &self.waiters,
                    &mut local.local_free_waiters,
                    node,
                );
            }
        } else {
            // SAFETY: Caller owns both references of unregistered `node`.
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
        // SAFETY: Caller guarantees `future` is a valid `FutureObject`.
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

    /// Checks and clears a pending cooperative preemption request on the active
    /// `OSWorker` when invoked directly with zero Rust frames on `BexTaskStack`
    /// (`worker.ext.rust_depth == 0`, e.g. direct non-anchored callers such as
    /// scheduler torture tests).
    ///
    /// Anchored runtime safepoint helpers (`baml_rt_safepoint_poll` and
    /// `baml_rt_safepoint_or_overflow`) MUST call
    /// [`Self::take_preempt_request_from_anchor`] instead, because
    /// `build_anchor_stub` increments `rust_depth` by `1` for the duration of
    /// the anchored call.
    #[inline]
    pub fn take_preempt_request(&self, worker: &OSWorker) -> bool {
        self.take_preempt_request_inner(worker, 0)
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
    #[inline]
    pub fn take_preempt_request_from_anchor(&self, worker: &OSWorker) -> bool {
        self.take_preempt_request_inner(worker, 1)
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

    #[inline]
    fn take_preempt_request_inner(&self, worker: &OSWorker, max_rust_depth: u32) -> bool {
        if worker.ext.rust_depth > max_rust_depth || worker.ext.current_task.is_null() {
            return false;
        }
        if self.shutdown.load(Ordering::Acquire) {
            return true;
        }
        let Some(slot) = self.current_worker_slot() else {
            return false;
        };
        self.workers[slot]
            .preempt_requested
            .swap(false, Ordering::AcqRel)
    }

    /// Spawns a stackless Rust `Future` ([`NativeFutureTask`]) onto this scheduler.
    ///
    /// Polled directly on `OSWorker.scheduler_sp` inside `worker.in_native(...)`
    /// (zero `BexTaskStack`, zero STW GC delay!).
    pub fn spawn_native_future<F>(self: &Arc<Self>, fut: F) -> NativeFutureHandle
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.ensure_workers_started();
        let (nf_ptr, handle) = NativeFutureTask::allocate(fut, self.wake_gate());
        self.wake_run_item(RunItem::from_native_future(nf_ptr));
        handle
    }

    /// Spawns a stackless [`NativeFutureTask`] using `&self` (when `Arc<Self>` is unavailable,
    /// e.g., from `extern "C"` C-ABI hooks like `baml_rt_spawn_native_future`).
    pub fn spawn_native_future_ref<F>(&self, fut: F) -> NativeFutureHandle
    where
        F: Future<Output = ()> + Send + 'static,
    {
        self.ensure_workers_started();
        let (nf_ptr, handle) = NativeFutureTask::allocate(fut, self.wake_gate());
        self.wake_run_item(RunItem::from_native_future(nf_ptr));
        handle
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
                    // SAFETY: `channel` lives inside an `Arc<ChannelInner>` that stays alive
                    // for the duration of this call.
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
                    // SAFETY: `channel` lives inside an `Arc<ChannelInner>` that stays alive
                    // for the duration of this call.
                    unsafe { heap.mark_traced_payload_ref_dirty_if_nursery(channel, rv) };
                }
                (CHANNEL_WAIT_OK, value, wake)
            }
            TryRecvOutcome::Empty => (CHANNEL_WAIT_TIMED_OUT, Value::NULL, None),
            TryRecvOutcome::Closed => (CHANNEL_WAIT_CLOSED, Value::NULL, None),
        }
    }

    /// Wakes (or lazily spawns) the single persistent `run_finalizer_queue` finalizer task.
    ///
    /// Fast path is lock-free and zero-allocation: ONLY calls `wake_task(run_finalizer_queue, gen)`
    /// when `parked_on_queue.swap(false, SeqCst)` was `true`, preventing spurious wakeups
    /// while `run_finalizer_queue` is suspended inside a `drop()` body.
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
                // SAFETY: `task` was exclusively allocated above and not yet published.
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
            // SAFETY: `run_finalizer_queue` is a non-moving slab entry valid for scheduler lifetime.
            let task_gen = unsafe { (*run_finalizer_queue).generation(Ordering::Acquire) };
            self.wake_task(run_finalizer_queue, task_gen);
        }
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
            worker.in_native(|| self.runtime.heap.user_drops.run());
        }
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
        let re_enqueue = worker.in_native(|| {
            // SAFETY: `nf_ptr` was popped from a scheduler queue, transferring its queue ref.
            unsafe { NativeFutureTask::poll_on_scheduler_stack(nf_ptr) }
        });
        if let Some(item) = re_enqueue {
            self.enqueue_run_item(slot, item);
        }
    }

    fn try_poll_io_nonblocking(&self) -> Option<RunItem> {
        let (ops, state) = self.active_io_poller()?;
        // SAFETY: `has_waiters` is a lock-free atomic check.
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

    /// Atomically transitions `(task, expected_gen)` from `TASK_PARKED -> TASK_RUNNABLE`
    /// (returning `true`, meaning caller must enqueue `task`) or `TASK_PARKING -> TASK_NOTIFIED`
    /// (returning `false`, meaning parking worker will self-resume).
    #[inline]
    pub(crate) fn try_claim_parked_task(task: *mut BexTask, expected_gen: u32) -> bool {
        if task.is_null() {
            return false;
        }
        // SAFETY: `task` is a non-moving slab entry valid for scheduler lifetime.
        let t = unsafe { &*task };
        let parked = pack_state_gen(TASK_PARKED, expected_gen);
        let runnable = pack_state_gen(TASK_RUNNABLE, expected_gen);
        let parking = pack_state_gen(TASK_PARKING, expected_gen);
        let notified = pack_state_gen(TASK_NOTIFIED, expected_gen);
        loop {
            // SeqCst load + CAS forms a full ARM64 Dekker barrier (`STLR`/`LDAR`)
            // with the parking worker's `TASK_PARKING` SeqCst store.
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
                return;
            }
        }
        if let Some(slot) = self.current_worker_slot() {
            self.enqueue_run_item(slot, item);
        } else {
            self.push_global(item);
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
        for (task, task_gen) in to_wake {
            self.wake_task(task, task_gen);
        }
        transitioned
    }

    /// Whether something other than a parked task's waker is due to run: an armed
    /// timer, a queued item, a native future, a `Drop` or a finalizer.
    pub(crate) fn has_pending_work(&self) -> bool {
        self.min_global_timer_deadline() != u64::MAX
            || self.has_queued_items()
            || self.wake_gate.has_live_native_futures()
            || !self.runtime.heap.user_drops.is_empty()
            || !self.runtime.heap.finalizer_queue().is_empty()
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
                    // SAFETY: Callback registered via `arm_native_timer`.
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

    /// Immediately settles a freshly allocated `FutureObject` as `FUTURE_CANCELLED`
    /// with null payload/context so unobserved cancelled spawns allocate zero panic
    /// objects, while `deliver_settled_future` materializes a fresh independent
    /// `Cancelled` exception for each awaiting task.
    fn finish_pre_cancelled_future(&self, slot: Option<usize>, future_val: Value) -> Value {
        if let Some(fut) = value_as_future(future_val) {
            // SAFETY: Newly allocated `FutureObject` not yet published; exclusive settlement.
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        future_val
    }

    #[inline]
    pub fn live_global_tasks(&self) -> usize {
        self.live_global_tasks.load(Ordering::Acquire)
    }

    #[inline]
    pub fn is_static_init_in_progress(&self) -> bool {
        self.static_init_in_progress.load(Ordering::Acquire)
    }

    /// Marks static package initialization (`$init`) as in progress so any
    /// `global_spawn` invoked before `$init` completes is deferred.
    #[inline]
    pub(crate) fn begin_static_init(&self) {
        self.static_init_in_progress.store(true, Ordering::Release);
    }

    /// If static `$init` is currently in progress, queues `task` in
    /// `deferred_global_tasks` and returns `Ok(())`. Otherwise returns
    /// `Err(semaphores)` so the caller enqueues immediately.
    ///
    /// Uses double-checked locking under `deferred_global_tasks` to close the
    /// check-then-act race with [`Self::finish_static_init`] while keeping the
    /// post-init fast path lock-free (single `Acquire` load).
    fn try_defer_global_task(
        &self,
        task: *mut BexTask,
        generation: u32,
        semaphores: Vec<Arc<SemaphoreInner>>,
    ) -> Result<(), Vec<Arc<SemaphoreInner>>> {
        if !self.static_init_in_progress.load(Ordering::Acquire) {
            return Err(semaphores);
        }
        let mut guard = self
            .deferred_global_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.static_init_in_progress.load(Ordering::Acquire) {
            guard.push(DeferredGlobalTask {
                task,
                generation,
                semaphores,
            });
            Ok(())
        } else {
            Err(semaphores)
        }
    }

    /// Finishes static package initialization (`$init`), clearing
    /// `static_init_in_progress` and draining all deferred `global_spawn` tasks.
    ///
    /// - When `succeeded == true`: counts each non-cancelled deferred task in
    ///   `live_global_tasks` and enqueues it (or admits its `Plan` semaphores).
    /// - When `succeeded == false` (`$init` threw or panicked): cancels each
    ///   deferred task's future and frees its slab slot without incrementing
    ///   `live_global_tasks` so shutdown never hangs.
    pub(crate) fn finish_static_init(&self, succeeded: bool) {
        let deferred = {
            let mut guard = self
                .deferred_global_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            self.static_init_in_progress.store(false, Ordering::Release);
            std::mem::take(&mut *guard)
        };
        if deferred.is_empty() {
            return;
        }
        let slot = self.current_worker_slot();
        if succeeded {
            for entry in deferred {
                self.release_deferred_global_task(slot, entry);
            }
        } else {
            for entry in deferred {
                self.cancel_deferred_global_task(slot, entry.task);
            }
        }
    }

    fn release_deferred_global_task(&self, slot: Option<usize>, entry: DeferredGlobalTask) {
        let DeferredGlobalTask {
            task,
            generation,
            semaphores,
        } = entry;
        // SAFETY: `task` was exclusively owned by `deferred_global_tasks` and has
        // not yet been published to any worker.
        if unsafe { (*task).is_cancelled() } {
            self.cancel_deferred_global_task(slot, task);
            return;
        }
        self.live_global_tasks.fetch_add(1, Ordering::AcqRel);
        self.enqueue_or_admit_spawned_task(task, generation, &semaphores);
    }

    fn cancel_deferred_global_task(&self, slot: Option<usize>, task: *mut BexTask) {
        // SAFETY: `task` was never counted in `live_global_tasks` and is exclusively
        // owned by the `$init` cleanup path.
        let t = unsafe { &mut *task };
        t.is_global_bg = false;
        if let Some(fut) = value_as_future(t.future) {
            // SAFETY: Valid `FutureObject`; null payload/context defers exception
            // allocation to `deliver_settled_future`.
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        self.finish_and_free_spawned_task(slot, task);
    }

    fn enqueue_or_admit_spawned_task(
        &self,
        child: *mut BexTask,
        child_gen: u32,
        semaphores: &[Arc<SemaphoreInner>],
    ) {
        if !semaphores.is_empty() {
            // SAFETY: `child` is exclusively owned until published to semaphore/run queue.
            let child_ref = unsafe { &mut *child };
            child_ref.set_state(TASK_PARKING, Ordering::SeqCst);
            match self
                .semaphores
                .try_admit_spawn(semaphores, child, child_gen)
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
    }

    pub fn drain_global_task_errors(&self) -> Vec<String> {
        let mut guard = self
            .global_task_errors
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *guard)
    }

    #[cfg(not(stackless))]
    pub(crate) fn report_unobserved_global_errors(&self) {
        let errors = self.drain_global_task_errors();
        for err in errors {
            let _ = catch_unwind_swallow(|| {
                write_diagnostic(&format!("baml: unobserved background task error: {err}"));
            });
        }
    }

    /// Direct C-ABI `spawn { body }` executed on the caller's `BexTaskStack`
    /// (zero `SwitchFrame` context switch, zero `baml.spawn.Plan` allocation,
    /// zero heap `CancelToken` allocation!).
    ///
    /// # Safety
    /// Must be invoked from an anchored compiled BAML call site on `worker`.
    pub unsafe fn spawn_closure_direct(
        &self,
        worker: &mut OSWorker,
        entry_val: Value,
        future_ty_val: Value,
    ) -> Value {
        unsafe { self.spawn_closure_inner(worker, entry_val, future_ty_val, false) }
    }

    /// Direct C-ABI process-scope background spawn (`global_spawn`).
    ///
    /// Detached from the parent's cancellation tree (`is_root = true`, `is_global_bg = true`),
    /// tracked by [`Self::live_global_tasks`] so the process scope waits for it after `main`
    /// finishes.
    ///
    /// # Safety
    /// Must be invoked from an anchored compiled BAML call site on `worker`.
    pub unsafe fn spawn_global_closure_direct(
        &self,
        worker: &mut OSWorker,
        entry_val: Value,
        future_ty_val: Value,
    ) -> Value {
        unsafe { self.spawn_closure_inner(worker, entry_val, future_ty_val, true) }
    }

    unsafe fn spawn_closure_inner(
        &self,
        worker: &mut OSWorker,
        entry_val: Value,
        future_ty_val: Value,
        is_global_bg: bool,
    ) -> Value {
        let mark = worker.root_mark();
        let r_entry = worker.push_root(entry_val);
        let effective_ty_val = if extract_type_ptr(future_ty_val).is_some() {
            future_ty_val
        } else {
            synthesize_future_ty_from_callable(worker, worker.get_root(r_entry))
                .map_or(Value::NULL, |ptr| unsafe {
                    Value::object(TAG_OBJ_TYPE, ptr.cast::<Object>())
                })
        };
        // SAFETY: Forwarded from this function's contract.
        let future = unsafe {
            self.spawn_child(worker, effective_ty_val, is_global_bg, |worker, child| {
                child.entry = worker.get_root(r_entry);
            })
        };
        worker.pop_roots_to(mark);
        future
    }

    /// Starts a task that calls the trampoline `entry` with `args` and
    /// `type_args`, as `baml_rt_call_value_prepare` returns them, and returns
    /// its `FutureObject`.
    ///
    /// # Safety
    /// `entry` must be a [`bex2_abi::TrampolineFn`] that accepts `args` and
    /// `type_args`, and `worker` must be in `SAFEPOINT_RUNNING`.
    /// Spawns a zero-Rust-frame concurrent root call from any thread.
    ///
    /// Allocates a detached task (not a root task, no `FutureObject`, no parent
    /// cancellation link), records `embedder_data`, enqueues it on the scheduler,
    /// and wakes a worker. [`RootCall::prepare`] and [`RootCall::complete`] run
    /// on the worker's scheduler stack with zero Rust frames on `BexTaskStack`.
    pub fn spawn_root_call(
        self: &Arc<Self>,
        call: Box<dyn RootCall>,
        embedder_data: u64,
    ) -> BexTaskRef {
        #[cfg(not(stackless))]
        self.ensure_workers_started();
        let task = self.tasks.allocate();
        // SAFETY: `task` was exclusively allocated above and is not yet published.
        let task_ref = unsafe {
            (*task).root_call = Some(call);
            (*task).set_embedder_data(embedder_data);
            BexTaskRef::from_raw(task)
        };
        self.wake_run_item(RunItem::from_bex_task(task));
        task_ref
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
        for (w, g) in wakes {
            self.wake_task(w, g);
        }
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
        let (_, cur_gen) = unsafe { (*task_ref.ptr).state_and_gen(Ordering::Acquire) };
        if cur_gen != task_ref.generation {
            return false;
        }
        let node = unsafe { &raw mut (*task_ref.ptr).cancel };
        let mut wakes = Vec::new();
        let already_fired =
            unsafe { CancelNode::attach_ext_token(node, task_ref.generation, token, &mut wakes) };
        for (w, g) in wakes {
            self.wake_task(w, g);
        }
        if already_fired {
            // SAFETY: Forwarded from this method's safety contract.
            let _ = unsafe { self.cancel_task_ref(task_ref) };
        }
        true
    }

    /// Drops any unfinished [`RootCall`] boxes still stored in task slots after
    /// all workers have stopped (e.g. during embedder shutdown).
    ///
    /// # Safety
    /// No scheduler worker may be executing tasks concurrently.
    pub unsafe fn drop_pending_root_calls(&self) {
        unsafe { self.tasks.drop_pending_root_calls() };
    }

    pub unsafe fn spawn_call(
        &self,
        worker: &mut OSWorker,
        entry: *const u8,
        args: &[Value],
        type_args: &[Value],
    ) -> Value {
        // SAFETY: Forwarded from this function's contract.
        unsafe { self.spawn_call_typed(worker, entry, args, type_args, Value::NULL) }
    }

    pub unsafe fn spawn_call_typed(
        &self,
        worker: &mut OSWorker,
        entry: *const u8,
        args: &[Value],
        type_args: &[Value],
        future_ty_val: Value,
    ) -> Value {
        let mark = worker.root_mark();
        for &arg in args.iter().chain(type_args) {
            worker.push_root(arg);
        }
        let (argc, ntypeargs) = (args.len(), type_args.len());
        // SAFETY: Forwarded from this function's contract.
        let future = unsafe {
            self.spawn_child(worker, future_ty_val, false, |worker, child| {
                child.boot_args = (0..argc).map(|i| worker.get_root(mark + i)).collect();
                child.boot_type_args = (argc..argc + ntypeargs)
                    .map(|i| worker.get_root(mark + i))
                    .collect();
                child.boot_fn = entry as usize;
                child.boot_args_ptr = if child.boot_args.is_empty() {
                    0
                } else {
                    child.boot_args.as_ptr() as usize
                };
                child.boot_arg_count = argc;
                child.boot_type_args_ptr = if child.boot_type_args.is_empty() {
                    0
                } else {
                    child.boot_type_args.as_ptr() as usize
                };
                child.boot_type_arg_count = ntypeargs;
            })
        };
        worker.pop_roots_to(mark);
        future
    }

    /// Allocates a child of the running task and its `FutureObject`, lets
    /// `install` set what it runs, and enqueues it.
    ///
    /// `install` runs after the last allocation, so it must read heap values
    /// from roots and must not allocate.
    unsafe fn spawn_child(
        &self,
        worker: &mut OSWorker,
        future_ty_val: Value,
        is_global_bg: bool,
        install: impl FnOnce(&OSWorker, &mut BexTask),
    ) -> Value {
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();
        let spawn_pc = capture_spawn_site(worker);

        if !is_global_bg
            && !parent.is_null()
            && unsafe { (*parent).shielded_depth == 0 && (*parent).is_cancelled() }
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
        // SAFETY: `child` was exclusively allocated above.
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        // Wire inline/sharded `CancelNode` parent -> child (zero heap alloc!).
        // `NB-29`: Tasks spawned inside a `defer` (`shielded_depth > 0`) and global
        // background tasks (`is_global_bg`) are detached from the parent's cancellation tree.
        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        if !is_global_bg && !parent.is_null() && unsafe { (*parent).shielded_depth == 0 } {
            // SAFETY: `parent` is the live currently running `BexTask`.
            let parent_gen = unsafe { (*parent).generation(Ordering::Acquire) };
            let parent_node = unsafe { &raw mut (*parent).cancel };
            let child_node = unsafe { &raw mut (*child).cancel };
            // SAFETY: Both `CancelNode`s live in non-moving `BexTaskSlab`.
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

        // SAFETY: `child` is not yet enqueued, exclusive access.
        unsafe {
            if is_global_bg {
                (*child).is_root = true;
                (*child).is_global_bg = true;
            }
            (*child).future = future_val;
            (*child).spawn_name = None;
            (*child).spawn_pc = spawn_pc;
            (*child).inherit_embedder_data(parent);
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

        if is_global_bg {
            if self
                .try_defer_global_task(child, child_gen, Vec::new())
                .is_ok()
            {
                return future_val;
            }
            self.live_global_tasks.fetch_add(1, Ordering::AcqRel);
        } else if already_cancelled || unsafe { (*child).is_cancelled() } {
            let r_fut = worker.push_root(future_val);
            self.cancel_unstarted_task(slot, worker, child);
            let live_fut = worker.get_root(r_fut);
            worker.pop_roots_to(mark);
            return live_fut;
        }

        self.wake_run_item(RunItem::from_bex_task(child));
        future_val
    }

    /// Direct C-ABI `Plan`-bearing `spawn` executed on the caller's `BexTaskStack`
    /// (zero `SwitchFrame` context switch!).
    ///
    /// # Safety
    /// Must be invoked from an anchored compiled BAML call site on `worker`.
    pub unsafe fn spawn_plan_direct(
        &self,
        worker: &mut OSWorker,
        plan_val: Value,
        packed_slots: u64,
    ) -> Value {
        unsafe { self.spawn_plan_direct_inner(worker, plan_val, packed_slots, false) }
    }

    pub unsafe fn spawn_global_plan_direct(
        &self,
        worker: &mut OSWorker,
        plan_val: Value,
        packed_slots: u64,
    ) -> Value {
        unsafe { self.spawn_plan_direct_inner(worker, plan_val, packed_slots, true) }
    }

    unsafe fn spawn_plan_direct_inner(
        &self,
        worker: &mut OSWorker,
        plan_val: Value,
        packed_slots: u64,
        is_global_bg: bool,
    ) -> Value {
        self.ensure_workers_started();
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();

        if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
            worker.throw_panic(RtPanic::UserPanic("spawn: invalid Plan object"));
            return Value::NULL;
        }

        // Six 10-bit slot indices packed into 60 bits of `u64`:
        // [body, semaphores, cancel_tokens, root, os_thread, name].
        let body_slot = (packed_slots & 0x3FF) as usize;
        let sem_slot = ((packed_slots >> 10) & 0x3FF) as usize;
        let tok_slot = ((packed_slots >> 20) & 0x3FF) as usize;
        let root_slot = ((packed_slots >> 30) & 0x3FF) as usize;
        let os_thread_slot = ((packed_slots >> 40) & 0x3FF) as usize;
        let name_slot = ((packed_slots >> 50) & 0x3FF) as usize;

        // SAFETY: Verified `ObjectLayout::Instance` above.
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(plan_val)) };
        let sems_val = unsafe { (*slots.add(sem_slot)).get_relaxed() };
        let toks_val = unsafe { (*slots.add(tok_slot)).get_relaxed() };
        let root_val = unsafe { (*slots.add(root_slot)).get_relaxed() };
        let os_thread_val = unsafe { (*slots.add(os_thread_slot)).get_relaxed() };
        let name_val = unsafe { (*slots.add(name_slot)).get_relaxed() };
        let is_root_spawn = is_global_bg || root_val.as_boolean().unwrap_or(false);
        let spawn_name: Option<Arc<str>> = if name_val.is_null() {
            None
        } else {
            // SAFETY: `name_val` is read before any GC allocation in this call.
            unsafe { bex2_heap::read_string_str(name_val) }.map(Arc::from)
        };
        let spawn_pc = if spawn_name.is_none() {
            capture_spawn_site(worker)
        } else {
            0
        };

        let semaphores = extract_semaphores(sems_val);
        let cancel_tokens = extract_cancel_tokens(toks_val);
        let os_thread = if os_thread_val.is_null() {
            None
        } else {
            extract_rust_handle_arc::<crate::os_thread::OsThreadHandle>(os_thread_val)
        };

        let mark = worker.root_mark();
        let r_plan = worker.push_root(plan_val);

        let parent_already_cancelled = !is_root_spawn
            && !parent.is_null()
            && unsafe { (*parent).shielded_depth == 0 && (*parent).is_cancelled() };
        let token_already_cancelled = cancel_tokens.iter().any(|tok| tok.is_cancelled());
        if parent_already_cancelled || token_already_cancelled {
            let fut_ty = resolve_plan_future_ty(worker, r_plan, body_slot);
            worker.pop_roots_to(mark);
            let future_val = worker.alloc_future_val_typed(0, fut_ty);
            return self.finish_pre_cancelled_future(slot, future_val);
        }

        let Some(child) = self.try_allocate_task_fast(slot) else {
            worker.pop_roots_to(mark);
            worker.throw_panic(RtPanic::AllocFailure("spawn failed: BexTaskSlab exhausted"));
            return Value::NULL;
        };
        // SAFETY: `child` was exclusively allocated above.
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        let child_node = unsafe { &raw mut (*child).cancel };
        if !is_root_spawn && !parent.is_null() && unsafe { (*parent).shielded_depth == 0 } {
            // SAFETY: `parent` is the live currently running `BexTask`.
            let parent_gen = unsafe { (*parent).generation(Ordering::Acquire) };
            let parent_node = unsafe { &raw mut (*parent).cancel };
            // SAFETY: Both `CancelNode`s live in non-moving `BexTaskSlab`.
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
            // SAFETY: `child_node` is valid.
            if unsafe {
                CancelNode::attach_ext_token(child_node, child_gen, tok, &mut cancel_wakes)
            } {
                already_cancelled = true;
            }
        }
        for (w, g) in cancel_wakes {
            self.wake_task(w, g);
        }

        let fut_ty = resolve_plan_future_ty(worker, r_plan, body_slot);
        let future_val = worker.alloc_future_val_typed(child_handle, fut_ty);
        let live_plan = worker.get_root(r_plan);
        worker.pop_roots_to(mark);

        // SAFETY: `live_plan` is a GC-forwarded `InstanceObject`.
        let live_slots = unsafe { instance_slots_ptr(value_as_raw_ptr(live_plan)) };
        let body_val = unsafe { (*live_slots.add(body_slot)).get_relaxed() };

        // SAFETY: `child` is not yet enqueued, exclusive access.
        let child_ref = unsafe { &mut *child };
        if is_global_bg {
            child_ref.is_root = true;
            child_ref.is_global_bg = true;
        }
        child_ref.future = future_val;
        child_ref.entry = body_val;
        child_ref.os_thread = os_thread;
        child_ref.spawn_name = spawn_name;
        child_ref.spawn_pc = spawn_pc;
        unsafe { child_ref.inherit_embedder_data(parent) };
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
            // Do not count pre-cancelled global task as live before clearing `is_global_bg`.
            child_ref.is_global_bg = false;
            let r_fut = worker.push_root(future_val);
            self.cancel_unstarted_task(slot, worker, child);
            let live_fut = worker.get_root(r_fut);
            worker.pop_roots_to(mark);
            return live_fut;
        }

        let semaphores = if is_global_bg {
            match self.try_defer_global_task(child, child_gen, semaphores) {
                Ok(()) => return future_val,
                Err(sems) => {
                    self.live_global_tasks.fetch_add(1, Ordering::AcqRel);
                    sems
                }
            }
        } else {
            semaphores
        };

        self.enqueue_or_admit_spawned_task(child, child_gen, &semaphores);

        future_val
    }

    fn run_task_step(
        self: &Arc<Self>,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) {
        let _turn = self
            .task_permit
            .as_ref()
            .map(|permit| permit.acquire(worker));
        let ws = slot.map(|s| &self.workers[s]);
        let turn = backend::TaskTurn::begin(worker, ws);
        loop {
            // SAFETY: Exclusive runnable ownership of `task`.
            let t = unsafe { &mut *task };

            if !matches!(t.active_wait, ActiveWait::None) {
                match self.resolve_active_wait(slot, worker, task) {
                    WaitResolution::Resume => {}
                    WaitResolution::ReParked | WaitResolution::FinishedCancelled => return,
                }
            }

            if !t.has_started {
                if t.is_cancelled() {
                    self.cancel_unstarted_task(slot, worker, task);
                    return;
                }
                if !t.is_root || t.is_global_bg {
                    if !self.prepare_spawned_task_boot(slot, worker, task) {
                        return;
                    }
                    match self.try_acquire_stack_fast(slot) {
                        Ok(stack) => backend::init_task_stack(t, stack),
                        Err(err) => {
                            let msg = worker
                                .alloc_string_val(&format!("failed to allocate task stack: {err}"));
                            // SAFETY: `task` is non-moving.
                            let t = unsafe { &mut *task };
                            if let Some(call) = t.root_call.take() {
                                call.complete(
                                    worker,
                                    RootCallEnd::Threw {
                                        value: msg,
                                        context: Value::NULL,
                                        cancelled: false,
                                    },
                                );
                            } else if let Some(fut) = value_as_future(t.future) {
                                // SAFETY: Valid `FutureObject`.
                                unsafe {
                                    self.settle_future_fast(
                                        slot,
                                        fut,
                                        FUTURE_ERROR,
                                        msg,
                                        Value::NULL,
                                    );
                                }
                                self.report_task_failure(worker, task, msg);
                            }
                            self.finish_and_free_spawned_task(slot, task);
                            return;
                        }
                    }
                }
                if !self.ensure_root_stack(slot, worker, task) {
                    return;
                }
                // SAFETY: `task` is non-moving and still exclusively ours.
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
            std::mem::swap(&mut worker.ext.pending_drops, &mut t.pending_drops);
            if let Some(ws) = ws {
                ws.preempt_requested.store(false, Ordering::Relaxed);
                turn.mark_run_start(self, ws);
            }
            worker.set_task_stack_limit(t.stack_limit);
            // Dekker `SeqCst` pair with `shutdown_background_workers()` / `detach()`
            // (`shutdown.store(true, SeqCst)` -> `poison_active_pinned_stack_limits()`)
            // so installing `t.stack_limit` never clears an in-flight shutdown poison.
            if self.shutdown.load(Ordering::SeqCst) {
                worker.stack_limit().store(usize::MAX, Ordering::SeqCst);
            }

            // 5. Enter compiled BAML code via the active execution backend.
            // SAFETY: `task` is prepared and installed on `worker`.
            unsafe {
                self.execute_task_frames(worker, task);
            }
            // Compiled code and parking entry points may update `task` through
            // `worker.current_task`; reborrow freshly after execution returns.
            // SAFETY: `task` is non-moving and still exclusively ours.
            let t = unsafe { &mut *task };

            if let Some(ws) = ws {
                ws.run_start_ns.store(0, Ordering::Release);
                ws.preempt_requested.store(false, Ordering::Relaxed);
            }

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
            std::mem::swap(&mut worker.ext.pending_drops, &mut t.pending_drops);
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

    /// Resolves `boot_fn` / `boot_args_ptr` / `boot_arg_count` from `task.entry` right before
    /// first execution (after any GCs that happened while waiting on semaphores).
    fn prepare_spawned_task_boot(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        // SAFETY: Exclusive ownership of `task`.
        if unsafe { (*task).root_call.is_some() } {
            let mut call = unsafe { (*task).root_call.take().unwrap() };
            let entry_opt = {
                // SAFETY: `boot_args` and `boot_type_args` are GC-visited in
                // `visit_single_task_roots`, so values pushed into `boot` survive
                // any GC triggered by subsequent allocations in `prepare`.
                let mut boot = unsafe {
                    BootSlots {
                        args: &mut (*task).boot_args,
                        type_args: &mut (*task).boot_type_args,
                    }
                };
                call.prepare(worker, &mut boot)
            };
            let Some(trampoline) = entry_opt else {
                call.complete(worker, RootCallEnd::NotStarted);
                self.finish_and_free_spawned_task(slot, task);
                return false;
            };
            let t = unsafe { &mut *task };
            t.root_call = Some(call);
            t.boot_fn = trampoline as usize;
            t.boot_arg_count = t.boot_args.len();
            t.boot_args_ptr = if t.boot_args.is_empty() {
                0
            } else {
                t.boot_args.as_ptr() as usize
            };
            t.boot_type_arg_count = t.boot_type_args.len();
            t.boot_type_args_ptr = if t.boot_type_args.is_empty() {
                0
            } else {
                t.boot_type_args.as_ptr() as usize
            };
            return true;
        }
        let t = unsafe { &mut *task };
        if t.boot_fn != 0 {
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
                // SAFETY: `task` is non-moving.
                let t = unsafe { &mut *task };
                if let Some(fut) = value_as_future(t.future) {
                    // SAFETY: Valid `FutureObject`.
                    unsafe {
                        self.settle_future_fast(slot, fut, FUTURE_ERROR, exc, ctx);
                    }
                    self.report_task_failure(worker, task, exc);
                }
                self.finish_and_free_spawned_task(slot, task);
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
        #[cfg(stackless)]
        if t.is_root && !t.is_global_bg {
            self.complete_stackless_root(slot.unwrap_or(0), task);
            return;
        }
        if let Some(call) = t.root_call.take() {
            call.complete(worker, RootCallEnd::CancelledBeforeStart);
            self.finish_and_free_spawned_task(slot, task);
            return;
        }
        if let Some(fut) = value_as_future(t.future) {
            // SAFETY: Valid `FutureObject`; null payload/context defers exception allocation
            // to `deliver_settled_future` so each awaiting task gets a fresh `Cancelled`.
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        self.finish_and_free_spawned_task(slot, task);
    }

    fn finish_task_cancel_node(&self, slot: Option<usize>, task: *mut BexTask) {
        // SAFETY: Exclusive completion ownership of `task`.
        let t = unsafe { &*task };
        let task_gen = t.generation(Ordering::Acquire);
        let node_ptr = (&raw const t.cancel).cast_mut();

        // SAFETY: `node_ptr` is a valid non-moving `CancelNode`.
        let outcome = unsafe {
            CancelNode::finish_node(node_ptr, || {
                // Single critical section: marks `TASK_DEAD` while holding `cancel.lock`
                // so racing `cancel_future` / `fire_cancel_token` sees `DEAD` cleanly!
                t.set_state(TASK_DEAD, Ordering::SeqCst);
            })
        };

        for tok in &outcome.ext_tokens {
            tok.unregister_task(task, task_gen);
        }

        // Preserve BAML cancellation propagation across cleanly-exiting intermediate parents!
        if !outcome.escaped_children.is_empty() && !outcome.was_cancelled {
            let mut wakes = Vec::new();
            let (gp, gp_gen) = outcome.grandparent;
            let worker_slot = slot.unwrap_or(0);
            for (child_node, child_gen) in outcome.escaped_children {
                if !gp.is_null() {
                    // SAFETY: Both `gp` and `child_node` are non-moving slab `CancelNode`s.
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
                    // SAFETY: `child_node` is a valid non-moving slab `CancelNode`.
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

    fn release_task_resources(
        &self,
        slot: Option<usize>,
        task: *mut BexTask,
    ) -> Vec<(*mut BexTask, u32)> {
        self.finish_task_cancel_node(slot, task);

        // SAFETY: Exclusive ownership of `TASK_DEAD` `task`.
        let t = unsafe { &mut *task };
        let sem_wakes = if !t.held_semaphores.is_empty() {
            let held_sems = std::mem::take(&mut t.held_semaphores);
            self.semaphores.release_spawn_semaphores(&held_sems)
        } else {
            Vec::new()
        };

        if let Some(stack) = t.stack.take() {
            self.release_stack_fast(slot, stack);
        }
        sem_wakes
    }

    fn finish_and_free_spawned_task(&self, slot: Option<usize>, task: *mut BexTask) {
        let was_global_bg = unsafe { (*task).is_global_bg };
        let on_done = unsafe { (*task).on_done.take() };
        let sem_wakes = self.release_task_resources(slot, task);
        // SAFETY: `task` is `TASK_DEAD`, stack released, cancel node finished.
        unsafe { self.free_task_fast(slot, task) };

        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        if let Some(cb) = on_done {
            cb();
        }
        if was_global_bg {
            let prev = self.live_global_tasks.fetch_sub(1, Ordering::AcqRel);
            if prev == 1 {
                #[cfg(not(stackless))]
                self.wake_all_workers();
            }
        }
    }

    fn resolve_active_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> WaitResolution {
        // SAFETY: Exclusive runnable ownership of `task`.
        let t = unsafe { &mut *task };
        // Explicitly abandoned roots (e.g. `close()` / `cancel_root_task`) must
        // retire even shielded waits instead of re-parking with a live stack.
        let abandoned = self.is_root_abandoned(task);
        let stuck = std::mem::take(&mut t.stuck_error);
        let stuck_exit = std::mem::take(&mut t.stuck_exit);
        let wait = std::mem::replace(&mut t.active_wait, ActiveWait::None);
        match wait {
            ActiveWait::None => WaitResolution::Resume,
            ActiveWait::SpawnSemaphores {
                semaphores,
                admitted,
            } => {
                let task_gen = t.generation(Ordering::Acquire);
                if abandoned || stuck || t.is_cancelled() {
                    let wakes = self.semaphores.cancel_or_withdraw_spawn(
                        task,
                        task_gen,
                        &semaphores,
                        &admitted,
                    );
                    for (w, g) in wakes {
                        self.wake_task(w, g);
                    }
                    self.cancel_unstarted_task(slot, worker, task);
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
                    if admitted.load(Ordering::SeqCst)
                        || abandoned
                        || t.stuck_error
                        || t.is_cancelled()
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
            }
            ActiveWait::SingleFuture { node, shielded } => {
                let shielded = shielded && !abandoned && !stuck;
                // SAFETY: Releases task's own reference on `node`.
                unsafe { self.release_waiter_fast(slot, node) };
                if let Some(fut) = value_as_future(t.park_val0) {
                    // SAFETY: Valid `FutureObject`.
                    let status = unsafe { future_status(fut) };
                    if status != FUTURE_PENDING {
                        t.park_val0 = Value::NULL;
                        self.deliver_settled_future(worker, task, fut);
                        return WaitResolution::Resume;
                    }
                    if abandoned || stuck || (!shielded && t.is_cancelled()) {
                        t.park_val0 = Value::NULL;
                        Self::set_task_abort_exception(worker, task, stuck, stuck_exit);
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
                awaited_handles,
                shielded,
            } => {
                let shielded = shielded && !abandoned && !stuck;
                // Deliver the caller's own cancellation before observing a
                // settled input so `all_settled` and `with_timeout` never
                // mistake their own cancellation for an input outcome or
                // deadline.
                if abandoned || stuck || (!shielded && t.is_cancelled()) {
                    for n in nodes {
                        // SAFETY: Releases task's reference on each waiter node.
                        unsafe { self.release_waiter_fast(slot, n) };
                    }
                    // SAFETY: Releases task's reference on `group`.
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    Self::set_task_abort_exception(worker, task, stuck, stuck_exit);
                    return WaitResolution::Resume;
                }
                // SAFETY: `group` is alive via our task reference.
                let winner = unsafe { (*group).winner() };
                if let Some(idx) = winner {
                    for n in nodes {
                        // SAFETY: Releases task's reference on each waiter node.
                        unsafe { self.release_waiter_fast(slot, n) };
                    }
                    // SAFETY: Releases task's reference on `group`.
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::int(idx)) };
                    return WaitResolution::Resume;
                }
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                t.active_wait = ActiveWait::AwaitAny {
                    group,
                    nodes,
                    awaited_handles,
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
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                let task_gen = t.generation(Ordering::Acquire);
                t.set_state(TASK_PARKING, Ordering::SeqCst);
                let armed_timer = match timer {
                    Some(h) if h.is_valid() => Some(h),
                    _ => Some(self.arm_timer_for_task(slot, deadline_ns, task, task_gen)),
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
                    // SAFETY: `task` has a valid `SwitchFrame`.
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
                // Re-poll directly on `OSWorker.scheduler_sp` (8 MiB OS stack!) without
                // returning to `BexTaskStack` until `DONE`, `THREW`, or `Cancelled`!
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
                        // SAFETY: Registered `NetWaitOps::cancel_wait`.
                        unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                    }
                    Self::set_task_cancelled_exception(worker, task);
                    return WaitResolution::Resume;
                }
                if deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns
                {
                    if let Some(ops) = self.active_net_wait_ops() {
                        // SAFETY: Registered `NetWaitOps::cancel_wait`.
                        unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                    }
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe {
                        t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_TIMED_OUT), 0);
                    }
                    return WaitResolution::Resume;
                }
                // Woken by `bex2_netpoll` (or spurious wakeup): clear any stale waiter
                // registration and resume so `std_net` retries the non-blocking syscall.
                if let Some(ops) = self.active_net_wait_ops() {
                    // SAFETY: Registered `NetWaitOps::cancel_wait`.
                    unsafe { (ops.cancel_wait)(poll_desc, mode, task, task_gen) };
                }
                // SAFETY: `task` has a valid `SwitchFrame`.
                unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_READY), 0) };
                WaitResolution::Resume
            }
            ActiveWait::SemaphorePermit { hold, shielded } => {
                let shielded = shielded && !abandoned && !stuck;
                if hold.is_admitted() {
                    t.park_val0 = Value::NULL;
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if abandoned || stuck || (!shielded && t.is_cancelled()) {
                    t.park_val0 = Value::NULL;
                    Self::set_task_abort_exception(worker, task, stuck, stuck_exit);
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
                    // SAFETY: `task` has a valid `SwitchFrame`.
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
                let shielded = shielded && !abandoned && !stuck;
                let cancelled = abandoned || stuck || (!shielded && t.is_cancelled());
                let timed_out = deadline_ns != 0
                    && deadline_ns != u64::MAX
                    && monotonic_now_ns() >= deadline_ns;
                // SAFETY: `channel` and `waiter` come from the same `ActiveWait::ChannelWait`
                // and `task` is the sole consumer of `waiter`.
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
                        Self::set_task_abort_exception(worker, task, stuck, stuck_exit);
                    }
                    WaiterPollResult::StillWaiting => unreachable!(),
                }
                WaitResolution::Resume
            }
            ActiveWait::MutexWait {
                mutex,
                waiter,
                shielded,
            } => {
                let shielded = shielded && !abandoned && !stuck;
                let cancelled = abandoned || stuck || (!shielded && t.is_cancelled());
                match mutex.poll_or_withdraw_waiter(&waiter, cancelled) {
                    MutexWaitPoll::Acquired => {
                        t.park_val0 = Value::NULL;
                        // SAFETY: `task` has a valid `SwitchFrame`.
                        unsafe { t.set_switch_frame_result(Value::NULL) };
                        WaitResolution::Resume
                    }
                    MutexWaitPoll::Cancelled {
                        handoff_wake,
                        skipped_wakes,
                    } => {
                        if let Some((wt, wg)) = handoff_wake {
                            self.wake_task(wt, wg);
                        }
                        for (wt, wg) in skipped_wakes {
                            self.wake_task(wt, wg);
                        }
                        t.park_val0 = Value::NULL;
                        Self::set_task_abort_exception(worker, task, stuck, stuck_exit);
                        WaitResolution::Resume
                    }
                    MutexWaitPoll::StillWaiting => {
                        self.park_mutex_waiter(slot, worker, task, mutex, waiter, shielded)
                    }
                }
            }
        }
    }

    /// Commits `TASK_PARKING -> TASK_PARKED`. Returns `true` if parked, `false`
    /// if a concurrent wakeup transitioned `TASK_PARKING -> TASK_NOTIFIED` or
    /// the task is an abandoned root (which must retire instead of parking).
    fn commit_park(&self, task: *mut BexTask) -> bool {
        // SAFETY: Exclusive parking ownership of `task`.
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
        // SeqCst CAS pairs with `try_claim_parked_task` SeqCst CAS on wakers.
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
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op: u32,
    ) -> StepNext {
        match op {
            PARK_OP_COMPLETE => self.handle_complete(slot, worker, task),
            PARK_OP_AWAIT_SLOW => self.handle_await_slow(slot, worker, task),
            PARK_OP_AWAIT_ANY => self.handle_await_any(slot, worker, task),
            PARK_OP_SLEEP => self.handle_sleep(slot, worker, task),
            PARK_OP_IO_WAIT => self.handle_io_wait(slot, worker, task),
            PARK_OP_ASYNC_AWAIT => self.handle_async_await(slot, worker, task),
            PARK_OP_NET_WAIT => self.handle_net_wait(slot, worker, task),
            PARK_OP_YIELD => {
                // SAFETY: Exclusive ownership of `task`.
                let t = unsafe { &mut *task };
                // SAFETY: `task` has a valid `SwitchFrame`.
                unsafe { t.set_switch_frame_result(Value::NULL) };
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                self.yield_run_item(RunItem::from_bex_task(task));
                StepNext::YieldToScheduler
            }
            PARK_OP_SEMAPHORE_WAIT => self.handle_semaphore_wait(slot, worker, task),
            PARK_OP_FINALIZER_NEXT => self.handle_finalizer_next(task),
            PARK_OP_COLLECT_GARBAGE => self.handle_collect_garbage(slot, worker, task),
            PARK_OP_CHANNEL_WAIT => self.handle_channel_wait(slot, worker, task),
            PARK_OP_MUTEX_WAIT => self.handle_mutex_wait(slot, worker, task),
            other => panic!("bex2_scheduler: unknown ParkOp {other}"),
        }
    }

    fn handle_finalizer_next(&self, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive runnable ownership of `run_finalizer_queue`.
        let t = unsafe { &mut *task };
        debug_assert!(t.is_finalizer);

        if t.active_finalizer_epoch != 0 {
            // `NB-27`: Swallow and log any uncaught exception from a `drop()` hook
            // so `run_finalizer_queue` never dies or poisons subsequent finalizers.
            let swallowed_exc = t.has_exception != 0;
            if swallowed_exc {
                t.thrown_value = Value::NULL;
                t.thrown_context = Value::NULL;
                t.has_exception = 0;
            }
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;
            crate::task::assert_pending_drops_empty(&t.pending_drops, "handle_finalizer_next");
            t.pending_drops.clear();

            t.boot_receiver = Value::NULL;
            let done_epoch = t.active_finalizer_epoch;
            t.active_finalizer_epoch = 0;
            self.complete_finalizer_epoch(done_epoch);

            if swallowed_exc {
                // Best-effort diagnostic after state cleanup & epoch completion so a
                // panicking writer can never abort finalizer progress or starve GC.
                let _ = catch_unwind_swallow(|| {
                    write_diagnostic(&format!(
                        "baml: uncaught exception inside baml.{} hook (swallowed)",
                        baml_words::DROP_INTERFACE
                    ));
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
        // SAFETY: Exclusive runnable ownership of `run_finalizer_queue`.
        let t = unsafe { &mut *task };
        let fq = self.runtime.heap.finalizer_queue();

        loop {
            while let Some(item) = fq.pop() {
                let already_cleaned = unsafe { item.instance.cast::<Object>().as_ref() }
                    .flags()
                    .contains(ObjectHeaderFlags::DROP_HOOK_STARTED);
                if already_cleaned {
                    self.complete_finalizer_epoch(item.epoch);
                    continue;
                }
                let cls_ref = unsafe { item.instance.as_ref().class().as_ref() };
                let Some(drop_hook_fn) =
                    (unsafe { lookup_class_drop_hook(cls_ref, item.drop_method_index) })
                else {
                    self.complete_finalizer_epoch(item.epoch);
                    continue;
                };

                // Root `item.instance` in `t.boot_receiver` so `baml_rt_finalizer_loop_trampoline`
                // reloads the fresh GC-forwarded pointer on resume even across migrations/GCs.
                t.boot_receiver = unsafe { instance_to_value(item.instance) };
                t.active_finalizer_epoch = item.epoch;
                // SAFETY: `run_finalizer_queue` has a valid `SwitchFrame`; passes `drop_hook_fn` in `x0`/`rax`.
                unsafe { t.set_switch_frame_raw_result(drop_hook_fn as usize, 0) };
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
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let in_finalizer_scope = t.in_finalizer_scope;
        t.park_arg = 0;

        force_major_gc(worker);
        worker.in_native(|| self.runtime.heap.user_drops.finish());

        // Inside `run_finalizer_queue` or any transitive child spawned by a `drop()` hook:
        // return immediately to avoid self-deadlock / transitive child deadlock.
        if in_finalizer_scope {
            // SAFETY: `task` has a valid `SwitchFrame`.
            unsafe { t.set_switch_frame_raw_result(0, 0) };
            return StepNext::ContinueSameTask;
        }

        let fq = self.runtime.heap.finalizer_queue();
        let target_epoch = fq.enqueued_epoch();
        if fq.completed_epoch() >= target_epoch {
            // SAFETY: `task` has a valid `SwitchFrame`.
            unsafe { t.set_switch_frame_raw_result(0, 0) };
            return StepNext::ContinueSameTask;
        }

        self.wake_finalizer_task();
        self.park_on_finalizer_epoch(slot, worker, task, target_epoch, shielded)
    }

    fn park_on_finalizer_epoch(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        target_epoch: u64,
        shielded: bool,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let fq = self.runtime.heap.finalizer_queue();

        if fq.completed_epoch() >= target_epoch {
            // SAFETY: `task` has a valid `SwitchFrame`.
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
                // SAFETY: `task` has a valid `SwitchFrame`.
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

    fn handle_complete(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        if t.is_root && !t.is_global_bg {
            self.complete_root_task(slot, task);
            return StepNext::YieldToScheduler;
        }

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
            return StepNext::YieldToScheduler;
        }

        let mut orphaned_payload: Option<Value> = None;
        let mut keep_future_pending = false;
        if let Some(fut) = value_as_future(t.future) {
            if t.has_exception != 0 {
                let exc = t.thrown_value;
                let ctx = t.thrown_context;
                let status = if self.is_cancelled_exception(exc) {
                    FUTURE_CANCELLED
                } else {
                    FUTURE_ERROR
                };
                // SAFETY: Valid `FutureObject`.
                let settled = unsafe { self.settle_future_fast(slot, fut, status, exc, ctx) };
                if status == FUTURE_ERROR {
                    if t.is_global_bg && !t.stuck_exit && !unsafe { future_is_observed(fut) } {
                        let msg = unsafe { format_unobserved_bg_error(exc) };
                        self.global_task_errors
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .push(msg);
                    }
                    self.report_task_failure(worker, task, exc);
                }
                if settled && status == FUTURE_ERROR {
                    // Reload `t.future` after `report_task_failure` (which may run `in_native` / GC).
                    if let Some(live_fut) = value_as_future(unsafe { (*task).future }) {
                        // SAFETY: Valid settled `FutureObject`.
                        orphaned_payload = unsafe { future_take_dropped_handle_payload(live_fut) };
                    }
                }
            } else {
                let res = t.boot_out;
                // Fast pre-settlement check: if the owning `Future` handle was already
                // dropped before this task finished, run `baml._drop_dynamic(res)`
                // BEFORE settling `fut` so any enclosing `scope` join observes the
                // deterministic drop completion before returning.
                let mut pre_claimed = false;
                if is_potentially_droppable_orphan(res) && self.runtime.drop_dynamic_fn().is_some()
                {
                    // SAFETY: Valid `FutureObject`.
                    let flags = unsafe { (*fut).flags.load(Ordering::SeqCst) };
                    if (flags & bex2_heap_types::FutureFlags::HANDLE_DROPPED.bits()) != 0
                        && (flags
                            & (bex2_heap_types::FutureFlags::OBSERVED.bits()
                                | bex2_heap_types::FutureFlags::PAYLOAD_DROPPED.bits()))
                            == 0
                    {
                        // SAFETY: Atomically claim payload before settlement.
                        let prev = unsafe {
                            (*fut).flags.fetch_or(
                                bex2_heap_types::FutureFlags::PAYLOAD_DROPPED.bits(),
                                Ordering::AcqRel,
                            )
                        };
                        if (prev
                            & (bex2_heap_types::FutureFlags::OBSERVED.bits()
                                | bex2_heap_types::FutureFlags::PAYLOAD_DROPPED.bits()))
                            == 0
                        {
                            orphaned_payload = Some(res);
                            keep_future_pending = true;
                            pre_claimed = true;
                        }
                    }
                }
                if !pre_claimed {
                    // SAFETY: Valid `FutureObject`.
                    let settled = unsafe {
                        self.settle_future_fast(slot, fut, FUTURE_READY, res, Value::NULL)
                    };
                    if settled {
                        // SAFETY: Valid settled `FutureObject`.
                        orphaned_payload = unsafe { future_take_dropped_handle_payload(fut) };
                    }
                }
            }
        }

        // If the owning `Future` handle was already dropped before settlement,
        // re-boot this task's stack to run `baml._drop_dynamic(orphaned)` so owned
        // `baml.Drop` values/errors are deterministically dropped instead of leaked.
        if let Some(orphaned) = orphaned_payload
            && is_potentially_droppable_orphan(orphaned)
            && let Some(drop_fn) = self.runtime.drop_dynamic_fn()
        {
            // SAFETY: Exclusive ownership of `task`.
            let t = unsafe { &mut *task };
            if !keep_future_pending {
                t.future = Value::NULL;
            }
            t.entry = Value::NULL;
            t.boot_receiver = Value::NULL;
            t.boot_out = Value::NULL;
            t.has_exception = 0;
            t.thrown_value = Value::NULL;
            t.thrown_context = Value::NULL;
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;
            t.shielded_depth = t.shielded_depth.saturating_add(1);
            t.boot_args.clear();
            t.boot_args.push(orphaned.without_borrowed());
            t.boot_type_args.clear();
            t.boot_fn = drop_fn as usize;
            t.boot_args_ptr = t.boot_args.as_ptr() as usize;
            t.boot_arg_count = 1;
            t.boot_type_args_ptr = 0;
            t.boot_type_arg_count = 0;
            #[cfg(stackless)]
            {
                t.sp = 0;
                t.resume.reset();
                t.has_switch_frame = false;
                t.switch_frame_has_result_value = false;
            }
            #[cfg(not(stackless))]
            if let Some(stack) = t.stack.take() {
                backend::init_task_stack(t, stack);
            }
            return StepNext::ContinueSameTask;
        }

        self.finish_and_free_spawned_task(slot, task);
        StepNext::YieldToScheduler
    }

    fn handle_await_slow(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let Some(fut) = value_as_future(t.park_val0) else {
            t.park_val0 = Value::NULL;
            Self::set_task_panic(
                worker,
                task,
                RtPanic::UserPanic("await: expected Future value"),
            );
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
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        shielded: bool,
    ) -> bool {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let Some(fut) = value_as_future(t.park_val0) else {
            t.park_val0 = Value::NULL;
            return false;
        };
        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let node =
            self.acquire_waiter_fast(slot, WAITER_KIND_SINGLE, task as usize, u64::from(task_gen));
        // SAFETY: Valid `FutureObject` and `WaiterNode`.
        if unsafe { future_try_push_waiter(fut, node) }.is_err() {
            // SAFETY: Unregistered waiter owns both refs.
            unsafe { self.discard_unregistered_waiter_fast(slot, node) };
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
        // SAFETY: Valid settled `FutureObject`.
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

    fn handle_await_any(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let futures_val = t.park_val0;

        // An already-settled input does not skip the cancellation checkpoint:
        // `all_settled` and `with_timeout` rely on `__await_any` delivering the
        // caller's own cancellation over any settled input.
        if !shielded && t.is_cancelled() {
            t.park_val0 = Value::NULL;
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let mut futs: Vec<(usize, *mut FutureObject)> = Vec::new();
        if unsafe { value_layout(futures_val) } == Some(ObjectLayout::Array) {
            let arr = value_as_raw_ptr(futures_val).cast::<ArrayObject>();
            // SAFETY: Verified `ObjectLayout::Array`.
            let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
            if len > 0 {
                let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
                futs.reserve(len);
                // When several inputs have already settled (their tasks all
                // ran before this one, e.g. timers that expired together),
                // the winner is the one that settled first, not the first in
                // input order.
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

        let task_gen = t.generation(Ordering::Acquire);
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        let group = AwaitAnyGroup::allocate(task, task_gen);
        let mut nodes = Vec::with_capacity(futs.len());
        let mut awaited_handles = Vec::with_capacity(futs.len());
        for &(orig_idx, fut) in &futs {
            unsafe { (*group).add_ref() };
            let node = self.acquire_waiter_fast(
                slot,
                WAITER_KIND_AWAIT_ANY,
                group as usize,
                orig_idx as u64,
            );
            if unsafe { future_try_push_waiter(fut, node) }.is_err() {
                #[allow(clippy::cast_possible_wrap)]
                let _ = unsafe { (*group).try_win(orig_idx as i64) };
                unsafe { self.discard_unregistered_waiter_fast(slot, node) };
                break;
            }
            awaited_handles.push(unsafe { (*fut).task.load(Ordering::Acquire) });
            nodes.push(node);
        }

        if !shielded && t.is_cancelled() {
            for n in nodes {
                unsafe { self.release_waiter_fast(slot, n) };
            }
            unsafe { AwaitAnyGroup::release(group) };
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            t.park_val0 = Value::NULL;
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        if let Some(winner) = unsafe { (*group).winner() } {
            for n in nodes {
                unsafe { self.release_waiter_fast(slot, n) };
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
            awaited_handles,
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

    fn handle_sleep(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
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
        let timer = self.arm_timer_for_task(slot, deadline_ns, task, task_gen);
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

    fn handle_io_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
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
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let op_ptr = t.park_arg as *mut c_void;
        let shielded = t.park_extra != 0 || t.shielded_depth > 0;
        t.park_arg = 0;
        t.park_extra = 0;
        self.poll_async_op_on_scheduler_sp(slot, worker, task, op_ptr, shielded)
    }

    fn poll_async_op_on_scheduler_sp(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        op_ptr: *mut c_void,
        shielded: bool,
    ) -> StepNext {
        let ws = slot.map(|s| &self.workers[s]);
        *worker.ext.current_task = task.cast::<c_void>();
        if let Some(ws) = ws {
            ws.preempt_requested.store(false, Ordering::Relaxed);
            ws.run_start_ns.store(monotonic_now_ns(), Ordering::Release);
        }

        let step = self.drive_async_op(slot, worker, task, op_ptr, shielded);

        // `task` may already be running on another worker: touch only `worker`.
        if let Some(ws) = ws {
            ws.run_start_ns.store(0, Ordering::Release);
            ws.preempt_requested.store(false, Ordering::Relaxed);
        }
        *worker.ext.current_task = ptr::null_mut();
        worker.set_task_stack_limit(ptr::null_mut());
        step
    }

    fn drive_async_op(
        &self,
        slot: Option<usize>,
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
        // SAFETY: Registered `'static` `NativeAsyncOps`.
        let ops = unsafe { &*ops_ptr };

        // Cap consecutive self-waking polls when running on an `OsThread` (`slot.is_none()`)
        // so a tight self-waking `NativeAsyncOp` yields fairly to other mailbox items & UI events.
        let pinned_poll_budget: u32 = 64;
        let mut pinned_polls: u32 = 0;

        loop {
            let t = unsafe { &mut *task };
            if self.is_root_abandoned(task) || (!shielded && t.is_cancelled()) {
                // SAFETY: Unlinks `task.active_async_op` in `RUNNING` (preventing any STW GC
                // race on `AsyncRootTable`), then drops the Rust future inside `SAFEPOINT_IN_NATIVE`.
                unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
                Self::set_task_cancelled_exception(worker, task);
                return StepNext::ContinueSameTask;
            }

            // Clear `io_notified` with SeqCst BEFORE polling so any waker firing
            // during `poll` sets `io_notified = true` and is observed below.
            t.io_notified.store(false, Ordering::SeqCst);

            let mut out_val = Value::NULL;
            // Temporarily transfer `t.handling_ctx` to `worker.ext.handling_ctx` so any
            // exception raised by `ops.poll` chains `cause = handling_ctx` (and stays
            // uniquely rooted on `worker.ext` during GC).
            worker.ext.handling_ctx = t.handling_ctx;
            t.handling_ctx = Value::NULL;
            std::mem::swap(&mut worker.ext.pending_drops, &mut t.pending_drops);
            // SAFETY: Runs on 8 MiB `worker.scheduler_sp`; `poll` handles its own
            // `enter_native`/`exit_native` around `Future::poll` and allocates GC
            // marshaled return values in `SAFEPOINT_RUNNING` while `task` is rooted.
            let status = unsafe { (ops.poll)(ptr::from_mut(worker), op_ptr, &raw mut out_val) };
            // SAFETY: `task` is non-moving.
            unsafe {
                (*task).handling_ctx = worker.ext.handling_ctx;
                std::mem::swap(&mut worker.ext.pending_drops, &mut (*task).pending_drops);
            }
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
                        // SAFETY: Unlinks `task.active_async_op` in `RUNNING`, then drops future in `IN_NATIVE`.
                        unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
                        Self::set_task_cancelled_exception(worker, task);
                        return StepNext::ContinueSameTask;
                    }
                    if t.io_notified.load(Ordering::SeqCst) {
                        let should_yield = match slot {
                            Some(s) => self.should_yield(s),
                            None => {
                                pinned_polls = pinned_polls.saturating_add(1);
                                pinned_polls >= pinned_poll_budget
                                    || self.shutdown.load(Ordering::Acquire)
                            }
                        };
                        if should_yield {
                            t.active_wait = ActiveWait::AsyncOp { op_ptr, shielded };
                            t.set_state(TASK_RUNNABLE, Ordering::Release);
                            self.yield_run_item(RunItem::from_bex_task(task));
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

    fn handle_net_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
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
        // SAFETY: Registered `NetWaitOps::try_arm` takes ownership of `wake_gate_raw`
        // and releases it via `c_wake_gate_drop` (whether armed, ready, or closed).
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
            Some(self.arm_timer_for_task(slot, deadline_ns, task, task_gen))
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

    fn handle_semaphore_wait(
        &self,
        slot: Option<usize>,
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
        // SAFETY: `t` has a valid `SwitchFrame`.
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
        slot: Option<usize>,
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
                _ => Some(self.arm_timer_for_task(slot, deadline_ns, task, task_gen)),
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
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive runnable ownership of `task`.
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

        // Extract `Arc<ChannelInner>` immediately before any possible allocation/GC.
        let Some(channel) = (unsafe { extract_channel_from_raw(ch_raw) }) else {
            Self::finish_channel_wait(t, is_send, CHANNEL_WAIT_CLOSED, Value::NULL);
            return StepNext::ContinueSameTask;
        };

        // Parking is a cancellation checkpoint unless already past deadline (non-blocking retry).
        let already_expired =
            deadline_ns != 0 && deadline_ns != u64::MAX && monotonic_now_ns() >= deadline_ns;
        if !already_expired && !shielded && t.is_cancelled() {
            t.park_arg = usize::from(CHANNEL_WAIT_OK);
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let task_gen = t.generation(Ordering::Acquire);
        // Set `TASK_PARKING` BEFORE enqueuing the waiter so any concurrent peer
        // handoff immediately transitions `TASK_PARKING -> TASK_NOTIFIED` (Dekker).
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

    fn park_mutex_waiter(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
        mutex: Arc<MutexInner>,
        waiter: Arc<MutexWaiter>,
        shielded: bool,
    ) -> WaitResolution {
        let t = unsafe { &mut *task };
        t.set_state(TASK_PARKING, Ordering::SeqCst);
        let waiter_ptr = Arc::as_ptr(&waiter);
        t.active_wait = ActiveWait::MutexWait {
            mutex,
            waiter,
            shielded,
        };
        if unsafe { (*waiter_ptr).is_done() } || t.stuck_error || (!shielded && t.is_cancelled()) {
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            return self.resolve_active_wait(slot, worker, task);
        }
        if self.commit_park(task) {
            WaitResolution::ReParked
        } else {
            self.resolve_active_wait(slot, worker, task)
        }
    }

    fn handle_mutex_wait(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive runnable ownership of `task`.
        let t = unsafe { &mut *task };
        let mutex_val = t.park_val0;
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        t.park_val0 = Value::NULL;
        t.park_arg = 0;

        let Some(mutex) = extract_mutex_from_val(mutex_val) else {
            let msg = format!("expected {}", baml_words::MUTEX);
            Self::set_task_panic(worker, task, RtPanic::UserPanic(&msg));
            return StepNext::ContinueSameTask;
        };

        if !shielded && t.is_cancelled() {
            Self::set_task_cancelled_exception(worker, task);
            return StepNext::ContinueSameTask;
        }

        let caller_id = t.handle();
        let task_gen = t.generation(Ordering::Acquire);
        // Set `TASK_PARKING` BEFORE enqueuing so any concurrent unlock immediately
        // transitions `TASK_PARKING -> TASK_NOTIFIED` (Dekker).
        t.set_state(TASK_PARKING, Ordering::SeqCst);

        match mutex.begin_lock_wait(caller_id, task, task_gen, shielded) {
            Err(MutexError::AlreadyLocked) => {
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                let msg = format!("{} locked twice by the same task", baml_words::MUTEX);
                Self::set_task_panic(worker, task, RtPanic::ReentrantLock(&msg));
                StepNext::ContinueSameTask
            }
            Ok(None) => {
                t.set_state(TASK_RUNNABLE, Ordering::Release);
                // SAFETY: `task` has a valid `SwitchFrame`.
                unsafe { t.set_switch_frame_result(Value::NULL) };
                StepNext::ContinueSameTask
            }
            Ok(Some(waiter)) => {
                match self.park_mutex_waiter(slot, worker, task, mutex, waiter, shielded) {
                    WaitResolution::ReParked => StepNext::YieldToScheduler,
                    WaitResolution::Resume | WaitResolution::FinishedCancelled => {
                        StepNext::ContinueSameTask
                    }
                }
            }
        }
    }

    pub fn alloc_cancelled_exception(&self, worker: &mut OSWorker) -> Value {
        worker.alloc_panic(RtPanic::Cancelled("task cancelled"))
    }

    fn set_task_panic(worker: &mut OSWorker, task: *mut BexTask, panic: RtPanic<'_>) {
        let cause = unsafe { (*task).handling_ctx };
        let (exc, ctx) = worker.build_panic_with_cause(panic, cause);
        let t = unsafe { &mut *task };
        t.thrown_value = exc;
        t.thrown_context = ctx;
        t.has_exception = 1;
        unsafe { t.set_switch_frame_result(Value::NULL) };
    }

    fn set_task_cancelled_exception(worker: &mut OSWorker, task: *mut BexTask) {
        Self::set_task_panic(worker, task, RtPanic::Cancelled("task cancelled"));
    }

    fn set_task_abort_exception(
        worker: &mut OSWorker,
        task: *mut BexTask,
        stuck: bool,
        stuck_exit: bool,
    ) {
        if stuck && !stuck_exit {
            Self::set_task_panic(worker, task, RtPanic::Deadlock(crate::DEADLOCK_MESSAGE));
        } else {
            Self::set_task_cancelled_exception(worker, task);
        }
    }

    /// Inspects all live non-finalizer tasks under Stop-The-World when every
    /// worker is idle with zero queued work (even if unrelated background
    /// timers, I/O waiters, or native futures exist).
    ///
    /// Computes the exact fixed point of tasks that can still make progress
    /// (seeded from external waits: timers, network, I/O, host futures). Any
    /// live task outside that fixed point is provably stuck:
    /// - During normal execution: cancels stuck non-root tasks (or the root task
    ///   itself if it is the only stuck task) and marks `stuck_error = true` so
    ///   the waiting scope / wait throws instead of hanging forever.
    /// - After `root_done` (process scope): cancels stuck background tasks cleanly
    ///   with a diagnostic note so the process exits cleanly.
    ///
    /// Returns `true` iff at least one stuck task was woken/cancelled.
    pub(crate) fn try_detect_and_break_deadlock(&self, worker: &mut OSWorker) -> bool {
        use std::collections::HashSet;

        enum TaskWaitKind {
            External,
            SingleFuture(u64),
            AwaitAny(Vec<u64>),
            MutexWait(u64),
            ChannelOrSemaphore,
        }

        struct LiveTaskInfo {
            ptr: *mut BexTask,
            handle: u64,
            generation: u32,
            is_main_root: bool,
            is_global_bg: bool,
            wait: TaskWaitKind,
        }

        let safepoint = Arc::clone(&worker.runtime().safepoint);
        #[cfg(not(stackless))]
        let mut tried_gc = false;
        #[cfg_attr(stackless, allow(clippy::never_loop))]
        let (to_cancel_nodes, to_wake, bg_exit_count) = loop {
            let Some((to_cancel_nodes, to_wake, bg_exit_count, needs_gc)) = safepoint
                .with_stop_the_world(&mut worker.0, |_stw| {
                    #[cfg(not(stackless))]
                    let has_pinned_steps =
                        self.backend.active_pinned_steps.load(Ordering::Acquire) != 0;
                    #[cfg(stackless)]
                    let has_pinned_steps = false;
                    if self.has_queued_items() || has_pinned_steps {
                        return (Vec::new(), Vec::new(), 0usize, false);
                    }

                    let deferred_ptrs: Vec<*mut BexTask> =
                        if self.static_init_in_progress.load(Ordering::Relaxed) {
                            // Safe during STW: `deferred_global_tasks` is never held across safepoints.
                            self.deferred_global_tasks
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .iter()
                                .map(|entry| entry.task)
                                .collect()
                        } else {
                            Vec::new()
                        };

                    let mut live = Vec::new();
                    let mut any_active = false;
                    // SAFETY: All mutators are paused/pinned under STW.
                    unsafe {
                        self.tasks.for_each_live_task(|task| {
                            let t = &*task;
                            if t.is_finalizer || deferred_ptrs.contains(&task) {
                                return;
                            }
                            let (state, generation) = t.state_and_gen(Ordering::Relaxed);
                            if state != TASK_PARKED {
                                any_active = true;
                                return;
                            }
                            let wait = match &t.active_wait {
                                ActiveWait::None => {
                                    any_active = true;
                                    return;
                                }
                                ActiveWait::Sleep { .. }
                                | ActiveWait::IoWait { .. }
                                | ActiveWait::AsyncOp { .. }
                                | ActiveWait::NetWait { .. }
                                | ActiveWait::FinalizerQueue
                                | ActiveWait::FinalizerEpoch { .. } => TaskWaitKind::External,
                                ActiveWait::SingleFuture { .. } => {
                                    let target_handle = value_as_future(t.park_val0)
                                        .map_or(0, |f| (*f).task.load(Ordering::Acquire));
                                    if target_handle == 0 {
                                        TaskWaitKind::External
                                    } else {
                                        TaskWaitKind::SingleFuture(target_handle)
                                    }
                                }
                                ActiveWait::AwaitAny {
                                    awaited_handles, ..
                                } => {
                                    if awaited_handles.contains(&0) {
                                        TaskWaitKind::External
                                    } else {
                                        TaskWaitKind::AwaitAny(awaited_handles.clone())
                                    }
                                }
                                ActiveWait::MutexWait { mutex, .. } => {
                                    TaskWaitKind::MutexWait(mutex.owner_stw().unwrap_or(0))
                                }
                                ActiveWait::ChannelWait { deadline_ns, .. } => {
                                    if *deadline_ns != u64::MAX {
                                        TaskWaitKind::External
                                    } else {
                                        TaskWaitKind::ChannelOrSemaphore
                                    }
                                }
                                ActiveWait::SemaphorePermit { .. }
                                | ActiveWait::SpawnSemaphores { .. } => {
                                    TaskWaitKind::ChannelOrSemaphore
                                }
                            };
                            live.push(LiveTaskInfo {
                                ptr: task,
                                handle: t.handle(),
                                generation,
                                is_main_root: t.is_root && !t.is_global_bg,
                                is_global_bg: t.is_global_bg,
                                wait,
                            });
                        });
                    }

                    if any_active || live.is_empty() {
                        return (Vec::new(), Vec::new(), 0usize, false);
                    }

                    let mut can_progress: HashSet<u64> = HashSet::new();
                    for info in &live {
                        if matches!(info.wait, TaskWaitKind::External) {
                            can_progress.insert(info.handle);
                        }
                    }
                    let has_external_activity = self.min_global_timer_deadline() != u64::MAX
                        || self.has_active_io_waiters()
                        || self.wake_gate.has_live_native_futures();
                    loop {
                        let before = can_progress.len();
                        let any_progress = has_external_activity || !can_progress.is_empty();
                        for info in &live {
                            if can_progress.contains(&info.handle) {
                                continue;
                            }
                            let reachable = match &info.wait {
                                TaskWaitKind::External => true,
                                TaskWaitKind::ChannelOrSemaphore => any_progress,
                                TaskWaitKind::MutexWait(owner) => {
                                    *owner != 0 && can_progress.contains(owner)
                                }
                                TaskWaitKind::SingleFuture(target) => can_progress.contains(target),
                                TaskWaitKind::AwaitAny(targets) => {
                                    targets.iter().any(|h| can_progress.contains(h))
                                }
                            };
                            if reachable {
                                can_progress.insert(info.handle);
                            }
                        }
                        if can_progress.len() == before {
                            break;
                        }
                    }

                    let stuck: Vec<&LiveTaskInfo> = live
                        .iter()
                        .filter(|info| !can_progress.contains(&info.handle))
                        .collect();
                    if stuck.is_empty() {
                        return (Vec::new(), Vec::new(), 0usize, false);
                    }

                    #[cfg(not(stackless))]
                    if !tried_gc
                        && stuck
                            .iter()
                            .any(|info| !matches!(info.wait, TaskWaitKind::MutexWait(_)))
                    {
                        return (Vec::new(), Vec::new(), 0usize, true);
                    }

                    #[cfg(not(stackless))]
                    let root_done = self.backend.root_done.load(Ordering::Acquire);
                    #[cfg(stackless)]
                    let root_done = false;
                    let mut cancel_nodes = Vec::new();
                    let mut wakes = Vec::new();
                    if root_done {
                        // Process-scope exit: only break if EVERY remaining live task is stuck.
                        if stuck.len() != live.len() {
                            return (Vec::new(), Vec::new(), 0usize, false);
                        }
                        let count = stuck.len();
                        for info in stuck {
                            unsafe {
                                (*info.ptr).stuck_error = true;
                                (*info.ptr).stuck_exit = true;
                            }
                            cancel_nodes.push((info.ptr, info.generation));
                            wakes.push((info.ptr, info.generation));
                        }
                        return (cancel_nodes, wakes, count, false);
                    }

                    // On stackless/WASM hosts, channel/semaphore/future deadlocks are
                    // reported asynchronously through `baml_wasm_deadlock()` (respecting
                    // `detectDeadlocks: false` and concurrent host `call()` submissions).
                    // Only `MutexWait` cycles are provably unbreakable by any future host
                    // call, so break those immediately inside `run_or_stop`.
                    #[cfg(stackless)]
                    let targets: Vec<&LiveTaskInfo> = {
                        let leaf_mutex: Vec<&LiveTaskInfo> = stuck
                            .iter()
                            .copied()
                            .filter(|info| {
                                !info.is_main_root
                                    && !info.is_global_bg
                                    && matches!(info.wait, TaskWaitKind::MutexWait(_))
                            })
                            .collect();
                        if !leaf_mutex.is_empty() {
                            leaf_mutex
                        } else {
                            stuck
                                .iter()
                                .copied()
                                .filter(|info| matches!(info.wait, TaskWaitKind::MutexWait(_)))
                                .collect()
                        }
                    };
                    #[cfg(stackless)]
                    if targets.is_empty() {
                        return (Vec::new(), Vec::new(), 0usize, false);
                    }

                    // Prefer breaking leaf non-root stuck tasks (waiting on a mutex,
                    // channel, or semaphore) so parent/test tasks parked on `SingleFuture`
                    // / `AwaitAny` (e.g. `scope_join`) observe the `Deadlock` without
                    // being cancelled themselves.
                    #[cfg(not(stackless))]
                    let targets: Vec<&LiveTaskInfo> = {
                        let leaf_non_root_stuck: Vec<&LiveTaskInfo> = stuck
                            .iter()
                            .copied()
                            .filter(|info| {
                                !info.is_main_root
                                    && !info.is_global_bg
                                    && matches!(
                                        info.wait,
                                        TaskWaitKind::MutexWait(_)
                                            | TaskWaitKind::ChannelOrSemaphore
                                    )
                            })
                            .collect();
                        let non_root_stuck: Vec<&LiveTaskInfo> = stuck
                            .iter()
                            .copied()
                            .filter(|info| !info.is_main_root && !info.is_global_bg)
                            .collect();
                        if !leaf_non_root_stuck.is_empty() {
                            leaf_non_root_stuck
                        } else if !non_root_stuck.is_empty() {
                            non_root_stuck
                        } else {
                            stuck
                        }
                    };

                    for info in targets {
                        unsafe {
                            (*info.ptr).stuck_error = true;
                        }
                        if !info.is_main_root {
                            cancel_nodes.push((info.ptr, info.generation));
                        }
                        wakes.push((info.ptr, info.generation));
                    }
                    (cancel_nodes, wakes, 0usize, false)
                })
            else {
                return false;
            };
            #[cfg(not(stackless))]
            if needs_gc {
                tried_gc = true;
                let report = worker.collect_major(0);
                let freed =
                    report.stats.freed_droppable_count + report.stats.revived_drop_hook_count;
                if freed > 0 || self.has_queued_items() {
                    return true;
                }
                continue;
            }
            #[cfg(stackless)]
            let _ = needs_gc;
            break (to_cancel_nodes, to_wake, bg_exit_count);
        };

        if to_wake.is_empty() && to_cancel_nodes.is_empty() {
            return false;
        }

        if bg_exit_count > 0 {
            let _ = catch_unwind_swallow(|| {
                write_diagnostic(&format!(
                    "baml: cancelling {bg_exit_count} stuck background task(s) at exit"
                ));
            });
        }

        let mut cascade_wakes = Vec::new();
        for (task_ptr, task_gen) in to_cancel_nodes {
            // SAFETY: Non-moving slab `CancelNode`.
            let node = unsafe { &raw mut (*task_ptr).cancel };
            unsafe { CancelNode::cancel_subtree(node, task_gen, &mut cascade_wakes) };
        }
        for (wt, wg) in to_wake {
            self.wake_task(wt, wg);
        }
        for (wt, wg) in cascade_wakes {
            self.wake_task(wt, wg);
        }
        true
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
        // SAFETY: `task` is a non-moving slab entry; `cancel_subtree` checks `expected_gen`
        // and `DEAD` under `task.cancel.lock`.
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
        self.static_init_in_progress.store(false, Ordering::Release);
        self.deferred_global_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();

        self.drain_backend_queues_on_drop();
        for slot in 0..self.workers.len() {
            self.flush_worker_local_caches(slot);
        }

        // Cancel & drop any remaining idle/self-waking `NativeFutureTask`s so their
        // embedded `Waker` clones cannot form permanent reference cycles across shutdown.
        for nf in self.wake_gate.close_and_drain_native_futures() {
            // SAFETY: `wake_gate` is closed, all OSWorkers have exited, and the drained
            // registry entry transferred one live counted reference to `nf`.
            unsafe {
                NativeFutureTask::cancel_on_shutdown(nf);
                NativeFutureTask::release_ref(nf);
            }
        }

        let run_finalizer_queue = self.finalizers.task.swap(ptr::null_mut(), Ordering::AcqRel);
        if !run_finalizer_queue.is_null() {
            // SAFETY: All `OSWorker`s have joined and `wake_gate` is closed.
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

enum WaitResolution {
    Resume,
    ReParked,
    FinishedCancelled,
}

enum StepNext {
    ContinueSameTask,
    YieldToScheduler,
}

/// Poll function signature for C-ABI spawned [`NativeFutureTask`]s (`0` = Ready, `1` = Pending).
///
/// `waker_data` is a borrowed opaque `*const NativeFutureTask` handle usable with
/// [`baml_rt_nf_waker_clone`], [`baml_rt_nf_waker_wake`], [`baml_rt_nf_waker_wake_by_ref`],
/// and [`baml_rt_nf_waker_drop`] (eliminating cross-staticlib `#[repr(Rust)] Context` casts, `NB-76`).
pub type CAbiNativeFuturePollFn =
    unsafe extern "C" fn(data: *mut c_void, waker_data: *const c_void) -> u8;

pub type CAbiNativeFutureDropFn = unsafe extern "C" fn(data: *mut c_void);

/// C-ABI `RawWakerVTable::clone` for [`NativeFutureTask`] (`NB-76`).
///
/// # Safety
/// `data` must be null or a live `*const NativeFutureTask` pointer with refcount >= 1.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_clone(data: *const c_void) -> *const c_void {
    // SAFETY: Caller guarantees `data` is null or a live `NativeFutureTask`.
    unsafe { NativeFutureTask::waker_clone_raw(data) }
}

/// C-ABI `RawWakerVTable::wake` (wakes and consumes one owned reference) (`NB-76`).
///
/// # Safety
/// `data` must be null or a live `*const NativeFutureTask` transferring one owned ref.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_wake(data: *const c_void) {
    // SAFETY: Caller transfers one owned `NativeFutureTask` ref.
    unsafe { NativeFutureTask::waker_wake_raw(data) };
}

/// C-ABI `RawWakerVTable::wake_by_ref` (wakes without changing refcount) (`NB-76`).
///
/// # Safety
/// `data` must be null or a live `*const NativeFutureTask` with refcount >= 1.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_wake_by_ref(data: *const c_void) {
    // SAFETY: Caller holds a live `NativeFutureTask` ref.
    unsafe { NativeFutureTask::waker_wake_by_ref_raw(data) };
}

/// C-ABI `RawWakerVTable::drop` (consumes one owned reference) (`NB-76`).
///
/// # Safety
/// `data` must be null or a live `*const NativeFutureTask` transferring one owned ref.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_nf_waker_drop(data: *const c_void) {
    // SAFETY: Caller transfers one owned `NativeFutureTask` ref.
    unsafe { NativeFutureTask::waker_drop_raw(data) };
}

struct CAbiNativeFuture {
    data: *mut c_void,
    poll_fn: CAbiNativeFuturePollFn,
    drop_fn: CAbiNativeFutureDropFn,
}

// SAFETY: Caller of `baml_rt_spawn_native_future` guarantees `data` is `Send`.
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
        // SAFETY: Valid `data`, `poll_fn`, and borrowed `waker_data` (`*const NativeFutureTask`).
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
            // SAFETY: Valid `data` and `drop_fn` called exactly once; guarded by `catch_unwind_swallow`.
            let _ = catch_unwind_swallow(|| unsafe {
                drop_fn(d);
            });
        }
    }
}

/// Spawns a type-erased C-ABI [`NativeFutureTask`] on `worker`'s [`BexScheduler`],
/// returning an opaque [`NativeFutureHandle`] pointer (free with
/// [`baml_rt_drop_native_future_handle`]).
///
/// # Safety
/// `worker` must be a valid `*mut OSWorker` attached to a live [`BexScheduler`]
/// (or null when invoked from an active `OSWorker` thread), and `data` must be
/// `Send` and valid for `poll_fn` / `drop_fn`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_native_future(
    worker: *mut OSWorker,
    data: *mut c_void,
    poll_fn: CAbiNativeFuturePollFn,
    drop_fn: CAbiNativeFutureDropFn,
) -> *mut c_void {
    let sched_opt = if !worker.is_null() {
        // SAFETY: Caller guarantees `worker` is valid.
        BexScheduler::from_worker(unsafe { &*worker })
    } else {
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees the scheduler pointer is live on this thread.
        current_scheduler().map(|p| unsafe { &*p })
    };
    let Some(sched) = sched_opt else {
        // SAFETY: Drop unscheduled payload safely without unwinding across C ABI.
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
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is live on this thread.
        let sched = unsafe { &*sched_ptr };
        let handle = sched.spawn_native_future_ref(CAbiNativeFuture {
            data,
            poll_fn,
            drop_fn,
        });
        return handle.into_raw();
    }
    if !gate.is_null() {
        // SAFETY: Caller passes a valid `Arc<SchedulerWakeGate>` raw pointer.
        let wake_gate = unsafe { &*gate.cast::<SchedulerWakeGate>() };
        return unsafe { wake_gate.spawn_native_future_cabi(data, poll_fn, drop_fn) };
    }
    // SAFETY: Drop unscheduled payload safely without unwinding across C ABI.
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
    // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is live on this thread.
    let sched = unsafe { &*sched_ptr };
    Arc::into_raw(sched.wake_gate()).cast::<c_void>()
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_clone_wake_gate(gate: *const c_void) -> *const c_void {
    if gate.is_null() {
        return ptr::null();
    }
    let ptr = gate.cast::<SchedulerWakeGate>();
    // SAFETY: Caller passes a valid `Arc<SchedulerWakeGate>` raw pointer.
    unsafe { Arc::increment_strong_count(ptr) };
    gate
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_wake_gate(gate: *const c_void) {
    if !gate.is_null() {
        // SAFETY: Caller transfers one owned `Arc<SchedulerWakeGate>` reference.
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
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is live on this thread.
        let sched = unsafe { &*sched_ptr };
        return sched.arm_native_timer_cancellable(deadline_ns, cb, ctx).0;
    }
    if !wake_gate.is_null() {
        // SAFETY: Caller passes a valid `Arc<SchedulerWakeGate>` raw pointer.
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
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is live on this thread.
        let sched = unsafe { &*sched_ptr };
        return u8::from(sched.cancel_timer(h));
    }
    if !wake_gate.is_null() {
        // SAFETY: Caller passes a valid `Arc<SchedulerWakeGate>` raw pointer.
        let gate = unsafe { &*wake_gate.cast::<SchedulerWakeGate>() };
        return u8::from(gate.cancel_timer(h));
    }
    0
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_native_future(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: Valid opaque `NativeFutureHandle` pointer (borrowed, not dropped).
        unsafe { NativeFutureTask::cancel_raw(handle.cast::<NativeFutureTask>()) };
    }
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_native_future_handle(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: Transfers ownership of the opaque handle.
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

/// Borrows `&T` directly out of a [`RustInstanceObject`] without touching `Arc` refcounts.
///
/// # Safety
/// Caller must ensure `val` remains live for `'a`.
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

unsafe fn extract_traced_arc<T: bex2_heap_types::TraceRustPayload + Send + Sync + 'static>(
    obj: ThinPtr<Object>,
) -> Option<Arc<T>> {
    let data = unsafe {
        extract_rust_payload_ptr::<T>(obj, bex2_heap_types::arc_payload_vtable_traced::<T>())?
    };
    unsafe {
        Arc::increment_strong_count(data);
        Some(Arc::from_raw(data))
    }
}

pub(crate) unsafe fn extract_channel_from_raw(raw: usize) -> Option<Arc<ChannelInner>> {
    let obj = unsafe { ThinPtr::<Object>::from_addr(NonNull::new(raw as *mut ())?) };
    unsafe { extract_traced_arc::<ChannelInner>(obj) }
}

pub fn extract_channel_from_val(val: Value) -> Option<Arc<ChannelInner>> {
    unsafe { extract_traced_arc::<ChannelInner>(val.as_ptr()?) }
}

pub fn extract_mutex_from_val(val: Value) -> Option<Arc<MutexInner>> {
    unsafe { extract_traced_arc::<MutexInner>(val.as_ptr()?) }
}

unsafe fn format_unobserved_bg_error(exc: Value) -> String {
    if let Some(s) = unsafe { bex2_heap::read_string_str(exc) } {
        return s.to_owned();
    }
    if unsafe { value_layout(exc) } == Some(ObjectLayout::Instance)
        && let Some(obj) = exc.as_ptr()
    {
        let inst = unsafe { obj.cast::<InstanceObject>().as_ref() };
        let cls = unsafe { inst.class().as_ref() };
        let name: &str = cls.name();
        let ta_count = usize::from(*cls.type_args());
        let field_count = usize::from(*cls.field_count());
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(exc)) };
        for i in 0..field_count {
            let v = unsafe { (*slots.add(ta_count + i)).get_relaxed() };
            if let Some(msg) = unsafe { bex2_heap::read_string_str(v) } {
                return format!("{name}: {msg}");
            }
        }
        return name.to_owned();
    }
    "unhandled error in background task".to_owned()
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

/// Converts a BAML `bigint` (two's-complement limbs) or `int` nanosecond duration
/// into `u64` nanoseconds (negative or zero -> `0`, overflow -> `u64::MAX`).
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

/// Async I/O wakeup hook invoked when a BEP-092 async future makes progress.
///
/// # Safety
/// `runtime` must be a valid [`Runtime`] pointer, and `task` must be a non-moving
/// `*mut BexTask` from that runtime's [`BexScheduler`].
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

/// Extracts `Plan<T, E>`'s leading two type-argument slots and allocates a
/// `TypeObject(RealizedTy::Future(T, E))` (safe across GC; `plan_val` must be
/// rooted by the caller before invoking this helper).
fn synthesize_future_ty_from_plan(
    worker: &mut OSWorker,
    plan_val: Value,
) -> Option<ThinPtr<TypeObject>> {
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

/// Resolves a `TypeObject(RealizedTy::Future(ret, throws))` from a callable
/// `Value`, preferring the `bex2_runtime` hook when registered and falling back
/// to direct `HostClosureObject` metadata otherwise.
fn synthesize_future_ty_from_callable(
    worker: &mut OSWorker,
    callable: Value,
) -> Option<ThinPtr<TypeObject>> {
    let mark = worker.root_mark();
    let r_callable = worker.push_root(callable);
    let raw_fn = GLOBAL_CALLABLE_FUTURE_TY_FN.load(Ordering::Acquire);
    if !raw_fn.is_null() {
        // SAFETY: Stored by `register_callable_future_ty_fn` with exact `CallableFutureTyFn` type.
        let hook: CallableFutureTyFn = unsafe { std::mem::transmute(raw_fn) };
        if let Some(ty) = hook(worker, worker.get_root(r_callable)) {
            worker.pop_roots_to(mark);
            return Some(ty);
        }
    }
    let callable = worker.get_root(r_callable);
    worker.pop_roots_to(mark);
    if unsafe { value_layout(callable) } == Some(ObjectLayout::HostClosure) {
        let raw = value_as_raw_ptr(callable);
        let hc =
            unsafe { ThinPtr::<HostClosureObject>::from_addr(NonNull::new_unchecked(raw.cast())) };
        let hc_ref = unsafe { hc.as_ref() };
        let ok_ty = *hc_ref.return_ty();
        let err_ty = *hc_ref.throws_ty();
        return Some(worker.alloc_future_ty_from_parts(ok_ty, err_ty));
    }
    None
}

/// Resolves `Future<T, E>` for a `Plan` rooted at `r_plan`, preferring `Plan`'s
/// type-argument slots and falling back to `Plan.body`'s callable signature.
fn resolve_plan_future_ty(
    worker: &mut OSWorker,
    r_plan: usize,
    body_slot: usize,
) -> Option<ThinPtr<TypeObject>> {
    let plan_val = worker.get_root(r_plan);
    if let Some(ty) = synthesize_future_ty_from_plan(worker, plan_val) {
        return Some(ty);
    }
    if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(plan_val)) };
    let body_val = unsafe { (*slots.add(body_slot)).get_relaxed() };
    synthesize_future_ty_from_callable(worker, body_val)
}

#[cfg(test)]
pub(crate) static DIAGNOSTIC_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod diagnostic_tests {
    use std::sync::Mutex;

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    fn record(line: &str) {
        LINES.lock().unwrap().push(line.to_owned());
    }

    #[test]
    fn diagnostics_go_to_the_registered_writer() {
        let _guard = super::DIAGNOSTIC_TEST_LOCK.lock().unwrap();
        LINES.lock().unwrap().clear();
        super::set_diagnostic_writer(Some(record));
        super::write_diagnostic("first");
        super::set_diagnostic_writer(None);
        super::write_diagnostic("second");
        assert_eq!(*LINES.lock().unwrap(), ["first"]);
    }
}
