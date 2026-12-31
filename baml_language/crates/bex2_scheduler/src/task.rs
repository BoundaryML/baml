use std::{
    cell::UnsafeCell,
    ffi::c_void,
    future::Future,
    mem::{ManuallyDrop, align_of, offset_of, size_of, take},
    pin::Pin,
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering},
    },
    task::{Context, RawWaker, RawWakerVTable, Waker},
};

#[cfg(not(stackless))]
use bex2_abi::STACK_MAP_VALUE;
use bex2_abi::{
    AnchorSegment, OSWorker, TrampolineFn, VALUE_SIZE, WORD_SIZE, WorkerRuntimeHeader,
    value_from_parts, value_to_parts,
};
use bex2_heap::{RootVisitor, StackMaps};
use bex2_heap_types::Value;

#[cfg(not(stackless))]
use crate::stack::BexTaskStack;
#[cfg(stackless)]
use crate::task_stack::BexTaskStack;
use crate::{
    future::WaiterNode,
    park::TimerHandle,
    scheduler::SchedulerWakeGate,
    sync::{CancelNode, ChannelWaiter, Ticket},
    sync_primitives::{AtomicPtr as LinkPtr, AtomicU32, AtomicU64 as TaskState, WakeFlag},
};

pub const TASK_FREE: u32 = 0;
pub const TASK_RUNNABLE: u32 = 1;
pub const TASK_RUNNING: u32 = 2;
/// Task has returned to `worker.scheduler_sp` and is registering a waiter / timer / IO op.
pub const TASK_PARKING: u32 = 3;
pub const TASK_PARKED: u32 = 4;
/// A concurrent wakeup raced while the task was `TASK_PARKING`; it must self-resume.
pub const TASK_NOTIFIED: u32 = 5;
pub const TASK_DEAD: u32 = 6;

/// Packs `(state: u32, generation: u32)` into a single 64-bit word stored in
/// [`BexTask::state_and_gen`] so `Scheduler::wake_task` atomically
/// checks generation and transitions state in one 64-bit CAS (zero TOCTOU / ABA).
#[inline]
pub const fn pack_state_gen(state: u32, generation: u32) -> u64 {
    ((generation as u64) << 32) | (state as u64)
}

#[inline]
pub const fn unpack_state_gen(packed: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let state = (packed & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (packed >> 32) as u32;
    (state, generation)
}

pub const PARK_OP_NONE: u32 = 0;
pub const PARK_OP_COMPLETE: u32 = 1;
pub const PARK_OP_AWAIT_SLOW: u32 = 4;
pub const PARK_OP_AWAIT_ANY: u32 = 5;
pub const PARK_OP_SLEEP: u32 = 6;
pub const PARK_OP_YIELD: u32 = 8;
pub const PARK_OP_ATOMIC_WAIT: u32 = 9;
pub const PARK_OP_SEMAPHORE_WAIT: u32 = 10;
pub const PARK_OP_ASYNC_AWAIT: u32 = 11;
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
    pub const NONE: Self = Self {
        ptr: ptr::null_mut(),
        generation: 0,
    };

    #[inline]
    pub const fn new(ptr: *mut BexTask, generation: u32) -> Self {
        Self { ptr, generation }
    }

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

#[inline]
pub const fn pack_task_handle(task_index: u32, generation: u32) -> u64 {
    pack_state_gen(task_index, generation)
}

#[inline]
pub const fn unpack_task_handle(handle: u64) -> (u32, u32) {
    unpack_state_gen(handle)
}

pub const RUN_ITEM_TAG_NATIVE_FUTURE: usize = 1;

/// Pointer-tagged runnable work item carried in every `OSWorker`'s `next_run_item`,
/// 256-slot [`crate::ChaseLevDeque`], and the global queue.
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
    #[inline]
    pub fn from_bex_task(task: *mut BexTask) -> Self {
        debug_assert!(!task.is_null());
        debug_assert_eq!((task as usize) & RUN_ITEM_TAG_NATIVE_FUTURE, 0);
        Self(task.cast::<u8>())
    }

    #[inline]
    pub fn from_native_future(nf: *mut NativeFutureTask) -> Self {
        debug_assert!(!nf.is_null());
        debug_assert_eq!((nf as usize) & RUN_ITEM_TAG_NATIVE_FUTURE, 0);
        Self(nf.cast::<u8>().map_addr(|a| a | RUN_ITEM_TAG_NATIVE_FUTURE))
    }

    #[inline]
    pub fn from_raw(raw: *mut u8) -> Option<Self> {
        if raw.is_null() { None } else { Some(Self(raw)) }
    }

    #[inline]
    pub const fn into_raw(self) -> *mut u8 {
        self.0
    }

    #[inline]
    pub fn is_native_future(self) -> bool {
        (self.0 as usize & RUN_ITEM_TAG_NATIVE_FUTURE) != 0
    }

    #[inline]
    pub fn as_bex_task(self) -> Option<*mut BexTask> {
        if self.is_native_future() {
            None
        } else {
            Some(self.0.cast::<BexTask>())
        }
    }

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

    /// The link to the item below this one in the intake of [`crate::GlobalQueue`].
    ///
    /// # Safety
    /// The caller must own the item, which keeps the task alive.
    #[inline]
    pub(crate) unsafe fn next_queued<'a>(self) -> &'a LinkPtr<u8> {
        // SAFETY: the item points to a live task of the kind that its tag says.
        unsafe {
            match self.as_native_future() {
                Some(future) => &(*future).next_queued,
                None => &(*self.0.cast::<BexTask>()).next_queued,
            }
        }
    }
}

/// In a queue, or woken while running and about to be queued again.
const NF_SCHEDULED: u32 = 1 << 0;
/// One thread owns the future: it is being polled or dropped.
const NF_RUNNING: u32 = 1 << 1;
/// The future has been dropped.
const NF_DONE: u32 = 1 << 2;
/// The next step drops the future instead of polling it.
const NF_CANCELLED: u32 = 1 << 3;

/// The state word of a [`NativeFutureTask`].
pub struct NativeFutureState(AtomicU32);

impl NativeFutureState {
    /// The state of a task that is about to be queued for its first poll.
    pub fn scheduled() -> Self {
        Self(AtomicU32::new(NF_SCHEDULED))
    }

    /// Records a wakeup, or a cancellation. Returns whether the caller must queue
    /// the task.
    ///
    /// This writes even if the task is already scheduled: the poll that takes the
    /// wakeup then sees everything the waker did before it.
    #[inline]
    pub fn wake(&self, cancel: bool) -> bool {
        let bits = NF_SCHEDULED | if cancel { NF_CANCELLED } else { 0 };
        self.0.fetch_or(bits, Ordering::AcqRel) & (NF_SCHEDULED | NF_RUNNING | NF_DONE) == 0
    }

    /// Takes the future for one step and consumes the wakeup. Returns whether the
    /// task is cancelled, or `None` if it is done.
    #[inline]
    pub fn start(&self) -> Option<bool> {
        if self.0.fetch_or(NF_RUNNING, Ordering::AcqRel) & NF_DONE != 0 {
            return None;
        }
        // Nobody queues the task while it is running, so a wakeup that lands
        // between these two writes is consumed here with the others.
        let state = self.0.fetch_and(!NF_SCHEDULED, Ordering::AcqRel);
        Some(state & NF_CANCELLED != 0)
    }

    /// Gives the future back after a step that left it pending. Returns whether
    /// the caller must queue the task again, because it was woken meanwhile.
    #[inline]
    pub fn pause(&self) -> bool {
        self.0.fetch_and(!NF_RUNNING, Ordering::AcqRel) & NF_SCHEDULED != 0
    }

    /// Takes the future for good, unless it is running or done.
    fn start_last(&self) -> bool {
        let bits = NF_RUNNING | NF_CANCELLED;
        self.0.fetch_or(bits, Ordering::AcqRel) & (NF_RUNNING | NF_DONE) == 0
    }

    pub fn finish(&self) {
        self.0.fetch_or(NF_DONE, Ordering::AcqRel);
    }

    #[inline]
    pub fn is_done(&self) -> bool {
        self.0.load(Ordering::Acquire) & NF_DONE != 0
    }
}

/// Stackless Rust `Future` work item (no `BexTaskStack`), polled directly on
/// `OSWorker.scheduler_sp` inside `worker.in_native(...)`.
///
/// Powers `hyper` 1.x HTTP/2 multiplexed connection drivers (`BexHyperExecutor`)
/// and internal runtime async state machines on the exact same `OSWorker`s and
/// `bex2_netpoll` reactor as BAML [`BexTask`]s.
///
/// Queues, wakers and [`NativeFutureHandle`]s each own one `Arc` reference, held
/// as a raw pointer in a [`RunItem`] or a [`RawWaker`].
#[repr(C, align(64))]
pub struct NativeFutureTask {
    next_queued: LinkPtr<u8>,
    state: NativeFutureState,
    wake_gate: Arc<SchedulerWakeGate>,
    /// `None` once done. Accessed only by whoever set `NF_RUNNING`.
    future: UnsafeCell<Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>>>,
}

const _: () = assert!(align_of::<NativeFutureTask>() >= 64);

// SAFETY: `future` is `Send` and accessed only by the one thread that set
// `NF_RUNNING`, or by `Drop`.
unsafe impl Send for NativeFutureTask {}
// SAFETY: As above; every other field is `Sync`.
unsafe impl Sync for NativeFutureTask {}

/// Cancellation handle returned when spawning a [`NativeFutureTask`].
///
/// Dropping the handle detaches it cleanly without cancelling the task; call
/// [`Self::cancel`] to request prompt drop of the future on an `OSWorker`.
pub struct NativeFutureHandle(pub(crate) Arc<NativeFutureTask>);

impl NativeFutureHandle {
    pub fn cancel(&self) {
        NativeFutureTask::wake(&self.0, true);
    }

    #[inline]
    pub fn is_completed(&self) -> bool {
        self.0.state.is_done()
    }

    #[inline]
    pub fn into_raw(self) -> *mut c_void {
        Arc::into_raw(self.0).cast_mut().cast::<c_void>()
    }

    /// Reconstructs a handle from a pointer produced by [`Self::into_raw`].
    ///
    /// # Safety
    /// `raw` must have been produced by [`Self::into_raw`] and not yet dropped.
    #[inline]
    pub unsafe fn from_raw(raw: *mut c_void) -> Self {
        // SAFETY: Forwarded from the caller.
        Self(unsafe { Arc::from_raw(raw.cast::<NativeFutureTask>()) })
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
    /// Makes a task that is about to be queued, and registers it in `wake_gate`.
    pub(crate) fn allocate<F>(fut: F, wake_gate: Arc<SchedulerWakeGate>) -> Arc<Self>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let this = Arc::new(Self {
            next_queued: LinkPtr::default(),
            state: NativeFutureState::scheduled(),
            wake_gate,
            future: UnsafeCell::new(Some(Box::pin(fut))),
        });
        this.wake_gate.register_native_future(&this);
        this
    }

    /// Turns one reference into the queue's.
    pub(crate) fn into_run_item(self: Arc<Self>) -> RunItem {
        RunItem::from_native_future(Arc::into_raw(self).cast_mut())
    }

    /// Drops the reference a queue held.
    ///
    /// # Safety
    /// `ptr` must come from a [`RunItem`] that no queue holds any more.
    pub(crate) unsafe fn release_ref(ptr: *mut Self) {
        // SAFETY: Forwarded from the caller.
        drop(unsafe { Arc::from_raw(ptr) });
    }

    /// Borrows the reference behind a waker's or a handle's raw pointer.
    ///
    /// # Safety
    /// `data` must own a live reference for as long as the result is used.
    unsafe fn borrow_raw(data: *const ()) -> ManuallyDrop<Arc<Self>> {
        // SAFETY: Forwarded from the caller.
        ManuallyDrop::new(unsafe { Arc::from_raw(data.cast::<Self>()) })
    }

    /// Wakes the task, and with `cancel` makes that step drop the future.
    fn wake(this: &Arc<Self>, cancel: bool) {
        if !this.state.wake(cancel) {
            return;
        }
        let item = Arc::clone(this).into_run_item();
        // SAFETY: `item` owns the reference just made.
        if !unsafe { this.wake_gate.wake_run_item(item) } {
            // The scheduler is gone, so no queue took the reference.
            // SAFETY: As above.
            unsafe { Self::release_ref(Arc::as_ptr(this).cast_mut()) };
            if cancel {
                this.cancel_on_shutdown();
            }
        }
    }

    /// Requests cancellation of the task behind a [`NativeFutureHandle::into_raw`] pointer.
    ///
    /// # Safety
    /// `ptr` must own a live reference.
    pub(crate) unsafe fn cancel_raw(ptr: *mut Self) {
        // SAFETY: Forwarded from the caller.
        let this = unsafe { Self::borrow_raw(ptr.cast_const().cast()) };
        Self::wake(&this, true);
    }

    /// Drops the future on scheduler shutdown, which breaks any reference cycle
    /// through its own waker. `wake_gate` must already be closed, so no `OSWorker`
    /// polls the task any more.
    pub(crate) fn cancel_on_shutdown(&self) {
        if self.state.start_last() {
            self.finish();
        }
    }

    /// Drops the future and marks the task done. The caller must have set `NF_RUNNING`.
    fn finish(&self) {
        // SAFETY: `NF_RUNNING` gives exclusive access to `future`.
        let _ = catch_unwind_swallow(|| drop(unsafe { (*self.future.get()).take() }));
        self.state.finish();
        self.wake_gate.unregister_native_future(self);
    }

    /// Polls this `NativeFutureTask` on the current `OSWorker`'s `scheduler_sp`
    /// (caller MUST invoke this inside `worker.in_native(...)`!). No panic from the
    /// future leaves this function.
    ///
    /// Consumes the scheduler queue's reference; returns `Some(RunItem)` if the
    /// task was woken or cancelled during `poll` and must be re-enqueued.
    ///
    /// # Safety
    /// `ptr` must be a valid `NativeFutureTask` popped from a scheduler queue
    /// (transferring the queue's reference to this call).
    pub(crate) unsafe fn poll_on_scheduler_stack(ptr: *mut Self) -> Option<RunItem> {
        // SAFETY: The caller transferred the queue's reference.
        let this = unsafe { Arc::from_raw(ptr) };
        let cancelled = this.state.start()?;
        // Borrows the reference `this` holds, so a poll that keeps no waker
        // changes no count.
        // SAFETY: `this` lives past the poll.
        let waker = ManuallyDrop::new(unsafe {
            Waker::from_raw(RawWaker::new(ptr.cast::<()>(), &NATIVE_FUTURE_WAKER_VTABLE))
        });
        let pending = !cancelled
            && catch_unwind_swallow(|| {
                // SAFETY: `NF_RUNNING` gives exclusive access to `future`.
                unsafe { (*this.future.get()).as_mut() }.is_some_and(|future| {
                    future
                        .as_mut()
                        .poll(&mut Context::from_waker(&waker))
                        .is_pending()
                })
            }) == Some(true);
        if !pending {
            this.finish();
            return None;
        }
        this.state.pause().then(|| this.into_run_item())
    }

    #[inline]
    pub(crate) fn waker_vtable() -> &'static RawWakerVTable {
        &NATIVE_FUTURE_WAKER_VTABLE
    }

    // The waker operations. `data` is `Arc::into_raw` of the task, and owns a
    // reference, which `waker_wake` and `waker_drop` consume.

    pub(crate) unsafe fn waker_clone(data: *const ()) -> RawWaker {
        // SAFETY: The source waker owns a reference.
        unsafe { Arc::increment_strong_count(data.cast::<Self>()) };
        RawWaker::new(data, &NATIVE_FUTURE_WAKER_VTABLE)
    }

    pub(crate) unsafe fn waker_wake(data: *const ()) {
        // SAFETY: Consumes the waker's reference.
        Self::wake(&unsafe { Arc::from_raw(data.cast::<Self>()) }, false);
    }

    pub(crate) unsafe fn waker_wake_by_ref(data: *const ()) {
        // SAFETY: The waker owns a reference.
        let this = unsafe { Self::borrow_raw(data) };
        Self::wake(&this, false);
    }

    pub(crate) unsafe fn waker_drop(data: *const ()) {
        // SAFETY: Consumes the waker's reference.
        drop(unsafe { Arc::from_raw(data.cast::<Self>()) });
    }
}

impl Drop for NativeFutureTask {
    /// Never unwinds: the last reference may be dropped by a worker or a C caller.
    fn drop(&mut self) {
        self.finish();
    }
}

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

/// Fallback `SwitchFrame` for targets without stack switching (compile-time stub).
#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize,
    pub ret_pc: usize,
    pub res_hdr: u64,
    pub res_pay: u64,
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
pub const SWITCH_FRAME_SIZE: usize = size_of::<SwitchFrame>();

impl SwitchFrame {
    #[inline]
    pub fn set_result(&mut self, val: Value) {
        let (hdr, pay) = value_to_parts(val);
        self.res_hdr = hdr;
        self.res_pay = pay;
    }

    #[inline]
    pub const fn result_value(&self) -> Value {
        value_from_parts(self.res_hdr, self.res_pay)
    }
}

/// Active wait registration owned by a parked [`BexTask`] so wakeup or
/// cancellation cleanly ends its waits and releases its tickets.
#[derive(Default)]
pub enum ActiveWait {
    #[default]
    None,
    /// Waiting on the [`bex2_heap_types::FutureObject`] of [`BexTask::await_node`].
    SingleFuture,
    /// Waiting on `AwaitAny` across an array of futures, for
    /// [`BexTask::await_winner`]. The nodes must not move while they are linked.
    AwaitAny {
        nodes: Vec<WaiterNode>,
    },
    Sleep {
        deadline_ns: u64,
        timer: Option<TimerHandle>,
    },
    AsyncOp {
        op_ptr: *mut c_void,
    },
    /// Waiting for semaphore slots or `baml.sync.atomic` keys.
    Admission {
        ticket: Arc<Ticket>,
    },
    FinalizerQueue,
    FinalizerEpoch {
        target_epoch: u64,
    },
    /// Waiting on a `baml.sync.Channel`, as [`BexTask::channel_waiter`] says.
    Channel {
        timer: Option<TimerHandle>,
    },
}

// SAFETY: Every pointer in `ActiveWait` (`WaiterNode`, `op_ptr`) is exclusively owned or atomically synchronized across `OSWorker`s.
unsafe impl Send for ActiveWait {}

/// Task-owned GC-rooted argument and type-argument buffers filled by
/// [`RootCall::prepare`] on the worker thread before entering compiled BAML.
pub struct BootSlots<'a> {
    pub args: &'a mut Vec<Value>,
    pub type_args: &'a mut Vec<Value>,
}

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

/// Declares [`BexTask`] from the fields that describe one run of a task, so that a
/// new field cannot be forgotten when the slot is freed.
///
/// The fields named in the macro itself outlive the run: other threads may still
/// use them through a stale reference to the slot.
macro_rules! bex_task {
    ($($(#[$meta:meta])* pub $field:ident: $ty:ty,)*) => {
        /// One unit of concurrent BAML execution (`spawn { ... }` or root entry).
        ///
        /// Allocated from two-level non-moving slabs ([`BexTaskSlab`]) so
        /// `*mut BexTask` pointers remain valid for the lifetime of the [`crate::Scheduler`].
        #[repr(C, align(128))]
        pub struct BexTask {
            $($(#[$meta])* pub $field: $ty,)*
            /// Packed atomic `(state: u32, generation: u32)` preventing TOCTOU / ABA in `wake_task`.
            pub state_and_gen: TaskState,
            /// Dense slab index (`0..MAX_TASK_SLAB_CHUNKS * TASKS_PER_SLAB`).
            pub slab_index: u32,
            /// Set to `true` when an external BEP-092 async waker wakes this task.
            pub io_notified: WakeFlag,
            /// Inline lazy sharded intrusive cancellation node (zero heap alloc for `<= 8` children).
            pub cancel: CancelNode,
            /// This task's place in the queue of the channel it waits on.
            pub channel_waiter: ChannelWaiter,
            /// The wait for a single future. Other threads reach it through that future.
            pub await_node: WaiterNode,
            /// Index of the first future to settle in an `AwaitAny` wait (`-1` until then).
            pub await_winner: AtomicI64,
        }

        impl BexTask {
            /// For [`BexTaskSlab`], and for models that need a task without one.
            #[doc(hidden)]
            pub fn new_free(slab_index: u32) -> Self {
                Self {
                    $($field: Default::default(),)*
                    state_and_gen: TaskState::new(pack_state_gen(TASK_FREE, 1)),
                    slab_index,
                    io_notified: WakeFlag::new(),
                    cancel: CancelNode::new(ptr::null_mut()),
                    channel_waiter: ChannelWaiter::default(),
                    await_node: WaiterNode::idle(),
                    await_winner: AtomicI64::new(-1),
                }
            }

            /// Ends the run and returns the slot to `TASK_FREE`, under a new generation.
            fn reset_to_free(&mut self) {
                $(self.$field = Default::default();)*
                self.io_notified.clear();
                // Release publishes `TASK_FREE` and the new generation, so STW GC skips the slot.
                let free = pack_state_gen(TASK_FREE, self.next_generation());
                self.state_and_gen.store(free, Ordering::Release);
            }
        }
    };
}

bex_task! {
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
    /// Optional monotonic deadline (ns) written by naked `baml_rt_channel_wait` (+112).
    pub park_deadline_ns: u64,
    /// Boot `type_args` pointer passed to `TrampolineFn` (`0` when `boot_type_arg_count == 0`) (+120).
    pub boot_type_args_ptr: usize,
    /// Boot `ntypeargs` count passed to `TrampolineFn` (+128).
    pub boot_type_arg_count: usize,

    /// Lazily assigned unique monotonic `baml.spawn.TaskId` (`0` = unassigned, reset on slab reuse).
    pub task_id: AtomicU64,
    /// One uninterpreted word of embedder state per task, inherited by child spawns
    /// and reset to `0` on slab slot activation/reuse.
    pub embedder_data: AtomicU64,
    /// `true` once `enter_task` has run at least once (for cancel-before-start semantics).
    pub has_started: bool,
    /// `true` iff `self.sp` currently points to a valid `SwitchFrame` (task is NOT on CPU).
    pub has_switch_frame: bool,
    pub is_root: bool,
    /// Whether it initializes a package loaded at run time.
    pub is_package_init: bool,
    /// Set on a cancelled root task whose host no longer waits for it: it must not run
    /// compiled code again, not even what is shielded from cancellation.
    pub abandoned: bool,
    pub is_finalizer: bool,
    /// `true` for `run_finalizer_queue` and any descendant task spawned (transitively) inside a
    /// `baml.Cleanup` hook; prevents self-deadlock on `baml.sys.collect_garbage()`.
    pub in_finalizer_scope: bool,
    pub active_finalizer_epoch: u64,
    /// `true` if `SwitchFrame.(res_hdr, res_pay)` holds a valid GC-traced [`Value`].
    pub switch_frame_has_result_value: bool,
    /// Generational Minor-GC suspended-stack filter (`2` = ran or result updated
    /// since last GC; `1` = scanned once while parked and may still hold age-0
    /// Nursery pointers; `0` = all reachable stack pointers have been promoted
    /// to Old-Gen/LOS, so Minor GC can skip walking this parked stack).
    pub gc_nursery_dirty: AtomicU8,
    pub current_worker: *mut c_void,
    pub saved_anchor_head: *mut AnchorSegment,
    pub stack_limit: *mut u8,
    pub stack: Option<BexTaskStack>,
    pub future: Value,
    pub entry: Value,
    pub boot_args: Vec<Value>,
    pub boot_type_args: Vec<Value>,
    pub root_call: Option<Box<dyn RootCall>>,
    pub thrown_value: Value,
    pub thrown_context: Value,
    pub has_exception: u64,
    pub handling_ctx: Value,
    pub transfer_target: Value,
    pub transfer_ctx: Value,
    /// The semaphore slots this task was spawned `with`, or waits for.
    pub admission: Option<Arc<Ticket>>,
    pub atomic_lock_depth: u32,
    pub active_wait: ActiveWait,
    /// Whether that wait goes on when the task is cancelled.
    pub wait_shielded: bool,
    pub active_async_op: *mut c_void,
    pub resume: TaskResume,
    pub on_done: Option<Box<dyn FnOnce() + Send>>,
    pub os_thread: Option<Arc<crate::os_thread::OsThreadHandle>>,
    pub spawn_name: Option<Arc<str>>,
    /// Caller return PC (native stackful) or global site ID (stackless) at the
    /// `spawn` site, resolved lazily to a function name when `spawn_name` is `None`.
    pub spawn_pc: usize,
    /// The item below this one in the intake of [`crate::GlobalQueue`].
    pub next_queued: LinkPtr<u8>,
}

// SAFETY: A `BexTask` is migrated across `OSWorker` threads via Release/Acquire
// queue transfers; concurrent external reads synchronize via `state_and_gen` and `cancel`.
unsafe impl Send for BexTask {}
// SAFETY: Concurrent external access touches only atomic fields (`state_and_gen`, `io_notified`, `cancel`).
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
    fn next_generation(&self) -> u32 {
        self.generation(Ordering::Relaxed).wrapping_add(1).max(1)
    }

    #[inline]
    pub fn state_and_gen(&self, order: Ordering) -> (u32, u32) {
        unpack_state_gen(self.state_and_gen.load(order))
    }

    #[inline]
    pub fn state(&self, order: Ordering) -> u32 {
        self.state_and_gen(order).0
    }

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

    #[inline]
    pub fn handle(&self) -> u64 {
        pack_task_handle(self.slab_index, self.generation(Ordering::Acquire))
    }

    #[inline]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    #[inline]
    pub fn embedder_data(&self) -> u64 {
        self.embedder_data.load(Ordering::Relaxed)
    }

    #[inline]
    pub fn set_embedder_data(&self, value: u64) {
        self.embedder_data.store(value, Ordering::Relaxed);
    }

    #[inline]
    pub unsafe fn inherit_embedder_data(&self, parent: *const Self) {
        if !parent.is_null() {
            let val = unsafe { (*parent).embedder_data() };
            self.set_embedder_data(val);
        }
    }

    /// Makes the task call the trampoline `entry` with its `boot_args` and
    /// `boot_type_args`, which must not change afterwards.
    pub(crate) fn set_boot(&mut self, entry: usize) {
        fn address(values: &[Value]) -> usize {
            if values.is_empty() {
                0
            } else {
                values.as_ptr() as usize
            }
        }
        self.boot_fn = entry;
        self.boot_args_ptr = address(&self.boot_args);
        self.boot_arg_count = self.boot_args.len();
        self.boot_type_args_ptr = address(&self.boot_type_args);
        self.boot_type_arg_count = self.boot_type_args.len();
    }

    /// Writes `val` as the result the suspended call returns when this task
    /// resumes (`SwitchFrame.(res_hdr, res_pay)` on stackful, `resume.value` on
    /// stackless).
    ///
    /// # Safety
    /// The task must be suspended (and have a valid `SwitchFrame` on stackful).
    #[inline]
    pub unsafe fn set_switch_frame_result(&mut self, val: Value) {
        #[cfg(not(stackless))]
        {
            debug_assert!(self.has_switch_frame && self.sp != 0);
            // SAFETY: Forwarded from the caller.
            unsafe { (*(self.sp as *mut SwitchFrame)).set_result(val) };
        }
        #[cfg(stackless)]
        {
            self.resume = TaskResume { value: val, raw: 0 };
        }
        self.switch_frame_has_result_value = true;
        self.gc_nursery_dirty.store(2, Ordering::Relaxed);
    }

    /// Writes raw scalar `(r0, r1)` as the result of a suspended scalar-return
    /// stub (such as `PARK_OP_FINALIZER_NEXT`).
    ///
    /// # Safety
    /// The task must be suspended (and have a valid `SwitchFrame` on stackful).
    #[inline]
    pub unsafe fn set_switch_frame_raw_result(&mut self, r0: usize, r1: usize) {
        #[cfg(not(stackless))]
        {
            debug_assert!(self.has_switch_frame && self.sp != 0);
            // SAFETY: Forwarded from the caller.
            let frame = unsafe { &mut *(self.sp as *mut SwitchFrame) };
            frame.res_hdr = r0 as u64;
            frame.res_pay = r1 as u64;
        }
        #[cfg(stackless)]
        {
            let _ = r1;
            let value = Value::int(r0 as i64);
            self.resume = TaskResume { value, raw: r0 };
        }
        self.switch_frame_has_result_value = false;
    }

    /// Makes the suspended task resume by throwing `value`.
    ///
    /// # Safety
    /// As for [`Self::set_switch_frame_result`].
    pub unsafe fn set_exception(&mut self, value: Value, context: Value) {
        self.thrown_value = value;
        self.thrown_context = context;
        self.has_exception = 1;
        // SAFETY: Forwarded from the caller.
        unsafe { self.set_switch_frame_result(Value::NULL) };
    }

    /// Moves the saved exception state to `ext`, for the task to run with.
    pub fn load_exception_state(&mut self, ext: &mut WorkerRuntimeHeader) {
        ext.thrown_value = take(&mut self.thrown_value);
        ext.thrown_context = take(&mut self.thrown_context);
        ext.has_exception = take(&mut self.has_exception);
        ext.handling_ctx = take(&mut self.handling_ctx);
        ext.transfer_target = take(&mut self.transfer_target);
        ext.transfer_ctx = take(&mut self.transfer_ctx);
    }

    /// Moves the exception state from `ext` back, once the task has stopped running.
    pub fn save_exception_state(&mut self, ext: &mut WorkerRuntimeHeader) {
        self.thrown_value = take(&mut ext.thrown_value);
        self.thrown_context = take(&mut ext.thrown_context);
        self.has_exception = take(&mut ext.has_exception);
        self.handling_ctx = take(&mut ext.handling_ctx);
        self.transfer_target = take(&mut ext.transfer_target);
        self.transfer_ctx = take(&mut ext.transfer_ctx);
    }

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
        #[cfg(all(target_arch = "x86_64", not(windows)))]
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
}

pub const TASKS_PER_SLAB: usize = 256;

pub const MAX_TASK_SLAB_CHUNKS: usize = 4096;

pub const LOCAL_TASK_CACHE_CAP: usize = 64;

pub const LOCAL_TASK_CACHE_BATCH: usize = 32;

/// Chunk directory owning all [`BexTask`] allocations.
///
/// Looking a task up and walking all of them take no lock. Each `OSWorker` keeps
/// a local free list (cap 64, batch-32 refill/spill), so spawning and finishing
/// tasks rarely touches the shared one.
pub struct BexTaskSlab {
    chunks: Box<[AtomicPtr<[BexTask; TASKS_PER_SLAB]>]>,
    chunk_count: AtomicUsize,
    /// Shared free list. Its lock also guards adding a chunk.
    central_free: Mutex<Vec<*mut BexTask>>,
}

// SAFETY: Chunks are append-only non-moving heap boxes freed only in `Drop`.
unsafe impl Send for BexTaskSlab {}
// SAFETY: Readers use Acquire loads on `chunks`/`chunk_count`; free-list mutations use `central_free`.
unsafe impl Sync for BexTaskSlab {}

impl BexTaskSlab {
    pub fn new() -> Self {
        Self {
            chunks: (0..MAX_TASK_SLAB_CHUNKS)
                .map(|_| AtomicPtr::new(ptr::null_mut()))
                .collect(),
            chunk_count: AtomicUsize::new(0),
            central_free: Mutex::new(Vec::new()),
        }
    }

    /// Adds a chunk to `free`, or returns `None` if the directory is full.
    fn grow_chunk_locked(&self, free: &mut Vec<*mut BexTask>) -> Option<()> {
        let chunk_idx = self.chunk_count.load(Ordering::Relaxed);
        let entry = self.chunks.get(chunk_idx)?;
        let base_idx = u32::try_from(chunk_idx * TASKS_PER_SLAB).ok()?;
        // Allocate directly on the heap via `Box::new_uninit` so `[BexTask; 256]`
        // (~200 KiB) is NEVER materialized on a caller's small `BexTaskStack`
        // (critical for direct-call `baml_rt_spawn_closure_typed` / `baml_rt_spawn_plan_direct`).
        let chunk = Box::into_raw(Box::<[BexTask; TASKS_PER_SLAB]>::new_uninit());
        let first = chunk.cast::<BexTask>();
        for (i, slab_index) in (base_idx..).take(TASKS_PER_SLAB).enumerate() {
            // SAFETY: `first.add(i)` is an uninitialized element of the new chunk.
            unsafe {
                let task = first.add(i);
                task.write(BexTask::new_free(slab_index));
                (*task).cancel.set_owner_task(task);
            }
        }
        // SAFETY: Every element is in bounds. Low indexes end up on top.
        free.extend((0..TASKS_PER_SLAB).rev().map(|i| unsafe { first.add(i) }));
        // Release publishes initialized chunk to lock-free `get_by_index` & STW `visit_gc_roots`.
        entry.store(chunk.cast(), Ordering::Release);
        self.chunk_count.store(chunk_idx + 1, Ordering::Release);
        Some(())
    }

    /// Allocates a [`BexTask`] slot in `TASK_RUNNABLE` state, from a worker's
    /// `local` free list if there is one. Returns `None` if all
    /// `MAX_TASK_SLAB_CHUNKS * TASKS_PER_SLAB` slots are in use.
    #[inline]
    pub fn try_allocate(&self, local: Option<&mut Vec<*mut BexTask>>) -> Option<*mut BexTask> {
        let mut central = Vec::new();
        let (local, batch) = match local {
            Some(local) => (local, LOCAL_TASK_CACHE_BATCH),
            None => (&mut central, 1),
        };
        if local.is_empty() {
            let mut free = self.central_free.lock().unwrap();
            if free.is_empty() {
                self.grow_chunk_locked(&mut free)?;
            }
            let keep = free.len().saturating_sub(batch);
            local.extend(free.drain(keep..));
        }
        let task = local.pop()?;
        // SAFETY: `task` came from a free list, so it is exclusively ours.
        let t = unsafe { &*task };
        let next_gen = t.next_generation();
        t.cancel.activate(next_gen);
        // Release publishes fresh `TASK_RUNNABLE` state and `next_gen`.
        t.state_and_gen
            .store(pack_state_gen(TASK_RUNNABLE, next_gen), Ordering::Release);
        Some(task)
    }

    /// Allocates a [`BexTask`] slot in `TASK_RUNNABLE` state from the shared free list.
    pub fn allocate(&self) -> *mut BexTask {
        self.try_allocate(None)
            .expect("BexTaskSlab exhausted (> 1,048,576 concurrent tasks)")
    }

    /// Returns a `TASK_DEAD` slot to the shared free list (`TASK_DEAD -> TASK_FREE`).
    ///
    /// # Safety
    /// Caller must hold exclusive ownership of `task` (`state == TASK_DEAD`),
    /// after releasing its stack and finishing its [`CancelNode`].
    pub unsafe fn free(&self, task: *mut BexTask) {
        // SAFETY: Forwarded from the caller.
        unsafe { (*task).reset_to_free() };
        self.central_free.lock().unwrap().push(task);
    }

    /// Like [`Self::free`], but to a worker's `local` free list (cap 64, batch-32 spill).
    ///
    /// # Safety
    /// As for [`Self::free`].
    #[inline]
    pub unsafe fn free_for_worker(&self, local: &mut Vec<*mut BexTask>, task: *mut BexTask) {
        // SAFETY: Forwarded from the caller.
        unsafe { (*task).reset_to_free() };
        if local.len() >= LOCAL_TASK_CACHE_CAP {
            self.spill_worker_cache(local, LOCAL_TASK_CACHE_BATCH);
        }
        local.push(task);
    }

    /// Moves up to `count` slots from a worker's free list to the shared one.
    pub fn spill_worker_cache(&self, local: &mut Vec<*mut BexTask>, count: usize) {
        let keep = local.len().saturating_sub(count);
        self.central_free
            .lock()
            .unwrap()
            .extend(local.drain(keep..));
    }

    #[inline]
    pub fn get_by_index(&self, slab_index: u32) -> *mut BexTask {
        let idx = slab_index as usize;
        let Some(chunk) = self.chunks.get(idx / TASKS_PER_SLAB) else {
            return ptr::null_mut();
        };
        // Acquire pairs with `grow_chunk_locked`'s Release store of the initialized chunk.
        let chunk = chunk.load(Ordering::Acquire);
        if chunk.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: `chunk` is a non-moving `[BexTask; 256]` valid for the slab's lifetime.
        unsafe { &raw mut (*chunk)[idx % TASKS_PER_SLAB] }
    }

    /// Every slot there is, free ones included.
    fn slots(&self) -> impl Iterator<Item = *mut BexTask> + '_ {
        let count = self.chunk_count.load(Ordering::Acquire);
        self.chunks[..count].iter().flat_map(|chunk| {
            let first = chunk.load(Ordering::Acquire).cast::<BexTask>();
            // SAFETY: A published chunk holds `TASKS_PER_SLAB` tasks and never moves.
            (0..TASKS_PER_SLAB).map(move |i| unsafe { first.add(i) })
        })
    }

    /// Every slot in use. A finished task stays in use until its slot is freed.
    ///
    /// The slots can change state at any time unless the world is stopped.
    pub(crate) fn used_slots(&self) -> impl Iterator<Item = *mut BexTask> + '_ {
        // SAFETY: Slots are valid, and the state is atomic.
        self.slots()
            .filter(|&task| unsafe { (*task).state(Ordering::Acquire) } != TASK_FREE)
    }

    /// Counts the slots in use, by looking at all of them (for leak tests).
    pub fn live_count(&self) -> usize {
        self.used_slots().count()
    }

    /// Visits the GC roots of every slot in use.
    ///
    /// # Safety
    /// Must ONLY be called during Stop-The-World GC while all `OSWorker`s are stopped.
    pub unsafe fn visit_gc_roots(&self, stack_maps: &StackMaps, visitor: &mut dyn RootVisitor) {
        for task in self.used_slots() {
            // SAFETY: Non-free task visited during STW GC.
            unsafe { visit_single_task_roots(task, stack_maps, visitor) };
        }
    }

    /// Drops any unfinished [`RootCall`] boxes still stored in slab slots after
    /// all workers have stopped (e.g. during embedder shutdown).
    ///
    /// # Safety
    /// Must only be called when no scheduler worker is executing tasks concurrently.
    pub unsafe fn drop_pending_root_calls(&self) {
        for task in self.slots() {
            // SAFETY: Nothing else uses the slots.
            drop(unsafe { (*task).root_call.take() });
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
        for task in self.used_slots() {
            // SAFETY: Nothing else uses the slots. `drop_op` unlinks the op from
            // `task.active_async_op` (advancing to `prev_op`) and drops it.
            unsafe {
                while !(*task).active_async_op.is_null() {
                    drop_op(ptr::null_mut(), (*task).active_async_op);
                }
            }
        }
    }
}

impl Drop for BexTaskSlab {
    fn drop(&mut self) {
        for chunk in &mut self.chunks {
            let chunk = *chunk.get_mut();
            if !chunk.is_null() {
                // SAFETY: `BexTaskSlab::drop` runs only after all `OSWorker`s have joined
                // and `SchedulerWakeGate` has closed; each chunk was created by `Box::into_raw`.
                drop(unsafe { Box::from_raw(chunk) });
            }
        }
    }
}

impl Default for BexTaskSlab {
    fn default() -> Self {
        Self::new()
    }
}

unsafe fn visit_single_task_roots(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    // SAFETY: The world is stopped, so this is the only access to `task`.
    unsafe {
        // Always visit task-owned heap Values, even for `TASK_RUNNING` or `TASK_DEAD`
        // tasks. The exception fields are null while the task runs, because they are
        // then on its `OSWorker`.
        let t = &mut *task;
        let owned = [
            &mut t.future,
            &mut t.entry,
            &mut t.park_val0,
            &mut t.boot_out,
            &mut t.boot_receiver,
            &mut t.thrown_value,
            &mut t.thrown_context,
            &mut t.handling_ctx,
            &mut t.transfer_target,
            &mut t.transfer_ctx,
            &mut t.await_node.future,
        ];
        for value in owned
            .into_iter()
            .chain(&mut t.boot_args)
            .chain(&mut t.boot_type_args)
        {
            visitor.visit_value(value, false);
        }
        bex2_abi::visit_active_async_op_roots(t.active_async_op, visitor);
        if let ActiveWait::AwaitAny { nodes } = &mut t.active_wait {
            for node in nodes {
                visitor.visit_value(&raw mut node.future, false);
            }
        }
        t.channel_waiter.visit_value(visitor);
        #[cfg(stackless)]
        visitor.visit_value(&raw mut t.resume.value, false);

        if !t.has_switch_frame {
            return;
        }
        let minor = visitor.is_minor_gc();
        let dirty = t.gc_nursery_dirty.load(Ordering::Relaxed);
        if minor && dirty == 0 {
            #[cfg(all(feature = "gc_verifier", not(stackless)))]
            verify_parked_task_has_no_nursery_refs(task, stack_maps, visitor);
            return;
        }
        walk_suspended_stack(task, stack_maps, visitor);
        let dirty = if minor { dirty.saturating_sub(1) } else { 0 };
        (*task).gc_nursery_dirty.store(dirty, Ordering::Relaxed);
    }
}

/// Visits every heap reference on the stack of a suspended `task`.
#[cfg(stackless)]
unsafe fn walk_suspended_stack(
    task: *mut BexTask,
    _stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    // SAFETY: The caller stopped the world; the frames of a suspended task run
    // from `sp` to `boot_fp`.
    unsafe {
        if (*task).sp != 0 {
            bex2_heap::walk_frame_stack((*task).sp, (*task).boot_fp, visitor);
        }
    }
}

/// Visits every heap reference on the stack of a suspended `task`, and the result
/// it is about to resume with.
#[cfg(not(stackless))]
unsafe fn walk_suspended_stack(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    // SAFETY: The caller stopped the world; a suspended task has a valid
    // `SwitchFrame` and segments.
    unsafe {
        if (*task).switch_frame_has_result_value {
            let frame = &mut *((*task).sp as *mut SwitchFrame);
            let mut val = frame.result_value();
            visitor.visit_value(&raw mut val, false);
            frame.set_result(val);
        }
        for segment in suspended_segments(task) {
            walk_compiled_segment(stack_maps, &segment, visitor);
        }
    }
}

/// One contiguous chain of compiled BAML frames, from `(sp, pc, fp)` up to `stop_fp`.
#[cfg(not(stackless))]
pub(crate) struct CompiledSegment {
    sp: usize,
    pub(crate) pc: usize,
    pub(crate) fp: usize,
    pub(crate) stop_fp: usize,
}

/// The compiled frames of a suspended `task`, innermost segment first.
///
/// # Safety
/// `task.has_switch_frame` must be set, and nothing may resume the task while
/// the result is used.
#[cfg(not(stackless))]
pub(crate) unsafe fn suspended_segments(
    task: *const BexTask,
) -> impl Iterator<Item = CompiledSegment> {
    // SAFETY: Forwarded from the caller. The top segment starts at the
    // `SwitchFrame`, and each older one is described by its anchor.
    unsafe {
        let sp = (*task).sp;
        let frame = &*(sp as *const SwitchFrame);
        let anchor = (*task).saved_anchor_head;
        let top = CompiledSegment {
            sp: sp + SWITCH_FRAME_SIZE,
            pc: frame.ret_pc,
            fp: frame.saved_fp,
            stop_fp: anchor.as_ref().map_or((*task).boot_fp, |a| a.stop_fp.get()),
        };
        let older = std::iter::successors(anchor.as_ref(), |a| a.prev.get().as_ref())
            .skip(1)
            .map(|a| CompiledSegment {
                sp: a.anchor_sp.get(),
                pc: a.anchor_pc.get(),
                fp: a.anchor_fp.get(),
                stop_fp: a.stop_fp.get(),
            });
        std::iter::once(top).chain(older)
    }
}

/// Where a suspended task keeps the result it resumes with: in its `SwitchFrame`
/// on stackful targets, so nothing here.
#[cfg(not(stackless))]
#[derive(Default)]
pub struct TaskResume;

/// Where a suspended task keeps the result its top frame resumes with: a boxed
/// value or a raw scalar.
#[cfg(stackless)]
#[derive(Default)]
pub struct TaskResume {
    value: Value,
    raw: usize,
}

#[cfg(stackless)]
impl TaskResume {
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn take_value(&mut self) -> Value {
        std::mem::take(self).value
    }

    pub fn take_raw(&mut self) -> usize {
        std::mem::take(self).raw
    }
}

#[cfg(all(feature = "gc_verifier", not(stackless)))]
unsafe fn verify_parked_task_has_no_nursery_refs(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    parent: &dyn RootVisitor,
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

    // SAFETY: Forwarded from the caller.
    unsafe {
        let slab_index = (*task).slab_index;
        let mut checker = VerifyNoNurseryVisitor { parent, slab_index };
        walk_suspended_stack(task, stack_maps, &mut checker);
    }
}

/// Visits the heap references in one chain of compiled BAML frames.
#[cfg(not(stackless))]
unsafe fn walk_compiled_segment(
    stack_maps: &StackMaps,
    segment: &CompiledSegment,
    visitor: &mut dyn RootVisitor,
) {
    let (mut sp, mut pc, mut fp) = (segment.sp, segment.pc, segment.fp);
    while fp != 0 && fp != segment.stop_fp {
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
