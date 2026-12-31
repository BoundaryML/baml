//! Runtime entry points of the stackless execution model.
//!
//! In the stackless model (`cfg(stackless)`: every wasm target, and native
//! builds with `--cfg baml_stackless`) compiled frames live on a per-task stack
//! in plain memory, and a task suspends by unwinding to the driver instead of
//! switching machine stacks (see `WASM_BACKEND.md`, "Suspension").
//!
//! This module holds what compiled code calls in that model:
//!
//! - The parking entry points (`baml_rt_yield`, `baml_rt_await_slow`, ...).
//!   They have the symbol names and parameter lists of the native naked stubs,
//!   but are ordinary functions: each records the park operation in the current
//!   task, saves `worker.top_fp` as the task's stack pointer, sets the
//!   suspending byte of the worker status word, and returns a dummy result. The
//!   driver handles the operation and later delivers the real result to the
//!   resumed frame in `worker.resume_value`.
//! - The slow paths behind the prologue stack check and the back-edge fuel poll.
//! - Process-wide settings: the active worker, the resume dispatcher, the fuel
//!   refill and the time slice.
//!
//! Spawning is not a park operation in either model: `baml_rt_spawn_closure_typed`
//! and `baml_rt_spawn_plan_direct` complete inline. `baml_rt_collect_garbage`
//! stays a park operation because it waits for finalizers to run.

#[cfg(target_family = "wasm")]
use std::sync::atomic::AtomicPtr;
use std::{
    ffi::c_void,
    sync::{
        RwLock,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
};

use bex2_abi::{OSWorker, RtPanic, ValueParts, value_from_parts};
use bex2_heap_types::Value;

use crate::{
    scheduler::BexScheduler,
    task::{
        BexTask, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
        PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_IO_WAIT, PARK_OP_NET_WAIT,
        PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_STACK, PARK_OP_YIELD,
    },
};

// ============================================================================
// Settings
// ============================================================================

/// Default number of back-edge polls between calls to `baml_rt_safepoint_poll`.
pub const DEFAULT_FUEL: i32 = 10_000;

/// Default time a task may run before the fuel poll asks it to yield (10 ms).
pub const DEFAULT_TIME_SLICE_NS: u64 = 10_000_000;

/// Default safepoint-poll cap per task turn (250 × 10,000 = 2.5M back-edges).
/// Ensures cooperative preemption still fires when the host clock is frozen
/// during synchronous execution (e.g. Cloudflare Workers Spectre mitigation).
/// Set to `0` to disable the poll cap.
pub const DEFAULT_MAX_TURN_POLLS: u32 = 250;

/// Default safepoint-poll cap per bounded host tick (1,000 × 10,000 = 10M
/// back-edges). Ensures `run_until_idle` with `Some(budget_ns)` returns
/// `DriverStatus::Yielded` even when the host monotonic clock does not advance
/// between I/O events. Set to `0` to disable the poll cap.
pub const DEFAULT_MAX_TICK_POLLS: u32 = 1_000;

static FUEL_REFILL: AtomicI32 = AtomicI32::new(DEFAULT_FUEL);
static TIME_SLICE_NS: AtomicU64 = AtomicU64::new(DEFAULT_TIME_SLICE_NS);
static MAX_TURN_POLLS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEFAULT_MAX_TURN_POLLS);
static MAX_TICK_POLLS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEFAULT_MAX_TICK_POLLS);

/// Settings of the stackless model, applied with [`StacklessConfig::apply`].
#[derive(Debug, Clone, Copy)]
pub struct StacklessConfig {
    /// Back-edge polls between calls to `baml_rt_safepoint_poll`.
    pub fuel: i32,
    /// Time a task may run before the fuel poll asks it to yield, which is
    /// also how often the driver can return to the host.
    pub time_slice_ns: u64,
    /// Maximum `baml_rt_safepoint_poll` calls per task turn before yielding
    /// even if the monotonic clock has not advanced (`0` disables; also
    /// bypassed when `time_slice_ns == u64::MAX`).
    pub max_turn_polls: u32,
    /// Maximum `baml_rt_safepoint_poll` calls per bounded host tick
    /// (`budget_ns = Some(b)` with `b > 0`) before returning `Yielded` even if
    /// the monotonic clock has not advanced (`0` disables).
    pub max_tick_polls: u32,
    /// Size in bytes that task stacks may grow to, or `None` for the same sizes
    /// as on native (see `set_task_stack_size`).
    pub task_stack_size: Option<usize>,
}

impl Default for StacklessConfig {
    fn default() -> Self {
        Self {
            fuel: DEFAULT_FUEL,
            time_slice_ns: DEFAULT_TIME_SLICE_NS,
            max_turn_polls: DEFAULT_MAX_TURN_POLLS,
            max_tick_polls: DEFAULT_MAX_TICK_POLLS,
            task_stack_size: None,
        }
    }
}

impl StacklessConfig {
    /// Makes these settings current for the process.
    pub fn apply(&self) {
        FUEL_REFILL.store(self.fuel.max(1), Ordering::Relaxed);
        TIME_SLICE_NS.store(self.time_slice_ns, Ordering::Relaxed);
        MAX_TURN_POLLS.store(self.max_turn_polls, Ordering::Relaxed);
        MAX_TICK_POLLS.store(self.max_tick_polls, Ordering::Relaxed);
        crate::task_stack::set_task_stack_size(self.task_stack_size);
    }
}

/// The fuel `baml_rt_safepoint_poll` puts back into the worker.
#[inline]
pub fn fuel_refill() -> i32 {
    FUEL_REFILL.load(Ordering::Relaxed)
}

/// The configured time slice in nanoseconds.
#[inline]
pub fn time_slice_ns() -> u64 {
    TIME_SLICE_NS.load(Ordering::Relaxed)
}

/// Maximum safepoint polls per task turn before yielding (`0` = unlimited).
#[inline]
pub fn max_turn_polls() -> u32 {
    MAX_TURN_POLLS.load(Ordering::Relaxed)
}

/// Maximum safepoint polls per bounded host tick before yielding (`0` = unlimited).
#[inline]
pub fn max_tick_polls() -> u32 {
    MAX_TICK_POLLS.load(Ordering::Relaxed)
}

// ============================================================================
// Active worker
// ============================================================================

#[cfg(target_family = "wasm")]
static ACTIVE_WORKER: AtomicPtr<OSWorker> = AtomicPtr::new(std::ptr::null_mut());

#[cfg(not(target_family = "wasm"))]
thread_local! {
    static ACTIVE_WORKER: std::cell::Cell<*mut OSWorker> =
        const { std::cell::Cell::new(std::ptr::null_mut()) };
}

/// The worker the driver is running, or null outside the driver.
///
/// The parking entry points take no worker parameter (they mirror the native
/// stubs), so they find the worker here. On wasm this is always the runtime's
/// one worker, `BAML_WASM_WORKER`; on native stackless builds each thread keeps
/// its own slot so parallel tests with independent schedulers do not collide.
#[inline]
pub fn active_worker() -> *mut OSWorker {
    #[cfg(target_family = "wasm")]
    {
        ACTIVE_WORKER.load(Ordering::Relaxed)
    }
    #[cfg(not(target_family = "wasm"))]
    {
        ACTIVE_WORKER.with(std::cell::Cell::get)
    }
}

/// Restores the previously active worker when dropped.
pub(crate) struct ActiveWorkerGuard {
    prev: *mut OSWorker,
}

impl ActiveWorkerGuard {
    pub(crate) fn enter(worker: *mut OSWorker) -> Self {
        #[cfg(target_family = "wasm")]
        let prev = ACTIVE_WORKER.swap(worker, Ordering::Relaxed);
        #[cfg(not(target_family = "wasm"))]
        let prev = ACTIVE_WORKER.with(|cell| cell.replace(worker));
        Self { prev }
    }
}

impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        #[cfg(target_family = "wasm")]
        ACTIVE_WORKER.store(self.prev, Ordering::Relaxed);
        #[cfg(not(target_family = "wasm"))]
        ACTIVE_WORKER.with(|cell| cell.set(self.prev));
    }
}

// ============================================================================
// Resume dispatch
// ============================================================================

/// Calls the resume thunk with table index `thunk` for the frame at `fp`.
///
/// The thunk receives `fp | 1`. Under wasm a function pointer is a table index,
/// so the default dispatcher calls the thunk directly; native builds of the
/// stackless model (tests) register their own table with
/// [`set_resume_dispatch`].
pub type ResumeDispatchFn = unsafe fn(thunk: u32, fp: usize);

static RESUME_DISPATCH: RwLock<Option<ResumeDispatchFn>> = RwLock::new(None);

/// Registers the resume dispatcher (see [`ResumeDispatchFn`]).
pub fn set_resume_dispatch(dispatch: Option<ResumeDispatchFn>) {
    *RESUME_DISPATCH
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dispatch;
}

/// Calls the resume thunk `thunk` with `fp | 1`.
///
/// Compiled code reads and writes the running worker (`top_fp`, the status
/// bytes, `resume_value`) through the `BAML_WASM_WORKER` global, not through
/// an argument. The caller (`stackless_run_frames`) holds no reference to the
/// worker across this call and has exposed the provenance of `worker`, so
/// those accesses are accesses through `worker` and the caller re-reads the
/// worker afterwards.
///
/// # Safety
/// `thunk` must be a resume thunk of the module that owns the frame at `fp`,
/// and `worker` the worker running it, with its provenance exposed.
pub(crate) unsafe fn call_resume_thunk(worker: *mut c_void, thunk: u32, fp: usize) {
    let _ = worker.expose_provenance();
    let registered = *RESUME_DISPATCH
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(dispatch) = registered {
        // SAFETY: forwarded from the caller.
        unsafe { dispatch(thunk, fp) };
        return;
    }
    #[cfg(target_family = "wasm")]
    {
        // SAFETY: on wasm a function pointer is its index in the indirect
        // function table, and resume thunks have type `(i32) -> ()`.
        let f: unsafe extern "C" fn(u32) = unsafe { std::mem::transmute(thunk as usize) };
        #[allow(clippy::cast_possible_truncation)]
        unsafe {
            f((fp | 1) as u32);
        }
    }
    #[cfg(not(target_family = "wasm"))]
    panic!("stackless: no resume dispatcher registered for thunk {thunk}");
}

// ============================================================================
// Parking entry points
// ============================================================================

/// Returns the current task if it may suspend, raising a panic on the worker
/// and returning `None` otherwise.
unsafe fn parkable_task(worker: &mut OSWorker) -> Option<&'static mut BexTask> {
    let task = worker.ext.current_task.cast::<BexTask>();
    if task.is_null() {
        worker.throw_panic(RtPanic::UserPanic(
            "a suspending operation was called outside a task",
        ));
        return None;
    }
    if worker.ext.rust_depth != 0 {
        // A Rust frame between the compiled caller and the driver would be
        // skipped by the unwind; such callers use resumable steps instead.
        worker.throw_panic(RtPanic::UserPanic(
            "a suspending operation was called from inside a runtime callback",
        ));
        return None;
    }
    // SAFETY: slab tasks never move and outlive the running turn.
    Some(unsafe { &mut *task })
}

/// Records park operation `op` on the current task and marks the worker
/// suspending, like the native `return_to_scheduler` stub.
unsafe fn park(op: u32, val0: Value, arg: usize, extra: usize) {
    let worker_ptr = active_worker();
    assert!(
        !worker_ptr.is_null(),
        "stackless: suspending operation called outside the driver"
    );
    // SAFETY: the driver keeps the active worker alive while it runs tasks.
    let worker = unsafe { &mut *worker_ptr };
    // SAFETY: `parkable_task` checks the task pointer.
    let Some(task) = (unsafe { parkable_task(worker) }) else {
        return;
    };
    task.park_op = op;
    task.park_val0 = val0;
    task.park_arg = arg;
    task.park_extra = extra;
    task.sp = worker.top_fp();
    worker.set_suspending();
}

/// Packs `net_wait`'s mode and shielded flag into `park_extra` (`usize` is 32
/// bits on wasm32, so the flag goes in bit 31 instead of bit 32).
#[inline]
pub(crate) const fn pack_net_wait_extra(mode: u32, shielded: bool) -> usize {
    ((mode & 0x7FFF_FFFF) as usize) | ((shielded as usize) << 31)
}

/// Inverse of [`pack_net_wait_extra`].
#[inline]
pub(crate) const fn unpack_net_wait_extra(extra: usize) -> (u32, bool) {
    #[allow(clippy::cast_possible_truncation)]
    ((extra & 0x7FFF_FFFF) as u32, (extra >> 31) & 1 != 0)
}

const DUMMY: ValueParts = ValueParts::from_value(Value::NULL);

/// `baml_rt_yield()`: yields to the driver; the task is requeued.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_yield() {
    unsafe { park(PARK_OP_YIELD, Value::NULL, 0, 0) };
}

/// `baml_rt_await_slow(future, shielded) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_await_slow(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_AWAIT_SLOW, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

/// `baml_rt_await_any(futures, shielded) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_await_any(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_AWAIT_ANY, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

/// `baml_rt_sleep(duration, shielded) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sleep(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_SLEEP, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

/// `baml_rt_sync_atomic_wait(ticket, shielded) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_atomic_wait(
    hdr: u64,
    pay: u64,
    shielded: usize,
) -> ValueParts {
    unsafe { park(PARK_OP_ATOMIC_WAIT, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

/// `baml_rt_semaphore_wait_permit(held, shielded) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(
    hdr: u64,
    pay: u64,
    shielded: usize,
) -> ValueParts {
    unsafe {
        park(
            PARK_OP_SEMAPHORE_WAIT,
            value_from_parts(hdr, pay),
            shielded,
            0,
        );
    };
    DUMMY
}

/// `baml_rt_channel_wait(val_hdr, val_pay, ch_pay, flags, deadline_ns) -> value`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_wait(
    val_hdr: u64,
    val_pay: u64,
    ch_pay: usize,
    flags: usize,
    deadline_ns: u64,
) -> ValueParts {
    let worker_ptr = active_worker();
    if !worker_ptr.is_null() {
        // SAFETY: the driver keeps the active worker alive.
        let task = unsafe { (&*worker_ptr).ext.current_task.cast::<BexTask>() };
        if !task.is_null() {
            // SAFETY: slab tasks never move.
            unsafe { (*task).park_deadline_ns = deadline_ns };
        }
    }
    unsafe {
        park(
            PARK_OP_CHANNEL_WAIT,
            value_from_parts(val_hdr, val_pay),
            ch_pay,
            flags,
        );
    };
    DUMMY
}

/// `baml_rt_collect_garbage(shielded)`: full collection, then waits for the
/// finalizers it queued.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_collect_garbage(shielded: usize) {
    unsafe { park(PARK_OP_COLLECT_GARBAGE, Value::NULL, shielded, 0) };
}

/// `baml_rt_async_await(op, shielded) -> value`: drives a BEP-092 async
/// operation from the driver.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_async_await(op_ptr: usize, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_ASYNC_AWAIT, Value::NULL, op_ptr, shielded) };
    DUMMY
}

/// `baml_rt_io_wait(op, shielded)`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_io_wait(op_ptr: usize, shielded: usize) {
    unsafe { park(PARK_OP_IO_WAIT, Value::NULL, op_ptr, shielded) };
}

/// `baml_rt_net_wait(poll_desc, mode, deadline_ns, shielded) -> status`. The
/// resumed frame receives the status as `Value::int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_net_wait(
    poll_desc: usize,
    mode: u32,
    deadline_ns: u64,
    shielded: usize,
) -> ValueParts {
    let worker_ptr = active_worker();
    if !worker_ptr.is_null() {
        // SAFETY: the driver keeps the active worker alive.
        let task = unsafe { (&*worker_ptr).ext.current_task.cast::<BexTask>() };
        if !task.is_null() {
            // SAFETY: slab tasks never move.
            unsafe { (*task).park_deadline_ns = deadline_ns };
        }
    }
    let extra = pack_net_wait_extra(mode, shielded != 0);
    unsafe { park(PARK_OP_NET_WAIT, Value::NULL, poll_desc, extra) };
    DUMMY
}

// ============================================================================
// Stack overflow and fuel
// ============================================================================

/// Bytes of frames that compiled code may push before the driver has it unwind
/// the host's call stack and start over from the innermost frame (64 KiB).
///
/// Every compiled frame also occupies the call stack of the JS engine, which is
/// about 1 MiB and cannot be measured from wasm; running out of it is an error
/// the program cannot catch. The code generator makes every frame at least a
/// quarter of what it estimates the engine to use, so this budget stands for at
/// most 256 KiB of it.
pub const ENGINE_STACK_BUDGET: usize = 64 * 1024;

/// Prologue slow path of a function that recursion can go through, called with
/// its frame stored as `worker.top_fp` when the frame starts below
/// `worker.stack_limit` but still fits on the task's stack. Suspends the task;
/// the driver frees the engine's stack, grows the task's if needed, and resumes
/// here.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_stack_suspend() {
    unsafe { park(PARK_OP_STACK, Value::NULL, 0, 0) };
}

/// Slow path of the prologue stack check. Compiled code calls it only when the
/// new frame would start below `worker.stack_floor`, so it always raises
/// `baml.panics.StackOverflow` (task stacks are plain memory: there is no
/// machine stack pointer to compare) and returns `0`.
pub fn safepoint_or_overflow(worker: &mut OSWorker) -> u8 {
    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }
    if let Some((exc, ctx)) = worker.runtime().stack_overflow_pair() {
        worker.set_exception_with_context(exc, ctx);
    } else {
        worker.throw_panic(RtPanic::StackOverflow("stack overflow"));
    }
    0
}

/// Slow path of the back-edge poll, called when `worker.fuel` runs out.
/// Refills the fuel and returns `1` when the running task has used up its time
/// slice (or a yield was requested), so the caller calls `baml_rt_yield`.
pub fn safepoint_poll(worker: &mut OSWorker) -> u8 {
    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }
    worker.set_fuel(fuel_refill());
    if worker.ext.rust_depth != 0 {
        return 0;
    }
    let Some(sched) = BexScheduler::from_worker(worker) else {
        return 0;
    };
    u8::from(sched.worker_should_yield(worker))
}

/// Calls `run(data)`. Without stacks to switch between, every task already runs
/// on that of the thread.
///
/// # Safety
/// As for `run`.
pub unsafe fn call_on_thread_stack(
    _worker: *mut OSWorker,
    run: unsafe extern "C" fn(*mut core::ffi::c_void),
    data: *mut core::ffi::c_void,
) {
    unsafe { run(data) };
}
