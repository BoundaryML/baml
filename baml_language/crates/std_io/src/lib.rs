//! Native BEP-092 implementation for `baml.io`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

use std::{
    future::Future,
    io::Write as _,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    task::{Context, Poll, Waker},
};

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

struct BlockingShared<T> {
    done: AtomicBool,
    result: Mutex<Option<T>>,
    waker: Mutex<Option<Waker>>,
}

struct BlockingThreadFuture<T, F> {
    work: Option<F>,
    shared: Arc<BlockingShared<T>>,
    started: bool,
}

impl<T, F> Unpin for BlockingThreadFuture<T, F> {}

impl<T, F> Future for BlockingThreadFuture<T, F>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        if this.shared.done.load(Ordering::Acquire) {
            let res = this
                .shared
                .result
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .expect("blocking thread result missing after completion");
            return Poll::Ready(res);
        }

        // Register waker before starting the thread or re-checking `done` to prevent lost wakeups.
        *this
            .shared
            .waker
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(cx.waker().clone());

        if !this.started {
            this.started = true;
            if let Some(work) = this.work.take() {
                let shared = Arc::clone(&this.shared);
                std::thread::spawn(move || {
                    let res = work();
                    *shared.result.lock().unwrap_or_else(PoisonError::into_inner) = Some(res);
                    shared.done.store(true, Ordering::Release);
                    if let Some(waker) = shared
                        .waker
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .take()
                    {
                        waker.wake();
                    }
                });
            }
        }

        if this.shared.done.load(Ordering::Acquire) {
            let res = this
                .shared
                .result
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .expect("blocking thread result missing after completion");
            return Poll::Ready(res);
        }

        Poll::Pending
    }
}

fn spawn_blocking_thread<T, F>(work: F) -> BlockingThreadFuture<T, F>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    BlockingThreadFuture {
        work: Some(work),
        shared: Arc::new(BlockingShared {
            done: AtomicBool::new(false),
            result: Mutex::new(None),
            waker: Mutex::new(None),
        }),
        started: false,
    }
}

impl crate::bindings::io::Rust for Natives {
    async fn input(
        prompt: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        spawn_blocking_thread(move || {
            if let Some(p) = prompt {
                let mut out = std::io::stdout().lock();
                out.write_all(p.as_bytes())
                    .and_then(|()| out.flush())
                    .map_err(|e| crate::bindings::errors::Io::Owned {
                        message: format!("Failed to write prompt to stdout: {e}"),
                    })?;
            }
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).map_err(|e| {
                crate::bindings::errors::Io::Owned {
                    message: format!("Failed to read line from stdin: {e}"),
                }
            })?;
            if line.ends_with('\n') {
                line.pop();
                if line.ends_with('\r') {
                    line.pop();
                }
            }
            Ok(line)
        })
        .await
    }

    async fn print(s: String) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }

    async fn eprint(s: String) {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(s.as_bytes());
        let _ = err.flush();
    }
}

#[cfg(test)]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread::Thread,
    };

    use crate::spawn_blocking_thread;

    struct ThreadWaker(Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    #[test]
    fn blocking_thread_future_completes() {
        let mut fut = pin!(spawn_blocking_thread(|| 40 + 2));
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(val) => {
                    assert_eq!(val, 42);
                    break;
                }
                Poll::Pending => std::thread::park(),
            }
        }
    }
}
