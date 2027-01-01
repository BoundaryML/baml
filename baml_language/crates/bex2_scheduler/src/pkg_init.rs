//! Static program initialization, and how an init function becomes a task.
//!
//! Static `$init` runs in a root task once the runtime, its workers and the
//! [`Scheduler`](crate::scheduler::Scheduler) are up, so it can spawn, await and sleep.
//! [`PackageInitTable`] makes it run once per [`bex2_abi::Runtime`]. A failure is kept
//! and thrown again to every later caller.
//!
//! Packages loaded at runtime do not use the table: see
//! [`BexScheduler::spawn_package_init`](crate::BexScheduler::spawn_package_init).

use std::{ffi::c_void, thread::ThreadId};

use bex2_abi::{OSWorker, ProgramInitFn, RtPanic, TrampolineFn};
use bex2_heap::RootVisitor;
use bex2_heap_types::Value;

use crate::{sync_primitives::Mutex, task::BexTask};

#[derive(Debug, Clone, Copy)]
pub enum PackageInitState {
    Uninit,
    /// Running, on behalf of a caller on this thread.
    Initializing {
        owner_thread: ThreadId,
    },
    Done,
    /// It threw this. Both values are GC roots.
    Failed {
        error: Value,
        context: Value,
    },
}

/// The state of static `$init` for one [`bex2_abi::Runtime`].
pub struct PackageInitTable {
    /// Never locked across a heap allocation, a safepoint or a task suspension.
    state: Mutex<PackageInitState>,
}

// SAFETY: the collector updates the values in `state`, whatever thread stored them.
unsafe impl Send for PackageInitTable {}
// SAFETY: as above, and the mutex synchronizes access.
unsafe impl Sync for PackageInitTable {}

impl PackageInitTable {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(PackageInitState::Uninit),
        }
    }

    /// Whether static init has ended without an exception.
    pub fn is_static_init_done(&self) -> bool {
        matches!(*self.state.lock(), PackageInitState::Done)
    }

    /// Visits the values of a failed init.
    ///
    /// # Safety
    /// Must only be called while the world is stopped.
    pub unsafe fn visit_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        if let PackageInitState::Failed { error, context } = &mut *self.state.lock() {
            // SAFETY: Forwarded from the caller.
            unsafe {
                visitor.visit_value(error, false);
                visitor.visit_value(context, false);
            }
        }
    }

    /// Returns `true` if the caller must run static init, and then call
    /// [`Self::complete`]. Otherwise it has ended, or cannot be waited for. An
    /// exception is then on `worker`, unless it succeeded.
    pub(crate) fn claim(&self, worker: &mut OSWorker) -> bool {
        let this_thread = std::thread::current().id();
        loop {
            let seen = {
                let mut state = self.state.lock();
                let seen = *state;
                if matches!(seen, PackageInitState::Uninit) {
                    *state = PackageInitState::Initializing {
                        owner_thread: this_thread,
                    };
                }
                seen
            };
            match seen {
                PackageInitState::Uninit => return true,
                PackageInitState::Done => return false,
                PackageInitState::Failed { error, context } => {
                    worker.rethrow_exception(error, context);
                    return false;
                }
                // The host is never blocked.
                PackageInitState::Initializing { .. } if cfg!(stackless) => {
                    worker.throw_panic(RtPanic::UserPanic(
                        "program initialization is still running",
                    ));
                    return false;
                }
                PackageInitState::Initializing { owner_thread } if owner_thread == this_thread => {
                    worker.throw_panic(RtPanic::UserPanic("cyclic static program initialization"));
                    return false;
                }
                PackageInitState::Initializing { .. } => {
                    worker.poll_safepoint();
                    std::thread::yield_now();
                }
            }
        }
    }

    /// Ends the init that [`Self::claim`] started.
    pub(crate) fn complete(&self, result: Result<(), (Value, Value)>) {
        *self.state.lock() = match result {
            Ok(()) => PackageInitState::Done,
            Err((error, context)) => PackageInitState::Failed { error, context },
        };
    }
}

impl Default for PackageInitTable {
    fn default() -> Self {
        Self::new()
    }
}

/// The init function of a program or package.
#[derive(Debug, Clone, Copy)]
pub enum InitEntry {
    Function(ProgramInitFn),
    /// One that is called like any other entry point, as in a wasm module.
    Trampoline(TrampolineFn),
}

impl InitEntry {
    /// Makes `task`, which has not started, run it.
    pub(crate) fn install(self, task: &mut BexTask) {
        match self {
            Self::Function(init) => {
                task.boot_fn = program_init_trampoline as *const () as usize;
                task.boot_args_ptr = init as usize;
            }
            Self::Trampoline(init) => task.boot_fn = init as usize,
        }
    }
}

/// Calls the `ProgramInitFn` that is passed in place of the arguments, with no Rust
/// frame on the task's stack.
#[cfg(all(not(stackless), target_arch = "aarch64"))]
#[unsafe(naked)]
unsafe extern "C" fn program_init_trampoline(
    _worker: *mut c_void,
    _init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    core::arch::naked_asm!("br x1");
}

/// Calls the `ProgramInitFn` that is passed in place of the arguments, with no Rust
/// frame on the task's stack.
#[cfg(all(not(stackless), target_arch = "x86_64", not(windows)))]
#[unsafe(naked)]
unsafe extern "C" fn program_init_trampoline(
    _worker: *mut c_void,
    _init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    core::arch::naked_asm!("jmp rsi");
}

/// Calls the `ProgramInitFn` that is passed in place of the arguments. Does nothing
/// after it returns, so it does not matter whether init suspended.
#[cfg(any(
    stackless,
    not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))
))]
unsafe extern "C" fn program_init_trampoline(
    worker: *mut c_void,
    init_fn_as_args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: `InitEntry::install` passes a `ProgramInitFn` here.
    let init: ProgramInitFn = unsafe { std::mem::transmute(init_fn_as_args) };
    // SAFETY: `worker` is the running worker.
    unsafe { init(worker) };
}

#[cfg(not(stackless))]
#[path = "pkg_init_stackful.rs"]
mod stackful;

#[cfg(not(stackless))]
pub use stackful::*;
