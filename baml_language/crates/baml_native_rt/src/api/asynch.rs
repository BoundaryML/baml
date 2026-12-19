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

pub struct AsyncBaml<'s> {
    op: usize,
    _scope: PhantomData<fn(&'s ()) -> &'s ()>,
}

thread_local! {
    static IN_ACCESS: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn polling_worker() -> *mut BamlCtx {
    let ctx = current_poll_ctx();
    assert!(
        !ctx.is_null(),
        "`baml` was used outside the Rust function it belongs to"
    );
    assert!(
        !IN_ACCESS.get(),
        "an async BAML operation cannot run inside `baml.access`"
    );
    ctx
}

struct InAccess;

impl InAccess {
    fn enter() -> Self {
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
        let mut call = unsafe {
            CallTask::start(self.op, function.slot, |ctx| {
                A::encode_each(args, self.roots(ctx), function.slot)
            })
        };
        let outcome = std::future::poll_fn(|cx| call.poll(cx)).await;
        let ctx = polling_worker();
        let roots = self.roots(ctx);
        let _running = ExitNativeGuard::enter(ctx);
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

    unsafe fn take(roots: Roots, slot: u32) -> RawVal {
        unsafe {
            let raw = roots.get(slot);
            ffi::baml_native_rt_async_root_free(roots.op, slot);
            raw
        }
    }

    #[must_use = "this does nothing useful without `.await`"]
    pub fn spawn_blocking<T: Send + 'static>(
        &self,
        f: impl FnOnce() -> T + Send + 'static,
    ) -> BlockingTask<T> {
        crate::spawn_blocking(f)
    }

    #[must_use = "this does nothing useful without `.await`"]
    pub fn spawn_blocking_cancellable<T: Send + 'static>(
        &self,
        f: impl FnOnce(CancelFlag) -> T + Send + 'static,
    ) -> BlockingTask<T> {
        crate::spawn_blocking_cancellable(f)
    }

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
        unsafe {
            let _guard = __glue::RootMarkGuard::enter(ctx);
            let _in_access = InAccess::enter();
            Poll::Ready(f(&mut Baml::new(self.baml.roots(ctx))))
        }
    }
}
