//! Custom `std::task::Waker` (`BexTaskWaker`) bridging Tokio reactor wakeups
//! through a lifetime-safe [`bex2_scheduler::SchedulerWakeGate`].

use std::{
    sync::Arc,
    task::{RawWaker, RawWakerVTable, Waker},
};

use bex2_scheduler::{BexTask, SchedulerWakeGate};

/// ABA-safe, lifetime-safe wakeup target for a single [`BexTask`] awaiting an
/// [`crate::AsyncOperation`].
///
/// Holds an `Arc<SchedulerWakeGate>` instead of a raw `*const Runtime`: if a
/// lingering Tokio or `spawn_blocking` thread wakes after `Runtime` / `Scheduler`
/// have already dropped, the wake gate observes `None` under its read lock and
/// cleanly no-ops with zero use-after-free.
pub struct WakeHandle {
    pub wake_gate: Option<Arc<SchedulerWakeGate>>,
    pub task: *mut BexTask,
    pub expected_gen: u32,
}

unsafe impl Send for WakeHandle {}
unsafe impl Sync for WakeHandle {}

impl WakeHandle {
    /// Creates a new refcounted wake handle for `(wake_gate, task, expected_gen)`.
    #[inline]
    pub fn new(
        wake_gate: Option<Arc<SchedulerWakeGate>>,
        task: *mut BexTask,
        expected_gen: u32,
    ) -> Arc<Self> {
        Arc::new(Self {
            wake_gate,
            task,
            expected_gen,
        })
    }

    /// Wakes the target [`BexTask`] through [`SchedulerWakeGate::wake_task_from_io`].
    #[inline]
    pub fn wake_task(&self) {
        if let Some(gate) = &self.wake_gate {
            unsafe { gate.wake_task_from_io(self.task, self.expected_gen) };
        }
    }
}

/// Namespace for the custom `RawWakerVTable` driving `BexTask` I/O wakeups.
pub struct BexTaskWaker;

impl BexTaskWaker {
    const VTABLE: RawWakerVTable = RawWakerVTable::new(
        Self::raw_clone,
        Self::raw_wake,
        Self::raw_wake_by_ref,
        Self::raw_drop,
    );

    /// Constructs a [`Waker`] referencing `handle` (incrementing its `Arc` count).
    #[inline]
    pub fn from_handle(handle: &Arc<WakeHandle>) -> Waker {
        let raw = Arc::into_raw(Arc::clone(handle)).cast::<()>();
        unsafe { Waker::from_raw(RawWaker::new(raw, &Self::VTABLE)) }
    }

    unsafe fn raw_clone(data: *const ()) -> RawWaker {
        unsafe { Arc::increment_strong_count(data.cast::<WakeHandle>()) };
        RawWaker::new(data, &Self::VTABLE)
    }

    unsafe fn raw_wake(data: *const ()) {
        let handle = unsafe { Arc::from_raw(data.cast::<WakeHandle>()) };
        handle.wake_task();
    }

    unsafe fn raw_wake_by_ref(data: *const ()) {
        let handle = unsafe { &*data.cast::<WakeHandle>() };
        handle.wake_task();
    }

    unsafe fn raw_drop(data: *const ()) {
        unsafe { drop(Arc::from_raw(data.cast::<WakeHandle>())) };
    }
}
