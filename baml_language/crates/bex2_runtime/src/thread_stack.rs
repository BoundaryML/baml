//! Running Rust on the stack of the worker's thread.
//!
//! The stack of a task is small, and compiled code leaves only
//! `RUNTIME_STACK_RESERVE` bytes of it for the Rust that it calls. Right below
//! lies the stack of another task. So Rust that needs more, or whose need
//! grows with a value or a type, runs on the stack of the thread.
//!
//! There Rust cannot call compiled code or suspend. The helpers that need BAML
//! hooks return a step to compiled code instead (see [`crate::resumable`]).

use std::{ffi::c_void, mem::ManuallyDrop};

use bex2_abi::{OSWorker, value_layout};
use bex2_heap_types::{ObjectLayout, Value};
pub(crate) use bex2_runtime_macros::on_thread_stack;

/// Calls `f` on the stack of `worker`'s thread. Must not unwind, as for any
/// function that compiled code calls: that ends the process.
pub(crate) fn on_thread_stack<R>(worker: *const OSWorker, f: impl FnOnce() -> R) -> R {
    on_thread_stack_if(true, worker, f)
}

/// [`on_thread_stack`] if `switch`. Else calls `f` on the current stack.
#[inline]
pub(crate) fn on_thread_stack_if<R>(
    switch: bool,
    worker: *const OSWorker,
    f: impl FnOnce() -> R,
) -> R {
    struct Call<F, R> {
        f: ManuallyDrop<F>,
        result: Option<R>,
    }
    unsafe extern "C" fn run<F: FnOnce() -> R, R>(call: *mut c_void) {
        let call = unsafe { &mut *call.cast::<Call<F, R>>() };
        // SAFETY: This is the only use of `f`.
        call.result = Some(unsafe { ManuallyDrop::take(&mut call.f) }());
    }
    fn entry<F: FnOnce() -> R, R>(_: &Call<F, R>) -> unsafe extern "C" fn(*mut c_void) {
        run::<F, R>
    }

    let mut call = Call {
        f: ManuallyDrop::new(f),
        result: None,
    };
    let run = entry(&call);
    let data = (&raw mut call).cast();
    // Both ways go through `run`, so that `f` is compiled once and inline in it.
    // SAFETY: `worker` runs this task, `data` is what `run` takes, and `run`
    // cannot unwind.
    unsafe {
        if switch && on_task_stack(worker) {
            bex2_scheduler::call_on_thread_stack(worker.cast_mut(), run, data);
        } else {
            run(data);
        }
    }
    call.result.expect("the call ran")
}

/// Whether this runs on the stack of `worker`'s current task. While a task
/// runs, its worker may already be on the stack of the thread. A second switch
/// would start at the same place as the first and overwrite its frames.
#[cfg(not(stackless))]
fn on_task_stack(worker: *const OSWorker) -> bool {
    let here = 0u8;
    let here = (&raw const here).addr();
    // SAFETY: `worker` is running.
    let task = unsafe { &*worker }.ext.current_task.get();
    let task = task.cast::<bex2_scheduler::BexTask>();
    if task.is_null() {
        return false;
    }
    // SAFETY: The current task is live. Nothing changes the stack of a running task.
    unsafe { &(*task).stack }
        .as_ref()
        .is_some_and(|stack| (stack.stack_lo().addr()..stack.stack_hi().addr()).contains(&here))
}

/// Every task runs on the stack of the thread.
#[cfg(stackless)]
fn on_task_stack(_worker: *const OSWorker) -> bool {
    false
}

/// Whether `val` is a number, a string or the like, with no other value or type
/// inside, so that the work on it needs little stack.
#[inline]
pub(crate) fn is_flat(val: Value) -> bool {
    // SAFETY: `val` is live.
    match unsafe { value_layout(val) } {
        None => true,
        Some(layout) => matches!(
            layout,
            ObjectLayout::SmallString
                | ObjectLayout::String
                | ObjectLayout::StringSlice
                | ObjectLayout::Bytes
                | ObjectLayout::BigInt
        ),
    }
}

/// [`is_flat`] for a value that compiled code passes in two words.
#[inline]
pub(crate) fn is_flat_parts(hdr: u64, pay: u64) -> bool {
    is_flat(bex2_abi::value_from_parts(hdr, pay))
}
