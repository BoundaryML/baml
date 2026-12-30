//! Lock-free two-level [`BexTaskSlab`], atomic [`BexTask`] lifecycle states,
//! dual [`RunItem`] (`BexTask` + stackless [`NativeFutureTask`]), [`SwitchFrame`]
//! layouts (`aarch64`, `x86_64` `SysV`, Windows x64), and suspended-task
//! Stop-The-World GC root walking.

use std::{
    cell::UnsafeCell,
    ffi::c_void,
    future::Future,
    mem::{ManuallyDrop, align_of, offset_of, size_of},
    pin::Pin,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{
            AtomicBool, AtomicPtr, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering, fence,
        },
    },
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

#[cfg(not(stackless))]
use bex2_abi::STACK_MAP_VALUE;
use bex2_abi::{
    AnchorSegment, OSWorker, TrampolineFn, VALUE_SIZE, WORD_SIZE, value_from_parts, value_to_parts,
};
use bex2_heap::{RootVisitor, StackMaps};
use bex2_heap_types::Value;

#[cfg(not(stackless))]
use crate::stack::BexTaskStack;
#[cfg(stackless)]
use crate::task_stack::BexTaskStack;
use crate::{
    future::{AwaitAnyGroup, WaiterNode},
    park::TimerHandle,
    scheduler::SchedulerWakeGate,
    sync::{AtomicWaitTicket, CancelNode, ChannelInner, ChannelWaiter, PermitHold, SemaphoreInner},
};

// ============================================================================
// BexTask Atomic States
// ============================================================================

/// Task slot is in the slab free list and unused.
pub const TASK_FREE: u32 = 0;
/// Task is queued (or about to be queued) to run on an `OSWorker`.
pub const TASK_RUNNABLE: u32 = 1;
/// Task is actively executing on an `OSWorker`.
pub const TASK_RUNNING: u32 = 2;
/// Task has returned to `worker.scheduler_sp` and is registering a waiter / timer / IO op.
pub const TASK_PARKING: u32 = 3;
/// Task is parked waiting for a wakeup (`FutureObject`, timer, semaphore, atomic lock, or IO).
pub const TASK_PARKED: u32 = 4;
/// A concurrent wakeup raced while the task was `TASK_PARKING`; it must self-resume.
pub const TASK_NOTIFIED: u32 = 5;
/// Task completed and is being cleaned up before transitioning back to `TASK_FREE`.
pub const TASK_DEAD: u32 = 6;

/// Packs `(state: u32, generation: u32)` into a single 64-bit word stored in
/// [`BexTask::state_and_gen`] so `Scheduler::wake_task` atomically
/// checks generation and transitions state in one 64-bit CAS (zero TOCTOU / ABA).
#[inline]
pub const fn pack_state_gen(state: u32, generation: u32) -> u64 {
    ((generation as u64) << 32) | (state as u64)
}

/// Unpacks `(state, generation)` from a packed [`BexTask::state_and_gen`] word.
#[inline]
pub const fn unpack_state_gen(packed: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let state = (packed & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (packed >> 32) as u32;
    (state, generation)
}

// ============================================================================
// ParkOp Codes (Written by Naked Stubs Before Switching to scheduler_sp)
// ============================================================================

pub const PARK_OP_NONE: u32 = 0;
pub const PARK_OP_COMPLETE: u32 = 1;
pub const PARK_OP_SPAWN_PLAN: u32 = 2;
pub const PARK_OP_SPAWN_SIMPLE: u32 = 3;
pub const PARK_OP_AWAIT_SLOW: u32 = 4;
pub const PARK_OP_AWAIT_ANY: u32 = 5;
pub const PARK_OP_SLEEP: u32 = 6;
pub const PARK_OP_IO_WAIT: u32 = 7;
pub const PARK_OP_YIELD: u32 = 8;
pub const PARK_OP_ATOMIC_WAIT: u32 = 9;
pub const PARK_OP_SEMAPHORE_WAIT: u32 = 10;
pub const PARK_OP_ASYNC_AWAIT: u32 = 11;
pub const PARK_OP_NET_WAIT: u32 = 12;
pub const PARK_OP_FINALIZER_NEXT: u32 = 13;
pub const PARK_OP_COLLECT_GARBAGE: u32 = 14;
pub const PARK_OP_CHANNEL_WAIT: u32 = 15;
/// Stackless model only: the task's frames used up the engine stack budget or
/// the task's own stack. The driver resumes the task at once.
pub const PARK_OP_STACK: u32 = 16;

/// Return statuses written into `BexTask::park_arg` for recv waits (and returned
/// directly as `Value::int(status)` for send waits).
pub const CHANNEL_WAIT_OK: u8 = 0;
pub const CHANNEL_WAIT_TIMED_OUT: u8 = 1;
pub const CHANNEL_WAIT_CLOSED: u8 = 2;

/// Return statuses written into `SwitchFrame.res_hdr` by `PARK_OP_NET_WAIT`.
pub const NET_WAIT_READY: i64 = 0;
pub const NET_WAIT_TIMED_OUT: i64 = 1;
pub const NET_WAIT_CLOSED: i64 = -1;

// ============================================================================
// Packed BexTaskHandle (stored in FutureObject.task & returned by Future._id)
// ============================================================================

/// Generation-checked identity for a [`BexTask`] slab slot, eliminating pointer-reuse
/// ABA bugs in `PackageInitTable` ownership and `AtomicLockTable` lock slots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BexTaskRef {
    pub ptr: *mut BexTask,
    pub generation: u32,
}

// SAFETY: `BexTaskRef` is an immutable identity value `(non-moving slab ptr, generation)`.
unsafe impl Send for BexTaskRef {}
// SAFETY: `BexTaskRef` is an immutable identity value.
unsafe impl Sync for BexTaskRef {}

impl BexTaskRef {
    /// Sentinel empty task reference (outside any [`BexTask`]).
    pub const NONE: Self = Self {
        ptr: ptr::null_mut(),
        generation: 0,
    };

    /// Creates a [`BexTaskRef`] from explicit `(ptr, generation)`.
    #[inline]
    pub const fn new(ptr: *mut BexTask, generation: u32) -> Self {
        Self { ptr, generation }
    }

    /// Snapshots `(ptr, ptr.generation())` from a live `*mut BexTask` (or [`Self::NONE`] if null).
    #[inline]
    pub unsafe fn from_raw(ptr: *mut BexTask) -> Self {
        if ptr.is_null() {
            Self::NONE
        } else {
            // SAFETY: Caller guarantees `ptr` points to a valid non-moving `BexTask`.
            let generation = unsafe { (*ptr).generation(Ordering::Acquire) };
            Self { ptr, generation }
        }
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.ptr.is_null()
    }
}

/// Packed 64-bit `(slab_index, generation)` ABA-free handle to a [`BexTask`].
#[repr(transparent)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BexTaskHandle(pub u64);

impl BexTaskHandle {
    #[inline]
    pub const fn new(slab_index: u32, generation: u32) -> Self {
        Self(pack_task_handle(slab_index, generation))
    }

    #[inline]
    pub const fn unpack(self) -> (u32, u32) {
        unpack_task_handle(self.0)
    }
}

/// Packs a slab `task_index` (`u32`) and monotonic `generation` (`u32`) into a
/// non-zero 64-bit handle stored in [`bex2_heap_types::FutureObject::task`].
#[inline]
pub const fn pack_task_handle(task_index: u32, generation: u32) -> u64 {
    ((generation as u64) << 32) | (task_index as u64)
}

/// Unpacks `(task_index, generation)` from a packed task handle.
#[inline]
pub const fn unpack_task_handle(handle: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let task_index = (handle & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (handle >> 32) as u32;
    (task_index, generation)
}

// ============================================================================
// Tagged RunItem (BexTask [bit 0 = 0] | NativeFutureTask [bit 0 = 1])
// ============================================================================

/// Low-bit tag identifying a `*mut NativeFutureTask` inside [`RunItem`].
pub const RUN_ITEM_TAG_NATIVE_FUTURE: usize = 1;

/// Pointer-tagged runnable work item carried in every `OSWorker`'s `next_run_item`,
/// 256-slot [`crate::ChaseLevDeque`], and the Vyukov MPSC global queue.
///
/// - Low bit `0`: `*mut BexTask` (`align(128)`, stackful BAML coroutine).
/// - Low bit `1`: `*mut NativeFutureTask` (`align(64)`, stackless Rust `Future`
///   polled on `OSWorker.scheduler_sp` inside `SAFEPOINT_IN_NATIVE`).
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunItem(*mut u8);

// SAFETY: A `RunItem` transfers exclusive runnable ownership of either a
// `BexTask` or a `NativeFutureTask` across `OSWorker` threads.
unsafe impl Send for RunItem {}
// SAFETY: `RunItem` is an immutable tagged pointer value.
unsafe impl Sync for RunItem {}

impl RunItem {
    /// Creates a [`RunItem`] wrapping a non-null `*mut BexTask` (low bit 0).
    #[inline]
    pub fn from_bex_task(task: *mut BexTask) -> Self {
        debug_assert!(!task.is_null());
        debug_assert_eq!((task as usize) & RUN_ITEM_TAG_NATIVE_FUTURE, 0);
        Self(task.cast::<u8>())
    }

    /// Creates a [`RunItem`] wrapping a non-null `*mut NativeFutureTask` (low bit 1).
    #[inline]
    pub fn from_native_future(nf: *mut NativeFutureTask) -> Self {
        debug_assert!(!nf.is_null());
        debug_assert_eq!((nf as usize) & RUN_ITEM_TAG_NATIVE_FUTURE, 0);
        Self(nf.cast::<u8>().map_addr(|a| a | RUN_ITEM_TAG_NATIVE_FUTURE))
    }

    /// Converts a raw non-null tagged pointer back into a [`RunItem`].
    #[inline]
    pub fn from_raw(raw: *mut u8) -> Option<Self> {
        if raw.is_null() { None } else { Some(Self(raw)) }
    }

    /// Returns the raw tagged pointer (non-null).
    #[inline]
    pub const fn into_raw(self) -> *mut u8 {
        self.0
    }

    /// Returns `true` if this `RunItem` is a stackless [`NativeFutureTask`].
    #[inline]
    pub fn is_native_future(self) -> bool {
        (self.0 as usize & RUN_ITEM_TAG_NATIVE_FUTURE) != 0
    }

    /// Extracts `*mut BexTask` if low bit is `0`.
    #[inline]
    pub fn as_bex_task(self) -> Option<*mut BexTask> {
        if self.is_native_future() {
            None
        } else {
            Some(self.0.cast::<BexTask>())
        }
    }

    /// Extracts `*mut NativeFutureTask` (untagged) if low bit is `1`.
    #[inline]
    pub fn as_native_future(self) -> Option<*mut NativeFutureTask> {
        if self.is_native_future() {
            Some(
                self.0
                    .map_addr(|a| a & !RUN_ITEM_TAG_NATIVE_FUTURE)
                    .cast::<NativeFutureTask>(),
            )
        } else {
            None
        }
    }
}

// ============================================================================
// NativeFutureTask (Stackless Rust Future Polled on OSWorker.scheduler_sp)
// ============================================================================

const NF_SCHEDULED: u32 = 1 << 0;
const NF_RUNNING: u32 = 1 << 1;
const NF_NOTIFIED: u32 = 1 << 2;
const NF_COMPLETED: u32 = 1 << 3;
const NF_CANCELLED: u32 = 1 << 4;
const NF_REF_ONE: u32 = 1 << 8;

/// Stackless Rust `Future` work item (~64 B header + pinned future, **0 `BexTaskStack`**)
/// polled directly on `OSWorker.scheduler_sp` inside `worker.in_native(...)`.
///
/// Powers `hyper` 1.x HTTP/2 multiplexed connection drivers (`BexHyperExecutor`)
/// and internal runtime async state machines on the exact same `OSWorker`s and
/// `bex2_netpoll` reactor as BAML [`BexTask`]s.
#[repr(C, align(64))]
pub struct NativeFutureTask {
    /// Intrusive next pointer for the scheduler's Vyukov MPSC global queue.
    pub sched_next: AtomicPtr<u8>,
    /// Packed atomic state (`NF_*` bits in `0..8`, reference count in `8..32`).
    state: AtomicU32,
    /// Lifetime-safe wakeup gate re-enqueuing this task when its `Waker` fires.
    wake_gate: Arc<SchedulerWakeGate>,
    /// Pinned future (`None` once completed or cancelled; exclusively accessed while `NF_RUNNING`).
    future: UnsafeCell<Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>>>,
}

const _: () = assert!(align_of::<NativeFutureTask>() >= 64);

// SAFETY: `future` is `Send` and accessed exclusively by the single `OSWorker`
// holding the `NF_RUNNING` bit (or by `Drop` when refcount reaches 0).
unsafe impl Send for NativeFutureTask {}
// SAFETY: Concurrent access is synchronized via `state` CAS transitions and `wake_gate`.
unsafe impl Sync for NativeFutureTask {}

/// Cancellation handle returned when spawning a [`NativeFutureTask`].
///
/// Dropping the handle detaches it cleanly without cancelling the task; call
/// [`Self::cancel`] to request prompt drop of the future on an `OSWorker`.
pub struct NativeFutureHandle {
    ptr: *mut NativeFutureTask,
}

// SAFETY: `NativeFutureHandle` holds one counted reference to a `Send + Sync` `NativeFutureTask`.
unsafe impl Send for NativeFutureHandle {}
// SAFETY: All operations on `NativeFutureHandle` are atomic on `NativeFutureTask::state`.
unsafe impl Sync for NativeFutureHandle {}

impl NativeFutureHandle {
    /// Requests cancellation of this [`NativeFutureTask`]. If the task is idle,
    /// schedules it onto an `OSWorker` to drop its future promptly.
    pub fn cancel(&self) {
        if !self.ptr.is_null() {
            // SAFETY: `self` holds a live counted reference to `self.ptr`.
            unsafe { NativeFutureTask::cancel_raw(self.ptr) };
        }
    }

    /// Returns `true` if the underlying future has finished or been cancelled/dropped.
    #[inline]
    pub fn is_completed(&self) -> bool {
        if self.ptr.is_null() {
            return true;
        }
        // SAFETY: `self` holds a live counted reference to `self.ptr`.
        (unsafe { (*self.ptr).state.load(Ordering::Acquire) } & NF_COMPLETED) != 0
    }

    /// Consumes this handle into a raw opaque pointer (for `extern "C"` FFI).
    #[inline]
    pub fn into_raw(self) -> *mut c_void {
        let p = self.ptr;
        std::mem::forget(self);
        p.cast::<c_void>()
    }

    /// Reconstructs a handle from a pointer produced by [`Self::into_raw`].
    ///
    /// # Safety
    /// `raw` must have been produced by [`Self::into_raw`] and not yet dropped.
    #[inline]
    pub unsafe fn from_raw(raw: *mut c_void) -> Self {
        Self {
            ptr: raw.cast::<NativeFutureTask>(),
        }
    }
}

impl Drop for NativeFutureHandle {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            let p = std::mem::replace(&mut self.ptr, ptr::null_mut());
            // SAFETY: Transfers `self`'s counted reference.
            unsafe { NativeFutureTask::release_ref(p) };
        }
    }
}

/// Single canonical `static` vtable for [`NativeFutureTask`] wakers (guaranteed unique
/// address across all codegen units so `ptr::eq(waker.vtable(), NativeFutureTask::waker_vtable())`
/// is always exact, unlike a promoted `const`).
static NATIVE_FUTURE_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    NativeFutureTask::waker_clone,
    NativeFutureTask::waker_wake,
    NativeFutureTask::waker_wake_by_ref,
    NativeFutureTask::waker_drop,
);

/// Drops a caught panic payload without ever allowing a panicking payload `Drop`
/// to unwind out of an `OSWorker` or `extern "C"` waker/FFI boundary.
#[cold]
fn swallow_panic_payload(payload: Box<dyn std::any::Any + Send>) {
    if let Err(nested) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop(payload);
    })) {
        // A second panic occurred while dropping the first panic's payload: leak
        // the secondary payload rather than aborting across an FFI/worker boundary.
        std::mem::forget(nested);
    }
}

/// Runs `f` inside `catch_unwind` and safely swallows any panic payload (including
/// payloads whose own `Drop` impl panics), returning `None` if `f` panicked.
#[inline]
pub(crate) fn catch_unwind_swallow<R>(f: impl FnOnce() -> R) -> Option<R> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(val) => Some(val),
        Err(payload) => {
            swallow_panic_payload(payload);
            None
        }
    }
}

impl NativeFutureTask {
    /// Atomically upgrades the strong reference count from `>= 1` to `refs + 1`.
    /// Returns `false` if the strong refcount has already reached `0`.
    #[inline]
    pub(crate) unsafe fn try_add_ref(ptr: *mut Self) -> bool {
        // SAFETY: Caller synchronizes via `live_native_futures` lock so `ptr` is not yet freed.
        let state = unsafe { &(*ptr).state };
        let mut s = state.load(Ordering::Relaxed);
        loop {
            if (s >> 8) == 0 {
                return false;
            }
            match state.compare_exchange_weak(
                s,
                s + NF_REF_ONE,
                Ordering::Acquire,
                Ordering::Relaxed,
            ) {
                Ok(_) => return true,
                Err(actual) => s = actual,
            }
        }
    }

    /// Allocates a new [`NativeFutureTask`] initialized in `NF_SCHEDULED` state
    /// with 2 strong references (1 for the scheduler queue, 1 for the returned
    /// [`NativeFutureHandle`]) and registers a non-owning pointer in `wake_gate`.
    pub(crate) fn allocate<F>(
        fut: F,
        wake_gate: Arc<SchedulerWakeGate>,
    ) -> (*mut Self, NativeFutureHandle)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let boxed = Box::new(Self {
            sched_next: AtomicPtr::new(ptr::null_mut()),
            // 2 refs: 1 owned by the scheduled RunItem, 1 owned by NativeFutureHandle.
            state: AtomicU32::new(NF_SCHEDULED | (NF_REF_ONE * 2)),
            wake_gate,
            future: UnsafeCell::new(Some(Box::pin(fut))),
        });
        let ptr = Box::into_raw(boxed);
        unsafe { (*ptr).wake_gate.register_native_future(ptr) };
        (ptr, NativeFutureHandle { ptr })
    }

    /// Decrements the reference count; unregisters and frees [`NativeFutureTask`] when it hits 0.
    ///
    /// # Safety
    /// Caller must own one live counted reference to `ptr`.
    pub(crate) unsafe fn release_ref(ptr: *mut Self) {
        // SAFETY: Caller owns one live ref. AcqRel synchronizes prior accesses before drop.
        let prev = unsafe { (*ptr).state.fetch_sub(NF_REF_ONE, Ordering::AcqRel) };
        let prev_refs = prev >> 8;
        debug_assert!(prev_refs >= 1, "NativeFutureTask double-release");
        if prev_refs == 1 {
            // Acquire fence ensures all writes by other threads before their Release
            // decrements happen-before unregistering and dropping the box.
            fence(Ordering::Acquire);
            // Unregister BEFORE freeing so `close_and_drain_native_futures` (which holds
            // the same lock during `try_add_ref`) can never dereference freed memory.
            unsafe { (*ptr).wake_gate.unregister_native_future(ptr) };
            // SAFETY: Last reference dropped and unregistered; `ptr` came from `Box::into_raw`.
            let _ = catch_unwind_swallow(|| {
                unsafe { drop(Box::from_raw(ptr)) };
            });
        }
    }

    /// Cancels and drops `nf.future` on scheduler shutdown (or closed `wake_gate`) to
    /// break any self-waker reference cycle (`nf -> nf.future -> Waker -> nf`).
    ///
    /// # Safety
    /// Caller must hold a live counted reference to `ptr`, and `wake_gate` must already
    /// be closed (no `OSWorker` will pop `ptr` from any queue).
    pub(crate) unsafe fn cancel_on_shutdown(ptr: *mut Self) {
        // SAFETY: Caller holds a live ref.
        let nf = unsafe { &*ptr };
        let mut s = nf.state.load(Ordering::Acquire);
        loop {
            if (s & (NF_COMPLETED | NF_RUNNING)) != 0 {
                return;
            }
            let next = (s & !(NF_SCHEDULED | NF_NOTIFIED)) | NF_CANCELLED | NF_RUNNING;
            match nf
                .state
                .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    let _ = catch_unwind_swallow(|| {
                        // SAFETY: Exclusive `NF_RUNNING` ownership of `nf.future`.
                        drop(unsafe { (*nf.future.get()).take() });
                    });
                    // SAFETY: Caller still holds a live reference across completion.
                    unsafe { Self::finish_completed_from_running(ptr) };
                    return;
                }
                Err(actual) => s = actual,
            }
        }
    }

    /// Attempts to schedule `ptr` if idle, or marks `NF_NOTIFIED` if currently polling.
    ///
    /// # Safety
    /// Caller must hold a live counted reference to `ptr`.
    unsafe fn wake_raw(ptr: *mut Self) {
        // SAFETY: Caller holds a live ref.
        let nf = unsafe { &*ptr };
        let mut s = nf.state.load(Ordering::Acquire);
        loop {
            if (s & NF_COMPLETED) != 0 {
                return;
            }
            if (s & NF_RUNNING) != 0 {
                if (s & NF_NOTIFIED) != 0 {
                    return;
                }
                // Release notifies the running OSWorker so it re-enqueues after poll() returns.
                match nf.state.compare_exchange_weak(
                    s,
                    s | NF_NOTIFIED,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return,
                    Err(actual) => s = actual,
                }
            } else if (s & NF_SCHEDULED) != 0 {
                // Already enqueued on a scheduler queue.
                return;
            } else {
                // Idle -> Scheduled, adding 1 reference for the scheduler queue.
                let next = (s | NF_SCHEDULED) + NF_REF_ONE;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        // SAFETY: Queue now owns the newly added reference.
                        if !unsafe { nf.wake_gate.wake_run_item(RunItem::from_native_future(ptr)) }
                        {
                            // Scheduler already dropped: release the queue ref we just added.
                            unsafe { Self::release_ref(ptr) };
                        }
                        return;
                    }
                    Err(actual) => s = actual,
                }
            }
        }
    }

    /// Requests cancellation of `ptr` (safe from any thread holding a live ref).
    ///
    /// # Safety
    /// Caller must hold a live counted reference to `ptr`.
    pub(crate) unsafe fn cancel_raw(ptr: *mut Self) {
        // SAFETY: Caller holds a live ref.
        let nf = unsafe { &*ptr };
        let mut s = nf.state.load(Ordering::Acquire);
        loop {
            if (s & NF_COMPLETED) != 0 {
                return;
            }
            if (s & NF_RUNNING) != 0 {
                let next = s | NF_CANCELLED | NF_NOTIFIED;
                if next == s {
                    return;
                }
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => return,
                    Err(actual) => s = actual,
                }
            } else if (s & NF_SCHEDULED) != 0 {
                let next = s | NF_CANCELLED;
                if next == s {
                    return;
                }
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => return,
                    Err(actual) => s = actual,
                }
            } else {
                // Idle -> Cancelled + Scheduled (+1 ref for the queue) so an OSWorker drops it.
                let next = (s | NF_CANCELLED | NF_SCHEDULED) + NF_REF_ONE;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        // SAFETY: Queue owns the newly added reference.
                        if !unsafe { nf.wake_gate.wake_run_item(RunItem::from_native_future(ptr)) }
                        {
                            // Scheduler already dropped: drop the future right here to break
                            // any self-waker cycle before releasing the unscheduled ref.
                            unsafe {
                                Self::cancel_on_shutdown(ptr);
                                Self::release_ref(ptr);
                            }
                        }
                        return;
                    }
                    Err(actual) => s = actual,
                }
            }
        }
    }

    /// Polls this `NativeFutureTask` on the current `OSWorker`'s `scheduler_sp`
    /// (caller MUST invoke this inside `worker.in_native(...)`!).
    ///
    /// Consumes the scheduler queue's reference; returns `Some(RunItem)` if the
    /// task was concurrently re-notified during `poll` and must be re-enqueued.
    ///
    /// # Safety
    /// `ptr` must be a valid `NativeFutureTask` popped from a scheduler queue
    /// (transferring the queue's counted reference to this call).
    pub(crate) unsafe fn poll_on_scheduler_stack(ptr: *mut Self) -> Option<RunItem> {
        // SAFETY: Caller transferred the queue's live reference to `ptr`.
        let nf = unsafe { &*ptr };

        // 1. Transition `NF_SCHEDULED -> NF_RUNNING` (clearing `NF_SCHEDULED | NF_NOTIFIED`).
        let mut s = nf.state.load(Ordering::Acquire);
        let cancelled_before_poll = loop {
            if (s & NF_COMPLETED) != 0 {
                // Already completed; release queue ref and exit.
                // SAFETY: Consumes queue ref.
                unsafe { Self::release_ref(ptr) };
                return None;
            }
            let next = (s & !(NF_SCHEDULED | NF_NOTIFIED)) | NF_RUNNING;
            match nf
                .state
                .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break (next & NF_CANCELLED) != 0,
                Err(actual) => s = actual,
            }
        };

        if cancelled_before_poll {
            // Guard `Future::drop` with `catch_unwind_swallow` (`NB-66`/`NB-75`) so neither
            // a panicking `Drop` nor a panicking panic payload unwinds out of `OSWorker`.
            let _ = catch_unwind_swallow(|| {
                // SAFETY: Exclusive `NF_RUNNING` ownership of `nf.future`.
                drop(unsafe { (*nf.future.get()).take() });
            });
            // SAFETY: Caller still holds the queue ref across completion.
            unsafe { Self::finish_completed_from_running(ptr) };
            // SAFETY: Consumes queue ref.
            unsafe { Self::release_ref(ptr) };
            return None;
        }

        // 2. Construct a zero-atomic borrowed `Waker` (`ManuallyDrop` avoids cloning/dropping
        //    our existing running reference unless the future itself calls `waker.clone()`).
        // SAFETY: `ptr` remains alive for the entire `poll` via the running reference.
        let borrowed_waker = ManuallyDrop::new(unsafe {
            Waker::from_raw(RawWaker::new(ptr.cast::<()>(), &NATIVE_FUTURE_WAKER_VTABLE))
        });
        let mut cx = Context::from_waker(&borrowed_waker);

        // Guard `Future::poll` with `catch_unwind_swallow` (`NB-66`/`NB-75`) so a panicking
        // native future (or a panicking panic payload `Drop`) completes safely without
        // unwinding out of the scheduler thread or killing the `OSWorker`.
        let polled = catch_unwind_swallow(|| {
            // SAFETY: Exclusive `NF_RUNNING` ownership of `nf.future`.
            match unsafe { (*nf.future.get()).as_mut() } {
                Some(fut) => fut.as_mut().poll(&mut cx),
                None => Poll::Ready(()),
            }
        });

        if !matches!(polled, Some(Poll::Pending)) {
            // Completed (`Poll::Ready`) or panicked (`None`): drop future safely while still
            // on `scheduler_sp` inside `SAFEPOINT_IN_NATIVE`, transition `NF_RUNNING -> NF_COMPLETED`,
            // release the queue reference, and keep `OSWorker` alive.
            let _ = catch_unwind_swallow(|| {
                // SAFETY: Exclusive `NF_RUNNING` ownership of `nf.future`.
                drop(unsafe { (*nf.future.get()).take() });
            });
            // SAFETY: Caller still holds the queue ref across completion.
            unsafe { Self::finish_completed_from_running(ptr) };
            // SAFETY: Consumes queue ref.
            unsafe { Self::release_ref(ptr) };
            return None;
        }

        // 3. `Poll::Pending`: atomically transition `NF_RUNNING -> IDLE | NF_SCHEDULED | NF_COMPLETED`.
        let mut s = nf.state.load(Ordering::Acquire);
        loop {
            if (s & NF_CANCELLED) != 0 {
                // Cancelled during poll: drop future safely now and complete!
                let _ = catch_unwind_swallow(|| {
                    // SAFETY: Still hold exclusive `NF_RUNNING` ownership of `nf.future`.
                    drop(unsafe { (*nf.future.get()).take() });
                });
                // SAFETY: Caller still holds the queue ref across completion.
                unsafe { Self::finish_completed_from_running(ptr) };
                // SAFETY: Consumes queue ref.
                unsafe { Self::release_ref(ptr) };
                return None;
            }
            if (s & NF_NOTIFIED) != 0 {
                // Woken during poll: transition `NF_RUNNING | NF_NOTIFIED -> NF_SCHEDULED`
                // keeping our existing reference as the queue's reference!
                let next = (s & !(NF_RUNNING | NF_NOTIFIED)) | NF_SCHEDULED;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => return Some(RunItem::from_native_future(ptr)),
                    Err(actual) => s = actual,
                }
            } else {
                // Transition `NF_RUNNING -> IDLE` and release our running reference.
                let next = s & !NF_RUNNING;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        // SAFETY: Consumes running ref.
                        unsafe { Self::release_ref(ptr) };
                        return None;
                    }
                    Err(actual) => s = actual,
                }
            }
        }
    }

    #[inline]
    unsafe fn finish_completed_from_running(ptr: *mut Self) {
        // SAFETY: Caller holds a live ref to `ptr`.
        let nf = unsafe { &*ptr };
        let mut s = nf.state.load(Ordering::Relaxed);
        loop {
            let next = (s & !(NF_RUNNING | NF_NOTIFIED | NF_SCHEDULED)) | NF_COMPLETED;
            match nf
                .state
                .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(actual) => s = actual,
            }
        }
        nf.wake_gate.unregister_native_future(ptr);
    }

    /// Returns the static [`RawWakerVTable`] used by [`NativeFutureTask`] wakers.
    #[inline]
    pub(crate) fn waker_vtable() -> &'static RawWakerVTable {
        &NATIVE_FUTURE_WAKER_VTABLE
    }

    /// C-ABI `Waker::clone` helper for [`NativeFutureTask`] (`NB-76`).
    ///
    /// # Safety
    /// `data` must be null or a valid `*const NativeFutureTask` with refcount >= 1.
    #[inline]
    pub(crate) unsafe fn waker_clone_raw(data: *const c_void) -> *const c_void {
        if !data.is_null() {
            let ptr = data.cast::<Self>();
            // SAFETY: Source waker holds a live reference so refcount >= 1.
            unsafe { (*ptr).state.fetch_add(NF_REF_ONE, Ordering::Relaxed) };
        }
        data
    }

    /// C-ABI `Waker::wake` helper (wakes and consumes one owned reference) (`NB-76`).
    ///
    /// # Safety
    /// `data` must be null or a valid `*const NativeFutureTask` transferring one owned ref.
    #[inline]
    pub(crate) unsafe fn waker_wake_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            // SAFETY: Waker owns one reference; wake then release it.
            unsafe {
                Self::wake_raw(ptr);
                Self::release_ref(ptr);
            }
        }
    }

    /// C-ABI `Waker::wake_by_ref` helper (wakes without changing refcount) (`NB-76`).
    ///
    /// # Safety
    /// `data` must be null or a valid `*const NativeFutureTask` with refcount >= 1.
    #[inline]
    pub(crate) unsafe fn waker_wake_by_ref_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            // SAFETY: Borrowed waker holds a live reference.
            unsafe { Self::wake_raw(ptr) };
        }
    }

    /// C-ABI `Waker::drop` helper (consumes one owned reference) (`NB-76`).
    ///
    /// # Safety
    /// `data` must be null or a valid `*const NativeFutureTask` transferring one owned ref.
    #[inline]
    pub(crate) unsafe fn waker_drop_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            // SAFETY: Consumes waker's reference.
            unsafe { Self::release_ref(ptr) };
        }
    }

    unsafe fn waker_clone(data: *const ()) -> RawWaker {
        let ptr = data.cast::<Self>().cast_mut();
        // SAFETY: Source waker holds a live reference so refcount >= 1.
        unsafe { (*ptr).state.fetch_add(NF_REF_ONE, Ordering::Relaxed) };
        RawWaker::new(data, &NATIVE_FUTURE_WAKER_VTABLE)
    }

    unsafe fn waker_wake(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        // SAFETY: Waker owns one reference; wake then release it.
        unsafe {
            Self::wake_raw(ptr);
            Self::release_ref(ptr);
        }
    }

    unsafe fn waker_wake_by_ref(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        // SAFETY: Borrowed waker holds a live reference.
        unsafe { Self::wake_raw(ptr) };
    }

    unsafe fn waker_drop(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        // SAFETY: Consumes waker's reference.
        unsafe { Self::release_ref(ptr) };
    }
}

// ============================================================================
// Cross-Platform SwitchFrame Layout (AArch64 Primary: 176 Bytes)
// ============================================================================

/// Exact 176-byte `AArch64` `SwitchFrame` pushed at the top of a suspended
/// `BexTaskStack`.
///
/// `x21` (pinned `*mut OSWorker`) is **NEVER** saved because a suspended
/// `BexTask` may resume on any `OSWorker`.
#[cfg(target_arch = "aarch64")]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize, // +0   x29
    pub ret_pc: usize,   // +8   x30
    pub x19: usize,      // +16
    pub x20: usize,      // +24
    pub x22: usize,      // +32
    pub x23: usize,      // +40
    pub x24: usize,      // +48
    pub x25: usize,      // +56
    pub x26: usize,      // +64
    pub x27: usize,      // +72
    pub x28: usize,      // +80
    pub res_hdr: u64,    // +88  x0 on resume
    pub res_pay: u64,    // +96  x1 on resume
    pub pad: usize,      // +104 aligns d8..d15 to 16 bytes
    pub d8: u64,         // +112
    pub d9: u64,         // +120
    pub d10: u64,        // +128
    pub d11: u64,        // +136
    pub d12: u64,        // +144
    pub d13: u64,        // +152
    pub d14: u64,        // +160
    pub d15: u64,        // +168
}

#[cfg(target_arch = "aarch64")]
pub const SWITCH_FRAME_SIZE: usize = 176;

#[cfg(target_arch = "aarch64")]
const _: () = {
    assert!(size_of::<SwitchFrame>() == SWITCH_FRAME_SIZE);
    assert!(align_of::<SwitchFrame>() == 16);
    assert!(offset_of!(SwitchFrame, saved_fp) == 0);
    assert!(offset_of!(SwitchFrame, ret_pc) == 8);
    assert!(offset_of!(SwitchFrame, x19) == 16);
    assert!(offset_of!(SwitchFrame, x22) == 32);
    assert!(offset_of!(SwitchFrame, x28) == 80);
    assert!(offset_of!(SwitchFrame, res_hdr) == 88);
    assert!(offset_of!(SwitchFrame, res_pay) == 96);
    assert!(offset_of!(SwitchFrame, d8) == 112);
    assert!(offset_of!(SwitchFrame, d15) == 168);
};

/// Documented `x86_64` `SysV` `SwitchFrame` layout (80 bytes, `r15` NOT saved).
#[cfg(all(target_arch = "x86_64", not(windows)))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub rbx: usize,      // +0
    pub r12: usize,      // +8
    pub r13: usize,      // +16
    pub r14: usize,      // +24
    pub res_hdr: u64,    // +32  rax on resume
    pub res_pay: u64,    // +40  rdx on resume
    pub fp_ctrl: u64,    // +48  mxcsr | x87_fcw
    pub pad: usize,      // +56
    pub saved_fp: usize, // +64  saved rbp
    pub ret_pc: usize,   // +72  return address
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
pub const SWITCH_FRAME_SIZE: usize = 80;

#[cfg(all(target_arch = "x86_64", not(windows)))]
const _: () = {
    assert!(size_of::<SwitchFrame>() == SWITCH_FRAME_SIZE);
    assert!(align_of::<SwitchFrame>() == 16);
    assert!(offset_of!(SwitchFrame, rbx) == 0);
    assert!(offset_of!(SwitchFrame, r12) == 8);
    assert!(offset_of!(SwitchFrame, res_hdr) == 32);
    assert!(offset_of!(SwitchFrame, res_pay) == 40);
    assert!(offset_of!(SwitchFrame, fp_ctrl) == 48);
    assert!(offset_of!(SwitchFrame, saved_fp) == 64);
    assert!(offset_of!(SwitchFrame, ret_pc) == 72);
};

/// Documented `x86_64` Windows MSVC `SwitchFrame` layout (256 bytes, `r15` NOT saved).
#[cfg(all(target_arch = "x86_64", windows))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub xmm: [[u64; 2]; 10], // +0..160   xmm6..xmm15
    pub rbx: usize,          // +160
    pub rdi: usize,          // +168
    pub rsi: usize,          // +176
    pub r12: usize,          // +184
    pub r13: usize,          // +192
    pub r14: usize,          // +200
    pub res_hdr: u64,        // +208
    pub res_pay: u64,        // +216
    pub fp_ctrl: u64,        // +224
    pub pad: usize,          // +232
    pub saved_fp: usize,     // +240
    pub ret_pc: usize,       // +248
}

#[cfg(all(target_arch = "x86_64", windows))]
pub const SWITCH_FRAME_SIZE: usize = 256;

#[cfg(all(target_arch = "x86_64", windows))]
const _: () = {
    assert!(size_of::<SwitchFrame>() == SWITCH_FRAME_SIZE);
    assert!(align_of::<SwitchFrame>() == 16);
    assert!(offset_of!(SwitchFrame, rbx) == 160);
    assert!(offset_of!(SwitchFrame, res_hdr) == 208);
    assert!(offset_of!(SwitchFrame, res_pay) == 216);
    assert!(offset_of!(SwitchFrame, saved_fp) == 240);
    assert!(offset_of!(SwitchFrame, ret_pc) == 248);
};

/// Fallback `SwitchFrame` for unsupported architectures (compile-time stub).
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize,
    pub ret_pc: usize,
    pub res_hdr: u64,
    pub res_pay: u64,
}

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub const SWITCH_FRAME_SIZE: usize = size_of::<SwitchFrame>();

impl SwitchFrame {
    /// Writes a BAML [`Value`] into the `(res_hdr, res_pay)` return slot.
    #[inline]
    pub fn set_result(&mut self, val: Value) {
        let (hdr, pay) = value_to_parts(val);
        self.res_hdr = hdr;
        self.res_pay = pay;
    }

    /// Reads the `(res_hdr, res_pay)` return slot as a [`Value`].
    #[inline]
    pub const fn result_value(&self) -> Value {
        value_from_parts(self.res_hdr, self.res_pay)
    }
}

// ============================================================================
// Wait State Held While a BexTask Is Parked
// ============================================================================

/// Active wait registration owned by a parked [`BexTask`] so wakeup or
/// cancellation cleanly releases pooled [`WaiterNode`]s and wait tickets.
pub enum ActiveWait {
    None,
    /// Waiting on a single [`bex2_heap_types::FutureObject`].
    SingleFuture {
        node: *mut WaiterNode,
        shielded: bool,
    },
    /// Waiting on `AwaitAny` across an array of futures.
    AwaitAny {
        group: *mut AwaitAnyGroup,
        nodes: Vec<*mut WaiterNode>,
        /// Snapshot of each registered future's settler task handle taken at
        /// park time, so `_task_report` is immune to later array mutation.
        awaited_handles: Vec<u64>,
        shielded: bool,
    },
    /// Waiting on a timer deadline (`baml.sys._sleep`).
    Sleep {
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
    /// Waiting on a legacy BEP-092 async future (`baml_rt_io_wait`).
    IoWait {
        shielded: bool,
    },
    /// Waiting on a stack-safe BEP-092 async future polled on `OSWorker.scheduler_sp`
    /// (`baml_rt_async_await`).
    AsyncOp {
        op_ptr: *mut c_void,
        shielded: bool,
    },
    /// Waiting on a native `bex2_netpoll` `PollDescriptor` (`baml_rt_net_wait`).
    NetWait {
        poll_desc: *mut c_void,
        mode: u32,
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
    /// Waiting on a `baml.sync.atomic` ticket.
    AtomicLock {
        ticket: Arc<AtomicWaitTicket>,
        shielded: bool,
    },
    /// Waiting on a `baml.sync.Semaphore` single-permit hold.
    SemaphorePermit {
        hold: Arc<PermitHold>,
        shielded: bool,
    },
    /// Spawned task waiting for multi-semaphore admission before running `body`.
    SpawnSemaphores {
        semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
        admitted: Arc<AtomicBool>,
    },
    /// Persistent `run_finalizer_queue` task parked waiting for `Heap::finalizer_queue` items.
    FinalizerQueue,
    /// Task parked in `baml.sys.collect_garbage()` waiting for `completed_epoch >= target_epoch`.
    FinalizerEpoch {
        target_epoch: u64,
        shielded: bool,
    },
    /// Waiting on a `baml.sync.Channel<T>` send or receive (with optional deadline timer).
    ChannelWait {
        channel: Arc<ChannelInner>,
        waiter: Arc<ChannelWaiter>,
        is_send: bool,
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
}

// SAFETY: Every pointer in `ActiveWait` (`WaiterNode`, `AwaitAnyGroup`, `op_ptr`,
// `poll_desc`) is exclusively owned or atomically synchronized across `OSWorker`s.
unsafe impl Send for ActiveWait {}

// ============================================================================
// Zero-Rust-Frame Embedder Root Calls & Per-Task Embedder Data
// ============================================================================

/// Task-owned GC-rooted argument and type-argument buffers filled by
/// [`RootCall::prepare`] on the worker thread before entering compiled BAML.
pub struct BootSlots<'a> {
    pub args: &'a mut Vec<Value>,
    pub type_args: &'a mut Vec<Value>,
}

/// Terminal outcome passed to [`RootCall::complete`] on the worker's scheduler
/// stack after a concurrent root call finishes or is cancelled before start.
pub enum RootCallEnd {
    Returned(Value),
    Threw {
        value: Value,
        context: Value,
        cancelled: bool,
    },
    NotStarted,
    CancelledBeforeStart,
}

/// Zero-Rust-frame concurrent root call submitted via
/// [`crate::BexScheduler::spawn_root_call`].
///
/// Only host bytes cross threads inside `Self`; [`Self::prepare`] decodes
/// arguments on the worker's scheduler stack before `enter_task`, and
/// [`Self::complete`] encodes the result on the worker's scheduler stack after
/// `PARK_OP_COMPLETE` (neither may park).
pub trait RootCall: Send + 'static {
    fn prepare(&mut self, worker: &mut OSWorker, boot: &mut BootSlots<'_>) -> Option<TrampolineFn>;
    fn complete(self: Box<Self>, worker: &mut OSWorker, end: RootCallEnd);
}

/// One word of embedder data carried by `worker`'s current task, or `None` when
/// `worker` is not running a task.
pub unsafe fn task_embedder_data(worker: *const OSWorker) -> Option<u64> {
    if worker.is_null() {
        return None;
    }
    let task = unsafe { (&*worker).ext.current_task.cast::<BexTask>() };
    if task.is_null() {
        return None;
    }
    Some(unsafe { (*task).embedder_data() })
}

/// Sets the embedder data word of `worker`'s current task. Returns `false` when
/// `worker` is not running a task.
pub unsafe fn set_task_embedder_data(worker: *const OSWorker, value: u64) -> bool {
    if worker.is_null() {
        return false;
    }
    let task = unsafe { (&*worker).ext.current_task.cast::<BexTask>() };
    if task.is_null() {
        return false;
    }
    unsafe { (*task).set_embedder_data(value) };
    true
}

// ============================================================================
// BexTask (128-byte aligned, non-moving slab entry)
// ============================================================================

/// One unit of concurrent BAML execution (`spawn { ... }` or root entry).
///
/// Allocated from lock-free two-level non-moving slabs ([`BexTaskSlab`]) so
/// `*mut BexTask` pointers remain valid for the lifetime of the [`crate::Scheduler`].
#[repr(C, align(128))]
pub struct BexTask {
    // ── Assembly-accessed prefix (pinned offsets below) ───────────────────
    /// Current saved stack pointer pointing to [`SwitchFrame`] when suspended (+0).
    pub sp: usize,
    /// Pending `PARK_OP_*` written by naked stubs before switching to `scheduler_sp` (+8).
    pub park_op: u32,
    /// Active nesting depth of `BasicBlock::shielded` (`defer`) blocks (+12).
    pub shielded_depth: u32,
    /// First `Value` argument passed into a naked parking stub (GC-traced!) (+16).
    pub park_val0: Value,
    /// Extra 64-bit scalar argument (shielded flag, packed Plan slots, `op_ptr`, or `poll_desc`) (+32).
    pub park_arg: usize,
    /// Second scalar argument (shielded flag or packed `(mode | shielded << 32)`) (+40).
    pub park_extra: usize,
    /// Boot `TrampolineFn` pointer invoked by `baml_rt_task_boot_trampoline` (+48).
    pub boot_fn: usize,
    /// Boot `args_ptr` passed to `boot_fn` (+56).
    pub boot_args_ptr: usize,
    /// Boot `arg_count` passed to `boot_fn` (+64).
    pub boot_arg_count: usize,
    /// Sentinel frame pointer at the top of `BexTaskStack` (+72).
    pub boot_fp: usize,
    /// Boot return `Value` written by `TrampolineFn` (GC-traced!) (+80).
    pub boot_out: Value,
    /// Boot receiver `Value` for `BoundMethodObject` entries (GC-traced!) (+96).
    pub boot_receiver: Value,
    /// Optional monotonic deadline (ns) written by naked `baml_rt_net_wait` (+112).
    pub park_deadline_ns: u64,
    /// Boot `type_args` pointer passed to `TrampolineFn` (`0` when `boot_type_arg_count == 0`) (+120).
    pub boot_type_args_ptr: usize,
    /// Boot `ntypeargs` count passed to `TrampolineFn` (+128).
    pub boot_type_arg_count: usize,

    // ── Scheduler & GC-traced Rust fields ─────────────────────────────────
    /// Intrusive next pointer for the scheduler's Vyukov MPSC global queue.
    pub sched_next: AtomicPtr<u8>,
    /// Packed atomic `(state: u32, generation: u32)` preventing TOCTOU / ABA in `wake_task`.
    pub state_and_gen: AtomicU64,
    /// Dense slab index (`0..MAX_TASK_SLAB_CHUNKS * TASKS_PER_SLAB`).
    pub slab_index: u32,
    /// Lazily assigned unique monotonic `baml.spawn.TaskId` (`0` = unassigned, reset on slab reuse).
    pub task_id: AtomicU64,
    /// One uninterpreted word of embedder state per task, inherited by child spawns
    /// and reset to `0` on slab slot activation/reuse.
    pub embedder_data: AtomicU64,
    /// Set to `true` when an external BEP-092 async waker wakes this task.
    pub io_notified: AtomicBool,
    /// `true` once `enter_task` has run at least once (for cancel-before-start semantics).
    pub has_started: bool,
    /// `true` iff `self.sp` currently points to a valid `SwitchFrame` (task is NOT on CPU).
    pub has_switch_frame: bool,
    /// `true` for the root entry task (8 MiB stack, notifies root completion).
    pub is_root: bool,
    /// `true` for the single persistent `run_finalizer_queue` finalizer task.
    pub is_finalizer: bool,
    /// `true` for `run_finalizer_queue` and any descendant task spawned (transitively) inside a
    /// `baml.Cleanup` hook; prevents self-deadlock on `baml.sys.collect_garbage()`.
    pub in_finalizer_scope: bool,
    /// Epoch of the `PendingFinalizer` currently executing on `run_finalizer_queue` (`0` if none).
    pub active_finalizer_epoch: u64,
    /// `true` if `SwitchFrame.(res_hdr, res_pay)` holds a valid GC-traced [`Value`].
    pub switch_frame_has_result_value: bool,
    /// Generational Minor-GC suspended-stack filter (`2` = ran or result updated
    /// since last GC; `1` = scanned once while parked and may still hold age-0
    /// Nursery pointers; `0` = all reachable stack pointers have been promoted
    /// to Old-Gen/LOS, so Minor GC can skip walking this parked stack).
    pub gc_nursery_dirty: AtomicU8,
    /// Monotonic timestamp (ns) when this task last parked (for `bex2_telemetry`).
    pub parked_at: u64,
    /// Optional per-task `bex2_telemetry` state pointer (null when telemetry is off).
    pub telemetry_state: *mut c_void,
    /// Live `*mut OSWorker` currently executing this task (`null` when suspended).
    pub current_worker: *mut c_void,
    /// Saved `OSWorkerHeader.anchor_head` while this task is suspended.
    pub saved_anchor_head: *mut AnchorSegment,
    /// Cached stack limit (`stack_lo + RUNTIME_STACK_RESERVE`) for `OSWorkerHeader.stack_limit`.
    pub stack_limit: *mut u8,
    /// Virtual stack slice owned by this task while active.
    pub stack: Option<BexTaskStack>,
    /// `FutureObject` settled when this task completes (`Value::NULL` for root task).
    pub future: Value,
    /// Entry callable `Value` (`ClosureObject`, `RawFunctionObject`, `BoundMethodObject`).
    /// Null for a task started by [`crate::BexScheduler::spawn_call`].
    pub entry: Value,
    /// Arguments of a task started by [`crate::BexScheduler::spawn_call`] or
    /// [`crate::BexScheduler::spawn_root_call`] (GC-traced).
    pub boot_args: Vec<Value>,
    /// Type arguments of a task started by [`crate::BexScheduler::spawn_call`] or
    /// [`crate::BexScheduler::spawn_root_call`] (GC-traced).
    pub boot_type_args: Vec<Value>,
    /// Optional zero-Rust-frame embedder call hooks (`prepare` / `complete`).
    pub root_call: Option<Box<dyn RootCall>>,
    /// Saved exception value while suspended (or final uncaught exception for root task).
    pub thrown_value: Value,
    /// Saved exception context while suspended.
    pub thrown_context: Value,
    /// Non-zero when a pending exception must be delivered upon resuming.
    pub has_exception: u64,
    /// Saved `WorkerRuntimeHeader::handling_ctx` while suspended (GC-traced).
    pub handling_ctx: Value,
    /// Saved `WorkerRuntimeHeader::transfer_target` while suspended (GC-traced).
    pub transfer_target: Value,
    /// Saved `WorkerRuntimeHeader::transfer_ctx` while suspended (GC-traced).
    pub transfer_ctx: Value,
    /// Inline lazy sharded intrusive cancellation node (zero heap alloc for `<= 8` children).
    pub cancel: CancelNode,
    /// Semaphores held for the lifetime of this task (`Plan.semaphores`).
    pub held_semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
    /// Count of active `baml.sync.atomic` lock holds/tickets entered by this task (0 = skip mutex on exit).
    pub atomic_lock_depth: u32,
    /// Active wait registration while parked.
    pub active_wait: ActiveWait,
    /// Reusable per-task [`ChannelWaiter`] cache eliminating `Arc::new` allocation per channel park.
    pub cached_channel_waiter: Option<Arc<ChannelWaiter>>,
    /// Intrusive head of active BEP-092 `NativeAsyncOp`s owning `AsyncRoot` slots for this task
    /// (unconditionally GC-traced in Step 1 of `visit_single_task_roots`, `NB-85`).
    pub active_async_op: *mut c_void,
    /// Intrusive free-list pointer used ONLY when `state == TASK_FREE`.
    pub next_free: *mut BexTask,
    /// Per-execution-model resume state: zero-sized on stackful native targets
    /// (where results live in `SwitchFrame`), holds `(value, raw)` on stackless.
    pub resume: TaskResume,
    /// Optional host callback invoked once when a spawned task finishes and its
    /// `FutureObject` has been settled (used by dynamic package `$init` on stackful targets).
    pub on_done: Option<Box<dyn FnOnce() + Send>>,
    /// Optional dedicated OS thread this task is pinned to (`Plan.os_thread`).
    /// Not inherited by child `spawn`s.
    pub os_thread: Option<Arc<crate::os_thread::OsThreadHandle>>,
    /// Optional explicit task name from `baml.spawn.Plan.name` (for task reports).
    pub spawn_name: Option<Arc<str>>,
    /// Caller return PC (native stackful) or global site ID (stackless) at the
    /// `spawn` site, resolved lazily to a function name when `spawn_name` is `None`.
    pub spawn_pc: usize,
}

// SAFETY: A `BexTask` is migrated across `OSWorker` threads via Release/Acquire
// queue transfers; concurrent external reads synchronize via `state_and_gen` and `cancel`.
unsafe impl Send for BexTask {}
// SAFETY: Concurrent external access touches only atomic fields (`state_and_gen`, `io_notified`, `cancel`, `sched_next`).
unsafe impl Sync for BexTask {}

// Compile-time pinned byte offsets used by naked assembly in `switch.rs`.
pub const BEX_TASK_SP_OFFSET: usize = offset_of!(BexTask, sp);
pub const BEX_TASK_PARK_OP_OFFSET: usize = offset_of!(BexTask, park_op);
pub const BEX_TASK_SHIELDED_DEPTH_OFFSET: usize = offset_of!(BexTask, shielded_depth);
pub const BEX_TASK_PARK_VAL0_HDR_OFFSET: usize = offset_of!(BexTask, park_val0);
pub const BEX_TASK_PARK_VAL0_PAY_OFFSET: usize = offset_of!(BexTask, park_val0) + WORD_SIZE;
pub const BEX_TASK_PARK_ARG_OFFSET: usize = offset_of!(BexTask, park_arg);
pub const BEX_TASK_PARK_EXTRA_OFFSET: usize = offset_of!(BexTask, park_extra);
pub const BEX_TASK_BOOT_FN_OFFSET: usize = offset_of!(BexTask, boot_fn);
pub const BEX_TASK_BOOT_ARGS_PTR_OFFSET: usize = offset_of!(BexTask, boot_args_ptr);
pub const BEX_TASK_BOOT_ARG_COUNT_OFFSET: usize = offset_of!(BexTask, boot_arg_count);
pub const BEX_TASK_BOOT_FP_OFFSET: usize = offset_of!(BexTask, boot_fp);
pub const BEX_TASK_BOOT_OUT_OFFSET: usize = offset_of!(BexTask, boot_out);
pub const BEX_TASK_BOOT_RECEIVER_PAY_OFFSET: usize = offset_of!(BexTask, boot_receiver) + WORD_SIZE;
pub const BEX_TASK_PARK_DEADLINE_OFFSET: usize = offset_of!(BexTask, park_deadline_ns);
pub const BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET: usize = offset_of!(BexTask, boot_type_args_ptr);
pub const BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET: usize = offset_of!(BexTask, boot_type_arg_count);
pub const BEX_TASK_CURRENT_WORKER_OFFSET: usize = offset_of!(BexTask, current_worker);

// The naked stubs of the stackful model read these offsets; the stackless
// model has no such stubs, and on wasm32 the `usize` fields are 4 bytes.
#[cfg(not(stackless))]
const _: () = {
    assert!(align_of::<BexTask>() == 128);
    assert!(BEX_TASK_SP_OFFSET == 0);
    assert!(BEX_TASK_PARK_OP_OFFSET == 8);
    assert!(BEX_TASK_SHIELDED_DEPTH_OFFSET == 12);
    assert!(BEX_TASK_PARK_VAL0_HDR_OFFSET == 16);
    assert!(BEX_TASK_PARK_VAL0_PAY_OFFSET == 24);
    assert!(BEX_TASK_PARK_ARG_OFFSET == 32);
    assert!(BEX_TASK_PARK_EXTRA_OFFSET == 40);
    assert!(BEX_TASK_BOOT_FN_OFFSET == 48);
    assert!(BEX_TASK_BOOT_ARGS_PTR_OFFSET == 56);
    assert!(BEX_TASK_BOOT_ARG_COUNT_OFFSET == 64);
    assert!(BEX_TASK_BOOT_FP_OFFSET == 72);
    assert!(BEX_TASK_BOOT_OUT_OFFSET == 80);
    assert!(BEX_TASK_BOOT_RECEIVER_PAY_OFFSET == 104);
    assert!(BEX_TASK_PARK_DEADLINE_OFFSET == 112);
    assert!(BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET == 120);
    assert!(BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET == 128);
};

impl BexTask {
    fn new_free(slab_index: u32) -> Self {
        Self {
            sp: 0,
            park_op: PARK_OP_NONE,
            shielded_depth: 0,
            park_val0: Value::NULL,
            park_arg: 0,
            park_extra: 0,
            boot_fn: 0,
            boot_args_ptr: 0,
            boot_arg_count: 0,
            boot_fp: 0,
            boot_out: Value::NULL,
            boot_receiver: Value::NULL,
            park_deadline_ns: 0,
            boot_type_args_ptr: 0,
            boot_type_arg_count: 0,
            sched_next: AtomicPtr::new(ptr::null_mut()),
            state_and_gen: AtomicU64::new(pack_state_gen(TASK_FREE, 1)),
            slab_index,
            task_id: AtomicU64::new(0),
            embedder_data: AtomicU64::new(0),
            io_notified: AtomicBool::new(false),
            has_started: false,
            has_switch_frame: false,
            is_root: false,
            is_finalizer: false,
            in_finalizer_scope: false,
            active_finalizer_epoch: 0,
            switch_frame_has_result_value: false,
            gc_nursery_dirty: AtomicU8::new(2),
            parked_at: 0,
            telemetry_state: ptr::null_mut(),
            current_worker: ptr::null_mut(),
            saved_anchor_head: ptr::null_mut(),
            stack_limit: ptr::null_mut(),
            stack: None,
            future: Value::NULL,
            entry: Value::NULL,
            boot_args: Vec::new(),
            boot_type_args: Vec::new(),
            root_call: None,
            thrown_value: Value::NULL,
            thrown_context: Value::NULL,
            has_exception: 0,
            handling_ctx: Value::NULL,
            transfer_target: Value::NULL,
            transfer_ctx: Value::NULL,
            cancel: CancelNode::new(ptr::null_mut()),
            held_semaphores: Vec::new(),
            atomic_lock_depth: 0,
            active_wait: ActiveWait::None,
            cached_channel_waiter: None,
            active_async_op: ptr::null_mut(),
            next_free: ptr::null_mut(),
            resume: TaskResume::new(),
            on_done: None,
            os_thread: None,
            spawn_name: None,
            spawn_pc: 0,
        }
    }

    /// Loads the packed `(state, generation)` atomically.
    #[inline]
    pub fn state_and_gen(&self, order: Ordering) -> (u32, u32) {
        unpack_state_gen(self.state_and_gen.load(order))
    }

    /// Loads the current atomic lifecycle state (`TASK_FREE..TASK_DEAD`).
    #[inline]
    pub fn state(&self, order: Ordering) -> u32 {
        self.state_and_gen(order).0
    }

    /// Loads the current monotonic generation of this slab slot.
    #[inline]
    pub fn generation(&self, order: Ordering) -> u32 {
        self.state_and_gen(order).1
    }

    /// Updates only the lifecycle state bits while preserving the current generation.
    ///
    /// Caller must hold exclusive state-transition ownership of this task (or be
    /// reverting out of `TASK_PARKING` before `commit_park` succeeds).
    #[inline]
    pub fn set_state(&self, new_state: u32, order: Ordering) {
        let cur_gen = self.generation(Ordering::Relaxed);
        self.state_and_gen
            .store(pack_state_gen(new_state, cur_gen), order);
    }

    /// Returns the packed `(slab_index, generation)` handle for this task.
    #[inline]
    pub fn handle(&self) -> u64 {
        pack_task_handle(self.slab_index, self.generation(Ordering::Acquire))
    }

    /// Returns `true` if cancellation has been requested on this task's [`CancelNode`].
    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// Reads this task's uninterpreted embedder data word (`0` if unset).
    #[inline]
    pub fn embedder_data(&self) -> u64 {
        self.embedder_data.load(Ordering::Relaxed)
    }

    /// Sets this task's uninterpreted embedder data word.
    #[inline]
    pub fn set_embedder_data(&self, value: u64) {
        self.embedder_data.store(value, Ordering::Relaxed);
    }

    /// Copies the embedder data word from `parent` if non-null.
    #[inline]
    pub unsafe fn inherit_embedder_data(&self, parent: *const Self) {
        if !parent.is_null() {
            let val = unsafe { (*parent).embedder_data() };
            self.set_embedder_data(val);
        }
    }

    /// Writes `val` as the result the suspended call returns when this task
    /// resumes (`SwitchFrame.(res_hdr, res_pay)` on stackful, `resume.value` on
    /// stackless).
    ///
    /// # Safety
    /// The task must be suspended (and have a valid `SwitchFrame` on stackful).
    #[inline]
    pub unsafe fn set_switch_frame_result(&mut self, val: Value) {
        unsafe { task_exec::set_switch_frame_result(self, val) }
    }

    /// Writes raw scalar `(r0, r1)` as the result of a suspended scalar-return
    /// stub (such as `baml_rt_net_wait` or `PARK_OP_FINALIZER_NEXT`).
    ///
    /// # Safety
    /// The task must be suspended (and have a valid `SwitchFrame` on stackful).
    #[inline]
    pub unsafe fn set_switch_frame_raw_result(&mut self, r0: usize, r1: usize) {
        unsafe { task_exec::set_switch_frame_raw_result(self, r0, r1) }
    }

    /// Initializes `self.stack` with a sentinel frame record and initial
    /// [`SwitchFrame`] targeting `boot_trampoline_pc`.
    #[cfg(not(stackless))]
    pub fn init_stack(&mut self, stack: BexTaskStack, boot_trampoline_pc: usize) {
        let stack_hi = stack.stack_hi() as usize;
        let stack_limit = stack.stack_limit();
        debug_assert!(stack_hi.is_multiple_of(16));

        // 16-byte sentinel frame record `[saved_fp = 0, saved_lr = 0]` at `stack_hi - 16`.
        let boot_fp = stack_hi - 16;
        // SAFETY: `boot_fp..boot_fp+16` lies at the top of the newly acquired `stack`.
        unsafe {
            *(boot_fp as *mut usize) = 0;
            *((boot_fp + WORD_SIZE) as *mut usize) = 0;
        }

        // Initial SwitchFrame immediately below the sentinel record.
        let frame_sp = boot_fp - SWITCH_FRAME_SIZE;
        debug_assert!(frame_sp.is_multiple_of(16));
        #[allow(unused_mut)]
        let mut frame = SwitchFrame {
            saved_fp: boot_fp,
            ret_pc: boot_trampoline_pc,
            ..SwitchFrame::default()
        };
        #[cfg(target_arch = "aarch64")]
        {
            frame.x19 = ptr::from_mut(self) as usize;
        }
        #[cfg(target_arch = "x86_64")]
        {
            frame.rbx = ptr::from_mut(self) as usize;
            // Default SSE MXCSR (0x1F80: all exceptions masked) | x87 FCW (0x037F).
            frame.fp_ctrl = (0x1F80u64 << 32) | 0x037Fu64;
        }
        // SAFETY: `frame_sp` is 16-byte aligned and within `stack`.
        unsafe {
            ptr::write(frame_sp as *mut SwitchFrame, frame);
        }

        self.sp = frame_sp;
        self.boot_fp = boot_fp;
        self.stack_limit = stack_limit;
        self.stack = Some(stack);
        self.has_switch_frame = true;
        self.switch_frame_has_result_value = false;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    /// Stackless model: gives the task `stack`. The task has no frames yet
    /// (`sp == 0`); `boot_fp` is the stack base its frames grow down from and
    /// `stack_limit` the lowest address a frame may use.
    #[cfg(stackless)]
    pub fn init_stack(&mut self, stack: BexTaskStack) {
        let stack_hi = stack.stack_hi() as usize;
        debug_assert!(stack_hi.is_multiple_of(16));
        self.sp = 0;
        self.boot_fp = stack_hi;
        self.stack_limit = stack.stack_limit();
        self.stack = Some(stack);
        self.has_switch_frame = false;
        self.switch_frame_has_result_value = false;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    /// Resets all per-invocation fields before returning this slab slot to the free list.
    pub fn reset_for_reuse(&mut self) {
        self.sp = 0;
        self.park_op = PARK_OP_NONE;
        self.shielded_depth = 0;
        self.park_val0 = Value::NULL;
        self.park_arg = 0;
        self.park_extra = 0;
        self.boot_fn = 0;
        self.boot_args_ptr = 0;
        self.boot_arg_count = 0;
        self.boot_fp = 0;
        self.boot_out = Value::NULL;
        self.boot_receiver = Value::NULL;
        self.park_deadline_ns = 0;
        self.boot_type_args_ptr = 0;
        self.boot_type_arg_count = 0;
        self.sched_next.store(ptr::null_mut(), Ordering::Relaxed);
        self.task_id.store(0, Ordering::Relaxed);
        self.embedder_data.store(0, Ordering::Relaxed);
        self.io_notified.store(false, Ordering::Relaxed);
        self.has_started = false;
        self.has_switch_frame = false;
        self.is_root = false;
        self.is_finalizer = false;
        self.in_finalizer_scope = false;
        self.active_finalizer_epoch = 0;
        self.switch_frame_has_result_value = false;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
        self.parked_at = 0;
        self.telemetry_state = ptr::null_mut();
        self.current_worker = ptr::null_mut();
        self.saved_anchor_head = ptr::null_mut();
        self.stack_limit = ptr::null_mut();
        self.future = Value::NULL;
        self.entry = Value::NULL;
        self.boot_args.clear();
        self.boot_type_args.clear();
        self.root_call = None;
        self.thrown_value = Value::NULL;
        self.thrown_context = Value::NULL;
        self.has_exception = 0;
        self.handling_ctx = Value::NULL;
        self.transfer_target = Value::NULL;
        self.transfer_ctx = Value::NULL;
        self.held_semaphores.clear();
        self.atomic_lock_depth = 0;
        self.active_wait = ActiveWait::None;
        self.cached_channel_waiter = None;
        self.active_async_op = ptr::null_mut();
        self.resume.reset();
        self.os_thread = None;
        self.spawn_name = None;
        self.spawn_pc = 0;
    }
}

// ============================================================================
// Lock-Free Two-Level BexTaskSlab (256 Tasks/Chunk × 4096 Chunks = 1,048,576)
// ============================================================================

/// Number of [`BexTask`]s per non-moving heap chunk (`1 << 8`).
pub const TASKS_PER_SLAB: usize = 256;

/// Maximum number of chunks in [`BexTaskSlab`] (`4096 × 256 = 1,048,576` concurrent tasks).
pub const MAX_TASK_SLAB_CHUNKS: usize = 4096;

/// Per-`OSWorker` local `BexTask` freelist capacity (zero mutexes on hot churn).
pub const LOCAL_TASK_CACHE_CAP: usize = 64;

/// Batch size moved between per-`OSWorker` local freelist and central [`BexTaskSlab`].
pub const LOCAL_TASK_CACHE_BATCH: usize = 32;

struct CentralFreeList {
    head: *mut BexTask,
    count: usize,
}

// SAFETY: Accessed exclusively while holding `BexTaskSlab::central_free`.
unsafe impl Send for CentralFreeList {}

/// Lock-free two-level chunk directory owning all [`BexTask`] allocations.
///
/// - [`Self::get_by_index`] and [`Self::visit_gc_roots`] are **100% lock-free**
///   (reading `chunks[idx >> 8].load(Acquire)` and `chunk_count.load(Acquire)`).
/// - Per-`OSWorker` `local_free_tasks` caches (cap 64, batch-32 refill/spill)
///   serve hot `spawn`/completion churn with **zero mutexes and zero atomics**.
pub struct BexTaskSlab {
    /// Fixed-size directory of append-only non-moving 256-task chunks (32 KiB boxed).
    chunks: Box<[AtomicPtr<[BexTask; TASKS_PER_SLAB]>; MAX_TASK_SLAB_CHUNKS]>,
    /// Number of populated chunk entries in `chunks[0..chunk_count]`.
    chunk_count: AtomicUsize,
    /// Cold central free list & chunk-growth lock (touched only on batch-32 refill/spill).
    central_free: Mutex<CentralFreeList>,
    /// Count of currently active (non-`TASK_FREE`) tasks (for leak diagnostics).
    live_count: AtomicUsize,
}

// SAFETY: Chunks are append-only non-moving heap boxes freed only in `Drop`.
unsafe impl Send for BexTaskSlab {}
// SAFETY: Readers use Acquire loads on `chunks`/`chunk_count`; free-list mutations use `central_free`.
unsafe impl Sync for BexTaskSlab {}

impl BexTaskSlab {
    /// Creates an empty two-level slab allocator (chunks allocate lazily on demand).
    pub fn new() -> Self {
        let chunks: Box<[AtomicPtr<[BexTask; TASKS_PER_SLAB]>; MAX_TASK_SLAB_CHUNKS]> =
            vec![(); MAX_TASK_SLAB_CHUNKS]
                .into_iter()
                .map(|()| AtomicPtr::new(ptr::null_mut()))
                .collect::<Vec<_>>()
                .into_boxed_slice()
                .try_into()
                .unwrap_or_else(|_| panic!("exact MAX_TASK_SLAB_CHUNKS length"));
        Self {
            chunks,
            chunk_count: AtomicUsize::new(0),
            central_free: Mutex::new(CentralFreeList {
                head: ptr::null_mut(),
                count: 0,
            }),
            live_count: AtomicUsize::new(0),
        }
    }

    fn grow_chunk_locked(&self, guard: &mut CentralFreeList) -> Option<()> {
        let chunk_idx = self.chunk_count.load(Ordering::Relaxed);
        if chunk_idx >= MAX_TASK_SLAB_CHUNKS {
            return None;
        }
        let base_idx = u32::try_from(chunk_idx * TASKS_PER_SLAB).ok()?;
        // Allocate directly on the heap via `Box::new_uninit` so `[BexTask; 256]`
        // (~160 KiB) is NEVER materialized on a caller's small `BexTaskStack`
        // (critical for direct-call `baml_rt_spawn_closure` / `baml_rt_spawn_plan_direct`).
        let mut uninit: Box<std::mem::MaybeUninit<[BexTask; TASKS_PER_SLAB]>> = Box::new_uninit();
        let base_ptr = uninit.as_mut_ptr().cast::<BexTask>();
        for i in 0..TASKS_PER_SLAB {
            // SAFETY: `base_ptr.add(i)` is a valid uninitialized element inside `uninit`.
            unsafe {
                ptr::write(
                    base_ptr.add(i),
                    BexTask::new_free(base_idx + u32::try_from(i).unwrap()),
                );
            }
        }
        // SAFETY: Every element `0..TASKS_PER_SLAB` was initialized above.
        let chunk: Box<[BexTask; TASKS_PER_SLAB]> = unsafe { uninit.assume_init() };
        let chunk_raw = Box::into_raw(chunk);
        // Bind each task's `cancel.owner_task` and link into central free list BEFORE publishing chunk!
        for i in (0..TASKS_PER_SLAB).rev() {
            // SAFETY: Exclusively owned newly allocated chunk.
            unsafe {
                let task_ptr = &raw mut (*chunk_raw)[i];
                (*task_ptr).cancel.set_owner_task(task_ptr);
                (*task_ptr).next_free = guard.head;
                guard.head = task_ptr;
            }
        }
        guard.count += TASKS_PER_SLAB;
        // Release publishes initialized chunk to lock-free `get_by_index` & STW `visit_gc_roots`.
        self.chunks[chunk_idx].store(chunk_raw, Ordering::Release);
        self.chunk_count.store(chunk_idx + 1, Ordering::Release);
        Some(())
    }

    #[inline]
    unsafe fn activate_slot(&self, task_ptr: *mut BexTask) -> *mut BexTask {
        debug_assert!(!task_ptr.is_null());
        // SAFETY: Caller popped `task_ptr` exclusively from a free list.
        unsafe {
            (*task_ptr).next_free = ptr::null_mut();
            (*task_ptr).task_id.store(0, Ordering::Relaxed);
            (*task_ptr).embedder_data.store(0, Ordering::Relaxed);
            let (_, prev_gen) = (*task_ptr).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task_ptr).cancel.activate(next_gen);
            // Release publishes fresh `TASK_RUNNABLE` state and `next_gen`.
            (*task_ptr)
                .state_and_gen
                .store(pack_state_gen(TASK_RUNNABLE, next_gen), Ordering::Release);
        }
        self.live_count.fetch_add(1, Ordering::Relaxed);
        task_ptr
    }

    #[inline]
    unsafe fn deactivate_slot(&self, task: *mut BexTask) {
        debug_assert!(!task.is_null());
        // SAFETY: Caller holds exclusive ownership of `TASK_DEAD` slot `task`.
        unsafe {
            let (_, prev_gen) = (*task).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task).reset_for_reuse();
            // Release publishes `TASK_FREE` and bumped generation so STW GC skips this slot.
            (*task)
                .state_and_gen
                .store(pack_state_gen(TASK_FREE, next_gen), Ordering::Release);
        }
        self.live_count.fetch_sub(1, Ordering::Relaxed);
    }

    /// Fallibly allocates a [`BexTask`] slot in `TASK_RUNNABLE` state from the central pool.
    /// Returns `None` if all `MAX_TASK_SLAB_CHUNKS * TASKS_PER_SLAB` slots are in use.
    pub fn try_allocate(&self) -> Option<*mut BexTask> {
        let task_ptr = {
            let mut guard = self.central_free.lock().unwrap();
            if guard.head.is_null() {
                self.grow_chunk_locked(&mut guard)?;
            }
            let ptr = guard.head;
            // SAFETY: `guard.head` is non-null and protected by `central_free`.
            guard.head = unsafe { (*ptr).next_free };
            guard.count -= 1;
            ptr
        };
        // SAFETY: Exclusively popped from `central_free`.
        Some(unsafe { self.activate_slot(task_ptr) })
    }

    /// Allocates a [`BexTask`] slot in `TASK_RUNNABLE` state from the central pool.
    pub fn allocate(&self) -> *mut BexTask {
        self.try_allocate()
            .expect("BexTaskSlab exhausted (> 1,048,576 concurrent tasks)")
    }

    /// Fallible per-`OSWorker` fast-path allocation using `local` freelist (cap 64, batch-32 refill).
    #[inline]
    pub fn try_allocate_for_worker(&self, local: &mut Vec<*mut BexTask>) -> Option<*mut BexTask> {
        let task_ptr = if let Some(ptr) = local.pop() {
            ptr
        } else {
            let mut guard = self.central_free.lock().unwrap();
            if guard.count < LOCAL_TASK_CACHE_BATCH
                && self.grow_chunk_locked(&mut guard).is_none()
                && guard.count == 0
            {
                return None;
            }
            let take = LOCAL_TASK_CACHE_BATCH.min(guard.count);
            for _ in 0..take {
                let p = guard.head;
                // SAFETY: `take <= guard.count`, so `p` is non-null.
                guard.head = unsafe { (*p).next_free };
                unsafe { (*p).next_free = ptr::null_mut() };
                guard.count -= 1;
                local.push(p);
            }
            local.pop()?
        };
        // SAFETY: Exclusively popped from `local` or `central_free`.
        Some(unsafe { self.activate_slot(task_ptr) })
    }

    /// Per-`OSWorker` fast-path allocation using `local` freelist (cap 64, batch-32 refill).
    #[inline]
    pub fn allocate_for_worker(&self, local: &mut Vec<*mut BexTask>) -> *mut BexTask {
        self.try_allocate_for_worker(local)
            .expect("BexTaskSlab exhausted (> 1,048,576 concurrent tasks)")
    }

    /// Returns a `TASK_DEAD` slot back to the central free list (`TASK_DEAD -> TASK_FREE`).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `task` (`state == TASK_DEAD`),
    /// after releasing its stack and finishing its [`CancelNode`].
    pub unsafe fn free(&self, task: *mut BexTask) {
        // SAFETY: Caller guarantees exclusive ownership of `task`.
        unsafe { self.deactivate_slot(task) };
        let mut guard = self.central_free.lock().unwrap();
        // SAFETY: Protected by `central_free`.
        unsafe { (*task).next_free = guard.head };
        guard.head = task;
        guard.count += 1;
    }

    /// Per-`OSWorker` fast-path free into `local` freelist (cap 64, batch-32 spill).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `task` (`state == TASK_DEAD`).
    #[inline]
    pub unsafe fn free_for_worker(&self, local: &mut Vec<*mut BexTask>, task: *mut BexTask) {
        // SAFETY: Caller guarantees exclusive ownership of `task`.
        unsafe { self.deactivate_slot(task) };
        if local.len() >= LOCAL_TASK_CACHE_CAP {
            self.spill_worker_cache(local, LOCAL_TASK_CACHE_BATCH);
        }
        local.push(task);
    }

    /// Spills `count` cached `TASK_FREE` slots from an `OSWorker`'s local freelist
    /// back to `central_free` under one lock acquisition.
    pub fn spill_worker_cache(&self, local: &mut Vec<*mut BexTask>, count: usize) {
        let take = count.min(local.len());
        if take == 0 {
            return;
        }
        let mut guard = self.central_free.lock().unwrap();
        for _ in 0..take {
            if let Some(p) = local.pop() {
                // SAFETY: `p` is `TASK_FREE` and exclusively owned by `local`.
                unsafe { (*p).next_free = guard.head };
                guard.head = p;
                guard.count += 1;
            }
        }
    }

    /// 100% lock-free lookup of `*mut BexTask` by its dense `slab_index`
    /// (returns null if out of range or not yet allocated).
    #[inline]
    pub fn get_by_index(&self, slab_index: u32) -> *mut BexTask {
        let idx = slab_index as usize;
        let chunk_idx = idx >> 8;
        if chunk_idx >= MAX_TASK_SLAB_CHUNKS {
            return ptr::null_mut();
        }
        // Acquire pairs with `grow_chunk_locked`'s Release store of the initialized chunk.
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        if chunk_ptr.is_null() {
            return ptr::null_mut();
        }
        let elem_idx = idx & (TASKS_PER_SLAB - 1);
        // SAFETY: `chunk_ptr` is a non-moving `[BexTask; 256]` valid for the slab's lifetime.
        unsafe { &raw mut (*chunk_ptr)[elem_idx] }
    }

    /// Returns the number of currently active (non-`TASK_FREE`) [`BexTask`]s.
    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count.load(Ordering::Acquire)
    }

    /// Lock-free Stop-The-World traversal over every live (non-`TASK_FREE`,
    /// non-`TASK_DEAD`) [`BexTask`] slot.
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World while all `OSWorker`s are stopped.
    pub(crate) unsafe fn for_each_live_task(&self, mut f: impl FnMut(*mut BexTask)) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].load(Ordering::Acquire);
            if chunk_ptr.is_null() {
                continue;
            }
            for i in 0..TASKS_PER_SLAB {
                // SAFETY: `chunk_ptr` points to a valid `[BexTask; 256]`; STW holds exclusive world.
                let task = unsafe { &raw mut (*chunk_ptr)[i] };
                let state = unsafe { (*task).state(Ordering::Relaxed) };
                if state == TASK_FREE || state == TASK_DEAD {
                    continue;
                }
                f(task);
            }
        }
    }

    /// Lock-free Stop-The-World GC root traversal across every active (non-`TASK_FREE`) [`BexTask`].
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all `OSWorker`s are stopped.
    pub unsafe fn visit_gc_roots(&self, stack_maps: &StackMaps, visitor: &mut dyn RootVisitor) {
        // Acquire pairs with `grow_chunk_locked`'s Release store; acquires ZERO locks!
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].load(Ordering::Acquire);
            if chunk_ptr.is_null() {
                continue;
            }
            for i in 0..TASKS_PER_SLAB {
                // SAFETY: `chunk_ptr` points to a valid `[BexTask; 256]`; STW holds exclusive world.
                let task = unsafe { &raw mut (*chunk_ptr)[i] };
                let state = unsafe { (*task).state(Ordering::Relaxed) };
                if state == TASK_FREE {
                    continue;
                }
                // SAFETY: Non-free task visited during STW GC.
                unsafe { visit_single_task_roots(task, stack_maps, visitor) };
            }
        }
    }

    /// Drops any unfinished [`RootCall`] boxes still stored in slab slots after
    /// all workers have stopped (e.g. during embedder shutdown).
    ///
    /// # Safety
    /// Must only be called when no scheduler worker is executing tasks concurrently.
    pub unsafe fn drop_pending_root_calls(&self) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].load(Ordering::Acquire);
            if chunk_ptr.is_null() {
                continue;
            }
            for i in 0..TASKS_PER_SLAB {
                let task = unsafe { &raw mut (*chunk_ptr)[i] };
                let _ = unsafe { (*task).root_call.take() };
            }
        }
    }

    /// Drops any BEP-092 `active_async_op` chains still attached to non-free
    /// tasks during scheduler teardown so boxed Rust futures run their `Drop`.
    ///
    /// # Safety
    /// Must only be called during scheduler teardown after all workers have
    /// stopped and the scheduler's GC root visitor has been unregistered.
    pub unsafe fn drain_active_async_ops(
        &mut self,
        drop_op: unsafe extern "C" fn(*mut bex2_abi::OSWorker, *mut c_void),
    ) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].load(Ordering::Acquire);
            if chunk_ptr.is_null() {
                continue;
            }
            for i in 0..TASKS_PER_SLAB {
                let task = unsafe { &raw mut (*chunk_ptr)[i] };
                if unsafe { (*task).state(Ordering::Relaxed) } == TASK_FREE {
                    continue;
                }
                loop {
                    let op_ptr = unsafe { (*task).active_async_op };
                    if op_ptr.is_null() {
                        break;
                    }
                    // SAFETY: `drop_op` unlinks `op_ptr` from `task.active_async_op`
                    // (advancing to `prev_op`) and drops the `NativeAsyncOp`.
                    unsafe { drop_op(ptr::null_mut(), op_ptr) };
                }
            }
        }
    }
}

impl Drop for BexTaskSlab {
    fn drop(&mut self) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].swap(ptr::null_mut(), Ordering::AcqRel);
            if !chunk_ptr.is_null() {
                // SAFETY: `BexTaskSlab::drop` runs only after all `OSWorker`s have joined
                // and `SchedulerWakeGate` has closed; each chunk was created by `Box::into_raw`.
                unsafe { drop(Box::from_raw(chunk_ptr)) };
            }
        }
    }
}

impl Default for BexTaskSlab {
    fn default() -> Self {
        Self::new()
    }
}

/// Walks all GC roots owned by a single non-`TASK_FREE` [`BexTask`].
unsafe fn visit_single_task_roots(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    unsafe {
        // 1. Always visit task-owned heap Values (even for `TASK_RUNNING` or `TASK_DEAD`
        // tasks, because `future`, `entry`, `boot_out`, `boot_receiver`, `park_val0`, and
        // `thrown_{value,context}` live on `BexTask`; `thrown_*` are cleared on `BexTask`
        // while actively running on an `OSWorker`).
        visitor.visit_value(&raw mut (*task).future, false);
        visitor.visit_value(&raw mut (*task).entry, false);
        for arg in &mut (*task).boot_args {
            visitor.visit_value(ptr::from_mut(arg), false);
        }
        for ty_arg in &mut (*task).boot_type_args {
            visitor.visit_value(ptr::from_mut(ty_arg), false);
        }
        visitor.visit_value(&raw mut (*task).park_val0, false);
        visitor.visit_value(&raw mut (*task).boot_out, false);
        visitor.visit_value(&raw mut (*task).boot_receiver, false);
        visitor.visit_value(&raw mut (*task).thrown_value, false);
        visitor.visit_value(&raw mut (*task).thrown_context, false);
        visitor.visit_value(&raw mut (*task).handling_ctx, false);
        visitor.visit_value(&raw mut (*task).transfer_target, false);
        visitor.visit_value(&raw mut (*task).transfer_ctx, false);
        bex2_abi::visit_active_async_op_roots((*task).active_async_op, visitor);
        if let ActiveWait::ChannelWait {
            channel, waiter, ..
        } = &(*task).active_wait
        {
            channel.visit_waiter_gc_roots(waiter, visitor);
        }

        task_exec::visit_suspended_stack(task, stack_maps, visitor);
    }
}

#[cfg(stackless)]
mod task_exec {
    use std::sync::atomic::Ordering;

    use bex2_heap::{RootVisitor, StackMaps};
    use bex2_heap_types::Value;

    use super::BexTask;

    /// Stackless per-task resume state: holds the boxed `Value` or raw scalar
    /// delivered to the top resumed frame.
    pub struct TaskResume {
        value: Value,
        raw: usize,
    }

    impl Default for TaskResume {
        fn default() -> Self {
            Self::new()
        }
    }

    impl TaskResume {
        #[inline]
        pub const fn new() -> Self {
            Self {
                value: Value::NULL,
                raw: 0,
            }
        }

        #[inline]
        pub fn reset(&mut self) {
            self.value = Value::NULL;
            self.raw = 0;
        }

        #[inline]
        pub fn take_value(&mut self) -> Value {
            let v = self.value;
            self.reset();
            v
        }

        #[inline]
        pub fn take_raw(&mut self) -> usize {
            let r = self.raw;
            self.reset();
            r
        }
    }

    #[inline]
    pub(super) unsafe fn set_switch_frame_result(task: &mut BexTask, val: Value) {
        task.resume.value = val;
        task.resume.raw = 0;
        task.switch_frame_has_result_value = true;
        task.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    #[inline]
    pub(super) unsafe fn set_switch_frame_raw_result(task: &mut BexTask, r0: usize, _r1: usize) {
        task.resume.value = Value::int(r0 as i64);
        task.resume.raw = r0;
        task.switch_frame_has_result_value = false;
    }

    pub(super) unsafe fn visit_suspended_stack(
        task: *mut BexTask,
        _stack_maps: &StackMaps,
        visitor: &mut dyn RootVisitor,
    ) {
        unsafe {
            visitor.visit_value(&raw mut (*task).resume.value, false);
            if !(*task).has_switch_frame {
                return;
            }
            let dirty = (*task).gc_nursery_dirty.load(Ordering::Relaxed);
            if visitor.is_minor_gc() && dirty == 0 {
                return;
            }
            let sp = (*task).sp;
            if sp != 0 {
                bex2_heap::walk_frame_stack(sp, (*task).boot_fp, visitor);
            }
            if visitor.is_minor_gc() {
                (*task)
                    .gc_nursery_dirty
                    .store(dirty.saturating_sub(1), Ordering::Relaxed);
            } else {
                (*task).gc_nursery_dirty.store(0, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(not(stackless))]
mod task_exec {
    use std::sync::atomic::Ordering;

    use bex2_heap::{RootVisitor, StackMaps};
    use bex2_heap_types::Value;

    use super::{BexTask, SWITCH_FRAME_SIZE, SwitchFrame, walk_compiled_segment};

    /// Zero-sized on stackful targets (results live inside the on-stack [`SwitchFrame`]).
    #[derive(Default)]
    pub struct TaskResume;

    impl TaskResume {
        #[inline]
        pub const fn new() -> Self {
            Self
        }

        #[inline]
        pub fn reset(&mut self) {}
    }

    #[inline]
    pub(super) unsafe fn set_switch_frame_result(task: &mut BexTask, val: Value) {
        debug_assert!(task.has_switch_frame && task.sp != 0);
        let frame = unsafe { &mut *(task.sp as *mut SwitchFrame) };
        frame.set_result(val);
        task.switch_frame_has_result_value = true;
        task.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    #[inline]
    pub(super) unsafe fn set_switch_frame_raw_result(task: &mut BexTask, r0: usize, r1: usize) {
        debug_assert!(task.has_switch_frame && task.sp != 0);
        let frame = unsafe { &mut *(task.sp as *mut SwitchFrame) };
        frame.res_hdr = r0 as u64;
        frame.res_pay = r1 as u64;
        task.switch_frame_has_result_value = false;
    }

    pub(super) unsafe fn visit_suspended_stack(
        task: *mut BexTask,
        stack_maps: &StackMaps,
        visitor: &mut dyn RootVisitor,
    ) {
        unsafe {
            if !(*task).has_switch_frame {
                return;
            }
            let dirty = (*task).gc_nursery_dirty.load(Ordering::Relaxed);
            if visitor.is_minor_gc() && dirty == 0 {
                #[cfg(feature = "gc_verifier")]
                super::verify_parked_task_has_no_nursery_refs(task, stack_maps, visitor);
                return;
            }
            let sp = (*task).sp;
            if sp == 0 {
                return;
            }
            let frame = &mut *(sp as *mut SwitchFrame);
            if (*task).switch_frame_has_result_value {
                let mut val = frame.result_value();
                visitor.visit_value(&raw mut val, false);
                frame.set_result(val);
            }
            let top_seg = (*task).saved_anchor_head;
            let top_stop_fp = if !top_seg.is_null() {
                (*top_seg).stop_fp.get()
            } else {
                (*task).boot_fp
            };
            walk_compiled_segment(
                stack_maps,
                sp + SWITCH_FRAME_SIZE,
                frame.ret_pc,
                frame.saved_fp,
                top_stop_fp,
                visitor,
            );
            if !top_seg.is_null() {
                let mut seg = (*top_seg).prev.get().cast_const();
                while !seg.is_null() {
                    walk_compiled_segment(
                        stack_maps,
                        (*seg).anchor_sp.get(),
                        (*seg).anchor_pc.get(),
                        (*seg).anchor_fp.get(),
                        (*seg).stop_fp.get(),
                        visitor,
                    );
                    seg = (*seg).prev.get().cast_const();
                }
            }
            if visitor.is_minor_gc() {
                (*task)
                    .gc_nursery_dirty
                    .store(dirty.saturating_sub(1), Ordering::Relaxed);
            } else {
                (*task).gc_nursery_dirty.store(0, Ordering::Relaxed);
            }
        }
    }
}

pub use task_exec::TaskResume;

/// Read-only `gc_verifier` check that proves a skipped suspended [`BexTask`]
/// (`gc_nursery_dirty == 0`) truly contains zero Nursery pointers in its
/// `SwitchFrame` or compiled stack frames.
#[cfg(all(feature = "gc_verifier", not(stackless)))]
unsafe fn verify_parked_task_has_no_nursery_refs(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    parent_visitor: &dyn RootVisitor,
) {
    struct VerifyNoNurseryVisitor<'a> {
        parent: &'a dyn RootVisitor,
        slab_index: u32,
    }
    impl RootVisitor for VerifyNoNurseryVisitor<'_> {
        unsafe fn visit_word(&mut self, slot: *mut usize) {
            let addr = unsafe { *slot };
            assert!(
                !self.parent.is_nursery_addr(addr),
                "gc_verifier: skipped BexTask(slab={}) with gc_nursery_dirty==0 still holds Nursery word pointer {addr:#x} at {slot:p}!",
                self.slab_index,
            );
        }

        unsafe fn visit_value(&mut self, slot: *mut Value, _in_frame: bool) {
            let val = unsafe { *slot };
            if let Some(obj) = val.as_ptr() {
                let addr = obj.addr().as_ptr() as usize;
                assert!(
                    !self.parent.is_nursery_addr(addr),
                    "gc_verifier: skipped BexTask(slab={}) with gc_nursery_dirty==0 still holds Nursery Value pointer {addr:#x} at {slot:p}!",
                    self.slab_index,
                );
            }
        }
    }

    unsafe {
        let sp = (*task).sp;
        if sp == 0 {
            return;
        }
        let mut checker = VerifyNoNurseryVisitor {
            parent: parent_visitor,
            slab_index: (*task).slab_index,
        };
        let frame = &*(sp as *const SwitchFrame);
        if (*task).switch_frame_has_result_value {
            let mut val = frame.result_value();
            checker.visit_value(&raw mut val, false);
        }
        let top_seg = (*task).saved_anchor_head;
        let top_stop_fp = if !top_seg.is_null() {
            (*top_seg).stop_fp.get()
        } else {
            (*task).boot_fp
        };
        walk_compiled_segment(
            stack_maps,
            sp + SWITCH_FRAME_SIZE,
            frame.ret_pc,
            frame.saved_fp,
            top_stop_fp,
            &mut checker,
        );
        if !top_seg.is_null() {
            let mut seg = (*top_seg).prev.get().cast_const();
            while !seg.is_null() {
                walk_compiled_segment(
                    stack_maps,
                    (*seg).anchor_sp.get(),
                    (*seg).anchor_pc.get(),
                    (*seg).anchor_fp.get(),
                    (*seg).stop_fp.get(),
                    &mut checker,
                );
                seg = (*seg).prev.get().cast_const();
            }
        }
    }
}

/// Walks one contiguous chain of compiled BAML frames from `(sp, pc, fp)` up to `stop_fp`.
#[cfg(not(stackless))]
unsafe fn walk_compiled_segment(
    stack_maps: &StackMaps,
    mut sp: usize,
    mut pc: usize,
    mut fp: usize,
    stop_fp: usize,
    visitor: &mut dyn RootVisitor,
) {
    if fp == 0 {
        return;
    }
    while fp != 0 && fp != stop_fp {
        if let Some(entries) = stack_maps.slots(pc) {
            for &entry in entries {
                let entry = entry as usize;
                if entry & STACK_MAP_VALUE == 0 {
                    unsafe { visitor.visit_word((sp + entry) as *mut usize) };
                } else {
                    unsafe {
                        visitor.visit_value((sp + (entry & !STACK_MAP_VALUE)) as *mut Value, true);
                    }
                }
            }
        }
        sp = fp + 2 * WORD_SIZE;
        pc = unsafe { *((fp + WORD_SIZE) as *const usize) };
        fp = unsafe { *(fp as *const usize) };
    }
}

const _: () = assert!(VALUE_SIZE == 16);
