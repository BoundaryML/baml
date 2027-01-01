//! Stack space for the runtime's own recursion.
//!
//! The prologue check of compiled code leaves a runtime call at least
//! [`RUNTIME_STACK_RESERVE`] bytes of a task's stack, and by default the stack
//! of another task starts right below it. A walker that recurses over a value
//! therefore asks [`stack_is_low`] at each level and continues on the stack of
//! the worker's thread, which is larger and has a guard page.

#[cfg(not(stackless))]
mod imp {
    use std::{
        ffi::c_void,
        panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
        ptr,
        thread::Result as Caught,
    };

    use bex2_abi::OSWorker;
    use bex2_scheduler::{RUNTIME_STACK_RESERVE, call_on_thread_stack};

    /// Whether the running task has less than `bytes` left above the end of its
    /// stack. `false` outside a task and when already on the thread's stack.
    #[inline]
    pub(crate) fn stack_has_less_than(w: &OSWorker, bytes: usize) -> bool {
        let marker = 0u8;
        let here = (&raw const marker).addr();
        let lowest = (w.saved_stack_limit().addr()).wrapping_sub(RUNTIME_STACK_RESERVE);
        // An address on another stack is either below `lowest`, which wraps to a
        // huge distance, or above the whole stack of the task.
        here.wrapping_sub(lowest) < bytes && !w.ext.current_task.is_null()
    }

    /// Calls `f` on the stack of the worker's thread.
    ///
    /// Only for a caller that saw [`stack_has_less_than`] return `true`. `f` must
    /// not call compiled code or suspend the task.
    #[cold]
    #[inline(never)]
    pub(crate) fn on_thread_stack<R>(w: &OSWorker, f: impl FnOnce() -> R) -> R {
        struct Call<F, R> {
            f: Option<F>,
            result: Option<Caught<R>>,
        }
        unsafe extern "C" fn run<F: FnOnce() -> R, R>(call: *mut c_void) {
            let call = unsafe { &mut *call.cast::<Call<F, R>>() };
            call.result = call.f.take().map(|f| catch_unwind(AssertUnwindSafe(f)));
        }
        fn entry<F: FnOnce() -> R, R>(_: &Call<F, R>) -> unsafe extern "C" fn(*mut c_void) {
            run::<F, R>
        }

        let mut call = Call {
            f: Some(f),
            result: None,
        };
        let run = entry(&call);
        // SAFETY: `w` is the running worker, and the task is on its own stack, so
        // the stack of the thread is free below `scheduler_sp`. `run` catches
        // panics, so nothing unwinds across the switch.
        unsafe { call_on_thread_stack(ptr::from_ref(w).cast_mut(), run, (&raw mut call).cast()) };
        match call.result.expect("the call ran") {
            Ok(result) => result,
            Err(panic) => resume_unwind(panic),
        }
    }

    /// Whether a recursive walker must continue with [`on_thread_stack`].
    #[inline]
    pub(crate) fn stack_is_low(w: &OSWorker) -> bool {
        stack_has_less_than(w, RUNTIME_STACK_RESERVE)
    }
}

/// Without stacks to switch between, every task runs on that of the thread.
#[cfg(stackless)]
mod imp {
    use bex2_abi::OSWorker;

    #[inline]
    pub(crate) fn stack_has_less_than(_w: &OSWorker, _bytes: usize) -> bool {
        false
    }

    pub(crate) fn on_thread_stack<R>(_w: &OSWorker, f: impl FnOnce() -> R) -> R {
        f()
    }

    #[inline]
    pub(crate) fn stack_is_low(_w: &OSWorker) -> bool {
        false
    }
}

use bex2_abi::OSWorker;

/// The walkers of `baml_type` recurse once per level of a type and have no limit,
/// so on a task's stack of the default size they always move.
const TYPE_WALK_STACK: usize = 1024 * 1024;

/// More stack than [`parse_json`](crate::json_text::parse_json) takes at its
/// limit of 127 levels, at which it has no worker to ask.
const JSON_PARSE_STACK: usize = 128 * 1024;

/// Calls `f`, which walks a type, where the stack is large.
#[inline]
pub(crate) fn with_type_walk_stack<R>(w: &OSWorker, f: impl FnOnce() -> R) -> R {
    with_stack(w, TYPE_WALK_STACK, f)
}

/// Calls `f`, which parses JSON text into a tree, where the stack is large enough.
#[inline]
pub(crate) fn with_json_parse_stack<R>(w: &OSWorker, f: impl FnOnce() -> R) -> R {
    with_stack(w, JSON_PARSE_STACK, f)
}

#[inline]
fn with_stack<R>(w: &OSWorker, bytes: usize, f: impl FnOnce() -> R) -> R {
    if stack_has_less_than(w, bytes) {
        on_thread_stack(w, f)
    } else {
        f()
    }
}

use imp::stack_has_less_than;
pub(crate) use imp::{on_thread_stack, stack_is_low};
