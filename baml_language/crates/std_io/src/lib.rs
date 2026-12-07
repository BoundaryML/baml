//! Native BEP-092 implementation for `baml.io`.

#![allow(non_snake_case, non_camel_case_types, clippy::unused_async_trait_impl)]

use std::io::Write as _;

pub mod bindings;
#[cfg(not(test))]
mod glue;

pub struct Natives;

impl crate::bindings::io::Rust for Natives {
    async fn input(
        prompt: Option<String>,
    ) -> Result<String, crate::bindings::OwnedThrow<crate::bindings::errors::Io::Owned>> {
        bex2_blocking::spawn_blocking(move || {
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
    extern crate bex2_runtime;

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
                Poll::Ready(val) => {
                    assert_eq!(val, 42);
                    break;
                }
                Poll::Pending => std::thread::park(),
            }
        }
    }
}
