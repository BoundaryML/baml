//! Two-phase zero-Rust-frame async closures (`hostfn`) for host callbacks.
//!
//! When compiled BAML calls a host function value:
//! 1. The closure's naked trampoline invokes the embedder's `start` callback
//!    ([`AsyncStartFn`]) on the task stack with `rust_depth + 1`.
//! 2. `start` encodes the arguments, allocates an [`Op`] with [`Worker::start_op`],
//!    posts the host call to the host thread, and returns [`AsyncStart::Pending`].
//! 3. The naked trampoline restores `rust_depth == 0` and invokes
//!    `baml_rt_async_await(op, 0)` with **zero Rust frames** on `BexTaskStack`.
//! 4. When the host replies via [`OpWaker::wake`], the scheduler calls
//!    [`OpState::poll`] on `OSWorker.scheduler_sp` to decode the reply into a
//!    BAML [`Value`] (or raise an exception).

use std::{ffi::c_void, sync::Arc};

use bex2_abi::{OSWorker, value_layout};
use bex2_heap_types::{ClosureObject, ObjectLayout, Value};
use bex2_runtime::native_abi::baml_native_rt_async_start;
use bex2_scheduler::{
    BexTask, NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, RustAsyncStartOutcome,
    Scheduler, SchedulerWakeGate, alloc_rust_async_closure, alloc_rust_async_closure_with_params,
};

use crate::heap::Worker;

/// An in-flight async host operation owned by the running [`BexTask`].
#[repr(transparent)]
#[derive(Debug)]
pub struct Op(pub(crate) *mut c_void);

impl Op {
    /// Raw `NativeAsyncOp` pointer consumed by the naked async closure trampoline.
    #[inline]
    #[must_use]
    pub fn into_raw(self) -> *mut c_void {
        self.0
    }
}

/// Result of a two-phase async closure's synchronous `start` phase.
pub enum AsyncStart {
    /// Completed synchronously; `*out` holds the return value.
    Ready,
    /// Completed synchronously with an exception raised on the worker.
    Threw,
    /// Suspended awaiting `Op` on the scheduler stack (`rust_depth == 0`).
    Pending(Op),
}

impl AsyncStart {
    /// Converts to the C-ABI outcome returned by [`bex2_scheduler::RustAsyncStartFn`].
    #[inline]
    #[must_use]
    pub fn into_outcome(self) -> RustAsyncStartOutcome {
        match self {
            Self::Ready => RustAsyncStartOutcome::ready(),
            Self::Threw => RustAsyncStartOutcome::threw(),
            Self::Pending(op) => RustAsyncStartOutcome::pending(op.into_raw()),
        }
    }
}

/// Start callback for [`alloc_async_closure`].
///
/// Runs on the task's stack under the naked closure trampoline; must not park.
pub type AsyncStartFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> RustAsyncStartOutcome;

/// Allocates a `ClosureObject` backed by a two-phase [`AsyncStartFn`] and user
/// `captures` (readable inside `start` via [`closure_capture`]).
pub fn alloc_async_closure(w: &mut Worker<'_>, start: AsyncStartFn, captures: &[Value]) -> Value {
    alloc_rust_async_closure(w.raw_mut(), start, captures)
}

/// Allocates a `ClosureObject` backed by a two-phase [`AsyncStartFn`] with
/// explicit `param_layout` (`None` = positional, `Some(name)` = optional kwarg).
pub fn alloc_async_closure_with_params(
    w: &mut Worker<'_>,
    start: AsyncStartFn,
    captures: &[Value],
    param_layout: &[Option<String>],
) -> Value {
    alloc_rust_async_closure_with_params(w.raw_mut(), start, captures, param_layout)
}

/// Reads user capture `index` (0-based, after the internal entry slot) of a
/// closure created by [`alloc_async_closure`].
#[must_use]
pub fn closure_capture(closure: Value, index: usize) -> Option<Value> {
    if unsafe { value_layout(closure) } != Some(ObjectLayout::Closure) {
        return None;
    }
    let obj = closure.as_ptr()?;
    let clo = unsafe { obj.cast::<ClosureObject>().as_ref() };
    let captures = clo.captures();
    // `captures[0]` is the internal `AsyncStartFn` pointer cell.
    let cap = captures.get(index + 1)?;
    let cell = unsafe { cap.cell.as_ref() };
    Some(cell.value.get_relaxed())
}

/// Poll outcome returned by [`OpState::poll`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpPoll {
    /// Operation finished; `*out` holds the result `Value`.
    Done,
    /// Operation raised an exception on `w`.
    Threw,
    /// Still waiting for the host to complete and call [`OpWaker::wake`].
    Wait,
}

/// Embedder-owned state for a pending host async operation.
///
/// - [`Self::poll`] runs on a scheduler worker's scheduler stack (`RUNNING`,
///   may allocate, must not park).
/// - `Drop` runs on a worker inside `SAFEPOINT_IN_NATIVE` (must NOT touch the
///   BAML heap!).
pub trait OpState: Send + 'static {
    fn poll(&mut self, w: &mut Worker<'_>, out: &mut Value) -> OpPoll;
}

/// Thread-safe handle waking the task awaiting an [`Op`].
///
/// Safe to call from any host thread, any number of times, including after the
/// operation has already completed or been cancelled (becomes a no-op).
#[derive(Clone)]
pub struct OpWaker {
    gate: Option<Arc<SchedulerWakeGate>>,
    task: *mut BexTask,
    expected_gen: u32,
}

// SAFETY: `task` is a non-moving slab pointer validated by `expected_gen` inside
// `SchedulerWakeGate::wake_task_from_io`.
unsafe impl Send for OpWaker {}
unsafe impl Sync for OpWaker {}

impl OpWaker {
    /// Wakes the task awaiting this operation.
    pub fn wake(&self) {
        if let Some(gate) = &self.gate
            && !self.task.is_null()
        {
            unsafe { gate.wake_task_from_io(self.task, self.expected_gen) };
        }
    }
}

struct BoxedOpState {
    inner: Box<dyn OpState>,
}

unsafe extern "C" fn poll_boxed_op_state(
    fut_ptr: *mut c_void,
    _waker_data: *const c_void,
    worker: *mut OSWorker,
    out_value: *mut Value,
) -> u64 {
    if fut_ptr.is_null() || worker.is_null() {
        return NATIVE_ASYNC_DONE;
    }
    let state = unsafe { &mut *fut_ptr.cast::<BoxedOpState>() };
    let mut w = Worker::new(unsafe { &mut *worker });
    let mut out = Value::NULL;
    let res = state.inner.poll(&mut w, &mut out);
    if !out_value.is_null() {
        unsafe { *out_value = out };
    }
    match res {
        OpPoll::Done => NATIVE_ASYNC_DONE,
        OpPoll::Threw => NATIVE_ASYNC_THREW,
        OpPoll::Wait => NATIVE_ASYNC_WAIT,
    }
}

unsafe extern "C" fn drop_boxed_op_state(fut_ptr: *mut c_void) {
    if !fut_ptr.is_null() {
        unsafe { drop(Box::from_raw(fut_ptr.cast::<BoxedOpState>())) };
    }
}

impl Worker<'_> {
    /// Creates an [`Op`] owned by the currently running task and its paired
    /// cross-thread [`OpWaker`].
    ///
    /// Returns `(op, waker)`. If the task is cancelled while waiting, the
    /// scheduler drops `state` without calling `poll` again and delivers the
    /// cancellation exception to the task.
    pub fn start_op(&mut self, state: Box<dyn OpState>) -> (Op, OpWaker) {
        let os = self.raw_mut();
        let gate = Scheduler::from_worker(os).map(Scheduler::wake_gate);
        let task = os.ext.current_task.cast::<BexTask>();
        let expected_gen = if !task.is_null() {
            unsafe { (*task).generation(std::sync::atomic::Ordering::Acquire) }
        } else {
            0
        };
        let waker = OpWaker {
            gate,
            task,
            expected_gen,
        };
        let boxed = Box::into_raw(Box::new(BoxedOpState { inner: state })).cast::<c_void>();
        // SAFETY: `os` is a valid live `OSWorker`; `poll_boxed_op_state` and
        // `drop_boxed_op_state` match `NativeAsyncPollFn` / `NativeAsyncDropFn`.
        let op_ptr = unsafe {
            baml_native_rt_async_start(os, boxed, poll_boxed_op_state, drop_boxed_op_state)
        };
        (Op(op_ptr), waker)
    }
}
