//! Async Rust functions.

use std::{
    cell::Cell,
    future::Future,
    marker::PhantomData,
    pin::Pin,
    task::{Context, Poll},
};

use super::{
    Baml, BamlType, CallError, Decode, Func, Handle, Panic, Roots, errors::Thrown, values::Params,
};
#[cfg(feature = "tokio")]
use crate::TokioTask;
use crate::{
    __glue::{self, RawVal},
    BamlCtx, BlockingTask, CancelFlag, ExitNativeGuard,
    call::{CallOutcome, CallTask},
    current_poll_ctx, ffi,
};

/// Access to BAML from an async Rust function.
///
/// The collector can run whenever the function is not inside
/// [`access`](Self::access), so objects are kept as [`Handle`]s.
pub struct AsyncBaml<'s> {
    /// The operation, as a number because a raw pointer is not `Send`.
    op: usize,
    _scope: PhantomData<fn(&'s ()) -> &'s ()>,
}

thread_local! {
    /// Whether a closure of [`AsyncBaml::access`] or
    /// [`AsyncCx::with_gc`](crate::AsyncCx::with_gc) runs on this thread.
    static IN_ACCESS: Cell<bool> = const { Cell::new(false) };
}

/// The worker that polls the current async function.
///
/// Refuses to be used in an `access` or `with_gc` closure, which can only happen if the
/// closure runs another future. The closure may hold a borrow of BAML's
/// memory, and the collector would be allowed to run during that future and
/// after it.
pub(crate) fn polling_worker() -> *mut BamlCtx {
    let ctx = current_poll_ctx();
    assert!(
        !ctx.is_null(),
        "`baml` was used outside the Rust function it belongs to"
    );
    assert!(
        !IN_ACCESS.get(),
        "an async BAML operation cannot run inside `baml.access` or `with_gc`"
    );
    ctx
}

pub(crate) struct InAccess;

impl InAccess {
    pub(crate) fn enter() -> Self {
        IN_ACCESS.set(true);
        Self
    }
}

impl Drop for InAccess {
    fn drop(&mut self) {
        IN_ACCESS.set(false);
    }
}

impl<'s> AsyncBaml<'s> {
    /// # Safety
    /// `op` must be an operation that outlives `'s`.
    pub(super) const unsafe fn new(op: usize) -> Self {
        Self {
            op,
            _scope: PhantomData,
        }
    }

    const fn roots(&self, ctx: *mut BamlCtx) -> Roots {
        Roots {
            ctx,
            op: self.op as *mut _,
        }
    }

    /// Lets other BAML code run if it is waiting, then gives `f` access to
    /// BAML's objects. Nothing else runs on the thread until `f` ends.
    pub const fn access<F, R>(&mut self, f: F) -> Access<'_, 's, F>
    where
        F: FnOnce(&mut Baml<'s>) -> R,
    {
        Access {
            baml: self,
            f: Some(f),
            paused: false,
        }
    }

    /// Calls a BAML function. Dropping the future cancels the call.
    pub async fn call<A, B, E>(
        &mut self,
        function: &Handle<'_, Func<A, B, E>>,
        args: A::Args<'s>,
    ) -> Result<B::Held<'s>, CallError<E>>
    where
        A: Params,
        B: BamlType,
        E: Thrown,
    {
        // SAFETY: `function` is an entry of this operation's table that holds
        // a function with parameters `A`.
        let mut call = unsafe {
            CallTask::start(self.op, function.slot, |ctx| {
                A::encode_each(args, self.roots(ctx), function.slot)
            })
        };
        let outcome = std::future::poll_fn(|cx| call.poll(cx)).await;
        let ctx = polling_worker();
        let roots = self.roots(ctx);
        let _running = ExitNativeGuard::enter(ctx);
        // SAFETY: `slot` is an entry of this operation's table. It holds what
        // `outcome` says, and nothing runs before the value is read.
        unsafe {
            match outcome {
                CallOutcome::Returned(slot) => {
                    let raw = Self::take(roots, slot);
                    Ok(B::Held::decode(roots.holding(), raw))
                }
                CallOutcome::Thrown(slot) if !roots.get(slot).is_panic() => {
                    let raw = Self::take(roots, slot);
                    Err(CallError::Error(E::catch(raw, roots)))
                }
                CallOutcome::Thrown(slot) | CallOutcome::Cancelled(slot) => {
                    Err(CallError::Panic(Panic::caught(roots, slot)))
                }
            }
        }
    }

    /// Reads entry `slot` and releases it, so a loop of calls needs no more
    /// entries than one call. A [`Panic`] keeps its entry until the operation
    /// ends, because it can be dropped on any thread.
    unsafe fn take(roots: Roots, slot: u32) -> RawVal {
        unsafe {
            let raw = roots.get(slot);
            ffi::baml_native_rt_async_root_free(roots.op, slot);
            raw
        }
    }

    /// Runs slow or blocking code on another thread.
    #[must_use = "this does nothing useful without `.await`"]
    pub fn spawn_blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> BlockingTask<T> {
        crate::spawn_blocking(f)
    }

    /// Like [`spawn_blocking`](Self::spawn_blocking), and gives `f` a flag that
    /// is set when the BAML task is cancelled.
    #[must_use = "this does nothing useful without `.await`"]
    pub fn spawn_blocking_cancellable<T: Send + 'static>(
        &self,
        f: impl FnOnce(CancelFlag) -> T + Send + 'static,
    ) -> BlockingTask<T> {
        crate::spawn_blocking_cancellable(f)
    }

    /// Runs code that needs Tokio, on a runtime that the program shares.
    #[cfg(feature = "tokio")]
    #[must_use = "this does nothing useful without `.await`"]
    pub fn tokio_spawn<F>(&self, future: F) -> TokioTask<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        crate::tokio_spawn(future)
    }
}

/// The future of [`AsyncBaml::access`].
#[must_use = "`baml.access` does nothing without `.await`"]
pub struct Access<'b, 's, F> {
    baml: &'b mut AsyncBaml<'s>,
    f: Option<F>,
    paused: bool,
}

impl<F> Unpin for Access<'_, '_, F> {}

impl<'s, F, R> Future for Access<'_, 's, F>
where
    F: FnOnce(&mut Baml<'s>) -> R,
{
    type Output = R;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<R> {
        let ctx = polling_worker();
        // SAFETY: `ctx` is the running worker.
        if !self.paused && unsafe { ffi::baml_native_rt_should_yield(ctx) } != 0 {
            self.paused = true;
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        let f = self
            .f
            .take()
            .expect("a finished `baml.access` was polled again");
        let _running = ExitNativeGuard::enter(ctx);
        // SAFETY: The worker is running, and the operation outlives `'s`. `R`
        // cannot contain a `Ref`, because `f` accepts any lifetime of `baml`.
        unsafe {
            let _guard = __glue::RootMarkGuard::enter(ctx);
            let _in_access = InAccess::enter();
            Poll::Ready(f(&mut Baml::new(self.baml.roots(ctx))))
        }
    }
}
