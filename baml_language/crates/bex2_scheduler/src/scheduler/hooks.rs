//! What other crates plug into the scheduler: the I/O poller, native asynchronous
//! operations, external runtimes, diagnostics and telemetry.

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, RwLock, Weak,
        atomic::{AtomicPtr, Ordering},
    },
};

use bex2_abi::OSWorker;
use bex2_heap::OnGcCompleteHook;
use bex2_heap_types::{ThinPtr, TypeObject, Value};

use super::{BexScheduler, gate::SchedulerWakeGate};
use crate::task::{BexTask, RunItem};

// Null-Default Capability Plugin VTables (IoPollerOps, NativeAsyncOps)
/// Callback invoked by [`IoPollerOps::poll_nonblocking`] / [`IoPollerOps::poll_blocking`]
/// to wake each ready [`RunItem`] on its owning `BexScheduler` (routing cross-scheduler
/// wakes through `owner_gate`).
pub type IoWakeCallbackFn = unsafe extern "C" fn(
    sched_ctx: *mut c_void,
    item_raw: *mut u8,
    expected_gen: u32,
    owner_gate: *const c_void,
);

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

pub(super) static GLOBAL_IO_POLLER_OPS: AtomicPtr<IoPollerOps> = AtomicPtr::new(ptr::null_mut());
pub(super) static GLOBAL_IO_POLLER_STATE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
pub(super) static GLOBAL_IO_POLLER_INIT_LOCK: Mutex<()> = Mutex::new(());

pub(super) static GLOBAL_NATIVE_ASYNC_OPS: AtomicPtr<NativeAsyncOps> =
    AtomicPtr::new(ptr::null_mut());

/// Drops a pending `NativeAsyncOp` created by an inline-rejected async closure
/// (`PARK_FLAG_INLINE_PARKED`) so its boxed `OpState` is not leaked.
#[cfg(all(
    not(stackless),
    any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))
))]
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

/// Runtime hook resolving a BAML callable `Value` into a `TypeObject` holding
/// `RealizedTy::Future(ret, throws)`. Registered by `bex2_runtime` so every
/// spawned closure or call populates `FutureObject.ty` even when the caller did
/// not pass an explicit `TypeObject`.
pub type CallableFutureTyFn =
    fn(worker: &mut OSWorker, callable: Value) -> Option<ThinPtr<TypeObject>>;

pub(super) static GLOBAL_CALLABLE_FUTURE_TY_FN: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

/// Registers the process-wide [`CallableFutureTyFn`] used to synthesize
/// `FutureObject.ty` from a spawned callable when no explicit `TypeObject` was
/// provided.
pub fn register_callable_future_ty_fn(f: CallableFutureTyFn) {
    GLOBAL_CALLABLE_FUTURE_TY_FN.store(f as *mut (), Ordering::Release);
}

/// Cooperative external runtime pump callback (e.g. `bex2_tokio_compat` on wasm32).
///
/// Called by the stackless driver loop (`run_until_idle`) to drive external executors
/// without nested `block_on`. Returns non-zero if it performed work or woke tasks.
pub type ExternalPumpFn = unsafe extern "C" fn() -> u8;

pub(super) static EXTERNAL_PUMPS: Mutex<Vec<ExternalPumpFn>> = Mutex::new(Vec::new());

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
    }
}

/// Receives one line of scheduler diagnostics, without a trailing newline.
pub type DiagnosticWriterFn = fn(line: &str);

pub(super) static DIAGNOSTIC_WRITER: RwLock<Option<DiagnosticWriterFn>> = RwLock::new(None);

/// Routes scheduler diagnostics (an uncaught exception swallowed in a
/// `baml.Cleanup` hook) to `writer`, or to the process's standard error with
/// `None`, the default. `bex2_runtime` registers its output writer here, so
/// on wasm the message reaches the embedder's stderr stream.
pub fn set_diagnostic_writer(writer: Option<DiagnosticWriterFn>) {
    *DIAGNOSTIC_WRITER
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = writer;
}

pub(super) fn write_diagnostic(line: &str) {
    let writer = *DIAGNOSTIC_WRITER
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    match writer {
        Some(writer) => writer(line),
        #[allow(clippy::print_stderr)]
        None => eprintln!("{line}"),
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
    kick_built_in_pollers();
    true
}

/// Every scheduler that may have a worker sleeping until its next timer.
pub(super) static LIVE_SCHEDULERS: Mutex<Vec<Weak<SchedulerWakeGate>>> = Mutex::new(Vec::new());

/// Called once the process has an I/O poller: workers that only watch timers must
/// switch to it, or nobody would see the I/O their scheduler's tasks wait for.
pub(super) fn kick_built_in_pollers() {
    for gate in LIVE_SCHEDULERS.lock().unwrap().iter() {
        if let Some(gate) = gate.upgrade()
            && let Some(sched) = *gate.scheduler.read().unwrap()
        {
            // SAFETY: `sched` stays valid while `gate.scheduler` is read-locked.
            unsafe { (*sched).on_io_poller_registered() };
        }
    }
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
        kick_built_in_pollers();
    }
    state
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

pub(super) struct PollDispatchCtx {
    pub(super) sched: *const BexScheduler,
    pub(super) push_to_global: bool,
    pub(super) first_item: Option<RunItem>,
}

/// Callback invoked by `IoPollerOps::poll_nonblocking` / `poll_blocking` for each
/// ready I/O event. Routes cross-scheduler `BexTask` wakes through `owner_gate` so
/// one scheduler never pushes another scheduler's `BexTask` into its own queues!
/// For same-scheduler events on an `OSWorker`, captures the first ready item directly
/// and pushes remaining ready items to the FIFO global queue.
pub(super) unsafe extern "C" fn io_poller_wake_callback(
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
    #[inline]
    pub(super) fn active_io_poller() -> Option<(&'static IoPollerOps, *mut c_void)> {
        let global_ops = GLOBAL_IO_POLLER_OPS.load(Ordering::Acquire);
        if !global_ops.is_null() {
            let st = GLOBAL_IO_POLLER_STATE.load(Ordering::Acquire);
            // SAFETY: Registered `'static` process-wide `IoPollerOps`.
            return Some((unsafe { &*global_ops }, st));
        }
        None
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use std::sync::Mutex;

    static LINES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    pub(super) fn record(line: &str) {
        LINES.lock().unwrap().push(line.to_owned());
    }

    #[test]
    pub(super) fn diagnostics_go_to_the_registered_writer() {
        super::set_diagnostic_writer(Some(record));
        super::write_diagnostic("first");
        super::set_diagnostic_writer(None);
        super::write_diagnostic("second");
        assert_eq!(*LINES.lock().unwrap(), ["first"]);
    }
}
