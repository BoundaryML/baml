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

/// The worker of this thread, if any.
#[derive(Clone, Copy)]
struct CurrentWorker {
    /// Null for a worker of an embedder, outside any scheduler.
    scheduler: *const BexScheduler,
    /// `None` while the thread runs a task pinned to it.
    slot: Option<usize>,
    worker: *mut OSWorker,
}

thread_local! {
    static CURRENT: Cell<CurrentWorker> = const {
        Cell::new(CurrentWorker {
            scheduler: ptr::null(),
            slot: None,
            worker: ptr::null_mut(),
        })
    };
}

/// Sets the worker of this thread, and puts the previous one back when dropped. The
/// scheduler and the worker must outlive it.
pub(super) struct CurrentWorkerGuard(CurrentWorker);

impl CurrentWorkerGuard {
    pub(super) fn enter(
        scheduler: *const BexScheduler,
        slot: Option<usize>,
        worker: *mut OSWorker,
    ) -> Self {
        Self(CURRENT.replace(CurrentWorker {
            scheduler,
            slot,
            worker,
        }))
    }
}

impl Drop for CurrentWorkerGuard {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// The scheduler that this thread works for, in a slot or for a pinned task.
#[inline]
pub fn current_scheduler() -> Option<*const BexScheduler> {
    let scheduler = CURRENT.get().scheduler;
    (!scheduler.is_null()).then_some(scheduler)
}

/// The worker of this thread, or null. Calls that suspend a task in a stackless build
/// take no worker parameter, so they find it here.
#[cfg(stackless)]
#[inline]
pub fn active_worker() -> *mut OSWorker {
    CURRENT.get().worker
}

impl BexScheduler {
    /// The slot that this thread works in, unless that is for another scheduler or it
    /// runs a pinned task.
    #[inline]
    pub fn current_worker_slot(&self) -> Option<usize> {
        let current = CURRENT.get();
        current.slot.filter(|_| ptr::eq(current.scheduler, self))
    }
}

/// Runs `f` while temporarily transitioning the current thread's active
/// [`OSWorker`] into `IN_NATIVE` if it belongs to `safepoint` and is currently
/// `RUNNING`. On non-worker threads (or workers already in `IN_NATIVE`/`IDLE`),
/// runs `f` directly.
pub fn with_worker_in_native_if_running<R>(
    safepoint: &bex2_heap::SafepointCoordinator,
    f: impl FnOnce() -> R,
) -> R {
    let worker = CURRENT.get().worker;
    if worker.is_null() {
        return f();
    }
    // SAFETY: the worker is live while it is current.
    unsafe { safepoint.with_running_mutator_in_native(&*worker, f) }
}

/// Runs `f` with `worker` registered as the current OS thread's active
/// [`OSWorker`] so [`with_worker_in_native_if_running`] transitions it into
/// `IN_NATIVE` before blocking coordinator operations (such as
/// `register_roots`, `RootsRegistration::drop`, or `set_task_failed_hook`).
///
/// # Safety
/// `worker` must be live until `f` returns, and belong to this thread.
pub unsafe fn with_active_os_worker<R>(worker: *mut OSWorker, f: impl FnOnce() -> R) -> R {
    let current = CURRENT.get();
    let _guard = CurrentWorkerGuard::enter(current.scheduler, current.slot, worker);
    f()
}

/// Returns `true` if the calling OS thread currently has a `run_pinned_task_step`
/// `OSWorker` registered in a non-native safepoint state (e.g. `SAFEPOINT_RUNNING`),
/// in which case registering a second `OSWorker` on the same stack could self-deadlock STW GC.
#[cfg(not(stackless))]
#[inline]
pub(crate) fn current_thread_has_running_pinned_mutator() -> bool {
    let current = CURRENT.get();
    // SAFETY: the worker is live while it is current.
    !current.scheduler.is_null()
        && current.slot.is_none()
        && !unsafe { (*current.worker).is_in_native_or_idle() }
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
    /// Owner-only local caches (accessed only by the thread that works in this slot).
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
