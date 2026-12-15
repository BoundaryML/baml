//! Unified M:N work-stealing [`BexScheduler`] (`Scheduler`), `num_searching` +
//! LIFO per-`OSWorker` parking, dual [`RunItem`] (`BexTask` + `NativeFutureTask`),
//! per-`OSWorker` 4-ary timer heaps, null-default [`IoPollerOps`] capability
//! vtable, cooperative `stack_limit = usize::MAX` preemption, direct-call `spawn`,
//! stack-safe `baml_rt_async_await`, and `baml_rt_net_wait`.

#[cfg(not(stackless))]
use std::sync::atomic::AtomicUsize;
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
use std::{
    sync::{Condvar, OnceLock, Weak, atomic::fence},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(all(
    not(stackless),
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))
))]
use bex2_abi::OSWorkerHeader;
use bex2_abi::{
    FUTURE_PENDING, OSWorker, RtPanic, Runtime, WellKnownClass, array_storage_data_ptr,
    instance_slots_ptr, lookup_class_cleanup, value_as_raw_ptr, value_layout,
};
#[cfg(not(stackless))]
use bex2_abi::{ProgramInitFn, TrampolineFn};
use bex2_heap::{OnGcCompleteHook, RootVisitor, instance_to_value};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BoundMethodObject, ClosureObject, FUTURE_CANCELLED, FUTURE_ERROR,
    FUTURE_READY, FutureObject, InstanceObject, Object, ObjectHeaderFlags, ObjectLayout,
    RawFunctionObject, RealizedFunctionObject, RustInstanceObject, ThinPtr, Value,
};

#[cfg(not(stackless))]
use crate::pkg_init::RustTaskTrampolineFn;
#[cfg(all(
    not(stackless),
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))
))]
use crate::pkg_init::baml_rt_program_init_once;
#[cfg(all(
    not(stackless),
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))
))]
use crate::pkg_init::{RootBootPayload, program_init_trampoline, root_init_and_run_entry};
#[cfg(stackless)]
use crate::task_stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes,
};
#[cfg(not(stackless))]
use crate::{
    deque::ChaseLevDeque,
    park::{
        OSWorkerParker, PushIdleOutcome, SchedulerParkState, SetPollerParkedOutcome,
        VyukovMpscQueue,
    },
    stack::{BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, task_stack_usable_bytes},
    switch::{baml_rt_finalizer_loop_trampoline, baml_rt_task_boot_trampoline, enter_task},
    sync_primitives::Ordering as LoomOrdering,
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

/// Monotonic nanoseconds since process timer epoch (never called when no timers are armed).
#[cfg(not(stackless))]
#[inline]
pub fn monotonic_now_ns() -> u64 {
    static ORIGIN: OnceLock<Instant> = OnceLock::new();
    let origin = ORIGIN.get_or_init(Instant::now);
    #[allow(clippy::cast_possible_truncation)]
    {
        origin.elapsed().as_nanos() as u64
    }
}

/// Monotonic nanoseconds from the clock registered with
/// [`bex2_heap::set_monotonic_clock`] (the host clock on wasm).
#[cfg(stackless)]
#[inline]
pub fn monotonic_now_ns() -> u64 {
    bex2_heap::monotonic_ns()
}

#[cfg(stackless)]
#[path = "stackless_driver.rs"]
mod stackless_driver;
#[cfg(stackless)]
pub use stackless_driver::{DriverStatus, RootTaskId, RootTaskOutcome};

/// Time slice before cooperative preemption poisons `worker.header.stack_limit = usize::MAX` (10 ms).
#[cfg(not(stackless))]
const PREEMPT_SLICE_NS: u64 = 10_000_000;
/// Polling cadence for the lazy cooperative-preemption watchdog thread (5 ms).
#[cfg(not(stackless))]
const PREEMPT_POLL_MS: u64 = 5;
/// Maximum staleness before a busy `OSWorker` polls `IoPollerOps::poll_nonblocking` in `find_runnable` (1 ms).
#[cfg(not(stackless))]
const NETPOLL_WORKER_INTERVAL_NS: u64 = 1_000_000;
/// Maximum staleness before `preempt_monitor_loop` polls `IoPollerOps::poll_nonblocking` (2 ms).
#[cfg(not(stackless))]
const NETPOLL_PREEMPT_MONITOR_INTERVAL_NS: u64 = 2_000_000;
/// Bit set on `WorkerSlot::preempt_guard` when an `OSWorker` is tearing down its loop.
#[cfg(not(stackless))]
const PREEMPT_EXITING: usize = 1usize << (usize::BITS - 1);
/// Default bounded timeout for draining `baml.Cleanup` finalizers on shutdown (`NB-49`).
#[cfg(not(stackless))]
const DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS: u64 = 5_000;

#[cfg(not(stackless))]
fn finalizer_shutdown_timeout() -> Duration {
    let ms = std::env::var("BAML_FINALIZER_SHUTDOWN_TIMEOUT_MS")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(DEFAULT_FINALIZER_SHUTDOWN_TIMEOUT_MS);
    Duration::from_millis(ms)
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
    /// Serializes one-time lazy allocation of `task`.
    init_lock: Mutex<()>,
    /// `true` ONLY while `run_finalizer_queue` is parking/parked on `ActiveWait::FinalizerQueue`,
    /// preventing spurious wakeups while `run_finalizer_queue` is suspended inside a `cleanup()` body.
    parked_on_queue: AtomicBool,
    /// Tasks parked in `baml.sys.collect_garbage()` waiting for `completed_epoch >= target_epoch`.
    waiters: Mutex<Vec<FinalizerEpochWaiter>>,
    /// Shutdown drain target epoch (`0` when no shutdown drain is active).
    drain_target_epoch: AtomicU64,
    /// Shutdown drain deadline in monotonic ns (`u64::MAX` when no shutdown drain is active).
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

// ============================================================================
// Null-Default Capability Plugin VTables (IoPollerOps, NetWaitOps, NativeAsyncOps)
// ============================================================================

/// Callback invoked by [`IoPollerOps::poll_nonblocking`] / [`IoPollerOps::poll_blocking`]
/// to wake each ready [`RunItem`] on its owning `BexScheduler` (routing cross-scheduler
/// wakes through `owner_gate`).
pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

/// C-ABI function waking `(task, expected_gen)` via an opaque `SchedulerWakeGate`.
pub type WakeGateWakeFn =
    unsafe extern "C" fn(gate: *const c_void, task: *mut c_void, expected_gen: u32);

/// C-ABI function dropping an owned reference to an opaque `SchedulerWakeGate`.
pub type WakeGateDropFn = unsafe extern "C" fn(gate: *const c_void);

/// Null-default 4-function-pointer capability vtable registered at runtime by
/// `bex2_netpoll`. Pure-compute binaries never register an `IoPollerOps` and
/// link **zero** OS socket/poller symbols.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IoPollerOps {
    /// Non-blocking poll (`timeout = 0`). Dispatches ready events via `wake_cb`.
    pub poll_nonblocking: unsafe extern "C" fn(
        state: *mut c_void,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    /// Blocking poll up to `timeout_ns` (`u64::MAX` = indefinite) inside `SAFEPOINT_IDLE`.
    pub poll_blocking: unsafe extern "C" fn(
        state: *mut c_void,
        timeout_ns: u64,
        wake_cb: IoWakeCallbackFn,
        sched_ctx: *mut c_void,
    ) -> usize,
    /// Lock-free coalesced wakeup kicking any `OSWorker` blocked in `poll_blocking`.
    pub wake: unsafe extern "C" fn(state: *mut c_void),
    /// Returns non-zero if there are any currently registered I/O waiters.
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
    /// Removes `(task, task_gen)` from `poll_desc` on cancellation or timeout.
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

/// Cooperative external runtime pump callback (e.g. `bex2_tokio_compat` on wasm32).
///
/// Called by the stackless driver loop (`run_until_idle`) to drive external executors
/// without nested `block_on`. Returns non-zero if it performed work or woke tasks.
pub type ExternalPumpFn = unsafe extern "C" fn() -> u8;

static HAS_EXTERNAL_PUMPS: AtomicBool = AtomicBool::new(false);
static EXTERNAL_PUMPS: Mutex<Vec<ExternalPumpFn>> = Mutex::new(Vec::new());

/// Registers a cooperative external runtime pump called by the stackless driver loop.
/// Duplicate registrations of the same function pointer are ignored.
pub fn register_external_pump(pump: ExternalPumpFn) {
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
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_register_external_pump(pump: Option<ExternalPumpFn>) {
    if let Some(pump) = pump {
        register_external_pump(pump);
    }
}

/// Cooperative pump callback status returned by [`ExternalPumpFn`]:
/// - `0`: no work ran and no runnable work remains (`Idle`).
/// - `1`: work ran and may have woken BEX tasks/timers/I/O, with none left runnable (`Progressed`).
/// - `>= 2`: runnable work still remains in the external runtime (`MoreWork`).
#[cfg(stackless)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum ExternalPumpStatus {
    Idle = 0,
    Progressed = 1,
    MoreWork = 2,
}

/// Invokes all registered external runtime pumps once. Returns the highest
/// [`ExternalPumpStatus`] reported across all pumps. Zero-allocation fast path
/// when 0–4 pumps are registered.
#[cfg(stackless)]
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

/// Receives one line of scheduler diagnostics, without a trailing newline.
pub type DiagnosticWriterFn = fn(line: &str);

static DIAGNOSTIC_WRITER: RwLock<Option<DiagnosticWriterFn>> = RwLock::new(None);

/// Routes scheduler diagnostics (an uncaught exception swallowed in a
/// `baml.Cleanup` hook) to `writer`, or to the process's standard error with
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

/// Returns the active [`BexScheduler`] pointer if the calling OS thread is currently
/// executing inside an `OSWorker`'s `worker_loop`.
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

/// Registers the process-wide [`IoPollerOps`] vtable and singleton `state` pointer.
/// Returns `true` if newly registered, `false` if one was already registered.
pub fn register_io_poller(ops: &'static IoPollerOps, state: *mut c_void) -> bool {
    let _g = GLOBAL_IO_POLLER_INIT_LOCK.lock().unwrap();
    if !GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire).is_null() {
        return false;
    }
    // Store `state` BEFORE publishing `ops` with `Release` so readers loading `ops` (Acquire)
    // always observe the initialized `state`.
    GLOBAL_IO_POLLER_STATE.store(state, Ordering::Release);
    GLOBAL_IO_POLLER_OPS.store(ptr::from_ref(ops).cast_mut(), Ordering::Release);
    true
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
    GLOBAL_IO_POLLER_OPS.store(ops.cast_mut(), Ordering::Release);
    true
}

/// Returns the process-wide singleton `IoPollerOps` state pointer (null if unregistered).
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
        GLOBAL_IO_POLLER_OPS.store(ops.cast_mut(), Ordering::Release);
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

/// Optional lifecycle hook table registered by Phase 3's `bex2_telemetry` archive.
#[derive(Clone, Copy, Default)]
pub struct TelemetryHooks {
    pub on_worker_idle: Option<fn(worker: *mut OSWorker)>,
    pub on_task_spawn: Option<fn(parent: *mut BexTask, child: *mut BexTask)>,
    pub on_task_park: Option<fn(task: *mut BexTask)>,
    pub on_task_resume: Option<fn(task: *mut BexTask)>,
    pub on_gc_complete: Option<OnGcCompleteHook>,
}

// ============================================================================
// Thread-Local Active OSWorker Slot (Zero Global Queue Touches on Same-Runtime Wake)
// ============================================================================

thread_local! {
    /// Active `(scheduler_ptr, worker_slot)` for the current OS thread while inside
    /// `worker_loop`, allowing `wake_task` / `wake_run_item` / `baml_rt_spawn_*`
    /// to push directly into this `OSWorker`'s `next_run_item`, local deque, and local caches.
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

// ============================================================================
// Per-OSWorker Local Caches & Shared Slot State (128-Byte Cache-Line Isolated)
// ============================================================================

#[cfg_attr(stackless, expect(clippy::struct_field_names))]
struct WorkerLocalCaches {
    local_free_tasks: Vec<*mut BexTask>,
    local_free_waiters: Vec<*mut WaiterNode>,
    local_free_stacks: Vec<BexTaskStack>,
    #[cfg(not(stackless))]
    poll_tick: u64,
    #[cfg(not(stackless))]
    rng_state: u64,
}

impl WorkerLocalCaches {
    fn new(slot: usize) -> Self {
        #[cfg(stackless)]
        let _ = slot;
        Self {
            local_free_tasks: Vec::with_capacity(LOCAL_TASK_CACHE_CAP),
            local_free_waiters: Vec::with_capacity(LOCAL_WAITER_CACHE_CAP),
            local_free_stacks: Vec::with_capacity(LOCAL_STACK_CACHE_CAP),
            #[cfg(not(stackless))]
            poll_tick: 0,
            #[cfg(not(stackless))]
            rng_state: (slot as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1,
        }
    }

    #[cfg(not(stackless))]
    #[inline]
    fn next_rand(&mut self) -> usize {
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

/// Per-`OSWorker` scheduling slot (`next_run_item`, 256-slot `ChaseLevDeque`, 4-ary timer
/// heap, preemption handshake, and owner-exclusive local freelists).
#[repr(C, align(128))]
struct WorkerSlot {
    /// Single-slot LIFO fast path holding a tagged [`RunItem`] raw pointer.
    #[cfg(not(stackless))]
    next_run_item: AtomicPtr<u8>,
    /// Monotonic counter incremented by the owning worker on every `enqueue_run_item`
    /// into `next_run_item` so stealers can detect active local handoffs without ABA.
    #[cfg(not(stackless))]
    next_run_seq: AtomicU64,
    /// 256-slot single-CAS batch work-stealing deque holding tagged [`RunItem`]s.
    #[cfg(not(stackless))]
    deque: ChaseLevDeque<u8>,
    /// Local 4-ary timer min-heap (uncontended when armed/polled by owning `OSWorker`).
    timers: Mutex<TimerHeap>,
    /// Cached earliest local timer deadline (`u64::MAX` when empty -> 0 syscalls!).
    next_deadline_ns: AtomicU64,
    /// Monotonic start timestamp (ns) of the currently executing `BexTask` (`0` when idle/scheduler).
    run_start_ns: AtomicU64,
    /// Cooperative preemption flag checked in `baml_rt_safepoint_poll` / `baml_rt_safepoint_or_overflow`.
    preempt_requested: AtomicBool,
    /// Pointer to live `OSWorker.header.stack_limit` while `worker_loop` is active.
    #[cfg(not(stackless))]
    preempt_stack_limit_ptr: AtomicPtr<AtomicUsize>,
    /// Reader refcount + `PREEMPT_EXITING` bit guarding `preempt_stack_limit_ptr` teardown.
    #[cfg(not(stackless))]
    preempt_guard: AtomicUsize,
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
            #[cfg(not(stackless))]
            next_run_item: AtomicPtr::new(ptr::null_mut()),
            #[cfg(not(stackless))]
            next_run_seq: AtomicU64::new(0),
            #[cfg(not(stackless))]
            deque: ChaseLevDeque::new(),
            timers: Mutex::new(TimerHeap::new()),
            next_deadline_ns: AtomicU64::new(u64::MAX),
            run_start_ns: AtomicU64::new(0),
            preempt_requested: AtomicBool::new(false),
            #[cfg(not(stackless))]
            preempt_stack_limit_ptr: AtomicPtr::new(ptr::null_mut()),
            #[cfg(not(stackless))]
            preempt_guard: AtomicUsize::new(PREEMPT_EXITING),
            local: RefCell::new(WorkerLocalCaches::new(slot)),
        }
    }
}

// ============================================================================
// SchedulerWakeGate (Lifetime-Safe External Wakeup Bridge)
// ============================================================================

struct LiveNativeFutures {
    closed: bool,
    tasks: std::collections::HashSet<usize>,
}

/// Lifetime-safe wakeup gate bridging external threads (`NativeFutureTask` wakers,
/// BEP-092 async future wakers, `bex2_blocking`, GC-finalized [`crate::PermitDropGuard`])
/// to a [`BexScheduler`].
pub struct SchedulerWakeGate {
    scheduler: RwLock<Option<*const BexScheduler>>,
    live_native_futures: Mutex<LiveNativeFutures>,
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
        })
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
        if !state.closed {
            state.tasks.insert(ptr as usize);
        }
    }

    /// Removes `ptr` from the live registry (does not modify `ptr`'s refcount).
    pub(crate) fn unregister_native_future(&self, ptr: *mut NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        state.tasks.remove(&(ptr as usize));
    }

    /// Marks the registry closed and upgrades every still-live [`NativeFutureTask`]
    /// via [`NativeFutureTask::try_add_ref`] while holding the registry lock (preventing
    /// any concurrent `release_ref` from freeing a task mid-upgrade).
    fn close_and_drain_native_futures(&self) -> Vec<*mut NativeFutureTask> {
        let mut state = self.live_native_futures.lock().unwrap();
        state.closed = true;
        let tasks = std::mem::take(&mut state.tasks);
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

    /// Wakes `(task, expected_gen)` if the owning [`BexScheduler`] is still alive.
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

    /// Enqueues a [`RunItem`] (`NativeFutureTask` or `BexTask`) if the owning
    /// [`BexScheduler`] is still alive. Returns `true` if enqueued, `false` if dropped.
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

    /// Spawns a C-ABI `NativeFutureTask` onto the owning [`BexScheduler`] (pushing to the
    /// global queue if called off-worker). Returns null if the scheduler was already dropped.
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

/// RAII claim guard over [`BexScheduler::poller_claimed`] ensuring `SeqCst` release on drop.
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

// ============================================================================
// BexScheduler (Canonical Coordinator — Re-Exported as `Scheduler`)
// ============================================================================

/// Unified M:N work-stealing scheduler coordinator owning `OSWorker`s,
/// [`BexTaskSlab`], [`BexStackArenaPool`], [`WaiterPool`], [`SchedulerParkState`],
/// per-worker 4-ary timer heaps, and optional [`IoPollerOps`].
pub struct BexScheduler {
    pub runtime: Arc<Runtime>,
    pub tasks: BexTaskSlab,
    pub stacks: BexStackArenaPool,
    pub waiters: WaiterPool,
    pub semaphores: Arc<SemaphoreCoordinator>,
    pub atomic_locks: AtomicLockTable,
    pub pkg_init: PackageInitTable,
    wake_gate: Arc<SchedulerWakeGate>,
    #[cfg(not(stackless))]
    self_weak: OnceLock<Weak<Self>>,

    max_workers: usize,
    #[cfg(not(stackless))]
    max_searching: u16,
    migrate_stress: bool,
    #[cfg(not(stackless))]
    workers_spawned: AtomicBool,
    #[cfg(not(stackless))]
    preempt_mon_started: AtomicBool,
    #[cfg(not(stackless))]
    bg_workers: Mutex<Vec<JoinHandle<()>>>,
    #[cfg(not(stackless))]
    preempt_mon_handle: Mutex<Option<JoinHandle<()>>>,

    workers: Vec<WorkerSlot>,
    #[cfg(not(stackless))]
    parkers: Vec<OSWorkerParker>,
    #[cfg(not(stackless))]
    park_state: SchedulerParkState,

    /// Wait-free-consumer Treiber batch stack global inject queue (`RunItem`).
    #[cfg(not(stackless))]
    global_queue: VyukovMpscQueue,
    /// Stackless model: the single FIFO run queue the driver pops from.
    #[cfg(stackless)]
    run_queue: Mutex<std::collections::VecDeque<RunItem>>,
    /// Stackless model: root tasks started by the embedder and their outcomes.
    #[cfg(stackless)]
    roots: Mutex<stackless_driver::RootTable>,

    /// Fallback indexed 4-ary timer heap for native timers armed from external threads.
    external_timers: Mutex<TimerHeap>,
    external_next_deadline_ns: AtomicU64,
    next_timer_seq: AtomicU64,

    /// Single-poller ownership flag ensuring at most 1 thread polls `IoPollerOps`
    /// (or `timer_parker.park_timeout` when pure-compute) at a time.
    poller_claimed: AtomicBool,
    /// Monotonic timestamp (ns) of the most recent `poll_nonblocking` or `poll_blocking`
    /// call; used to prevent I/O poller starvation when all `OSWorker`s are 100% CPU-busy.
    last_netpoll_ns: AtomicU64,
    /// Sole pure-compute timer sleeper parker (used when `IoPollerOps` is unregistered).
    #[cfg(not(stackless))]
    timer_parker: OSWorkerParker,

    /// Optional per-scheduler `IoPollerOps` override (falls back to process-wide `GLOBAL_IO_POLLER_OPS`).
    local_io_poller_ops: AtomicPtr<IoPollerOps>,
    local_io_poller_state: AtomicPtr<c_void>,
    /// Optional per-scheduler `NetWaitOps` override (falls back to `GLOBAL_NET_WAIT_OPS`).
    local_net_wait_ops: AtomicPtr<NetWaitOps>,

    /// Preemption monitor sleep/wake signal for instant shutdown.
    #[cfg(not(stackless))]
    preempt_mon_lock: Mutex<bool>,
    #[cfg(not(stackless))]
    preempt_mon_cv: Condvar,

    root_done: AtomicBool,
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

/// Public re-export alias preserving existing `Scheduler` API name.
pub type Scheduler = BexScheduler;

// SAFETY: All interior state is atomic, mutex-protected, or slot-owner exclusive.
unsafe impl Send for BexScheduler {}
// SAFETY: Concurrent access is synchronized via atomics and locks.
unsafe impl Sync for BexScheduler {}

#[cfg(not(stackless))]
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

#[cfg(not(stackless))]
fn detect_migrate_stress() -> bool {
    std::env::var("BAML_MIGRATE_STRESS")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

/// Lock-free post-STW notification registered on `Runtime.safepoint` to wake `run_finalizer_queue`.
fn on_finalizers_enqueued_cb(context: *const c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: Registered by `BexScheduler::with_worker_count` and cleared in `detach`/`Drop`.
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    scheduler.wake_finalizer_task();
}

/// Stop-The-World GC `ExtraRootVisitorFn` registered on `Runtime.safepoint`.
unsafe fn visit_scheduler_roots(context: *const c_void, visitor: &mut dyn RootVisitor) {
    if context.is_null() {
        return;
    }
    // SAFETY: Registered by `BexScheduler::with_worker_count` and removed before drop.
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    // SAFETY: Called exclusively during Stop-The-World GC while all `OSWorker`s are paused.
    unsafe {
        scheduler
            .tasks
            .visit_gc_roots(&scheduler.runtime.stack_maps, visitor);
        scheduler.pkg_init.visit_gc_roots(visitor);
        #[cfg(stackless)]
        scheduler.visit_root_table(visitor);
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
        // Multi-scheduler routing (`NB-16`): if `owner_gate` belongs to a DIFFERENT
        // `BexScheduler`, route directly through its `SchedulerWakeGate`!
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
        #[cfg(not(stackless))]
        let workers = detect_worker_count();
        // The stackless model runs every task on one worker.
        #[cfg(stackless)]
        let workers = 1;
        Self::with_worker_count(runtime, workers)
    }

    /// Creates a [`BexScheduler`] with an explicit maximum `OSWorker` count (`1..=64`).
    pub fn with_worker_count(runtime: Arc<Runtime>, max_workers: usize) -> Arc<Self> {
        #[cfg(not(stackless))]
        let max_workers = max_workers.clamp(1, 64);
        // The stackless model has exactly one worker, whatever is requested.
        #[cfg(stackless)]
        let max_workers = {
            let _ = max_workers;
            1
        };
        #[cfg(not(stackless))]
        #[allow(clippy::cast_possible_truncation)]
        let max_searching = (max_workers / 2).max(1) as u16;
        #[cfg(not(stackless))]
        let migrate_stress = detect_migrate_stress();
        #[cfg(stackless)]
        let migrate_stress = false;
        let workers = (0..max_workers).map(WorkerSlot::new).collect();
        #[cfg(not(stackless))]
        let parkers = (0..max_workers).map(|_| OSWorkerParker::new()).collect();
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
            #[cfg(not(stackless))]
            self_weak: OnceLock::new(),
            max_workers,
            #[cfg(not(stackless))]
            max_searching,
            migrate_stress,
            #[cfg(not(stackless))]
            workers_spawned: AtomicBool::new(max_workers <= 1),
            #[cfg(not(stackless))]
            preempt_mon_started: AtomicBool::new(false),
            #[cfg(not(stackless))]
            bg_workers: Mutex::new(Vec::new()),
            #[cfg(not(stackless))]
            preempt_mon_handle: Mutex::new(None),
            workers,
            #[cfg(not(stackless))]
            parkers,
            #[cfg(not(stackless))]
            park_state: SchedulerParkState::new(),
            #[cfg(not(stackless))]
            global_queue: VyukovMpscQueue::new(),
            #[cfg(stackless)]
            run_queue: Mutex::new(std::collections::VecDeque::new()),
            #[cfg(stackless)]
            roots: Mutex::new(stackless_driver::RootTable::default()),
            external_timers: Mutex::new(TimerHeap::new()),
            external_next_deadline_ns: AtomicU64::new(u64::MAX),
            next_timer_seq: AtomicU64::new(1),
            poller_claimed: AtomicBool::new(false),
            last_netpoll_ns: AtomicU64::new(0),
            #[cfg(not(stackless))]
            timer_parker: OSWorkerParker::new(),
            local_io_poller_ops: AtomicPtr::new(ptr::null_mut()),
            local_io_poller_state: AtomicPtr::new(ptr::null_mut()),
            local_net_wait_ops: AtomicPtr::new(ptr::null_mut()),
            #[cfg(not(stackless))]
            preempt_mon_lock: Mutex::new(false),
            #[cfg(not(stackless))]
            preempt_mon_cv: Condvar::new(),
            root_done: AtomicBool::new(false),
            shutdown: AtomicBool::new(false),
            finalizers: FinalizerState::new(),
            telemetry_hooks: Mutex::new(TelemetryHooks::default()),
            has_telemetry_hooks: AtomicBool::new(false),
        });

        let raw_ptr = Arc::as_ptr(&sched).cast::<c_void>().cast_mut();
        #[cfg(not(stackless))]
        let _ = sched.self_weak.set(Arc::downgrade(&sched));
        sched.wake_gate.bind(Arc::as_ptr(&sched));
        sched.runtime.scheduler.store(raw_ptr, Ordering::Release);
        // SAFETY: `raw_ptr` stays valid until `detach()` or `Drop` removes the hooks.
        unsafe {
            sched
                .runtime
                .safepoint
                .add_extra_root_visitor(visit_scheduler_roots, raw_ptr.cast_const());
            sched.runtime.safepoint.set_on_finalizers_enqueued(Some((
                on_finalizers_enqueued_cb,
                raw_ptr.cast_const(),
            )));
        }
        sched
    }

    /// Returns a cloned lifetime-safe [`SchedulerWakeGate`].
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

    /// Returns a borrowed reference to the [`BexScheduler`] attached to `worker.runtime`.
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

    /// Returns the active worker slot if the calling OS thread is currently inside
    /// THIS [`BexScheduler`]'s `worker_loop`.
    #[inline]
    pub fn current_worker_slot(&self) -> Option<usize> {
        let self_ptr = ptr::from_ref(self);
        CURRENT_WORKER_SLOT.with(|c| match c.get() {
            Some((s, slot)) if s == self_ptr => Some(slot),
            _ => None,
        })
    }

    /// Returns the maximum configured number of `OSWorker` threads.
    #[inline]
    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    /// Returns `true` if background `OSWorker` threads (`1..N`) have been spawned.
    #[cfg(not(stackless))]
    #[inline]
    pub fn workers_spawned(&self) -> bool {
        self.workers_spawned.load(Ordering::Acquire)
    }

    /// Installs a per-scheduler [`IoPollerOps`] override (primarily for isolated tests).
    ///
    /// # Safety
    /// `ops` and `state` must remain valid for the lifetime of this [`BexScheduler`].
    pub unsafe fn set_local_io_poller(&self, ops: *const IoPollerOps, state: *mut c_void) {
        self.local_io_poller_state.store(state, Ordering::Release);
        self.local_io_poller_ops
            .store(ops.cast_mut(), Ordering::Release);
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

    /// Registers optional Phase 3 (`bex2_telemetry`) lifecycle hooks.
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

    // ========================================================================
    // Per-OSWorker Local Allocation & Release Helpers (Zero Mutexes on Hot Path)
    // ========================================================================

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

    // ========================================================================
    // Lazy Worker Spawning & Cooperative Preemption Watchdog
    // ========================================================================

    #[cfg(not(stackless))]
    /// Lazily spawns background `OSWorker`s `1..max_workers` and the non-GC
    /// cooperative-preemption watchdog thread on first `spawn`.
    pub fn ensure_workers_started(&self) {
        let need_workers = !self.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1;
        let need_mon = !self.preempt_mon_started.load(Ordering::Acquire);
        if !need_workers && !need_mon {
            return;
        }
        let Some(sched_arc) = self.self_weak.get().and_then(Weak::upgrade) else {
            return;
        };
        if need_workers {
            let mut guard = self.bg_workers.lock().unwrap();
            if !self.workers_spawned.load(Ordering::Acquire) && self.max_workers > 1 {
                for slot in 1..self.max_workers {
                    let sched_clone = Arc::clone(&sched_arc);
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
        }
        if need_mon {
            let mut mon_guard = self.preempt_mon_handle.lock().unwrap();
            if !self.preempt_mon_started.load(Ordering::Acquire) {
                {
                    let mut stop = self.preempt_mon_lock.lock().unwrap();
                    *stop = false;
                }
                let sched_clone = Arc::clone(&sched_arc);
                let mon_handle = thread::Builder::new()
                    .name("bex2-preempt-monitor".to_owned())
                    .spawn(move || {
                        sched_clone.preempt_monitor_loop();
                    })
                    .expect("spawn preemption monitor thread");
                *mon_guard = Some(mon_handle);
                self.preempt_mon_started.store(true, Ordering::Release);
            }
        }
    }

    #[cfg(not(stackless))]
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
        let mut stop_guard = self.preempt_mon_lock.lock().unwrap();
        loop {
            if *stop_guard {
                return;
            }
            let (g, _) = self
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
            }

            stop_guard = self.preempt_mon_lock.lock().unwrap();
        }
    }

    #[cfg(not(stackless))]
    /// Checks whether runnable work or an expired timer is waiting while any
    /// `OSWorker` has executed the same `BexTask` for `>= PREEMPT_SLICE_NS` (10 ms),
    /// and cooperatively requests preemption via `stack_limit = usize::MAX`.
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
        if !has_expired_timer && !self.any_queued_work() {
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

    #[cfg(not(stackless))]
    /// Atomically sets `preempt_requested = true` and poisons `worker.header.stack_limit = usize::MAX`
    /// on `slot` without risking use-after-free during `OSWorker` loop exit.
    fn request_preempt_slot(&self, slot: usize) {
        let ws = &self.workers[slot];
        // Increment reader count unless `PREEMPT_EXITING` is set.
        let mut cur = ws.preempt_guard.load(Ordering::Acquire);
        loop {
            if (cur & PREEMPT_EXITING) != 0 {
                return;
            }
            match ws.preempt_guard.compare_exchange_weak(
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
        let sl_ptr = ws.preempt_stack_limit_ptr.load(Ordering::Acquire);
        if !sl_ptr.is_null() {
            // SAFETY: Holding a `preempt_guard` reader reference guarantees `OSWorker`
            // has not exited `worker_loop` and `stack_limit` is live.
            // SeqCst poisons `stack_limit` for compiled prologue/backedge checks.
            unsafe { (*sl_ptr).store(usize::MAX, Ordering::SeqCst) };
        }

        ws.preempt_guard.fetch_sub(1, Ordering::Release);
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

    #[cfg(not(stackless))]
    /// Requests preemption on a specific worker slot (exposed for tests).
    pub fn force_preempt_slot(&self, slot: usize) {
        if slot < self.max_workers {
            self.request_preempt_slot(slot);
        }
    }

    // ========================================================================
    // NativeFutureTask Spawning & Native Timer Arming
    // ========================================================================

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

    /// Arms a native callback timer (`cb(ctx)`) at monotonic `deadline_ns` on the
    /// current `OSWorker`'s 4-ary timer heap (or `external_timers` if called off-worker).
    /// Powers `BexHyperTimer`.
    pub fn arm_native_timer(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) {
        let _ = self.arm_native_timer_cancellable(deadline_ns, cb, ctx);
    }

    /// Arms a cancellable native callback timer (`cb(ctx)`) at monotonic `deadline_ns`
    /// on the current `OSWorker`'s indexed 4-ary timer heap (or `external_timers` if
    /// called off-worker), returning a [`TimerHandle`] for `O(log_4 N)` cancellation.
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

    /// Cancels a previously armed timer in `O(log_4 N)`.
    /// Returns `true` iff the timer was still armed and removed BEFORE firing.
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

    // ========================================================================
    // Root Task Execution & Teardown
    // ========================================================================

    #[cfg(not(stackless))]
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
        self.root_done.store(false, Ordering::Release);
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

    #[cfg(not(stackless))]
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

    /// Configures the statically compiled package count (`0..static_pkg_count`).
    pub fn set_static_pkg_count(&self, count: u32) {
        self.pkg_init.set_static_pkg_count(count);
    }

    /// Allocates a new dynamic package ID (`static_pkg_count + idx`) in `Uninit` state.
    pub fn allocate_dynamic_package_id(&self, has_own_init: bool) -> u32 {
        self.pkg_init.allocate_dynamic_package_id(has_own_init)
    }

    /// Resolves an immediate [`TrySendOutcome`] into `(CHANNEL_WAIT_*, wake)` while
    /// marking `channel` dirty for Minor GC if a Nursery `Value` was buffered.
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

    /// Resolves an immediate [`TryRecvOutcome`] into `(CHANNEL_WAIT_*, Value, wake)` while
    /// marking `channel` dirty for Minor GC if a refilled Nursery `Value` was buffered.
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

    /// Runs `f` with a fresh `direct_task_id` scope on `worker`, restoring the
    /// prior ID afterwards (used by non-stack-switching direct-call fallbacks).
    #[inline]
    #[cfg(all(
        not(stackless),
        not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))
    ))]
    fn with_fresh_direct_task_id<R>(
        worker: &mut OSWorker,
        f: impl FnOnce(&mut OSWorker) -> R,
    ) -> R {
        let prev = worker.replace_direct_task_id(0);
        let res = f(worker);
        worker.replace_direct_task_id(prev);
        res
    }

    #[cfg(not(stackless))]
    /// Executes static `baml_program_init` at most once per [`Runtime`] inside a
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

            self.root_done.store(false, Ordering::Release);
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

    #[cfg(not(stackless))]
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

    #[cfg(not(stackless))]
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

    #[cfg(not(stackless))]
    /// Cleanly stops and joins all lazily spawned background `OSWorker` threads,
    /// keeping `preempt_mon` running until AFTER every worker thread has joined so
    /// CPU-bound background workers are guaranteed to yield promptly on shutdown!
    pub fn shutdown_background_workers(&self, worker: &mut OSWorker) {
        self.shutdown.store(true, Ordering::SeqCst);
        // Proactively preempt all running slots before waking & joining workers.
        for slot in 0..self.max_workers {
            if self.workers[slot].run_start_ns.load(Ordering::Acquire) != 0 {
                self.request_preempt_slot(slot);
            }
        }
        self.wake_all_workers();

        let worker_handles: Vec<JoinHandle<()>> = {
            let mut guard = self.bg_workers.lock().unwrap();
            std::mem::take(&mut *guard)
        };
        if !worker_handles.is_empty() {
            worker.enter_idle();
            for handle in worker_handles {
                let _ = handle.join();
            }
            worker.exit_idle();
        }

        // Only stop and join `preempt_mon` AFTER all worker threads have exited!
        {
            let mut stop = self.preempt_mon_lock.lock().unwrap();
            *stop = true;
            self.preempt_mon_cv.notify_all();
        }
        let mon_handle = self.preempt_mon_handle.lock().unwrap().take();
        if let Some(handle) = mon_handle {
            worker.enter_idle();
            let _ = handle.join();
            worker.exit_idle();
        }

        // Reset lazy-spawn flags in case another root task runs on this Scheduler.
        self.workers_spawned
            .store(self.max_workers <= 1, Ordering::Release);
        self.preempt_mon_started.store(false, Ordering::Release);
    }

    /// Wakes (or lazily spawns) the single persistent `run_finalizer_queue` finalizer task.
    ///
    /// Fast path is lock-free and zero-allocation: ONLY calls `wake_task(run_finalizer_queue, gen)`
    /// when `parked_on_queue.swap(false, SeqCst)` was `true`, preventing spurious wakeups
    /// while `run_finalizer_queue` is suspended inside a `cleanup()` body.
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
                    #[cfg(not(stackless))]
                    (*task).init_stack(
                        stack,
                        baml_rt_finalizer_loop_trampoline as *const () as usize,
                    );
                    #[cfg(stackless)]
                    (*task).init_stack(stack);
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

    #[cfg(not(stackless))]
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

    #[cfg(not(stackless))]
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

    /// Detaches this [`BexScheduler`] from `Runtime` (unregistering its GC root visitor
    /// and finalizer wake hook).
    pub fn detach(&self) {
        let self_ptr = ptr::from_ref(self).cast::<c_void>();
        self.runtime
            .safepoint
            .clear_on_finalizers_enqueued(self_ptr);
        self.runtime
            .safepoint
            .remove_extra_root_visitor(visit_scheduler_roots, self_ptr);
        self.runtime
            .scheduler
            .store(ptr::null_mut(), Ordering::Release);
    }

    // ========================================================================
    // Core Work-Stealing Loop, Adaptive Spinning & Unified Parking
    // ========================================================================

    #[cfg(not(stackless))]
    fn background_worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker) {
        self.worker_loop(slot, worker, false);
    }

    #[cfg(not(stackless))]
    fn worker_loop(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, is_main: bool) {
        let _slot_guard = WorkerSlotGuard::enter(ptr::from_ref(self), slot);

        // Publish `worker.header.stack_limit` for cooperative preemption poisoning.
        let ws = &self.workers[slot];
        ws.preempt_stack_limit_ptr.store(
            ptr::from_ref(&*worker.header.stack_limit).cast_mut(),
            Ordering::Release,
        );
        ws.preempt_requested.store(false, Ordering::Release);
        ws.run_start_ns.store(0, Ordering::Release);
        // Clear `PREEMPT_EXITING` bit so preemption watchdog can observe this worker.
        ws.preempt_guard.store(0, Ordering::Release);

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
                    if self.park_state.stop_searching() {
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
                    if self.park_state.stop_searching() {
                        self.maybe_wake_worker();
                    }
                }
                self.execute_run_item(slot, worker, item);
            }
        }

        // Clean exit: release searching token if still held, fence out preemption watchdog,
        // and flush per-worker caches back to central pools.
        if is_searching {
            let _ = self.park_state.stop_searching();
        }
        ws.run_start_ns.store(0, Ordering::Release);
        ws.preempt_requested.store(false, Ordering::Release);
        // Set `PREEMPT_EXITING` and wait for any in-flight preemption reader to finish.
        ws.preempt_guard.fetch_or(PREEMPT_EXITING, Ordering::AcqRel);
        while (ws.preempt_guard.load(Ordering::Acquire) & !PREEMPT_EXITING) != 0 {
            core::hint::spin_loop();
        }
        ws.preempt_stack_limit_ptr
            .store(ptr::null_mut(), Ordering::Release);
        self.flush_worker_local_caches(slot);
    }

    #[inline]
    fn execute_run_item(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, item: RunItem) {
        if let Some(task) = item.as_bex_task() {
            self.run_task_step(slot, worker, task);
        } else if let Some(nf_ptr) = item.as_native_future() {
            self.run_native_future_step(slot, worker, nf_ptr);
        }
    }

    /// Polls one [`NativeFutureTask`] directly on `worker.scheduler_sp` inside
    /// `worker.in_native(...)` (zero `BexTaskStack`, zero STW GC delay!).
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

    #[cfg(not(stackless))]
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
            let next_seq = ws.next_run_seq.load(Ordering::Relaxed).wrapping_add(1);
            ws.next_run_seq.store(next_seq, Ordering::Relaxed);
            let displaced = ws.next_run_item.swap(item.into_raw(), Ordering::AcqRel);
            if let Some(disp_item) = RunItem::from_raw(displaced)
                && let Err(overflow) = ws.deque.push_bottom(disp_item.into_raw())
            {
                let mut spilled_raw = Vec::with_capacity(130);
                ws.deque.spill_half(&mut spilled_raw);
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

    /// Enqueues a runnable `*mut BexTask` onto `slot`'s local queue.
    #[inline]
    pub fn enqueue_task(&self, slot: usize, task: *mut BexTask) {
        self.enqueue_run_item(slot, RunItem::from_bex_task(task));
    }

    #[cfg(not(stackless))]
    /// Wait-free push onto the global Vyukov MPSC queue + `maybe_wake_worker`.
    #[inline]
    pub fn push_global(&self, item: RunItem) {
        self.global_queue.push(item);
        self.maybe_wake_worker();
    }

    #[cfg(not(stackless))]
    #[inline]
    fn push_global_batch(&self, items: &[RunItem]) {
        if items.is_empty() {
            return;
        }
        self.global_queue.push_batch(items);
        self.maybe_wake_worker();
    }

    #[cfg(not(stackless))]
    #[inline]
    fn wake_poller_or_timer_sleeper(&self) {
        if let Some((ops, state)) = self.active_io_poller() {
            // SAFETY: Registered `IoPollerOps::wake` is thread-safe and lock-free coalesced.
            unsafe { (ops.wake)(state) };
        } else {
            self.timer_parker.unpark_plain();
        }
    }

    #[cfg(not(stackless))]
    #[inline]
    fn maybe_wake_worker(&self) {
        self.park_state
            .maybe_wake_worker(&self.parkers, || self.wake_poller_or_timer_sleeper());
    }

    #[cfg(not(stackless))]
    fn wake_all_workers(&self) {
        self.park_state
            .wake_all_idle(&self.parkers, || self.wake_poller_or_timer_sleeper());
    }

    #[cfg(not(stackless))]
    fn pop_global(&self, dst_deque: Option<&ChaseLevDeque<u8>>) -> Option<RunItem> {
        if !self.global_queue.has_items(Ordering::Acquire) {
            return None;
        }
        let max_extra = if !self.migrate_stress && dst_deque.is_some() {
            (self.global_queue.approx_len() / self.max_workers.max(1)).min(16)
        } else {
            0
        };
        let mut overflow_item: Option<RunItem> = None;
        let first = self.global_queue.pop_batch(max_extra, |extra| {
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
            self.global_queue.push(ov);
        }
        first
    }

    /// Tries a single non-blocking poll of `IoPollerOps` if registered, waiters exist,
    /// and `poller_claimed` is uncontended. Returns the first woken [`RunItem`] directly!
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

    #[cfg(not(stackless))]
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

    #[cfg(not(stackless))]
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
        if !self.park_state.is_poller_parked()
            && (unsafe { (ops.has_waiters)(state) } != 0
                || self.min_global_timer_deadline() != u64::MAX)
        {
            self.maybe_wake_worker();
        }
    }

    #[cfg(not(stackless))]
    #[inline]
    fn has_active_io_waiters(&self) -> bool {
        self.active_io_poller()
            .is_some_and(|(ops, state)| unsafe { (ops.has_waiters)(state) } != 0)
    }

    #[cfg(not(stackless))]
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
            local.poll_tick = local.poll_tick.wrapping_add(1);
            local.poll_tick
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
        if let Some(rn) =
            RunItem::from_raw(ws.next_run_item.swap(ptr::null_mut(), Ordering::AcqRel))
        {
            return Some(rn);
        }

        // 3. Local 256-slot Chase-Lev deque.
        if let Some(raw) = ws.deque.pop_bottom()
            && let Some(item) = RunItem::from_raw(raw)
        {
            return Some(item);
        }

        // 4. Global Vyukov MPSC queue (batch pull into local deque).
        if let Some(item) = self.pop_global(Some(&ws.deque)) {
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
            if self.park_state.try_start_searching(self.max_searching) {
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
            if let Some(item) = self.pop_global(Some(&ws.deque)) {
                return Some(item);
            }
            self.poll_external_timers();
            if let Some(item) = self.try_poll_io_nonblocking() {
                return Some(item);
            }
            if let Some(rn) =
                RunItem::from_raw(ws.next_run_item.swap(ptr::null_mut(), Ordering::AcqRel))
            {
                return Some(rn);
            }
            if let Some(raw) = ws.deque.pop_bottom()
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

    #[cfg(not(stackless))]
    fn steal_once(&self, slot: usize, steal_runnext: bool) -> Option<RunItem> {
        let n = self.workers.len();
        if n <= 1 {
            return None;
        }
        let ws = &self.workers[slot];
        let start = {
            let mut local = ws.local.borrow_mut();
            local.next_rand() % n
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
            if let Some(raw) = victim.deque.steal_half_into(&ws.deque, |_| {})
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
                let candidate = victim.next_run_item.load(Ordering::Acquire);
                if !candidate.is_null() {
                    let seq0 = victim.next_run_seq.load(Ordering::Acquire);
                    for _ in 0..256 {
                        core::hint::spin_loop();
                    }
                    if victim.next_run_seq.load(Ordering::Acquire) == seq0
                        && victim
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

    #[cfg(not(stackless))]
    fn any_queued_work(&self) -> bool {
        if self.global_queue.has_items(Ordering::SeqCst) {
            return true;
        }
        for ws in &self.workers {
            if !ws.next_run_item.load(Ordering::Acquire).is_null() || !ws.deque.is_empty() {
                return true;
            }
        }
        false
    }

    #[cfg(not(stackless))]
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
            let was_last = self.park_state.stop_searching();
            if was_last {
                // Delicate Dance: SeqCst fence + final recheck of all queues & timers!
                fence(Ordering::SeqCst);
                if self.any_queued_work() || self.has_expired_timers() {
                    return None;
                }
            }
        }

        if self.is_stopping(is_main) || self.any_queued_work() {
            return None;
        }

        if self.has_telemetry_hooks.load(Ordering::Acquire) {
            let hook = self.telemetry_hooks.lock().unwrap().on_worker_idle;
            if let Some(f) = hook {
                f(ptr::from_mut(worker));
            }
        }

        // Step 2: Enter `SAFEPOINT_IDLE` so STW GC pins this worker without waking it!
        worker.enter_idle();

        // Step 3 & 4: Try to become the single poller / timer sleeper!
        let mut bounced_off_poller_claim = false;
        if let Some(poller_guard) = PollerClaimGuard::try_claim(&self.poller_claimed) {
            if let Some((ops, state)) = self.active_io_poller() {
                match self.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        // Post-set SeqCst recheck (pairs with `maybe_wake_worker` / `wake_all`).
                        if self.is_stopping(is_main) || self.any_queued_work() {
                            self.park_state.clear_poller_parked();
                            drop(poller_guard);
                            worker.exit_idle();
                            return None;
                        }
                        let earliest = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if earliest != u64::MAX && now >= earliest {
                            self.park_state.clear_poller_parked();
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
                                timeout_ns,
                                io_poller_wake_callback,
                                (&raw mut ctx).cast::<c_void>(),
                            )
                        };
                        let wake_now = monotonic_now_ns();
                        self.last_netpoll_ns.store(wake_now, Ordering::Relaxed);
                        self.park_state.clear_poller_parked();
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
                match self.park_state.set_poller_parked() {
                    SetPollerParkedOutcome::BecameSearching => {
                        *is_searching = true;
                        drop(poller_guard);
                        worker.exit_idle();
                        return None;
                    }
                    SetPollerParkedOutcome::Set => {
                        // Re-read `min_global_timer_deadline()` AFTER `set_poller_parked()`'s
                        // `SeqCst` fence to close the Dekker race against `arm_timer_entry`
                        // arming an earlier deadline concurrently.
                        let earliest_now = self.min_global_timer_deadline();
                        let now = monotonic_now_ns();
                        if !self.is_stopping(is_main)
                            && !self.any_queued_work()
                            && earliest_now != u64::MAX
                            && earliest_now > now
                        {
                            self.timer_parker
                                .park_timeout(Duration::from_nanos(earliest_now - now));
                        }
                        self.park_state.clear_poller_parked();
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
        match self.park_state.push_idle(slot, &self.parkers) {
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
            let woke_searching = self.parkers[slot].park();
            *is_searching = woke_searching;
            worker.exit_idle();
            return None;
        }

        let needs_poller_retry = bounced_off_poller_claim
            && !self.park_state.is_poller_parked()
            && !self.poller_claimed.load(Ordering::SeqCst)
            && (self.has_active_io_waiters() || self.min_global_timer_deadline() != u64::MAX);

        if self.any_queued_work() || self.has_expired_timers() || needs_poller_retry {
            if self
                .park_state
                .try_pop_self_or_wake_top(slot, &self.parkers)
            {
                // Popped ourselves directly off `idle_head` with a searching token!
                *is_searching = true;
                worker.exit_idle();
                return None;
            }
            // Another worker was woken (or already popped us); park cleanly to preserve
            // the no-cycle invariant on `idle_head`.
        }

        let woke_searching = self.parkers[slot].park();
        *is_searching = woke_searching;
        worker.exit_idle();
        None
    }

    #[cfg(not(stackless))]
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
            self.root_done.load(Ordering::SeqCst)
        } else {
            self.shutdown.load(Ordering::SeqCst)
        }
    }

    // ========================================================================
    // Wakeup & Cancellation Helpers
    // ========================================================================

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

    /// Wakes a parked (or parking) [`BexTask`] if its generation matches `expected_gen`.
    ///
    /// - When called from an `OSWorker` of this scheduler: pushes directly into that
    ///   `OSWorker`'s `next_run_item`/local deque (0 global MPSC queue touches!).
    /// - When called from an external thread: pushes onto the wait-free Vyukov MPSC queue.
    pub(crate) fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if Self::try_claim_parked_task(task, expected_gen) {
            self.wake_run_item(RunItem::from_bex_task(task));
        }
    }

    /// Enqueues a runnable [`RunItem`] onto the current `OSWorker` if on-scheduler,
    /// otherwise onto the global Vyukov MPSC queue.
    #[inline]
    pub(crate) fn wake_run_item(&self, item: RunItem) {
        if let Some(slot) = self.current_worker_slot() {
            self.enqueue_run_item(slot, item);
        } else {
            self.push_global(item);
        }
    }

    /// Fires an explicit [`CancelTokenInner`], cascading through every registered
    /// task's inline/sharded [`CancelNode`] subtree and waking all cancelled descendants.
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

    // ========================================================================
    // Per-OSWorker 4-Ary Timer Heaps
    // ========================================================================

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

    #[cfg(not(stackless))]
    #[inline]
    fn has_expired_timers(&self) -> bool {
        let earliest = self.min_global_timer_deadline();
        earliest != u64::MAX && monotonic_now_ns() >= earliest
    }

    /// Polls expired timers across the current `OSWorker` (or all heaps if called off-worker).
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

    #[cfg(not(stackless))]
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
            // SeqCst fence pairs with `park_worker`'s `set_poller_parked()` + post-set
            // `min_global_timer_deadline()` load (Dekker barrier for earlier timer wakeup).
            #[cfg(not(stackless))]
            {
                fence(Ordering::SeqCst);
                // Kick the single polling/timer worker only if our new deadline is earlier!
                if self.park_state.load(LoomOrdering::SeqCst).poller_parked {
                    self.wake_poller_or_timer_sleeper();
                } else {
                    self.maybe_wake_worker();
                }
            }
        }
        handle
    }

    // ========================================================================
    // Direct-Call C-ABI Spawn (Zero SwitchFrame Switch, Zero Plan Alloc on Plain Spawn)
    // ========================================================================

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
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();

        // Fast-path short-circuit when the spawning parent is already cancelled
        // (and not shielded inside `defer`): skip `BexTask` allocation, `StackPool`,
        // and `CancelNode` locking completely, returning a pre-settled cancelled Future.
        if !parent.is_null() && unsafe { (*parent).shielded_depth == 0 && (*parent).is_cancelled() }
        {
            let ty_opt = extract_type_ptr(future_ty_val);
            let future_val = worker.alloc_future_val_typed(0, ty_opt);
            return self.finish_pre_cancelled_future(slot, future_val);
        }

        self.ensure_workers_started();

        let mark = worker.root_mark();
        let r_entry = worker.push_root(entry_val);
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
        // `NB-29`: Tasks spawned inside a `defer` (`shielded_depth > 0`) are detached
        // from the parent's cancellation tree so cleanup work is not pre-cancelled.
        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        if !parent.is_null() && unsafe { (*parent).shielded_depth == 0 } {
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

        // Allocate `FutureObject` (may trigger GC; caller stack is anchored & `r_entry`/`r_ty` are rooted!).
        let ty_opt = extract_type_ptr(worker.get_root(r_ty));
        let future_val = worker.alloc_future_val_typed(child_handle, ty_opt);
        let live_entry = worker.get_root(r_entry);
        worker.pop_roots_to(mark);

        // SAFETY: `child` is not yet enqueued, exclusive access.
        unsafe {
            (*child).future = future_val;
            (*child).entry = live_entry;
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
        self.ensure_workers_started();
        let slot = self.current_worker_slot();
        let parent = worker.ext.current_task.cast::<BexTask>();

        if unsafe { value_layout(plan_val) } != Some(ObjectLayout::Instance) {
            worker.throw_panic(RtPanic::UserPanic("spawn: invalid Plan object"));
            return Value::NULL;
        }

        // Four 16-bit slot indices; the masks make each `as usize` lossless.
        let body_slot = (packed_slots & 0xFFFF) as usize;
        let sem_slot = ((packed_slots >> 16) & 0xFFFF) as usize;
        let tok_slot = ((packed_slots >> 32) & 0xFFFF) as usize;
        let root_slot = ((packed_slots >> 48) & 0xFFFF) as usize;

        // SAFETY: Verified `ObjectLayout::Instance` above.
        let slots = unsafe { instance_slots_ptr(value_as_raw_ptr(plan_val)) };
        let sems_val = unsafe { (*slots.add(sem_slot)).get_relaxed() };
        let toks_val = unsafe { (*slots.add(tok_slot)).get_relaxed() };
        let root_val = unsafe { (*slots.add(root_slot)).get_relaxed() };
        let is_root_spawn = root_val.as_boolean().unwrap_or(false);

        let semaphores = extract_semaphores(sems_val);
        let cancel_tokens = extract_cancel_tokens(toks_val);

        let mark = worker.root_mark();
        let r_plan = worker.push_root(plan_val);

        // Fast-path short-circuit when the spawning parent (unless `root`/shielded) or
        // any attached `CancelToken` is already cancelled: skip `BexTask` allocation,
        // `StackPool`, and `CancelNode` locking completely.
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
        // SAFETY: `child` was exclusively allocated above.
        let (child_gen, child_handle) =
            unsafe { ((*child).generation(Ordering::Acquire), (*child).handle()) };

        let mut cancel_wakes = Vec::new();
        let mut already_cancelled = false;
        let child_node = unsafe { &raw mut (*child).cancel };
        // `NB-29`: Tasks spawned inside a `defer` (`shielded_depth > 0`) are detached
        // from the parent's cancellation tree (matching `root` spawns).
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

        // Allocate `FutureObject` (may trigger GC; `r_plan` is rooted!).
        let fut_ty = synthesize_future_ty_from_plan(worker, worker.get_root(r_plan));
        let future_val = worker.alloc_future_val_typed(child_handle, fut_ty);
        let live_plan = worker.get_root(r_plan);
        worker.pop_roots_to(mark);

        // SAFETY: `live_plan` is a GC-forwarded `InstanceObject`.
        let live_slots = unsafe { instance_slots_ptr(value_as_raw_ptr(live_plan)) };
        let body_val = unsafe { (*live_slots.add(body_slot)).get_relaxed() };

        // SAFETY: `child` is not yet enqueued, exclusive access.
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

    // ========================================================================
    // Task Execution Step & ParkOp Dispatch
    // ========================================================================

    /// Executes one turn of `task` on `worker`, handling pre-start cancellation,
    /// deferred wakeup completion, `enter_task`, and any resulting `ParkOp`.
    fn run_task_step(self: &Arc<Self>, slot: usize, worker: &mut OSWorker, task: *mut BexTask) {
        let ws = &self.workers[slot];
        #[cfg(stackless)]
        let turn_start_ns = monotonic_now_ns();
        #[cfg(stackless)]
        worker.set_fuel(crate::stackless::fuel_refill());
        loop {
            // SAFETY: Exclusive runnable ownership of `task`.
            let t = unsafe { &mut *task };

            // 1. If woken from a parked wait, finalize wait cleanup & check if ready to resume.
            if !matches!(t.active_wait, ActiveWait::None) {
                match self.resolve_active_wait(slot, worker, task) {
                    WaitResolution::Resume => {}
                    WaitResolution::ReParked | WaitResolution::FinishedCancelled => return,
                }
            }

            // 2. If task has never started yet, check cancellation & lazily prepare stack + boot_fn.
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
                        Ok(stack) => {
                            #[cfg(not(stackless))]
                            t.init_stack(stack, baml_rt_task_boot_trampoline as *const () as usize);
                            #[cfg(stackless)]
                            t.init_stack(stack);
                        }
                        Err(err) => {
                            let msg = worker
                                .alloc_string_val(&format!("failed to allocate task stack: {err}"));
                            // SAFETY: `task` is non-moving.
                            let t = unsafe { &mut *task };
                            if let Some(fut) = value_as_future(t.future) {
                                // SAFETY: Valid `FutureObject`.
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
                // Stackless root tasks also get their stack on first run, so
                // roots that have not started hold no stack.
                #[cfg(stackless)]
                if t.is_root && t.stack.is_none() {
                    match self.try_acquire_stack_fast(Some(slot)) {
                        Ok(stack) => t.init_stack(stack),
                        Err(err) => {
                            let (exc, ctx) = worker.build_panic_with_cause(
                                RtPanic::UserPanic(&format!(
                                    "failed to allocate task stack: {err}"
                                )),
                                Value::NULL,
                            );
                            // SAFETY: `task` is non-moving.
                            let t = unsafe { &mut *task };
                            t.thrown_value = exc;
                            t.thrown_context = ctx;
                            t.has_exception = 1;
                            self.complete_stackless_root(slot, task);
                            return;
                        }
                    }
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

            // 4. Transition `TASK_RUNNABLE -> TASK_RUNNING`, record coarse run start
            //    for cooperative preemption, and load task state onto `worker`.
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
            // Record monotonic start timestamp only when watchdog is active (`preempt_mon_started`).
            #[cfg(not(stackless))]
            if self.preempt_mon_started.load(Ordering::Relaxed) {
                ws.run_start_ns.store(monotonic_now_ns(), Ordering::Release);
            }
            // The stackless model measures the entire turn (including immediate
            // `ContinueSameTask` continuations) against the time slice that
            // `baml_rt_safepoint_poll` enforces.
            #[cfg(stackless)]
            ws.run_start_ns.store(turn_start_ns, Ordering::Release);
            worker.set_task_stack_limit(t.stack_limit);

            // 5. Switch from `worker.scheduler_sp` to `task.sp` and run compiled BAML code!
            // SAFETY: `task.sp` points to a valid `SwitchFrame` on `task.stack`.
            #[cfg(not(stackless))]
            unsafe {
                enter_task(ptr::from_mut(worker), task);
            }
            // Stackless: call the boot function or resume the top frame, and
            // keep resuming frames until the task suspends or completes.
            #[cfg(stackless)]
            unsafe {
                self.stackless_run_frames(worker, task);
            }
            // Compiled code and the parking entry points wrote the task
            // through `worker.current_task`; take a fresh reference.
            #[cfg(stackless)]
            // SAFETY: `task` is non-moving and still exclusively ours.
            let t = unsafe { &mut *task };

            // 6. Returned on `worker.scheduler_sp`! Clear preemption timer & save task state.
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

            // 7. Dispatch `ParkOp` on `worker.scheduler_sp` (zero Rust frames on `task.stack`).
            match self.handle_park_op(slot, worker, task, op) {
                StepNext::ContinueSameTask => {
                    #[cfg(not(stackless))]
                    if self.migrate_stress && self.max_workers > 1 {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        self.push_global(RunItem::from_bex_task(task));
                        return;
                    }
                    #[cfg(stackless)]
                    {
                        // Preserve preemption budget across immediate continuations
                        // (e.g. tight `sleep(0ns)` loops): charge fuel and yield back
                        // to the driver once fuel or the turn time slice is exhausted.
                        let remaining = worker.fuel().saturating_sub(1);
                        worker.set_fuel(remaining);
                        if remaining <= 0
                            || monotonic_now_ns().saturating_sub(turn_start_ns)
                                >= crate::stackless::time_slice_ns()
                        {
                            t.set_state(TASK_RUNNABLE, Ordering::Release);
                            self.push_global(RunItem::from_bex_task(task));
                            return;
                        }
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
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> bool {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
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
        if let Some(fut) = value_as_future(t.future) {
            // SAFETY: Valid `FutureObject`; null payload/context defers exception allocation
            // to `deliver_settled_future` so each awaiting task gets a fresh `Cancelled`.
            unsafe {
                self.settle_future_fast(slot, fut, FUTURE_CANCELLED, Value::NULL, Value::NULL);
            }
        }
        self.finish_and_free_spawned_task(slot, task);
    }

    /// Finalizes a task's [`CancelNode`] (atomically transitioning `TASK_DEAD`
    /// under `cancel.lock`, detaching from parent, re-parenting any escaped children
    /// to live grandparent/`ext_tokens`, and unregistering explicit `CancelToken`s).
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

    /// Shared task teardown releasing cancel node, held semaphores, held atomic locks,
    /// and task stack — and returning every newly admitted/granted waiter (`NB-53`/`NB-112`).
    /// Called identically from BOTH root-task completion and spawned-task completion.
    #[allow(clippy::type_complexity)]
    fn release_task_resources(
        &self,
        slot: Option<usize>,
        task: *mut BexTask,
    ) -> (Vec<(*mut BexTask, u32)>, Vec<(*mut BexTask, u32)>) {
        self.finish_task_cancel_node(slot, task);

        // SAFETY: Exclusive ownership of `TASK_DEAD` `task`.
        let t = unsafe { &mut *task };
        let task_gen = t.generation(Ordering::Acquire);
        let sem_wakes = if !t.held_semaphores.is_empty() {
            let held_sems = std::mem::take(&mut t.held_semaphores);
            self.semaphores.release_spawn_semaphores(&held_sems)
        } else {
            Vec::new()
        };

        // Guard `AtomicLockTable`'s mutex behind `t.atomic_lock_depth > 0` so
        // normal tasks NEVER touch `AtomicLockTable`'s lock!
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
        let (sem_wakes, atomic_wakes) = self.release_task_resources(slot, task);
        // SAFETY: `task` is `TASK_DEAD`, stack released, cancel node finished.
        unsafe { self.free_task_fast(slot, task) };

        for (w, g) in sem_wakes {
            self.wake_task(w, g);
        }
        for (w, g) in atomic_wakes {
            self.wake_task(w, g);
        }
    }

    fn resolve_active_wait(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> WaitResolution {
        // SAFETY: Exclusive runnable ownership of `task`.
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
                    if admitted.load(Ordering::SeqCst) || t.is_cancelled() {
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
                // SAFETY: Releases task's own reference on `node`.
                unsafe { self.release_waiter_fast(Some(slot), node) };
                if let Some(fut) = value_as_future(t.park_val0) {
                    // SAFETY: Valid `FutureObject`.
                    let status = unsafe { future_status(fut) };
                    if status != FUTURE_PENDING {
                        t.park_val0 = Value::NULL;
                        self.deliver_settled_future(worker, task, fut);
                        return WaitResolution::Resume;
                    }
                    if !shielded && t.is_cancelled() {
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
                // SAFETY: `group` is alive via our task reference.
                let winner = unsafe { (*group).winner() };
                if let Some(idx) = winner {
                    for n in nodes {
                        // SAFETY: Releases task's reference on each waiter node.
                        unsafe { self.release_waiter_fast(Some(slot), n) };
                    }
                    // SAFETY: Releases task's reference on `group`.
                    unsafe { AwaitAnyGroup::release(group) };
                    t.park_val0 = Value::NULL;
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::int(idx)) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
                    for n in nodes {
                        // SAFETY: Releases task's reference on each waiter node.
                        unsafe { self.release_waiter_fast(Some(slot), n) };
                    }
                    // SAFETY: Releases task's reference on `group`.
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
                if unsafe { (*group).winner().is_some() } || (!shielded && t.is_cancelled()) {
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
                if !shielded && t.is_cancelled() {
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
                // `NB-60`: Reuse existing armed timer on spurious re-park instead of pushing a duplicate!
                let armed_timer = match timer {
                    Some(h) if h.is_valid() => Some(h),
                    _ => Some(self.arm_timer_for_task(Some(slot), deadline_ns, task, task_gen)),
                };
                t.active_wait = ActiveWait::Sleep {
                    deadline_ns,
                    timer: armed_timer,
                    shielded,
                };
                if (!shielded && t.is_cancelled()) || monotonic_now_ns() >= deadline_ns {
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
                if !shielded && t.is_cancelled() {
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
                if t.io_notified.load(Ordering::SeqCst) || (!shielded && t.is_cancelled()) {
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
                // Re-poll directly on `OSWorker.scheduler_sp` (8 MiB OS stack!) without
                // returning to `BexTaskStack` until `DONE`, `THREW`, or `Cancelled`!
                match self.poll_async_op_on_scheduler_sp(worker, task, op_ptr, shielded) {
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
                if let Some(h) = timer {
                    let _ = self.cancel_timer(h);
                }
                let task_gen = t.generation(Ordering::Acquire);
                if !shielded && t.is_cancelled() {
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
            ActiveWait::AtomicLock { ticket, shielded } => {
                if self.atomic_locks.is_granted(&ticket) {
                    t.park_val0 = Value::NULL;
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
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
                if self.atomic_locks.is_granted(&ticket) || (!shielded && t.is_cancelled()) {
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
                if hold.is_admitted() {
                    t.park_val0 = Value::NULL;
                    // SAFETY: `task` has a valid `SwitchFrame`.
                    unsafe { t.set_switch_frame_result(Value::NULL) };
                    return WaitResolution::Resume;
                }
                if !shielded && t.is_cancelled() {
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
                if already || hold.is_admitted() || (!shielded && t.is_cancelled()) {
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
                if !shielded && t.is_cancelled() {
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
                let cancelled = !shielded && t.is_cancelled();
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
                        Self::set_task_cancelled_exception(worker, task);
                    }
                    WaiterPollResult::StillWaiting => unreachable!(),
                }
                WaitResolution::Resume
            }
        }
    }

    /// Commits `TASK_PARKING -> TASK_PARKED`. Returns `true` if parked, `false`
    /// if a concurrent wakeup transitioned `TASK_PARKING -> TASK_NOTIFIED`.
    fn commit_park(&self, task: *mut BexTask) -> bool {
        // SAFETY: Exclusive parking ownership of `task`.
        let t = unsafe { &mut *task };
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
            PARK_OP_ASYNC_AWAIT => self.handle_async_await(worker, task),
            PARK_OP_NET_WAIT => self.handle_net_wait(slot, worker, task),
            PARK_OP_YIELD => {
                // SAFETY: Exclusive ownership of `task`.
                let t = unsafe { &mut *task };
                // SAFETY: `task` has a valid `SwitchFrame`.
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

    /// Runs on `OSWorker.scheduler_sp` between consecutive `baml.Cleanup` invocations
    /// on the single persistent `run_finalizer_queue` task (`PARK_OP_FINALIZER_NEXT`).
    fn handle_finalizer_next(&self, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive runnable ownership of `run_finalizer_queue`.
        let t = unsafe { &mut *task };
        debug_assert!(t.is_finalizer);

        if t.active_finalizer_epoch != 0 {
            // `NB-27`: Swallow and log any uncaught exception from a `cleanup()` hook
            // so `run_finalizer_queue` never dies or poisons subsequent finalizers.
            if t.has_exception != 0 {
                write_diagnostic("baml: uncaught exception inside baml.Cleanup hook (swallowed)");
                t.thrown_value = Value::NULL;
                t.thrown_context = Value::NULL;
                t.has_exception = 0;
            }
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;

            // Release any `baml.sync.atomic` locks leaked by an aborted `cleanup()` hook.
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
        }

        self.dispatch_or_park_finalizer(task)
    }

    /// Advances `FinalizerQueue::completed_epoch`, wakes ready `collect_garbage()`
    /// waiters, and notifies any active bounded shutdown drain.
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

    /// Pops the next runnable finalizer item for `run_finalizer_queue`, or Dekker-parks `run_finalizer_queue`
    /// on `ActiveWait::FinalizerQueue` when empty.
    fn dispatch_or_park_finalizer(&self, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive runnable ownership of `run_finalizer_queue`.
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

                // Root `item.instance` in `t.boot_receiver` so `baml_rt_finalizer_loop_trampoline`
                // reloads the fresh GC-forwarded pointer on resume even across migrations/GCs.
                t.boot_receiver = unsafe { instance_to_value(item.instance) };
                t.active_finalizer_epoch = item.epoch;
                // SAFETY: `run_finalizer_queue` has a valid `SwitchFrame`; passes `cleanup_fn` in `x0`/`rax`.
                unsafe { t.set_switch_frame_raw_result(cleanup_fn as usize, 0) };
                return StepNext::ContinueSameTask;
            }

            // Queue empty: Dekker-park `run_finalizer_queue` on `ActiveWait::FinalizerQueue`.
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
            // Concurrent waker won `TASK_PARKING -> TASK_NOTIFIED`; retry pop immediately.
            t.active_wait = ActiveWait::None;
            self.finalizers
                .parked_on_queue
                .store(false, Ordering::SeqCst);
        }
    }

    /// `PARK_OP_COLLECT_GARBAGE`: forces a full Major GC and waits until `run_finalizer_queue`
    /// completes every finalizer revived by (or prior to) that cycle.
    fn handle_collect_garbage(
        &self,
        slot: usize,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let in_finalizer_scope = t.in_finalizer_scope;
        t.park_arg = 0;

        force_major_gc(worker);

        // Inside `run_finalizer_queue` or any transitive child spawned by a `cleanup()` hook:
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
        slot: usize,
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

    fn handle_complete(&self, slot: usize, _worker: &mut OSWorker, task: *mut BexTask) {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        #[cfg(stackless)]
        if t.is_root {
            self.complete_stackless_root(slot, task);
            return;
        }
        if t.is_root {
            let (sem_wakes, atomic_wakes) = self.release_task_resources(Some(slot), task);
            for (w, g) in sem_wakes {
                self.wake_task(w, g);
            }
            for (w, g) in atomic_wakes {
                self.wake_task(w, g);
            }
            self.root_done.store(true, Ordering::SeqCst);
            self.wake_all_workers();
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
                // SAFETY: Valid `FutureObject`.
                unsafe {
                    self.settle_future_fast(Some(slot), fut, status, exc, ctx);
                }
            } else {
                let res = t.boot_out;
                // SAFETY: Valid `FutureObject`.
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
        // SAFETY: Exclusive ownership of `task`.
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
        // SAFETY: Exclusive ownership of `task`.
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
        // SAFETY: Valid `FutureObject` and `WaiterNode`.
        if unsafe { future_try_push_waiter(fut, node) }.is_err() {
            // SAFETY: Unregistered waiter owns both refs.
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

    fn handle_await_any(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let shielded = t.park_arg != 0 || t.shielded_depth > 0;
        let futures_val = t.park_val0;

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

    /// Stack-safe `PARK_OP_ASYNC_AWAIT`: polls `NativeAsyncOp` exclusively on
    /// `OSWorker.scheduler_sp` (8 MiB OS stack!), never switching back onto
    /// `BexTaskStack` until `DONE`, `THREW`, or `Cancelled`.
    fn handle_async_await(&self, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let op_ptr = t.park_arg as *mut c_void;
        let shielded = t.park_extra != 0 || t.shielded_depth > 0;
        t.park_arg = 0;
        t.park_extra = 0;
        self.poll_async_op_on_scheduler_sp(worker, task, op_ptr, shielded)
    }

    fn poll_async_op_on_scheduler_sp(
        &self,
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

        loop {
            let t = unsafe { &mut *task };
            if !shielded && t.is_cancelled() {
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
            // SAFETY: Runs on 8 MiB `worker.scheduler_sp`; `poll` handles its own
            // `enter_native`/`exit_native` around `Future::poll` and allocates GC
            // marshaled return values in `SAFEPOINT_RUNNING` while `task` is rooted.
            let status = unsafe { (ops.poll)(ptr::from_mut(worker), op_ptr, &raw mut out_val) };
            // SAFETY: `task` is non-moving.
            unsafe { (*task).handling_ctx = worker.ext.handling_ctx };
            worker.ext.handling_ctx = Value::NULL;

            match status {
                NATIVE_ASYNC_DONE => {
                    // `ops.poll` already dropped `op_ptr` on DONE.
                    let t = unsafe { &mut *task };
                    unsafe { t.set_switch_frame_result(out_val) };
                    return StepNext::ContinueSameTask;
                }
                NATIVE_ASYNC_THREW => {
                    // `ops.poll` already dropped `op_ptr` and wrote exception onto `worker.ext`.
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
                    // NATIVE_ASYNC_WAIT: check cancellation / immediate notification before parking.
                    let t = unsafe { &mut *task };
                    if !shielded && t.is_cancelled() {
                        // SAFETY: Unlinks `task.active_async_op` in `RUNNING`, then drops future in `IN_NATIVE`.
                        unsafe { (ops.drop_op)(ptr::from_mut(worker), op_ptr) };
                        Self::set_task_cancelled_exception(worker, task);
                        return StepNext::ContinueSameTask;
                    }
                    if t.io_notified.load(Ordering::SeqCst) {
                        // Ready immediately during poll: re-poll on `scheduler_sp`!
                        continue;
                    }

                    t.set_state(TASK_PARKING, Ordering::SeqCst);
                    if (!shielded && t.is_cancelled()) || t.io_notified.load(Ordering::SeqCst) {
                        t.set_state(TASK_RUNNABLE, Ordering::Release);
                        continue;
                    }
                    t.active_wait = ActiveWait::AsyncOp { op_ptr, shielded };
                    if self.commit_park(task) {
                        return StepNext::YieldToScheduler;
                    }
                    // Concurrent wakeup raced with `commit_park`: reclaim `ActiveWait` and re-poll!
                    t.active_wait = ActiveWait::None;
                }
            }
        }
    }

    /// Naked `PARK_OP_NET_WAIT`: arms `(task, task_gen)` on `bex2_netpoll`'s `PollDescriptor`
    /// (with optional deadline timer) and parks on `scheduler_sp`.
    fn handle_net_wait(&self, slot: usize, worker: &mut OSWorker, task: *mut BexTask) -> StepNext {
        // SAFETY: Exclusive ownership of `task`.
        let t = unsafe { &mut *task };
        let poll_desc = t.park_arg as *mut c_void;
        #[allow(clippy::cast_possible_truncation)]
        #[cfg(not(stackless))]
        let (mode, shielded) = (
            (t.park_extra & 0xFFFF_FFFF) as u32,
            (t.park_extra >> 32) != 0,
        );
        #[cfg(stackless)]
        let (mode, shielded) = crate::stackless::unpack_net_wait_extra(t.park_extra);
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
            // Already ready (`READY_BIT` consumed)!
            t.set_state(TASK_RUNNABLE, Ordering::Release);
            unsafe { t.set_switch_frame_raw_result(net_wait_status_word(NET_WAIT_READY), 0) };
            return StepNext::ContinueSameTask;
        }
        if arm_rc < 0 {
            // Descriptor closed or errored.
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

    /// Shared park / re-park path for `ActiveWait::ChannelWait` (arms optional timer,
    /// publishes `ActiveWait`, runs the Dekker re-check, and commits `TASK_PARKING -> TASK_PARKED`).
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

    /// Naked `PARK_OP_CHANNEL_WAIT`: parks a sender or receiver on `ChannelInner`
    /// with optional direct 4-ary `TimerHeap` deadline (zero spawned timer tasks).
    fn handle_channel_wait(
        &self,
        slot: usize,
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

    // ========================================================================
    // Cancellation Exception Helpers & Future.cancel
    // ========================================================================

    /// Allocates a typed `baml.panics.Cancelled` instance.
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

    /// Returns `true` if `exc` is an instance of `baml.panics.Cancelled`.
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

    /// Cancels the [`BexTask`] settling `future` via its inline sharded [`CancelNode`]
    /// (zero `meta_lock` mutexes, lock-free `BexTaskSlab::get_by_index`).
    pub unsafe fn cancel_future(&self, future: *mut FutureObject) -> bool {
        if future.is_null() || unsafe { future_status(future) } != FUTURE_PENDING {
            return false;
        }
        let handle = unsafe { (*future).task.load(Ordering::Acquire) };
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

        // Drain any remaining `NativeFutureTask`s sitting in queues so their memory never leaks.
        #[cfg(stackless)]
        for item in std::mem::take(
            &mut *self
                .run_queue
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner),
        ) {
            if let Some(nf) = item.as_native_future() {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
        #[cfg(not(stackless))]
        while let Some(item) = self.global_queue.pop_one() {
            if let Some(nf) = item.as_native_future() {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
        }
        for slot in 0..self.workers.len() {
            #[cfg(not(stackless))]
            if let Some(item) = RunItem::from_raw(
                self.workers[slot]
                    .next_run_item
                    .swap(ptr::null_mut(), Ordering::AcqRel),
            ) && let Some(nf) = item.as_native_future()
            {
                // SAFETY: Consumes queue's reference on dropped scheduler.
                unsafe { NativeFutureTask::release_ref(nf) };
            }
            #[cfg(not(stackless))]
            while let Some(raw) = self.workers[slot].deque.pop_bottom() {
                if let Some(item) = RunItem::from_raw(raw)
                    && let Some(nf) = item.as_native_future()
                {
                    // SAFETY: Consumes queue's reference on dropped scheduler.
                    unsafe { NativeFutureTask::release_ref(nf) };
                }
            }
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
                .remove_extra_root_visitor(visit_scheduler_roots, self_ptr.cast_const());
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

// ============================================================================
// C-ABI NativeFutureTask Wrapper (`baml_rt_spawn_native_future`) & Waker Ops
// ============================================================================

/// Poll function signature for C-ABI spawned [`NativeFutureTask`]s (`0` = Ready, `1` = Pending).
///
/// `waker_data` is a borrowed opaque `*const NativeFutureTask` handle usable with
/// [`baml_rt_nf_waker_clone`], [`baml_rt_nf_waker_wake`], [`baml_rt_nf_waker_wake_by_ref`],
/// and [`baml_rt_nf_waker_drop`] (eliminating cross-staticlib `#[repr(Rust)] Context` casts, `NB-76`).
pub type CAbiNativeFuturePollFn =
    unsafe extern "C" fn(data: *mut c_void, waker_data: *const c_void) -> u8;

/// Drop function signature for C-ABI spawned [`NativeFutureTask`]s.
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

/// Spawns a type-erased C-ABI [`NativeFutureTask`] onto the scheduler referenced by
/// an opaque [`SchedulerWakeGate`] (`gate`), or onto the current `OSWorker`'s scheduler
/// if `gate` is null (`NB-65`).
///
/// Returns an opaque [`NativeFutureHandle`] pointer, or null if no live scheduler exists
/// (dropping `data` in that case).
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

/// Captures an owned opaque [`SchedulerWakeGate`] pointer (`Arc::into_raw`) for the
/// current `OSWorker`'s [`BexScheduler`], or returns null if called off-worker.
/// Release with [`baml_rt_drop_wake_gate`].
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_current_wake_gate() -> *const c_void {
    let Some(sched_ptr) = current_scheduler() else {
        return ptr::null();
    };
    // SAFETY: `CURRENT_WORKER_SLOT` guarantees `sched_ptr` is live on this thread.
    let sched = unsafe { &*sched_ptr };
    Arc::into_raw(sched.wake_gate()).cast::<c_void>()
}

/// Increments the reference count of an opaque [`SchedulerWakeGate`] pointer.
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

/// Drops one owned reference to an opaque [`SchedulerWakeGate`] pointer.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_wake_gate(gate: *const c_void) {
    if !gate.is_null() {
        // SAFETY: Caller transfers one owned `Arc<SchedulerWakeGate>` reference.
        unsafe { drop(Arc::from_raw(gate.cast::<SchedulerWakeGate>())) };
    }
}

/// Arms a cancellable native callback timer (`cb(ctx)`) at monotonic `deadline_ns`
/// on `worker`'s [`BexScheduler`], the current `OSWorker`'s scheduler, or `wake_gate`'s
/// `external_timers` (`NB-60`).
///
/// Returns a packed [`TimerHandle`] (`0` if no active [`BexScheduler`] is available).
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

/// Cancels a previously armed native timer in `O(log_4 N)` (`NB-60`).
/// Returns `1` iff the timer was still armed and removed BEFORE firing, `0` otherwise.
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

/// Requests cancellation of an opaque [`NativeFutureHandle`] returned by
/// [`baml_rt_spawn_native_future`].
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_native_future(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: Valid opaque `NativeFutureHandle` pointer (borrowed, not dropped).
        unsafe { NativeFutureTask::cancel_raw(handle.cast::<NativeFutureTask>()) };
    }
}

/// Drops an opaque [`NativeFutureHandle`] returned by [`baml_rt_spawn_native_future`].
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_drop_native_future_handle(handle: *mut c_void) {
    if !handle.is_null() {
        // SAFETY: Transfers ownership of the opaque handle.
        unsafe { drop(NativeFutureHandle::from_raw(handle)) };
    }
}

// ============================================================================
// Value Extraction Helpers (RustInstanceObject, Semaphore[], CancelToken[], BigInt)
// ============================================================================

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

/// Extracts a cloned `Arc<T>` stored inside a [`RustInstanceObject`], type-checking its vtable.
pub fn extract_rust_handle_arc<T: Send + Sync + 'static>(val: Value) -> Option<Arc<T>> {
    let raw = unsafe {
        extract_rust_payload_ptr::<T>(val.as_ptr()?, bex2_heap_types::arc_payload_vtable::<T>())?
    };
    unsafe {
        Arc::increment_strong_count(raw);
        Some(Arc::from_raw(raw))
    }
}

/// Extracts a cloned `Arc<ChannelInner>` from a raw `RustInstanceObject` pointer before any GC.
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

/// Extracts a cloned `Arc<PermitHold>` from a [`RustInstanceObject`] storing a [`PermitHandle`].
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

/// Extracts `ThinPtr<TypeObject>` if `val` is a `TypeObject` heap value.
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
        // Back on the default (standard error), the writer sees nothing.
        super::write_diagnostic("second");
        assert_eq!(*LINES.lock().unwrap(), ["first"]);
    }
}
