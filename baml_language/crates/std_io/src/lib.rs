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
    Stdout = 1,
    Stderr = 2,
}

trait IoPlatform {
    fn write_out(stream: Stream, bytes: &[u8]);

    async fn input(
        prompt: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>;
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

    async fn print(s: String) {
        Platform::write_out(Stream::Stdout, s.as_bytes());
    }

    async fn eprint(s: String) {
        Platform::write_out(Stream::Stderr, s.as_bytes());
    }
}

/// Decodes one line as read, dropping its `\n` or `\r\n`.
fn decode_line(mut line: Vec<u8>) -> Result<String, String> {
    if line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    String::from_utf8(line).map_err(|_| {
        "Failed to read line from stdin: stream did not contain valid UTF-8".to_owned()
    })
}

#[cfg(not(target_family = "wasm"))]
mod os {
    use std::{
        collections::VecDeque,
        future::Future,
        io::{BufRead as _, Write as _},
        pin::Pin,
        sync::{Arc, Condvar, Mutex, OnceLock, PoisonError},
        task::{Context, Poll, Waker},
    };

    use super::{IoPlatform, Stream};

    #[allow(unsafe_code)]
    unsafe extern "C" {
        fn baml_rt_write_output(stream: u32, ptr: *const u8, len: usize);
    }

    pub(crate) struct Os;

    impl IoPlatform for Os {
        /// Errors are ignored, as `print` has no error channel.
        #[allow(unsafe_code)]
        fn write_out(stream: Stream, bytes: &[u8]) {
            // SAFETY: `bytes` is readable for its length.
            unsafe { baml_rt_write_output(stream as u32, bytes.as_ptr(), bytes.len()) };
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
    }

    impl StdinHub {
        fn global() -> &'static Self {
            static HUB: OnceLock<StdinHub> = OnceLock::new();
            HUB.get_or_init(|| {
                let hub = StdinHub {
                    queue: Mutex::new(VecDeque::new()),
                    cv: Condvar::new(),
                };
                let _ = std::thread::Builder::new()
                    .name("bex2-stdin-reader".to_string())
                    .spawn(|| {
                        StdinHub::global().reader_loop();
                    });
                hub
            })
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
            // What was read for a reader that was cancelled, kept for the next one.
            let mut unclaimed = None;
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

                let res = unclaimed.take().unwrap_or_else(|| {
                    let mut line = Vec::new();
                    match std::io::stdin().lock().read_until(b'\n', &mut line) {
                        Ok(_) => super::decode_line(line),
                        Err(e) => Err(format!("Failed to read line from stdin: {e}")),
                    }
                });
                if waiter.complete(res.clone()) {
                    continue;
                }
                let mut q = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
                let claimed = std::iter::from_fn(|| q.pop_front()).any(|w| w.complete(res.clone()));
                if !claimed {
                    unclaimed = Some(res);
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

/// Standard I/O through the wasm host. `input` raises `HostUnavailable` when the
/// embedder supplies no standard input, as in a browser.
#[cfg(target_family = "wasm")]
mod web {
    use baml_native_rt::host::{self, Status};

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

        async fn input(
            prompt: Option<String>,
        ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>>
        {
            let Some(mut op) = host::stdin_read_line() else {
                return Err(crate::bindings::OwnedThrow::Panic(
                    crate::bindings::OwnedPanic::HostUnavailable(
                        crate::bindings::panics::HostUnavailable::Owned {
                            resource: "stdin".to_string(),
                            message: "baml.io.input is not available without a host stdin provider"
                                .to_string(),
                        },
                    ),
                ));
            };
            if let Some(p) = prompt {
                Self::write_out(Stream::Stdout, p.as_bytes());
            }
            match op.next_message().await {
                Some(msg) if msg.status == Status::End => super::decode_line(msg.data),
                Some(msg) => Err(format!("Failed to read line from stdin: {}", msg.text())),
                None => Err("Failed to read line from stdin: host closed operation".to_owned()),
            }
            .map_err(|message| crate::bindings::errors::Io::Owned { message }.into())
        }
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
    fn lines_drop_only_their_terminator() {
        let decode = |bytes: &[u8]| crate::decode_line(bytes.to_vec());
        assert_eq!(decode(b"a\r\n").unwrap(), "a");
        assert_eq!(decode(b"a\r\r\n").unwrap(), "a\r");
        assert_eq!(decode(b"a\r").unwrap(), "a\r");
        assert_eq!(decode(b"").unwrap(), "");
        assert!(decode(b"\xff\n").is_err());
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

    #[test]
    fn print_reaches_the_registered_writer() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::{IoPlatform as _, Platform, Stream};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        #[allow(unsafe_code)]
        unsafe extern "C" fn writer(_: u32, _: *const u8, _: usize) {
            CALLS.fetch_add(1, Ordering::SeqCst);
        }
        bex2_runtime::output::set_output_writer(Some(writer));
        bex2_runtime::output::write_bytes(
            bex2_runtime::output::OutputStream::Stdout,
            b"via runtime\n",
        );
        assert_eq!(CALLS.load(Ordering::SeqCst), 1);
        Platform::write_out(Stream::Stdout, b"via print\n");
        assert_eq!(CALLS.load(Ordering::SeqCst), 2, "print bypassed the writer");
    }
}
