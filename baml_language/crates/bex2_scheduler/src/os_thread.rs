//! Dedicated OS threads (`baml.sys.OsThread`) and the process-wide OS Thread 0.
//!
//! Shared across:
//! - `bex2_runtime` (`baml_rt_main` Thread-0 inversion & C-ABI exports for `baml_native_rt`),
//! - `bex2_scheduler` (`baml.sys.OsThread` and `spawn with thread { ... }` task routing), and
//! - `baml_native_rt` (Rust `OsThread`, `Pinned<T>`, and `enter_loop_async` across all packages).
//!
//! Keeping the single process-wide `MAIN_THREAD` static here (exposed via C-ABI symbols
//! from `bex2_runtime`) guarantees that independent user packages compiled into separate
//! crates or staticlibs always target the exact same OS Thread 0 instance.
//!
//! Stackful builds give each thread a FIFO mailbox (`mailbox`). Stackless builds have one
//! thread, so a handle there is only an identity (`identity`).

use std::sync::{Arc, OnceLock};

#[cfg(stackless)]
mod identity;
#[cfg(not(stackless))]
mod mailbox;
#[cfg(not(stackless))]
mod os_queue;

#[cfg(stackless)]
pub use identity::*;
#[cfg(not(stackless))]
pub use mailbox::*;

/// Single process-wide OS Thread 0 handle. Stackful builds initialize it ONLY from standalone
/// process entrypoints (`baml_rt_main`). Embedded/bridge hosts leave it uninitialized so
/// `OsThread::main()` returns `Unavailable`.
static MAIN_THREAD: OnceLock<Arc<OsThreadHandle>> = OnceLock::new();

/// Spawns a new dedicated OS thread with an optional name and stack size (in bytes).
/// On stackless targets, returns the handle of the single thread.
pub fn spawn_os_thread(
    name: Option<&str>,
    stack_size: Option<usize>,
) -> std::io::Result<Arc<OsThreadHandle>> {
    if name.is_some_and(|n| n.contains('\0')) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "thread name may not contain interior NUL bytes",
        ));
    }
    spawn(name, stack_size)
}
