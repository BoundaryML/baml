//! Native BEP-092 implementation for `baml.io`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

// Links the definitions of the `baml_native_rt_*` hooks into the test binary.
#[cfg(all(test, not(target_family = "wasm")))]
extern crate bex2_runtime;

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

#[derive(Clone, Copy)]
enum Stream {
    Stdout,
    Stderr,
}

trait IoPlatform {
    fn write_out(stream: Stream, bytes: &[u8]);

    async fn input(
        prompt: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>;

    fn end_with_input();
}

#[cfg(not(target_family = "wasm"))]
type Platform = os::Os;
#[cfg(target_family = "wasm")]
type Platform = web::Web;

impl crate::bindings::io::Rust for Natives {
    async fn input(
        prompt: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        Platform::input(prompt).await
    }

    async fn _end_with_input() {
        Platform::end_with_input();
    }

    async fn print(s: String) {
        Platform::write_out(Stream::Stdout, s.as_bytes());
    }

    async fn eprint(s: String) {
        Platform::write_out(Stream::Stderr, s.as_bytes());
    }
}

/// Standard I/O on the operating system.
#[cfg(not(target_family = "wasm"))]
mod os {
    use std::{
        collections::VecDeque,
        future::Future,
        io::Write as _,
        pin::Pin,
        sync::{Arc, Condvar, Mutex, OnceLock, PoisonError, mpsc},
        task::{Context, Poll, Waker},
    };

    use super::{IoPlatform, Stream};

    pub(crate) struct Os;

    impl IoPlatform for Os {
        /// Writes to standard output or error and flushes. Errors are ignored, as
        /// `print` has no error channel.
        fn write_out(stream: Stream, bytes: &[u8]) {
            let _ = match stream {
                Stream::Stdout => {
                    let mut out = std::io::stdout().lock();
                    out.write_all(bytes).and_then(|()| out.flush())
                }
                Stream::Stderr => {
                    let mut err = std::io::stderr().lock();
                    err.write_all(bytes).and_then(|()| err.flush())
                }
            };
        }

        async fn input(
            prompt: Option<String>,
        ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>
        {
            if let Some(p) = prompt {
                let mut out = std::io::stdout().lock();
                out.write_all(p.as_bytes())
                    .and_then(|()| out.flush())
                    .map_err(|e| crate::bindings::errors::Io::Owned {
                        message: format!("Failed to write prompt to stdout: {e}"),
                    })?;
            }
            StdinHub::global().enqueue().await.map_err(|message| {
                crate::bindings::OwnedThrow::Error(crate::bindings::errors::Io::Owned { message })
            })
        }

        fn end_with_input() {
            StdinHub::global().end_with_input();
        }
    }

    // ============================================================================
    // Lazy Dedicated Stdin Reader Thread + Queue (`NB-62`)
    // ============================================================================
    // Never consumes `BlockingPool` threads for `std::io::stdin().read_line()`, so
    // cancelled `baml.io.input()` calls can never exhaust the shared blocking pool!

    struct StdinWaiterState {
        result: Option<Result<String, String>>,
        waker: Option<Waker>,
        cancelled: bool,
    }

    struct StdinWaiter {
        inner: Mutex<StdinWaiterState>,
    }

    impl StdinWaiter {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                inner: Mutex::new(StdinWaiterState {
                    result: None,
                    waker: None,
                    cancelled: false,
                }),
            })
        }

        fn is_cancelled(&self) -> bool {
            self.inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .cancelled
        }

        fn complete(&self, res: Result<String, String>) -> bool {
            let waker = {
                let mut g = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
                if g.cancelled {
                    return false;
                }
                g.result = Some(res);
                g.waker.take()
            };
            if let Some(w) = waker {
                w.wake();
            }
            true
        }
    }

    struct StdinHub {
        queue: Mutex<VecDeque<Arc<StdinWaiter>>>,
        cv: Condvar,
        /// The lines that [`Self::end_with_input`] reads.
        ahead: Mutex<Option<mpsc::Receiver<String>>>,
    }

    /// A line of the input without its line break, or `None` at the end.
    fn read_line() -> Result<Option<String>, String> {
        let mut line = String::new();
        let length = std::io::stdin()
            .read_line(&mut line)
            .map_err(|e| format!("Failed to read line from stdin: {e}"))?;
        if line.ends_with('\n') {
            line.pop();
            if line.ends_with('\r') {
                line.pop();
            }
        }
        Ok((length > 0).then_some(line))
    }

    impl StdinHub {
        fn global() -> &'static Self {
            static HUB: OnceLock<StdinHub> = OnceLock::new();
            HUB.get_or_init(|| {
                let hub = StdinHub {
                    queue: Mutex::new(VecDeque::new()),
                    cv: Condvar::new(),
                    ahead: Mutex::new(None),
                };
                let _ = std::thread::Builder::new()
                    .name("bex2-stdin-reader".to_string())
                    .spawn(|| {
                        StdinHub::global().reader_loop();
                    });
                hub
            })
        }

        /// Only a thread that always reads sees the end of the input at once, also
        /// while the program computes.
        fn end_with_input(&self) {
            let (sender, lines) = mpsc::channel();
            *self.ahead.lock().unwrap_or_else(PoisonError::into_inner) = Some(lines);
            let _ = std::thread::Builder::new()
                .name("bex2-stdin-end".to_string())
                .spawn(move || {
                    while let Ok(Some(line)) = read_line() {
                        let _ = sender.send(line);
                    }
                    std::process::exit(1);
                });
        }

        fn enqueue(&self) -> StdinReadFuture {
            let waiter = StdinWaiter::new();
            {
                let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
                q.push_back(Arc::clone(&waiter));
                self.cv.notify_one();
            }
            StdinReadFuture { waiter }
        }

        fn reader_loop(&self) {
            loop {
                let waiter = {
                    let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
                    loop {
                        if let Some(front) = q.pop_front() {
                            if !front.is_cancelled() {
                                break front;
                            }
                            continue;
                        }
                        q = self.cv.wait(q).unwrap_or_else(PoisonError::into_inner);
                    }
                };

                let res = match &*self.ahead.lock().unwrap_or_else(PoisonError::into_inner) {
                    Some(lines) => Ok(lines.recv().unwrap_or_default()),
                    None => read_line().map(Option::unwrap_or_default),
                };

                if !waiter.complete(res.clone()) {
                    let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
                    while let Some(next) = q.pop_front() {
                        if next.complete(res.clone()) {
                            break;
                        }
                    }
                }
            }
        }
    }

    struct StdinReadFuture {
        waiter: Arc<StdinWaiter>,
    }

    impl Future for StdinReadFuture {
        type Output = Result<String, String>;

        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            let mut g = self
                .waiter
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(res) = g.result.take() {
                return Poll::Ready(res);
            }
            g.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }

    impl Drop for StdinReadFuture {
        fn drop(&mut self) {
            let mut g = self
                .waiter
                .inner
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            g.cancelled = true;
            g.waker = None;
        }
    }
}

/// On wasm, stdout/stderr go to the host's `write` import and `input` raises
/// `HostUnavailable`.
#[cfg(any(target_family = "wasm", test))]
#[cfg_attr(not(target_family = "wasm"), allow(dead_code))]
mod web {
    use baml_native_rt::host;

    use super::{IoPlatform, Stream};

    pub(crate) struct Web;

    impl IoPlatform for Web {
        fn write_out(stream: Stream, bytes: &[u8]) {
            let fd = match stream {
                Stream::Stdout => host::FD_STDOUT,
                Stream::Stderr => host::FD_STDERR,
            };
            host::write(fd, bytes);
        }

        #[allow(clippy::unused_async)]
        async fn input(
            _prompt: Option<String>,
        ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>
        {
            Err(crate::bindings::OwnedThrow::Panic(
                crate::bindings::OwnedPanic::HostUnavailable(
                    crate::bindings::panics::HostUnavailable::Owned {
                        resource: "stdin".to_string(),
                        message: "baml.io.input is not available in the WebAssembly runtime"
                            .to_string(),
                    },
                ),
            ))
        }

        fn end_with_input() {}
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests {
    use std::{
        future::Future,
        pin::pin,
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread::Thread,
    };

    struct ThreadWaker(Thread);

    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    #[test]
    fn blocking_pool_future_completes() {
        let mut fut = pin!(bex2_blocking::spawn_blocking(|| 40 + 2));
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(v) => {
                    assert_eq!(v, 42);
                    break;
                }
                Poll::Pending => std::thread::park(),
            }
        }
    }
}
