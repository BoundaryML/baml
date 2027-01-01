//! Awaits Rust futures in tasks the way compiled programs do, as native async
//! operations, but without `bex2_runtime`.

use std::{
    ffi::c_void,
    pin::Pin,
    ptr,
    sync::{Arc, atomic::Ordering},
    task::{Context, Poll, Wake, Waker},
};

use bex2_abi::OSWorker;
use bex2_heap_types::{ClosureObject, Value};
use bex2_scheduler::{
    BexTask, NATIVE_ASYNC_DONE, NATIVE_ASYNC_WAIT, NativeAsyncOps, RustAsyncStartOutcome,
    Scheduler, SchedulerWakeGate, alloc_rust_async_closure, register_native_async_ops,
    task_await_future, task_spawn_simple,
};

type Op = Pin<Box<dyn Future<Output = i64> + Send>>;

/// Wakes the task that awaits an operation.
struct TaskWaker {
    gate: Arc<SchedulerWakeGate>,
    task: *mut BexTask,
    task_gen: u32,
}

// SAFETY: `task` is a slab pointer that does not move, checked by `task_gen`.
unsafe impl Send for TaskWaker {}
// SAFETY: As above.
unsafe impl Sync for TaskWaker {}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        // SAFETY: As above, and `gate` belongs to the scheduler of `task`.
        unsafe { self.gate.wake_task_from_io(self.task, self.task_gen) };
    }
}

unsafe extern "C" fn poll_op(worker: *mut OSWorker, op: *mut c_void, out: *mut Value) -> u64 {
    let running = unsafe { &*worker };
    let task = running.ext.current_task.cast::<BexTask>();
    let waker = Waker::from(Arc::new(TaskWaker {
        gate: Scheduler::from_worker(running).unwrap().wake_gate(),
        task,
        task_gen: unsafe { (*task).generation(Ordering::Acquire) },
    }));
    let future = unsafe { &mut *op.cast::<Op>() };
    match future.as_mut().poll(&mut Context::from_waker(&waker)) {
        Poll::Pending => NATIVE_ASYNC_WAIT,
        Poll::Ready(result) => {
            unsafe {
                out.write(Value::int(result));
                drop_op(worker, op);
            }
            NATIVE_ASYNC_DONE
        }
    }
}

unsafe extern "C" fn drop_op(_worker: *mut OSWorker, op: *mut c_void) {
    drop(unsafe { Box::from_raw(op.cast::<Op>()) });
}

unsafe extern "C" fn start_op(
    _worker: *mut OSWorker,
    args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
) -> RustAsyncStartOutcome {
    // The closure is its own first argument. Its first capture is this
    // function and its second is the operation.
    let op = unsafe {
        let closure = (*args).as_ptr().unwrap().cast::<ClosureObject>();
        closure.as_ref().captures()[1]
            .cell
            .as_ref()
            .value
            .get_relaxed()
    };
    let op = usize::try_from(op.as_int().unwrap()).unwrap();
    RustAsyncStartOutcome::pending(ptr::with_exposed_provenance_mut(op))
}

/// Awaits `future` in a new task, and awaits that task.
///
/// # Safety
/// `worker` must be running a task of a scheduler.
pub(crate) unsafe fn await_rust_future(
    worker: *mut OSWorker,
    future: impl Future<Output = i64> + Send + 'static,
) -> (*mut OSWorker, Value) {
    static OPS: NativeAsyncOps = NativeAsyncOps {
        poll: poll_op,
        drop_op,
    };
    let op = Box::into_raw(Box::new(Box::pin(future) as Op));
    let op = i64::try_from(op.expose_provenance()).unwrap();
    unsafe {
        register_native_async_ops(&raw const OPS);
        let task = alloc_rust_async_closure(&mut *worker, start_op, &[Value::int(op)]);
        let (worker, future) = task_spawn_simple(worker, task);
        task_await_future(worker, future, false)
    }
}
