//! How code that may outlive a scheduler refers to it.

use std::{
    collections::HashMap,
    ffi::c_void,
    ptr,
    sync::{Arc, Mutex, RwLock, Weak, atomic::Ordering},
};

use bex2_abi::Runtime;

use super::BexScheduler;
use crate::{
    c_api::{CAbiNativeFuture, CAbiNativeFutureDropFn, CAbiNativeFuturePollFn},
    park::TimerHandle,
    task::{BexTask, NativeFutureTask, RunItem, catch_unwind_swallow},
};

pub(super) struct LiveNativeFutures {
    pub(super) closed: bool,
    /// By address. Weak, so that this keeps no future alive.
    pub(super) tasks: HashMap<usize, Weak<NativeFutureTask>>,
}

pub struct SchedulerWakeGate {
    pub(super) scheduler: RwLock<Option<*const BexScheduler>>,
    pub(super) live_native_futures: Mutex<LiveNativeFutures>,
}

// SAFETY: Access to the raw scheduler pointer is synchronized by `RwLock`; cleared in `Drop`.
unsafe impl Send for SchedulerWakeGate {}
// SAFETY: Concurrent readers take shared `RwLock::read` while `Drop` takes exclusive `write`.
unsafe impl Sync for SchedulerWakeGate {}

impl SchedulerWakeGate {
    pub(super) fn new_unlinked() -> Arc<Self> {
        Arc::new(Self {
            scheduler: RwLock::new(None),
            live_native_futures: Mutex::new(LiveNativeFutures {
                closed: false,
                tasks: HashMap::new(),
            }),
        })
    }

    pub(super) fn bind(&self, sched: *const BexScheduler) {
        *self.scheduler.write().unwrap() = Some(sched);
    }

    pub(super) fn close(&self) {
        *self.scheduler.write().unwrap() = None;
    }

    /// Registers a live [`NativeFutureTask`] so [`BexScheduler::drop`] can cancel
    /// idle self-waking futures.
    pub(crate) fn register_native_future(&self, task: &Arc<NativeFutureTask>) {
        let mut state = self.live_native_futures.lock().unwrap();
        if !state.closed {
            state
                .tasks
                .insert(Arc::as_ptr(task).addr(), Arc::downgrade(task));
        }
    }

    /// Removes `task` from the live registry.
    pub(crate) fn unregister_native_future(&self, task: *const NativeFutureTask) {
        let mut state = self.live_native_futures.lock().unwrap();
        state.tasks.remove(&task.addr());
    }

    pub(crate) fn has_live_native_futures(&self) -> bool {
        !self.live_native_futures.lock().unwrap().tasks.is_empty()
    }

    /// Marks the registry closed and returns every [`NativeFutureTask`] still alive.
    pub(super) fn close_and_drain_native_futures(&self) -> Vec<Arc<NativeFutureTask>> {
        let mut state = self.live_native_futures.lock().unwrap();
        state.closed = true;
        let tasks = std::mem::take(&mut state.tasks);
        tasks.values().filter_map(Weak::upgrade).collect()
    }

    pub unsafe fn wake_task(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.wake_task(task, expected_gen);
        }
    }

    pub unsafe fn wake_run_item(&self, item: RunItem) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.wake_run_item(item);
            true
        } else {
            false
        }
    }

    /// Marks `task.io_notified = true` (if generation still matches) and wakes
    /// `(task, expected_gen)` if the owning [`BexScheduler`] is still alive.
    pub unsafe fn wake_task_from_io(&self, task: *mut BexTask, expected_gen: u32) {
        if task.is_null() {
            return;
        }
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            // SAFETY: `task` is a non-moving slab pointer alive while `sched` is alive.
            unsafe {
                if (*task).generation(Ordering::Acquire) != expected_gen {
                    return;
                }
                (*task).io_notified.set();
            }
            sched.wake_task(task, expected_gen);
        }
    }

    /// Arms a cancellable native callback timer on the owning [`BexScheduler`].
    /// Returns [`TimerHandle::NONE`] if closed.
    pub unsafe fn arm_native_timer_cancellable(
        &self,
        deadline_ns: u64,
        cb: unsafe extern "C" fn(*mut c_void),
        ctx: *mut c_void,
    ) -> TimerHandle {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.arm_native_timer_cancellable(deadline_ns, cb, ctx)
        } else {
            TimerHandle::NONE
        }
    }

    /// Cancels a previously armed timer handle on the owning [`BexScheduler`].
    /// Returns `true` iff the timer was removed BEFORE firing.
    pub fn cancel_timer(&self, handle: TimerHandle) -> bool {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            sched.cancel_timer(handle)
        } else {
            false
        }
    }

    pub unsafe fn spawn_native_future_cabi(
        &self,
        data: *mut c_void,
        poll_fn: CAbiNativeFuturePollFn,
        drop_fn: CAbiNativeFutureDropFn,
    ) -> *mut c_void {
        let guard = self.scheduler.read().unwrap();
        if let Some(sched_ptr) = *guard {
            // SAFETY: `sched_ptr` stays valid while we hold `self.scheduler.read()`.
            let sched = unsafe { &*sched_ptr };
            let handle = sched.spawn_native_future(CAbiNativeFuture {
                data,
                poll_fn,
                drop_fn,
            });
            handle.into_raw()
        } else {
            // SAFETY: Scheduler dropped; free unscheduled payload safely without unwinding.
            let _ = catch_unwind_swallow(|| unsafe {
                drop_fn(data);
            });
            ptr::null_mut()
        }
    }
}

/// Async I/O wakeup hook invoked when a BEP-092 async future makes progress.
///
/// # Safety
/// `runtime` must be a valid [`Runtime`] pointer, and `task` must be a non-moving
/// `*mut BexTask` from that runtime's [`BexScheduler`].
pub unsafe fn wake_task_from_io(runtime: *const Runtime, task: *mut BexTask, expected_gen: u32) {
    if runtime.is_null() || task.is_null() {
        return;
    }
    let sched_ptr = unsafe { (*runtime).scheduler.load(Ordering::Acquire) };
    if !sched_ptr.is_null() {
        let sched = unsafe { &*sched_ptr.cast::<BexScheduler>() };
        unsafe { sched.wake_gate.wake_task_from_io(task, expected_gen) };
    }
}
