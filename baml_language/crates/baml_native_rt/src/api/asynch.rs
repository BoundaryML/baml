use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use super::{
    Baml, BamlType, CallError, Decode, Func, Handle, Panic, Roots, errors::Thrown, values::Params,
};
#[cfg(feature = "tokio")]
use crate::TokioTask;
use crate::{
    BlockingTask, CancelFlag,
    call::{CallOutcome, CallTask},
    gc_core::{AsyncAccessState, AsyncScope},
};

/// Access to BAML from an async Rust function.
///
/// The collector can run whenever the function is not inside
/// [`access`](Self::access), so objects are kept as [`Handle`]s.
pub struct AsyncBaml<'s> {
    scope: AsyncScope<'s>,
}

impl<'s> AsyncBaml<'s> {
    /// # Safety
    /// `op` must be an operation that outlives `'s`.
    pub(super) const unsafe fn new(op: usize) -> Self {
        Self {
            scope: unsafe { AsyncScope::new(op) },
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
            state: AsyncAccessState::new(),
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
        let func_slot = function.slot.raw();
        let scope_ref = &self.scope;
        // SAFETY: `function` is an entry of this operation's table that holds
        // a function with parameters `A`.
        let mut call = unsafe {
            CallTask::start(scope_ref.op_ptr(), func_slot, |ctx| {
                let roots = Roots::from_table(scope_ref.root_table(ctx));
                A::encode_each(args, roots, func_slot)
            })
        };
        let outcome = std::future::poll_fn(|cx| call.poll(cx)).await;
        self.scope.enter_running(|table| {
            let roots = Roots::from_table(table);
            // SAFETY: `slot` is an entry of this operation's table. It holds
            // what `outcome` says, and nothing runs before the value is read.
            unsafe {
                match outcome {
                    CallOutcome::Returned(slot) => {
                        let raw = table.take_async_slot(slot);
                        Ok(B::Held::decode(roots.holding(), raw))
                    }
                    CallOutcome::Thrown(slot) if !table.get(slot).is_panic() => {
                        let raw = table.take_async_slot(slot);
                        Err(CallError::Error(E::catch(raw, roots)))
                    }
                    CallOutcome::Thrown(slot) | CallOutcome::Cancelled(slot) => {
                        Err(CallError::Panic(Panic::caught(roots, slot)))
                    }
                }
            }
        })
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
    state: AsyncAccessState,
}

impl<F> Unpin for Access<'_, '_, F> {}

impl<'s, F, R> Future for Access<'_, 's, F>
where
    F: FnOnce(&mut Baml<'s>) -> R,
{
    type Output = R;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<R> {
        let this = &mut *self;
        this.state
            .poll_with(&mut this.baml.scope, cx, &mut this.f, |f, scope| {
                f(Baml::from_scope_mut(scope))
            })
    }
}
