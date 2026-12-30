//! Once-guard for static program initialization ([`PackageInitTable`]), owned
//! per-[`bex2_abi::Runtime`] on [`Scheduler`].
//!
//! - `baml_program_init` runs inside a real [`BexTask`] after [`bex2_abi::Runtime`] +
//!   [`OSWorker`] pool + [`Scheduler`] are up, so static `$init` can freely `spawn`,
//!   `await`, `sleep`, suspend on async I/O, and migrate across [`OSWorker`]s.
//! - Guarded per-[`bex2_abi::Runtime`] via `static_init_done: AtomicBool`
//!   (NEVER a `.bss` process-global static). Once static init succeeds,
//!   `baml_rt_program_init_once` returns immediately with **zero locks**.
//! - If a second [`BexTask`] races while static init is in flight, it awaits
//!   the static init [`bex2_heap_types::FutureObject`] without blocking its
//!   [`OSWorker`]. If static init throws an exception, the failure is recorded
//!   in `Failed { error, context }` (GC-rooted!) and propagated to all waiters
//!   and subsequent callers.
//! - Tracks `owner_task` (NOT `worker_id`), so cycle detection remains exact even
//!   when a [`BexTask`] suspends and migrates across [`OSWorker`]s mid-initialization.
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
use bex2_heap_types::{FUTURE_ERROR, FUTURE_READY, Value};

use crate::{
    future::{future_settle, value_as_future},
    scheduler::Scheduler,
    task::{BexTask, BexTaskRef, BexTaskSlab},
};

// ============================================================================
// PackageInitState & Per-Runtime PackageInitTable
// ============================================================================

/// Lifecycle state of static program init.
#[derive(Debug, Clone, Copy)]
pub enum PackageInitState {
    /// Not yet initialized.
    Uninit,
    /// Currently initializing on `owner_task` (or `owner_thread` when outside a `BexTask`).
    Initializing {
        /// Owning [`BexTaskRef`] (`(task_ptr, generation)` — ABA-safe and migration-safe).
        /// [`BexTaskRef::NONE`] only when started on a raw OS thread outside any `BexTask`.
        owner_task: BexTaskRef,
        /// Owning OS thread ID (used for cycle detection ONLY when `owner_task` is null,
        /// preventing `null == null` false cycle classification across concurrent non-task threads).
        owner_thread: ThreadId,
        /// Pending [`bex2_heap_types::FutureObject`] awaited by racing [`BexTask`]s
        /// (GC-rooted while `Initializing`).
        future: Value,
    },
    /// Successfully initialized; zero heap references retained.
    Done,
    /// Initialization threw an exception; error and context stay GC-rooted for
    /// propagation to all subsequent callers.
    Failed {
        /// Thrown error [`Value`] (GC-rooted).
        error: Value,
        /// Thrown exception context [`Value`] (GC-rooted).
        context: Value,
    },
}

unsafe impl Send for PackageInitState {}
unsafe impl Sync for PackageInitState {}

/// Per-[`bex2_abi::Runtime`] static `$init` coordinator owned by [`Scheduler`].
///
/// Completely separate from `Runtime.globals_ptr` so Cheney GC never scans
/// completed guards and only visits active `Initializing.future` and
/// `Failed.{error, context}` [`Value`]s.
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
    /// Creates a [`PackageInitTable`] whose static init has not run.
    pub fn new() -> Self {
        Self {
            static_init_done: AtomicBool::new(false),
            state: Mutex::new(PackageInitState::Uninit),
        }
    }

    /// Lock-free fast-path check: returns `true` iff static
    /// `baml_program_init` has completed successfully on this [`bex2_abi::Runtime`].
    #[inline]
    pub fn is_static_init_done(&self) -> bool {
        self.static_init_done.load(Ordering::Acquire)
    }

    /// Visits every active `Initializing.future` and `Failed.{error, context}`
    /// [`Value`] during Stop-The-World Cheney GC (both pass-1 pointer forwarding
    /// and pass-2 `StringSliceObject` flattening).
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all [`OSWorker`]s are stopped.
    pub unsafe fn visit_gc_roots(&self, visitor: &mut dyn RootVisitor) {
        // Safe to lock during STW: no OSWorker holds `self.state` across heap
        // allocation, safepoints, or task suspension.
        let mut guard = self.state.lock().unwrap();
        unsafe { visit_init_state(&mut guard, visitor) };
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

        let current_thread = std::thread::current().id();
        let mut prealloc_future: Option<Value> = None;
        let mut prealloc_task: Option<*mut BexTask> = None;

        loop {
            let action = {
                let mut guard = self.state.lock().unwrap();
                match *guard {
                    PackageInitState::Done => ClaimAction::Done,
                    PackageInitState::Uninit => {
                        if let (Some(future_val), Some(root_task)) =
                            (prealloc_future.take(), prealloc_task.take())
                        {
                            *guard = PackageInitState::Initializing {
                                owner_task: unsafe { BexTaskRef::from_raw(root_task) },
                                owner_thread: current_thread,
                                future: future_val,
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
                    if prealloc_future.is_none() {
                        prealloc_future = Some(worker.alloc_future_val(0));
                    }
                    if prealloc_task.is_none() {
                        prealloc_task = Some(tasks.allocate());
                    }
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

    /// Finalizes static initialization started via [`Self::claim_static_init_for_root`],
    /// transitioning `Initializing -> Done | Failed` and settling the waiter future.
    pub(crate) unsafe fn complete_static_init_for_root(
        &self,
        scheduler: &Scheduler,
        has_exc: bool,
        error: Value,
        context: Value,
    ) {
        let future_val = {
            let mut guard = self.state.lock().unwrap();
            let prev_future = match *guard {
                PackageInitState::Initializing { future, .. } => future,
                _ => Value::NULL,
            };
            if !has_exc {
                *guard = PackageInitState::Done;
                self.static_init_done.store(true, Ordering::Release);
            } else {
                *guard = PackageInitState::Failed { error, context };
            }
            prev_future
        };

        if let Some(future_ptr) = value_as_future(future_val) {
            if !has_exc {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_READY,
                        Value::NULL,
                        Value::NULL,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            } else {
                unsafe {
                    future_settle(
                        &scheduler.runtime.heap,
                        future_ptr,
                        FUTURE_ERROR,
                        error,
                        context,
                        &scheduler.waiters,
                        |t, g| scheduler.wake_task(t, g),
                    );
                }
            }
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
        PackageInitState::Uninit | PackageInitState::Done => {}
        PackageInitState::Initializing { future, .. } => {
            unsafe { visitor.visit_value(future, false) };
        }
        PackageInitState::Failed { error, context } => unsafe {
            visitor.visit_value(error, false);
            visitor.visit_value(context, false);
        },
    }
}

/// Helper for Rust-written child [`BexTask`] trampolines: executes `f(worker, args, arg_count, out)`
/// returning the live post-migration `*mut OSWorker`, and updates the pinned worker
/// register (`x21` / `r15`) before returning to `baml_rt_task_boot_trampoline`.
pub type RustTaskTrampolineFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> *mut OSWorker;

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
