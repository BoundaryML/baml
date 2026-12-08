//! Legacy transition shim delegating to [`bex2_tokio_compat::TokioBridge`] so
//! existing `std_*` crates stay green until Stage B2 migrates them to native
//! `bex2_netpoll` + `bex2_blocking` + `bex2_async_io`.

use std::future::Future;

pub use bex2_tokio_compat::{TokioBridge, TokioTask, runtime_handle};

/// Spawns an async future onto the shared [`TokioBridge`] runtime, returning a
/// drop-cancellable [`TokioTask`].
#[inline]
pub fn spawn<F>(fut: F) -> TokioTask<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    TokioBridge::tokio_spawn(fut)
}

/// Spawns a blocking closure onto the shared [`TokioBridge`] blocking pool,
/// returning a drop-cancellable [`TokioTask`].
#[inline]
pub fn spawn_blocking<F, T>(f: F) -> TokioTask<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    TokioBridge::tokio_spawn_blocking(f)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn legacy_bex2_io_core_delegates_to_tokio_bridge() {
        let rt = runtime_handle();
        let async_val = rt.block_on(spawn(async {
            tokio::time::sleep(Duration::from_millis(2)).await;
            40_i64 + 2
        }));
        assert_eq!(async_val, 42);

        let blocking_val = rt.block_on(spawn_blocking(|| "hello".to_owned()));
        assert_eq!(blocking_val, "hello");
    }
}
