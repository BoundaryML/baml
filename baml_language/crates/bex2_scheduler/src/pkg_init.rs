//! Once-guard for static program initialization ([`PackageInitTable`]), owned
//! per-[`bex2_abi::Runtime`] on [`Scheduler`](crate::scheduler::Scheduler).
//!
//! - `baml_program_init` runs inside a real [`BexTask`] after [`bex2_abi::Runtime`] +
//!   [`OSWorker`] pool + [`Scheduler`](crate::scheduler::Scheduler) are up, so static `$init` can freely `spawn`,
//!   `await`, `sleep`, suspend on async I/O, and migrate across [`OSWorker`]s.
//! - Guarded per-[`bex2_abi::Runtime`] via `static_init_done: AtomicBool`
//!   (NEVER a `.bss` process-global static). Once static init succeeds,
//!   later calls return immediately with **zero locks**.
//! - A caller outside any [`BexTask`] that races while static init is in flight
//!   polls safepoints until it finishes. If static init throws an exception, the
//!   failure is recorded in `Failed { error, context }` (GC-rooted!) and propagated
//!   to all waiters and subsequent callers.
//! - Zero-alloc-under-lock STW invariant: the internal mutex is NEVER held
//!   across heap allocation, GC safepoints, or task suspension.
//!
//! Packages loaded at runtime do not use this table: their `$init` is spawned as
//! its own task by the scheduler's package-init entry points.

use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::ThreadId,
};

use bex2_abi::OSWorker;
use bex2_heap::RootVisitor;
use bex2_heap_types::Value;

use crate::task::{BexTask, BexTaskSlab};

#[derive(Debug, Clone, Copy)]
pub enum PackageInitState {
    Uninit,
    /// Claimed by a caller that is running `baml_program_init`.
    Initializing {
        /// OS thread that claimed initialization, so targets that run it inline can
        /// report re-entry as a cycle.
        owner_thread: ThreadId,
    },
    Done,
    /// Initialization threw an exception; error and context stay GC-rooted for
    /// propagation to all subsequent callers.
    Failed {
        error: Value,
        context: Value,
    },
}

unsafe impl Send for PackageInitState {}
unsafe impl Sync for PackageInitState {}

/// Per-[`bex2_abi::Runtime`] static `$init` coordinator owned by [`Scheduler`](crate::scheduler::Scheduler).
///
/// Completely separate from `Runtime.globals_ptr` so Cheney GC never scans
/// completed guards and only visits `Failed.{error, context}` [`Value`]s.
pub struct PackageInitTable {
    /// Fast-path lock-free flag set (`Release`) ONLY once static `baml_program_init`
    /// completes without throwing an exception.
    static_init_done: AtomicBool,
    /// Cold-path state protected by a short-lived mutex that is NEVER held across
    /// heap allocation, Stop-The-World GC safepoints, or task suspension.
    state: Mutex<PackageInitState>,
}

unsafe impl Send for PackageInitTable {}
unsafe impl Sync for PackageInitTable {}

impl PackageInitTable {
    pub fn new() -> Self {
        Self {
            static_init_done: AtomicBool::new(false),
            state: Mutex::new(PackageInitState::Uninit),
        }
    }

    #[inline]
    pub fn is_static_init_done(&self) -> bool {
        self.static_init_done.load(Ordering::Acquire)
    }

    /// Visits the `Failed.{error, context}` [`Value`]s during Stop-The-World Cheney GC
    /// (both pass-1 pointer forwarding and pass-2 `StringSliceObject` flattening).
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all [`OSWorker`]s are stopped.
    pub unsafe fn visit_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        // Safe to lock during STW: no OSWorker holds `self.state` across heap
        // allocation, safepoints, or task suspension.
        let mut guard = self.state.lock().unwrap();
        unsafe { visit_init_state(&mut guard, visitor) };
    }

    /// Returns `true` iff this OS thread claimed static init and has not finished it.
    #[cfg(not(any(
        stackless,
        target_arch = "aarch64",
        all(target_arch = "x86_64", not(windows))
    )))]
    pub(crate) fn is_initializing_on_this_thread(&self) -> bool {
        matches!(
            *self.state.lock().unwrap(),
            PackageInitState::Initializing { owner_thread }
                if owner_thread == std::thread::current().id()
        )
    }

    /// Claims static initialization on behalf of a fresh root [`BexTask`]
    /// so [`Scheduler::run_program_init_once`] can execute `baml_program_init` on
    /// a completely clean `BexTaskStack` with zero Rust frames.
    ///
    /// Returns `Some(root_task)` iff this call transitioned `Uninit -> Initializing`.
    /// Returns `None` if static init is already `Done` or `Failed` (setting any
    /// failure exception on `worker`), or after waiting for another owner to finish.
    #[cfg_attr(not(target_arch = "aarch64"), allow(dead_code))]
    pub(crate) unsafe fn claim_static_init_for_root(
        &self,
        worker: &mut OSWorker,
        tasks: &BexTaskSlab,
    ) -> Option<*mut BexTask> {
        enum ClaimAction {
            Done,
            NeedAlloc,
            Claimed(*mut BexTask),
            Wait,
            Failed(Value, Value),
        }

        let mut prealloc_task: Option<*mut BexTask> = None;

        loop {
            let action = {
                let mut guard = self.state.lock().unwrap();
                match *guard {
                    PackageInitState::Done => ClaimAction::Done,
                    PackageInitState::Uninit => {
                        if let Some(root_task) = prealloc_task.take() {
                            *guard = PackageInitState::Initializing {
                                owner_thread: std::thread::current().id(),
                            };
                            ClaimAction::Claimed(root_task)
                        } else {
                            ClaimAction::NeedAlloc
                        }
                    }
                    PackageInitState::Initializing { .. } => ClaimAction::Wait,
                    PackageInitState::Failed { error, context } => {
                        ClaimAction::Failed(error, context)
                    }
                }
            };

            match action {
                ClaimAction::Done => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    return None;
                }
                ClaimAction::NeedAlloc => {
                    prealloc_task = Some(tasks.allocate());
                }
                ClaimAction::Claimed(root_task) => return Some(root_task),
                ClaimAction::Wait => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    unsafe { self.wait_static_outside_task(std::ptr::from_mut(worker)) };
                    return None;
                }
                ClaimAction::Failed(error, context) => {
                    if let Some(unused_task) = prealloc_task.take() {
                        unsafe { tasks.free(unused_task) };
                    }
                    worker.rethrow_exception(error, context);
                    return None;
                }
            }
        }
    }

    /// transitioning `Initializing -> Done | Failed`.
    pub(crate) unsafe fn complete_static_init_for_root(
        &self,
        has_exc: bool,
        error: Value,
        context: Value,
    ) {
        let mut guard = self.state.lock().unwrap();
        if has_exc {
            *guard = PackageInitState::Failed { error, context };
        } else {
            *guard = PackageInitState::Done;
            self.static_init_done.store(true, Ordering::Release);
        }
    }
}

impl Default for PackageInitTable {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
unsafe fn visit_init_state(state: &mut PackageInitState, visitor: &mut dyn RootVisitor) {
    match state {
        PackageInitState::Uninit
        | PackageInitState::Initializing { .. }
        | PackageInitState::Done => {}
        PackageInitState::Failed { error, context } => unsafe {
            visitor.visit_value(error, false);
            visitor.visit_value(context, false);
        },
    }
}

#[cfg(not(stackless))]
#[path = "pkg_init_stackful.rs"]
mod stackful;

#[cfg(not(stackless))]
pub use stackful::*;

#[cfg(stackless)]
mod stackful {
    use bex2_abi::{OSWorker, RtPanic};

    use super::PackageInitTable;

    impl PackageInitTable {
        /// The stackless model never blocks the host: a caller outside any task
        /// that finds static init still running gets an error instead.
        #[allow(clippy::unused_self)]
        pub(super) unsafe fn wait_static_outside_task(&self, worker: *mut OSWorker) {
            let worker_ref = unsafe { &mut *worker };
            worker_ref.throw_panic(RtPanic::UserPanic(
                "program initialization is still running",
            ));
        }
    }
}
