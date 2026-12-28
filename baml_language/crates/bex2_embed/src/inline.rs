//! Direct inline execution on a pooled [`Guest`] mutator (host thread,
//! `current_task == null`) for non-waiting BAML functions (~0.35 µs fast path).
//!
//! Any accidental park attempt inside an inline call sets
//! [`bex2_abi::PARK_FLAG_INLINE_PARKED`] and unwinds cleanly with a catchable
//! `HostContractViolation` panic rather than aborting the host process.

use std::{ffi::c_void, ptr, sync::Arc};

use bex2_abi::{
    OSWorker, PARK_FLAG_INLINE_ERROR, PARK_FLAG_INLINE_PARKED, RtPanic, Runtime, TrampolineFn,
};
use bex2_heap_types::Value;
use bex2_scheduler::BexTaskStack;

pub use crate::stack_switch::run_on_stack;
use crate::{call::Engine, heap::Worker};

/// Default stack size for a pooled [`Guest`] mutator (2 MiB usable + guard page).
pub const DEFAULT_GUEST_STACK_BYTES: usize = 2 * 1024 * 1024;

/// A registered GC mutator that is not a scheduler worker, paired with its own
/// guard-paged stack. Pooled by the embedder; used by one host thread at a time.
pub struct Guest {
    runtime: Arc<Runtime>,
    worker: Box<OSWorker>,
    stack: BexTaskStack,
}

// SAFETY: A `Guest` is exclusively owned by whichever host thread checks it out
// from the embedder's pool; `Guest::run` re-binds the debug thread-owner check
// (`bind_current_thread`) and transitions `IDLE -> RUNNING -> IDLE`.
unsafe impl Send for Guest {}

impl Engine {
    /// Registers a new idle [`Guest`] mutator with a guard-paged stack of
    /// `stack_bytes` usable bytes (clamped to at least 64 KiB).
    ///
    /// Each live [`Guest`] registers a mutator with the Stop-The-World safepoint
    /// coordinator (sitting in `SAFEPOINT_IDLE` when not inside [`Guest::run`]).
    /// If called while an active worker is running on this OS thread, the outer
    /// worker is suspended in `IN_NATIVE` during registration so stop-the-world
    /// collections cannot deadlock; callers must root any outer [`Value`]s held
    /// across this call.
    #[must_use]
    pub fn new_guest(&self, stack_bytes: usize) -> Guest {
        let usable = stack_bytes.max(64 * 1024);
        let stack = BexTaskStack::allocate(usable);
        let runtime = Arc::clone(self.runtime());
        let mut worker =
            bex2_scheduler::with_worker_in_native_if_running(&runtime.safepoint, || {
                OSWorker::new(Arc::clone(&runtime))
            });
        worker.enter_idle();
        Guest {
            runtime,
            worker,
            stack,
        }
    }
}

impl Guest {
    /// Binds this guest mutator to the current host thread, leaves `SAFEPOINT_IDLE`,
    /// switches onto the guest's guard-paged stack with `stack_limit` set, runs `f`,
    /// switches back, and returns to `SAFEPOINT_IDLE`.
    ///
    /// If called while another worker is active on this OS thread, the outer
    /// worker is suspended in `IN_NATIVE` across the nested entry so an inner
    /// collection cannot deadlock. Callers nesting inside an active worker must
    /// root any outer [`Value`]s retained across this call, since moving GC can
    /// run while the outer worker is suspended.
    ///
    /// Returns `None` if `f` panicked (the caller should drop this [`Guest`]
    /// rather than returning it to a pool).
    pub fn run<R>(&mut self, f: impl FnOnce(&mut Worker<'_>) -> R) -> Option<R> {
        let runtime = Arc::clone(&self.runtime);
        bex2_scheduler::with_worker_in_native_if_running(&runtime.safepoint, || {
            self.worker.bind_current_thread();
            self.worker.exit_idle();

            let stack_top = self.stack.stack_hi();
            let stack_limit = self.stack.stack_limit();
            self.worker.set_task_stack_limit(stack_limit);

            let mut f_opt = Some(f);
            let mut result: Option<R> = None;
            let worker_ptr: *mut OSWorker = &raw mut *self.worker;

            let ok = bex2_scheduler::with_active_os_worker(&self.worker, || unsafe {
                run_on_stack(stack_top, &mut || {
                    let func = f_opt.take().expect("run_on_stack invokes once");
                    let mut w = Worker::new(&mut *worker_ptr);
                    result = Some(func(&mut w));
                })
            });

            self.worker.set_task_stack_limit(ptr::null_mut());
            self.worker.enter_idle();

            if ok { result } else { None }
        })
    }
}

impl Worker<'_> {
    /// Invokes a compiled [`TrampolineFn`] directly on this worker (inline on a
    /// [`Guest`] mutator outside any task).
    ///
    /// Arms [`PARK_FLAG_INLINE_ERROR`] for the duration of the call so any
    /// unexpected park attempt (e.g. a bug in `may_wait` analysis) unwinds
    /// cleanly and raises a catchable `HostContractViolation` panic instead of
    /// aborting the host process.
    ///
    /// # Safety
    /// - `entry` must be a valid compiled [`TrampolineFn`] whose expected
    ///   signature matches `args` and `type_args`.
    /// - Every heap-bearing `Value` in `args` and `type_args` must remain rooted
    ///   across the call (e.g. via external roots or the worker's root stack).
    pub unsafe fn call_trampoline(
        &mut self,
        entry: TrampolineFn,
        args: &[Value],
        type_args: &[Value],
    ) -> Value {
        let os = self.raw_mut();
        let prev_flags = os.ext.park_flags;
        os.ext.park_flags = (prev_flags | PARK_FLAG_INLINE_ERROR) & !PARK_FLAG_INLINE_PARKED;

        let mut out = Value::NULL;
        let args_ptr = if args.is_empty() {
            ptr::null()
        } else {
            args.as_ptr()
        };
        let type_args_ptr = if type_args.is_empty() {
            ptr::null()
        } else {
            type_args.as_ptr()
        };

        // SAFETY: Caller guarantees `entry`, `args`, and `type_args` are valid
        // and rooted; compiled trampolines push their own AnchorSegment.
        unsafe {
            entry(
                ptr::from_mut(os).cast::<c_void>(),
                args_ptr,
                args.len(),
                &raw mut out,
                type_args_ptr,
                type_args.len(),
            );
        }

        let parked_inline = (os.ext.park_flags & PARK_FLAG_INLINE_PARKED) != 0;
        os.ext.park_flags = prev_flags;

        if parked_inline {
            // The naked park stub set `has_exception = 1` with zero allocation
            // to unwind compiled frames cleanly; materialize a real typed panic
            // now that we are back in Rust on the guest stack.
            os.clear_exception();
            os.throw_panic(RtPanic::HostContractViolation {
                message: "cannot park/wait inside an inline (non-task) call",
                class_name: None,
                language: None,
            });
            return Value::NULL;
        }

        out
    }
}
