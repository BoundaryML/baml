//! The task that runs `baml.Cleanup` hooks, and `baml.sys.collect_garbage`.

use std::{
    ffi::c_void,
    ptr,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use bex2_abi::{OSWorker, lookup_class_cleanup};
use bex2_heap::instance_to_value;
use bex2_heap_types::{Object, ObjectHeaderFlags, Value};

use super::{BexScheduler, hooks::write_diagnostic, wait::WaitEnd};
use crate::task::{ActiveWait, BexTask, BexTaskRef, RunItem, catch_unwind_swallow};

/// Forces at least one complete Major GC cycle after entry, retrying if a peer
/// concurrently won the STW race with a Minor GC.
pub(super) fn force_major_gc(worker: &mut OSWorker) {
    let heap = Arc::clone(worker.heap());
    let before_major = heap.major_collections();
    loop {
        let report = worker.collect_major(0);
        if (report.ran_collection && report.stats.is_major)
            || heap.major_collections() > before_major
        {
            break;
        }
    }
}

pub(super) struct FinalizerEpochWaiter {
    pub(super) target_epoch: u64,
    pub(super) task: *mut BexTask,
    pub(super) expected_gen: u32,
}

// SAFETY: `task` is a non-moving `BexTaskSlab` pointer validated by `expected_gen`.
unsafe impl Send for FinalizerEpochWaiter {}

pub(super) struct FinalizerState {
    /// The task that runs all finalizers, from the first one on.
    pub(super) task: OnceLock<BexTaskRef>,
    /// `true` ONLY while `run_finalizer_queue` is parking/parked on `ActiveWait::FinalizerQueue`,
    /// preventing spurious wakeups while `run_finalizer_queue` is suspended inside a `cleanup()` body.
    pub(super) parked_on_queue: AtomicBool,
    /// Tasks parked in `baml.sys.collect_garbage()` waiting for `completed_epoch >= target_epoch`.
    pub(super) waiters: Mutex<Vec<FinalizerEpochWaiter>>,
    pub(super) drain_target_epoch: AtomicU64,
    pub(super) drain_deadline_ns: AtomicU64,
}

impl FinalizerState {
    pub(super) fn new() -> Self {
        Self {
            task: OnceLock::new(),
            parked_on_queue: AtomicBool::new(false),
            waiters: Mutex::new(Vec::new()),
            drain_target_epoch: AtomicU64::new(0),
            drain_deadline_ns: AtomicU64::new(u64::MAX),
        }
    }
}

/// Lock-free post-STW notification registered on `Runtime.safepoint` to wake `run_finalizer_queue`.
pub(super) fn on_finalizers_enqueued_cb(context: *const c_void) {
    if context.is_null() {
        return;
    }
    // SAFETY: Registered by `BexScheduler::with_worker_count` and cleared in `detach`/`Drop`.
    let scheduler = unsafe { &*context.cast::<BexScheduler>() };
    scheduler.wake_finalizer_task();
}

impl BexScheduler {
    /// Wakes (or lazily spawns) the single persistent `run_finalizer_queue` finalizer task.
    ///
    /// Fast path is lock-free and zero-allocation: ONLY calls `wake_task(run_finalizer_queue, gen)`
    /// when `parked_on_queue.swap(false, SeqCst)` was `true`, preventing spurious wakeups
    /// while `run_finalizer_queue` is suspended inside a `cleanup()` body.
    pub fn wake_finalizer_task(&self) {
        if !self.shutdown.load(Ordering::Acquire) {
            self.ensure_workers_started();
        }
        let mut is_new = false;
        let task = *self.finalizers.task.get_or_init(|| {
            is_new = true;
            let task = self.tasks.allocate();
            // SAFETY: the task is ours until it is queued.
            unsafe {
                (*task).is_finalizer = true;
                (*task).in_finalizer_scope = true;
                BexTaskRef::from_raw(task)
            }
        });
        if is_new {
            self.wake_run_item(RunItem::from_bex_task(task.ptr));
        } else if self
            .finalizers
            .parked_on_queue
            .swap(false, Ordering::SeqCst)
        {
            self.wake_task(task.ptr, task.generation);
        }
    }

    /// Ends the `cleanup()` hook that the finalizer task `t` ran last, if any.
    pub(super) fn finish_cleanup(&self, t: &mut BexTask) {
        debug_assert!(t.is_finalizer);

        if t.active_finalizer_epoch != 0 {
            // `NB-27`: Swallow and log any uncaught exception from a `cleanup()` hook
            // so `run_finalizer_queue` never dies or poisons subsequent finalizers.
            let swallowed_exc = t.has_exception != 0;
            if swallowed_exc {
                t.thrown_value = Value::NULL;
                t.thrown_context = Value::NULL;
                t.has_exception = 0;
            }
            t.handling_ctx = Value::NULL;
            t.transfer_target = Value::NULL;
            t.transfer_ctx = Value::NULL;

            self.release_atomic_keys(t);

            t.boot_receiver = Value::NULL;
            let done_epoch = t.active_finalizer_epoch;
            t.active_finalizer_epoch = 0;
            self.complete_finalizer_epoch(done_epoch);

            if swallowed_exc {
                // Best-effort diagnostic after state cleanup & epoch completion so a
                // panicking writer can never abort finalizer progress or starve GC.
                let _ = catch_unwind_swallow(|| {
                    write_diagnostic(
                        "baml: uncaught exception inside baml.Cleanup hook (swallowed)",
                    );
                });
            }
        }
    }

    pub(super) fn complete_finalizer_epoch(&self, epoch: u64) {
        let completed = self.runtime.heap.finalizer_queue().mark_completed(epoch);
        let ready: Vec<_> = (self.finalizers.waiters.lock().unwrap())
            .extract_if(.., |waiter| waiter.target_epoch <= completed)
            .map(|waiter| (waiter.task, waiter.expected_gen))
            .collect();
        self.wake_tasks(ready);

        let drain_target = self.finalizers.drain_target_epoch.load(Ordering::SeqCst);
        if drain_target != 0 && completed >= drain_target {
            self.wake_all_workers();
        }
    }

    /// Takes the next object to clean up off the finalizer queue. Returns its
    /// `cleanup()` hook, for the finalizer task `t` to run.
    pub(super) fn next_cleanup(&self, t: &mut BexTask) -> Option<usize> {
        let fq = self.runtime.heap.finalizer_queue();
        while let Some(item) = fq.pop() {
            let already_cleaned = unsafe { item.instance.cast::<Object>().as_ref() }
                .flags()
                .contains(ObjectHeaderFlags::CLEANED_UP);
            let cls_ref = unsafe { item.instance.as_ref().class().as_ref() };
            let cleanup_fn = unsafe { lookup_class_cleanup(cls_ref, item.cleanup_method_index) };
            if let Some(cleanup_fn) = cleanup_fn.filter(|_| !already_cleaned) {
                // Root `item.instance` in `t.boot_receiver` so `baml_rt_finalizer_loop_trampoline`
                // reloads the fresh GC-forwarded pointer on resume even across migrations/GCs.
                t.boot_receiver = unsafe { instance_to_value(item.instance) };
                t.active_finalizer_epoch = item.epoch;
                return Some(cleanup_fn as usize);
            }
            self.complete_finalizer_epoch(item.epoch);
        }
        None
    }

    #[inline(never)]
    pub(super) fn start_collect_garbage(
        &self,
        slot: Option<usize>,
        worker: &mut OSWorker,
        task: *mut BexTask,
    ) -> Option<WaitEnd> {
        force_major_gc(worker);
        self.run_in_native(slot, worker, || self.runtime.heap.user_drops.finish());

        // Inside `run_finalizer_queue` or any transitive child spawned by a `cleanup()` hook:
        // return immediately to avoid self-deadlock / transitive child deadlock.
        // SAFETY: slab tasks never move.
        if unsafe { (*task).in_finalizer_scope } {
            return Some(WaitEnd::Raw(0));
        }
        let target_epoch = self.runtime.heap.finalizer_queue().enqueued_epoch();
        if self.runtime.heap.finalizer_queue().completed_epoch() < target_epoch {
            self.wake_finalizer_task();
        }
        // SAFETY: Exclusive ownership of `task`.
        unsafe { (*task).active_wait = ActiveWait::FinalizerEpoch { target_epoch } };
        None
    }

    // The rare waits are out of line, so that the others need only a small stack frame.
    #[inline(never)]
    pub(super) fn poll_finalizer_queue(&self, t: &mut BexTask) -> Option<WaitEnd> {
        // From here on, whoever queues a finalizer wakes the task.
        let parked_on_queue = &self.finalizers.parked_on_queue;
        parked_on_queue.store(true, Ordering::SeqCst);
        let cleanup = self.next_cleanup(t)?;
        parked_on_queue.store(false, Ordering::SeqCst);
        Some(WaitEnd::Raw(cleanup))
    }

    #[inline(never)]
    pub(super) fn poll_finalizer_epoch(
        &self,
        t: &mut BexTask,
        target_epoch: u64,
        interrupted: bool,
    ) -> Option<WaitEnd> {
        let task = ptr::from_mut(t);
        let mut waiters = self.finalizers.waiters.lock().unwrap();
        waiters.retain(|waiter| waiter.task != task);
        if self.runtime.heap.finalizer_queue().completed_epoch() >= target_epoch {
            Some(WaitEnd::Raw(0))
        } else if interrupted {
            Some(WaitEnd::Cancelled)
        } else {
            waiters.push(FinalizerEpochWaiter {
                target_epoch,
                task,
                expected_gen: t.generation(Ordering::Acquire),
            });
            None
        }
    }
}
