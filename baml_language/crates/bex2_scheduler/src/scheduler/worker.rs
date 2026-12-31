//! What the scheduler keeps for each worker, and for the thread it runs on.

use std::{
    cell::{Cell, RefCell},
    ptr,
};

use bex2_abi::OSWorker;

use super::{
    BexScheduler,
    backend::{BexTaskStack, LOCAL_STACK_CACHE_CAP},
};
use crate::task::{BexTask, LOCAL_TASK_CACHE_CAP};

#[inline]
pub fn current_scheduler() -> Option<*const BexScheduler> {
    CURRENT_WORKER_SLOT.with(|c| c.get().map(|(sched, _)| sched))
}

thread_local! {
    /// Active `(scheduler_ptr, optional_worker_slot)` for the current OS thread while inside
    /// `worker_loop` (`Some(slot)`) or `run_pinned_task_step` (`None`).
    ///
    /// `current_scheduler()` sees both pool workers and pinned `OsThread`s, while
    /// `current_worker_slot()` returns `Some(slot)` only on pool `OSWorker`s.
    pub(super) static CURRENT_WORKER_SLOT: Cell<Option<(*const BexScheduler, Option<usize>)>> = const { Cell::new(None) };
    /// Active `OSWorker` registered on the current OS thread by `run_pinned_task_step`.
    /// Used by `os_thread::drain_pending()` to avoid registering a nested `OSWorker` while
    /// an outer `OSWorker` on this same OS thread is in `SAFEPOINT_RUNNING` (STW self-deadlock).
    pub(super) static ACTIVE_PINNED_WORKER: Cell<*const OSWorker> = const { Cell::new(ptr::null()) };
    /// Active `OSWorker` owned by the current OS thread (pool worker, pinned worker,
    /// or stackless driver). Used by [`with_worker_in_native_if_running`] so blocking
    /// coordinator operations on a `RUNNING` worker cannot deadlock STW GC.
    static ACTIVE_OS_WORKER: Cell<*const OSWorker> = const { Cell::new(ptr::null()) };
}

/// Runs `f` while temporarily transitioning the current thread's active
/// [`OSWorker`] into `IN_NATIVE` if it belongs to `safepoint` and is currently
/// `RUNNING`. On non-worker threads (or workers already in `IN_NATIVE`/`IDLE`),
/// runs `f` directly.
pub fn with_worker_in_native_if_running<R>(
    safepoint: &bex2_heap::SafepointCoordinator,
    f: impl FnOnce() -> R,
) -> R {
    let ptr = ACTIVE_OS_WORKER.with(Cell::get);
    if ptr.is_null() {
        return f();
    }
    // SAFETY: `WorkerSlotGuard` / `ActiveOsWorkerGuard` keeps `ptr` live on this OS thread.
    unsafe { safepoint.with_running_mutator_in_native(&*ptr, f) }
}

/// Runs `f` with `worker` registered as the current OS thread's active
/// [`OSWorker`] so [`with_worker_in_native_if_running`] transitions it into
/// `IN_NATIVE` before blocking coordinator operations (such as
/// `register_roots`, `RootsRegistration::drop`, or `set_task_failed_hook`).
pub fn with_active_os_worker<R>(worker: &OSWorker, f: impl FnOnce() -> R) -> R {
    let _guard = ActiveOsWorkerGuard::enter(ptr::from_ref(worker));
    f()
}

pub(super) struct ActiveOsWorkerGuard {
    pub(super) prev: *const OSWorker,
}

impl ActiveOsWorkerGuard {
    pub(super) fn enter(worker: *const OSWorker) -> Self {
        let prev = ACTIVE_OS_WORKER.with(|c| c.replace(worker));
        Self { prev }
    }
}

impl Drop for ActiveOsWorkerGuard {
    fn drop(&mut self) {
        ACTIVE_OS_WORKER.with(|c| c.set(self.prev));
    }
}

/// Returns `true` if the calling OS thread currently has a `run_pinned_task_step`
/// `OSWorker` registered in a non-native safepoint state (e.g. `SAFEPOINT_RUNNING`),
/// in which case registering a second `OSWorker` on the same stack could self-deadlock STW GC.
#[cfg(not(stackless))]
#[inline]
pub(crate) fn current_thread_has_running_pinned_mutator() -> bool {
    ACTIVE_PINNED_WORKER.with(|c| {
        let ptr = c.get();
        if ptr.is_null() {
            return false;
        }
        // SAFETY: `ActivePinnedWorkerGuard` keeps `ptr` live for the entire scope it is installed.
        !unsafe { (*ptr).is_in_native_or_idle() }
    })
}

pub(super) struct WorkerSlotGuard {
    pub(super) prev: Option<(*const BexScheduler, Option<usize>)>,
}

impl WorkerSlotGuard {
    pub(super) fn enter(sched: *const BexScheduler, slot: usize) -> Self {
        let prev = CURRENT_WORKER_SLOT.with(|c| c.replace(Some((sched, Some(slot)))));
        Self { prev }
    }

    #[cfg(not(stackless))]
    pub(super) fn enter_pinned(sched: *const BexScheduler) -> Self {
        let prev = CURRENT_WORKER_SLOT.with(|c| c.replace(Some((sched, None))));
        Self { prev }
    }
}

impl Drop for WorkerSlotGuard {
    fn drop(&mut self) {
        CURRENT_WORKER_SLOT.with(|c| c.set(self.prev));
    }
}

pub(super) struct WorkerLocalCaches {
    pub(super) local_free_tasks: Vec<*mut BexTask>,
    pub(super) local_free_stacks: Vec<BexTaskStack>,
    #[allow(dead_code)]
    pub(super) extra: super::backend::LocalCacheExtra,
}

impl WorkerLocalCaches {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            local_free_tasks: Vec::with_capacity(LOCAL_TASK_CACHE_CAP),
            local_free_stacks: Vec::with_capacity(LOCAL_STACK_CACHE_CAP),
            extra: super::backend::LocalCacheExtra::new(slot),
        }
    }
}

/// Per-`OSWorker` scheduling slot (backend queue/preemption state, preemption
/// handshake, and owner-exclusive local freelists).
#[repr(C, align(128))]
pub(super) struct WorkerSlot {
    pub(super) extra: super::backend::WorkerSlotExtra,
    /// Owner-only local caches (accessed strictly when `CURRENT_WORKER_SLOT == Some((sched, slot))`).
    pub(super) local: RefCell<WorkerLocalCaches>,
}

// SAFETY: `local` is accessed strictly by the single OS thread bound to this `slot`
// (and drained only in `Scheduler::drop` after all worker threads have joined).
unsafe impl Send for WorkerSlot {}
// SAFETY: Shared fields are atomic or mutex-protected; `local` is slot-owner exclusive,
// and so is `extra` in the stackless model, which has one worker.
unsafe impl Sync for WorkerSlot {}

impl WorkerSlot {
    pub(super) fn new(slot: usize) -> Self {
        Self {
            extra: super::backend::WorkerSlotExtra::new(),
            local: RefCell::new(WorkerLocalCaches::new(slot)),
        }
    }
}
