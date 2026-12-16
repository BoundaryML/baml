//! Calls from an async Rust function to a BAML function.

use std::{
    ffi::c_void,
    sync::{Arc, Mutex, PoisonError},
    task::{Context, Poll, Waker},
};

use bex2_heap_types::StartedCall;

use crate::{__glue::RawVal, BamlCtx, ExitNativeGuard, current_poll_ctx, ffi};

/// Root slot of what a [`CallTask`] finished with.
pub(crate) enum CallOutcome {
    Returned(u32),
    Thrown(u32),
    Cancelled(u32),
}

/// A running BAML call. Dropping it before it finishes cancels the call.
pub(crate) struct CallTask {
    op_ptr: usize,
    state: CallState,
    waker: Arc<CallWaker>,
}

// SAFETY: The scheduler pointer in `StartedCall` is only used to poll, on the
// worker that polls the operation, and to cancel, which any thread may do.
unsafe impl Send for CallTask {}

enum CallState {
    /// The call could not start. Holds the slot of the panic.
    Failed(u32),
    Running(StartedCall),
    Finished,
}

/// Wakes the Rust future that waits for a call, from any thread.
#[derive(Default)]
struct CallWaker(Mutex<Option<Waker>>);

impl CallWaker {
    fn set(&self, waker: &Waker) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *slot {
            Some(current) => current.clone_from(waker),
            None => *slot = Some(waker.clone()),
        }
    }

    fn take(&self) -> Option<Waker> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

unsafe extern "C" fn wake_call(ctx: *mut c_void) {
    // SAFETY: `ctx` is the `Arc<CallWaker>` that `CallTask::start` handed over.
    let waker = unsafe { &*ctx.cast::<CallWaker>() }.take();
    if let Some(waker) = waker {
        waker.wake();
    }
}

unsafe extern "C" fn drop_call_waker(ctx: *mut c_void) {
    // SAFETY: As for `wake_call`. The runtime calls this once, last.
    drop(unsafe { Arc::from_raw(ctx.cast::<CallWaker>()) });
}

impl CallTask {
    /// Starts the BAML function in root `func_slot` of `op_ptr`. `args` runs
    /// where heap values may be read and created.
    ///
    /// # Safety
    /// `op_ptr` must be the operation being polled, `func_slot` must hold a
    /// function, and `args` must return values that fit its parameters.
    pub(crate) unsafe fn start(
        op_ptr: usize,
        func_slot: u32,
        args: impl FnOnce(*mut BamlCtx) -> Vec<RawVal>,
    ) -> Self {
        let ctx = current_poll_ctx();
        assert!(
            !ctx.is_null(),
            "a BAML function can only be called while BAML polls the Rust function"
        );
        let waker = Arc::new(CallWaker::default());
        let mut started = StartedCall::default();
        let _running = ExitNativeGuard::enter(ctx);
        let args = args(ctx);
        // SAFETY: By the caller's contract. The runtime takes over one
        // reference to `waker`.
        let ok = unsafe {
            ffi::baml_native_rt_call_start(
                ctx,
                op_ptr as *mut c_void,
                func_slot,
                args.as_ptr(),
                args.len(),
                &raw mut started,
                wake_call,
                drop_call_waker,
                Arc::into_raw(Arc::clone(&waker))
                    .cast_mut()
                    .cast::<c_void>(),
            )
        };
        let state = if ok == 0 {
            CallState::Failed(started.slot)
        } else {
            CallState::Running(started)
        };
        Self {
            op_ptr,
            state,
            waker,
        }
    }

    pub(crate) fn poll(&mut self, cx: &Context<'_>) -> Poll<CallOutcome> {
        let slot = match &self.state {
            CallState::Failed(slot) => {
                let slot = *slot;
                self.state = CallState::Finished;
                return Poll::Ready(CallOutcome::Thrown(slot));
            }
            CallState::Running(call) => call.slot,
            CallState::Finished => panic!("a finished BAML call was polled again"),
        };
        // Set the waker before looking, so a call that finishes in between wakes it.
        self.waker.set(cx.waker());
        let ctx = current_poll_ctx();
        assert!(
            !ctx.is_null(),
            "a BAML call can only be awaited in the Rust function that started it"
        );
        let status = {
            let _running = ExitNativeGuard::enter(ctx);
            // SAFETY: `slot` is the root slot that `call_start` returned.
            unsafe { ffi::baml_native_rt_call_try_poll(ctx, self.op_ptr as *mut c_void, slot) }
        };
        let outcome = match status {
            0 => return Poll::Pending,
            1 => CallOutcome::Returned(slot),
            2 => CallOutcome::Thrown(slot),
            _ => CallOutcome::Cancelled(slot),
        };
        self.state = CallState::Finished;
        Poll::Ready(outcome)
    }
}

impl Drop for CallTask {
    fn drop(&mut self) {
        if let CallState::Running(call) = &self.state {
            drop(self.waker.take());
            // SAFETY: `call` came from `call_start`. This never touches the heap.
            unsafe { ffi::baml_native_rt_call_cancel(call) };
        }
    }
}
