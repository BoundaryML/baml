//! Minimal shared Tokio reactor handle and cancellable task future for async
//! `std_*` I/O crates (`std_fs`, `std_net`, `std_process`, `std_http`, `std_ws`).
//!
//! Intentionally keeps zero dependencies on `bex2_heap`, `bex2_abi`,
//! `bex2_scheduler`, or `bex2_runtime` so pure-compute programs never pull in
//! Tokio.

use std::{
    future::Future,
    pin::Pin,
    sync::OnceLock,
    task::{Context, Poll},
};

use tokio::{runtime::Handle, task::JoinHandle};

static TOKIO_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Returns a handle to the lazily-initialized shared multi-threaded Tokio
/// reactor (`enable_io()` + `enable_time()`).
pub fn runtime_handle() -> &'static Handle {
    TOKIO_RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_io()
                .enable_time()
                .thread_name("bex2-io")
                .build()
                .expect("failed to build shared bex2_io_core Tokio runtime")
        })
        .handle()
}

/// A [`Future`] wrapping a spawned Tokio [`JoinHandle`] that aborts the
/// underlying Tokio task when dropped (propagating BAML task cancellation into
/// in-flight async I/O).
pub struct TokioTask<T>(JoinHandle<T>);

impl<T> Future for TokioTask<T> {
    type Output = T;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(val)) => Poll::Ready(val),
            Poll::Ready(Err(join_err)) => {
                if join_err.is_panic() {
                    std::panic::resume_unwind(join_err.into_panic());
                }
                panic!("bex2_io_core Tokio task was cancelled: {join_err}");
            }
        }
    }
}

impl<T> Drop for TokioTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Spawns an async future onto the shared Tokio reactor, returning a
/// drop-cancellable [`TokioTask`].
pub fn spawn<F>(fut: F) -> TokioTask<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TokioTask(runtime_handle().spawn(fut))
}

/// Spawns a blocking closure onto the shared Tokio blocking pool, returning a
/// drop-cancellable [`TokioTask`].
pub fn spawn_blocking<F, T>(f: F) -> TokioTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TokioTask(runtime_handle().spawn_blocking(f))
}

#[cfg(test)]
mod tests {
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::Duration,
    };

    use super::*;

    #[test]
    fn spawn_and_spawn_blocking_resolve_values() {
        let rt = runtime_handle();
        let async_val = rt.block_on(spawn(async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            40_i64 + 2
        }));
        assert_eq!(async_val, 42);

        let blocking_val = rt.block_on(spawn_blocking(|| "hello from blocking".to_string()));
        assert_eq!(blocking_val, "hello from blocking");
    }

    #[test]
    fn dropping_tokio_task_aborts_in_flight_work() {
        struct DropFlag(Arc<AtomicBool>);
        impl Drop for DropFlag {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        let started = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicBool::new(false));
        let started_bg = Arc::clone(&started);
        let dropped_bg = Arc::clone(&dropped);

        let task = spawn(async move {
            let _guard = DropFlag(dropped_bg);
            started_bg.store(true, Ordering::SeqCst);
            std::future::pending::<()>().await;
        });

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !started.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "spawned task did not start"
            );
            std::thread::sleep(Duration::from_millis(2));
        }

        drop(task);

        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !dropped.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "dropping TokioTask did not abort in-flight task"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
