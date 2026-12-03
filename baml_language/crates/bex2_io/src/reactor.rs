//! Lazy single-threaded Tokio I/O reactor (`"bex2-io-reactor"`) and shared
//! `reqwest::Client` (rustls).
//!
//! Pure-compute, `spawn`/`await`, and `sleep`-only programs never link
//! `libbex2_io.a`; even when `libbex2_io.a` IS linked, the background reactor
//! thread is started lazily on the very first I/O operation.

use std::{
    sync::{OnceLock, mpsc},
    thread,
};

static REACTOR_HANDLE: OnceLock<tokio::runtime::Handle> = OnceLock::new();
static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// Returns `true` if the lazy Tokio reactor thread has been started.
#[inline]
pub fn is_reactor_started() -> bool {
    REACTOR_HANDLE.get().is_some()
}

/// Returns a handle to the process-wide lazy 1-thread Tokio I/O reactor,
/// spawning the daemon `"bex2-io-reactor"` OS thread on first call.
///
/// The background thread runs a `current_thread` runtime with `enable_all()`
/// blocked on `std::future::pending::<()>()` so epoll/kqueue/IOCP, timers,
/// and HTTP/2 connection drivers run without consuming worker threads.
pub fn reactor_handle() -> &'static tokio::runtime::Handle {
    REACTOR_HANDLE.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<tokio::runtime::Handle>(1);
        thread::Builder::new()
            .name("bex2-io-reactor".to_string())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("bex2_io: failed to build single-thread Tokio reactor");
                let handle = runtime.handle().clone();
                let _ = tx.send(handle);
                runtime.block_on(std::future::pending::<()>());
            })
            .expect("bex2_io: failed to spawn bex2-io-reactor thread");
        rx.recv()
            .expect("bex2_io: reactor thread exited before publishing Handle")
    })
}

/// Returns the shared lazy `reqwest::Client` configured with `rustls` (`aws_lc_rs`).
pub fn http_client() -> &'static reqwest::Client {
    HTTP_CLIENT.get_or_init(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let _enter = reactor_handle().enter();
        reqwest::Client::builder()
            .build()
            .expect("bex2_io: failed to initialize reqwest::Client")
    })
}
