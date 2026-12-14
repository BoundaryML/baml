//! Opt-in Tokio compatibility bridge ([`TokioBridge`]) for user BAML `rust function`s
//! that depend on third-party Tokio-coupled Rust crates (e.g., `sqlx`, `tonic`, `aws-sdk`).
//!
//! Never linked by `bex2_scheduler`, `bex2_runtime`, pure-compute binaries, or
//! first-party `std_*` crates once migrated off `bex2_io_core`. Lazily initializes a
//! slim multi-threaded Tokio runtime (`"bex2-tokio-compat"`) only on first call to
//! [`TokioBridge::runtime_handle`], [`tokio_spawn`], or [`tokio_spawn_blocking`].

use std::{
    future::Future,
    pin::Pin,
    sync::OnceLock,
    task::{Context, Poll},
};

use tokio::{runtime::Handle, task::JoinHandle};

static TOKIO_BRIDGE_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

/// Opt-in Tokio compatibility bridge exposing lazy runtime access and drop-cancellable
/// task spawning ([`TokioBridge::tokio_spawn`] / [`TokioBridge::tokio_spawn_blocking`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioBridge;

impl TokioBridge {
    /// Returns a handle to the lazily-initialized slim Tokio runtime
    /// (`enable_io()` + `enable_time()`, threads named `"bex2-tokio-compat"`).
    pub fn runtime_handle() -> &'static Handle {
        TOKIO_BRIDGE_RUNTIME
            .get_or_init(|| {
                let workers = std::thread::available_parallelism()
                    .map(std::num::NonZeroUsize::get)
                    .unwrap_or(2)
                    .clamp(1, 4);
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(workers)
                    .enable_io()
                    .enable_time()
                    .thread_name("bex2-tokio-compat")
                    .build()
                    .expect("failed to build lazy bex2_tokio_compat Tokio runtime")
            })
            .handle()
    }

    /// Spawns a Tokio-coupled async future onto the lazy [`TokioBridge`] runtime,
    /// returning a drop-cancellable [`TokioTask<F::Output>`].
    pub fn tokio_spawn<F>(fut: F) -> TokioTask<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        TokioTask(Self::runtime_handle().spawn(fut))
    }

    /// Spawns a blocking closure onto the lazy [`TokioBridge`] blocking pool,
    /// returning a drop-cancellable [`TokioTask<T>`].
    pub fn tokio_spawn_blocking<F, T>(f: F) -> TokioTask<T>
    where
        F: FnOnce() -> T + Send + 'static,
        T: Send + 'static,
    {
        TokioTask(Self::runtime_handle().spawn_blocking(f))
    }
}

/// A [`Future`] wrapping a spawned Tokio [`JoinHandle`] that aborts the underlying
/// Tokio task when dropped (propagating BAML task cancellation into in-flight Tokio work).
pub struct TokioTask<T>(JoinHandle<T>);

impl<T> TokioTask<T> {
    /// Explicitly requests abort of the underlying Tokio task.
    #[inline]
    pub fn abort(&self) {
        self.0.abort();
    }
}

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
                panic!("bex2_tokio_compat TokioTask was cancelled: {join_err}");
            }
        }
    }
}

impl<T> Drop for TokioTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Returns a handle to the lazily-initialized [`TokioBridge`] runtime.
#[inline]
pub fn runtime_handle() -> &'static Handle {
    TokioBridge::runtime_handle()
}

/// Spawns an async future onto the lazy [`TokioBridge`] runtime, returning a
/// drop-cancellable [`TokioTask`].
#[inline]
pub fn tokio_spawn<F>(fut: F) -> TokioTask<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TokioBridge::tokio_spawn(fut)
}

/// Spawns a blocking closure onto the lazy [`TokioBridge`] runtime, returning a
/// drop-cancellable [`TokioTask`].
#[inline]
pub fn tokio_spawn_blocking<F, T>(f: F) -> TokioTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TokioBridge::tokio_spawn_blocking(f)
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
    fn tokio_bridge_spawn_and_spawn_blocking_resolve_values() {
        let rt = runtime_handle();
        let async_val = rt.block_on(tokio_spawn(async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            40_i64 + 2
        }));
        assert_eq!(async_val, 42);

        let blocking_val = rt.block_on(tokio_spawn_blocking(|| "hello from bridge".to_owned()));
        assert_eq!(blocking_val, "hello from bridge");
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

        let task = TokioBridge::tokio_spawn(async move {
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
                "dropping TokioTask did not abort in-flight work"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// `NB-75`: Verifies panicking `tokio_spawn` and `tokio_spawn_blocking` tasks propagate
    /// cleanly as catchable unwinds, `TokioTask::drop` never panics (even on panicked/aborted
    /// tasks), and the `TokioBridge` runtime remains healthy for subsequent tasks.
    #[test]
    fn nb75_panicking_tokio_task_caught_cleanly_and_drop_never_panics() {
        let rt = runtime_handle();

        // 1. Panicking async task: caught cleanly, and dropping after panic never panics.
        let caught_async = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let task = tokio_spawn(async {
                panic!("intentional tokio_spawn panic");
            });
            rt.block_on(task)
        }));
        assert!(caught_async.is_err(), "panicking tokio_spawn must unwind");

        // 2. Panicking blocking task: caught cleanly.
        let caught_blocking = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let task = tokio_spawn_blocking(|| -> i64 {
                panic!("intentional tokio_spawn_blocking panic");
            });
            rt.block_on(task)
        }));
        assert!(
            caught_blocking.is_err(),
            "panicking tokio_spawn_blocking must unwind"
        );

        // 3. Dropping an unpolled task that already panicked must never panic in `Drop`.
        let done = Arc::new(AtomicBool::new(false));
        let done_bg = Arc::clone(&done);
        let panicked_unpolled = tokio_spawn(async move {
            done_bg.store(true, Ordering::SeqCst);
            panic!("unpolled tokio panic");
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !done.load(Ordering::SeqCst) {
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(5));
        drop(panicked_unpolled);

        // 4. Runtime remains healthy for subsequent work!
        let ok_val = rt.block_on(tokio_spawn(async { 99_i64 }));
        assert_eq!(ok_val, 99);
    }
}
