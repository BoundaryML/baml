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
use bex2_abi::{AnchorSegment, VALUE_SIZE, WORD_SIZE, value_from_parts, value_to_parts};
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

pub const TASK_FREE: u32 = 0;
pub const TASK_RUNNABLE: u32 = 1;
pub const TASK_RUNNING: u32 = 2;
pub const TASK_PARKING: u32 = 3;
pub const TASK_PARKED: u32 = 4;
pub const TASK_NOTIFIED: u32 = 5;
pub const TASK_DEAD: u32 = 6;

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

pub const CHANNEL_WAIT_OK: u8 = 0;
pub const CHANNEL_WAIT_TIMED_OUT: u8 = 1;
pub const CHANNEL_WAIT_CLOSED: u8 = 2;

pub const NET_WAIT_READY: i64 = 0;
pub const NET_WAIT_TIMED_OUT: i64 = 1;
pub const NET_WAIT_CLOSED: i64 = -1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BexTaskRef {
    pub ptr: *mut BexTask,
    pub generation: u32,
}

unsafe impl Send for BexTaskRef {}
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
            let generation = unsafe { (*ptr).generation(Ordering::Acquire) };
            Self { ptr, generation }
        }
    }

    #[inline]
    pub fn is_null(self) -> bool {
        self.ptr.is_null()
    }
}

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

#[inline]
pub const fn pack_task_handle(task_index: u32, generation: u32) -> u64 {
    ((generation as u64) << 32) | (task_index as u64)
}

#[inline]
pub const fn unpack_task_handle(handle: u64) -> (u32, u32) {
    #[allow(clippy::cast_possible_truncation)]
    let task_index = (handle & 0xFFFF_FFFF) as u32;
    #[allow(clippy::cast_possible_truncation)]
    let generation = (handle >> 32) as u32;
    (task_index, generation)
}

pub const RUN_ITEM_TAG_NATIVE_FUTURE: usize = 1;

#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RunItem(*mut u8);

unsafe impl Send for RunItem {}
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
}

const NF_SCHEDULED: u32 = 1 << 0;
const NF_RUNNING: u32 = 1 << 1;
const NF_NOTIFIED: u32 = 1 << 2;
const NF_COMPLETED: u32 = 1 << 3;
const NF_CANCELLED: u32 = 1 << 4;
const NF_REF_ONE: u32 = 1 << 8;

#[repr(C, align(64))]
pub struct NativeFutureTask {
    pub sched_next: AtomicPtr<u8>,
    state: AtomicU32,
    wake_gate: Arc<SchedulerWakeGate>,
    future: UnsafeCell<Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>>>,
}

const _: () = assert!(align_of::<NativeFutureTask>() >= 64);

unsafe impl Send for NativeFutureTask {}
unsafe impl Sync for NativeFutureTask {}

pub struct NativeFutureHandle {
    ptr: *mut NativeFutureTask,
}

unsafe impl Send for NativeFutureHandle {}
unsafe impl Sync for NativeFutureHandle {}

impl NativeFutureHandle {
    pub fn cancel(&self) {
        if !self.ptr.is_null() {
            unsafe { NativeFutureTask::cancel_raw(self.ptr) };
        }
    }

    #[inline]
    pub fn is_completed(&self) -> bool {
        if self.ptr.is_null() {
            return true;
        }
        (unsafe { (*self.ptr).state.load(Ordering::Acquire) } & NF_COMPLETED) != 0
    }

    #[inline]
    pub fn into_raw(self) -> *mut c_void {
        let p = self.ptr;
        std::mem::forget(self);
        p.cast::<c_void>()
    }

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
            unsafe { NativeFutureTask::release_ref(p) };
        }
    }
}

static NATIVE_FUTURE_WAKER_VTABLE: RawWakerVTable = RawWakerVTable::new(
    NativeFutureTask::waker_clone,
    NativeFutureTask::waker_wake,
    NativeFutureTask::waker_wake_by_ref,
    NativeFutureTask::waker_drop,
);

#[cold]
fn swallow_panic_payload(payload: Box<dyn std::any::Any + Send>) {
    if let Err(nested) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        drop(payload);
    })) {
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
    #[inline]
    pub(crate) unsafe fn try_add_ref(ptr: *mut Self) -> bool {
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

    pub(crate) fn allocate<F>(
        fut: F,
        wake_gate: Arc<SchedulerWakeGate>,
    ) -> (*mut Self, NativeFutureHandle)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let boxed = Box::new(Self {
            sched_next: AtomicPtr::new(ptr::null_mut()),
            state: AtomicU32::new(NF_SCHEDULED | (NF_REF_ONE * 2)),
            wake_gate,
            future: UnsafeCell::new(Some(Box::pin(fut))),
        });
        let ptr = Box::into_raw(boxed);
        unsafe { (*ptr).wake_gate.register_native_future(ptr) };
        (ptr, NativeFutureHandle { ptr })
    }

    pub(crate) unsafe fn release_ref(ptr: *mut Self) {
        let prev = unsafe { (*ptr).state.fetch_sub(NF_REF_ONE, Ordering::AcqRel) };
        let prev_refs = prev >> 8;
        debug_assert!(prev_refs >= 1, "NativeFutureTask double-release");
        if prev_refs == 1 {
            fence(Ordering::Acquire);
            unsafe { (*ptr).wake_gate.unregister_native_future(ptr) };
            let _ = catch_unwind_swallow(|| {
                unsafe { drop(Box::from_raw(ptr)) };
            });
        }
    }

    pub(crate) unsafe fn cancel_on_shutdown(ptr: *mut Self) {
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
                        drop(unsafe { (*nf.future.get()).take() });
                    });
                    unsafe { Self::finish_completed_from_running(ptr) };
                    return;
                }
                Err(actual) => s = actual,
            }
        }
    }

    unsafe fn wake_raw(ptr: *mut Self) {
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
                return;
            } else {
                let next = (s | NF_SCHEDULED) + NF_REF_ONE;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        if !unsafe { nf.wake_gate.wake_run_item(RunItem::from_native_future(ptr)) }
                        {
                            unsafe { Self::release_ref(ptr) };
                        }
                        return;
                    }
                    Err(actual) => s = actual,
                }
            }
        }
    }

    pub(crate) unsafe fn cancel_raw(ptr: *mut Self) {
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
                let next = (s | NF_CANCELLED | NF_SCHEDULED) + NF_REF_ONE;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
                        if !unsafe { nf.wake_gate.wake_run_item(RunItem::from_native_future(ptr)) }
                        {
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

    pub(crate) unsafe fn poll_on_scheduler_stack(ptr: *mut Self) -> Option<RunItem> {
        let nf = unsafe { &*ptr };

        let mut s = nf.state.load(Ordering::Acquire);
        let cancelled_before_poll = loop {
            if (s & NF_COMPLETED) != 0 {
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
            let _ = catch_unwind_swallow(|| {
                drop(unsafe { (*nf.future.get()).take() });
            });
            unsafe { Self::finish_completed_from_running(ptr) };
            unsafe { Self::release_ref(ptr) };
            return None;
        }

        let borrowed_waker = ManuallyDrop::new(unsafe {
            Waker::from_raw(RawWaker::new(ptr.cast::<()>(), &NATIVE_FUTURE_WAKER_VTABLE))
        });
        let mut cx = Context::from_waker(&borrowed_waker);

        let polled = catch_unwind_swallow(|| {
            match unsafe { (*nf.future.get()).as_mut() } {
                Some(fut) => fut.as_mut().poll(&mut cx),
                None => Poll::Ready(()),
            }
        });

        if !matches!(polled, Some(Poll::Pending)) {
            let _ = catch_unwind_swallow(|| {
                drop(unsafe { (*nf.future.get()).take() });
            });
            unsafe { Self::finish_completed_from_running(ptr) };
            unsafe { Self::release_ref(ptr) };
            return None;
        }

        let mut s = nf.state.load(Ordering::Acquire);
        loop {
            if (s & NF_CANCELLED) != 0 {
                let _ = catch_unwind_swallow(|| {
                    drop(unsafe { (*nf.future.get()).take() });
                });
                unsafe { Self::finish_completed_from_running(ptr) };
                unsafe { Self::release_ref(ptr) };
                return None;
            }
            if (s & NF_NOTIFIED) != 0 {
                let next = (s & !(NF_RUNNING | NF_NOTIFIED)) | NF_SCHEDULED;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => return Some(RunItem::from_native_future(ptr)),
                    Err(actual) => s = actual,
                }
            } else {
                let next = s & !NF_RUNNING;
                match nf
                    .state
                    .compare_exchange_weak(s, next, Ordering::AcqRel, Ordering::Acquire)
                {
                    Ok(_) => {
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

    #[inline]
    pub(crate) fn waker_vtable() -> &'static RawWakerVTable {
        &NATIVE_FUTURE_WAKER_VTABLE
    }

    #[inline]
    pub(crate) unsafe fn waker_clone_raw(data: *const c_void) -> *const c_void {
        if !data.is_null() {
            let ptr = data.cast::<Self>();
            unsafe { (*ptr).state.fetch_add(NF_REF_ONE, Ordering::Relaxed) };
        }
        data
    }

    #[inline]
    pub(crate) unsafe fn waker_wake_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            unsafe {
                Self::wake_raw(ptr);
                Self::release_ref(ptr);
            }
        }
    }

    #[inline]
    pub(crate) unsafe fn waker_wake_by_ref_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            unsafe { Self::wake_raw(ptr) };
        }
    }

    #[inline]
    pub(crate) unsafe fn waker_drop_raw(data: *const c_void) {
        if !data.is_null() {
            let ptr = data.cast::<Self>().cast_mut();
            unsafe { Self::release_ref(ptr) };
        }
    }

    unsafe fn waker_clone(data: *const ()) -> RawWaker {
        let ptr = data.cast::<Self>().cast_mut();
        unsafe { (*ptr).state.fetch_add(NF_REF_ONE, Ordering::Relaxed) };
        RawWaker::new(data, &NATIVE_FUTURE_WAKER_VTABLE)
    }

    unsafe fn waker_wake(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        unsafe {
            Self::wake_raw(ptr);
            Self::release_ref(ptr);
        }
    }

    unsafe fn waker_wake_by_ref(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        unsafe { Self::wake_raw(ptr) };
    }

    unsafe fn waker_drop(data: *const ()) {
        let ptr = data.cast::<Self>().cast_mut();
        unsafe { Self::release_ref(ptr) };
    }
}

#[cfg(target_arch = "aarch64")]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub saved_fp: usize,
    pub ret_pc: usize,
    pub x19: usize,
    pub x20: usize,
    pub x22: usize,
    pub x23: usize,
    pub x24: usize,
    pub x25: usize,
    pub x26: usize,
    pub x27: usize,
    pub x28: usize,
    pub res_hdr: u64,
    pub res_pay: u64,
    pub pad: usize,
    pub d8: u64,
    pub d9: u64,
    pub d10: u64,
    pub d11: u64,
    pub d12: u64,
    pub d13: u64,
    pub d14: u64,
    pub d15: u64,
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

#[cfg(all(target_arch = "x86_64", not(windows)))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub rbx: usize,
    pub r12: usize,
    pub r13: usize,
    pub r14: usize,
    pub res_hdr: u64,
    pub res_pay: u64,
    pub fp_ctrl: u64,
    pub pad: usize,
    pub saved_fp: usize,
    pub ret_pc: usize,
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

#[cfg(all(target_arch = "x86_64", windows))]
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub struct SwitchFrame {
    pub xmm: [[u64; 2]; 10],
    pub rbx: usize,
    pub rdi: usize,
    pub rsi: usize,
    pub r12: usize,
    pub r13: usize,
    pub r14: usize,
    pub res_hdr: u64,
    pub res_pay: u64,
    pub fp_ctrl: u64,
    pub pad: usize,
    pub saved_fp: usize,
    pub ret_pc: usize,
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

pub enum ActiveWait {
    None,
    SingleFuture {
        node: *mut WaiterNode,
        shielded: bool,
    },
    AwaitAny {
        group: *mut AwaitAnyGroup,
        nodes: Vec<*mut WaiterNode>,
        shielded: bool,
    },
    Sleep {
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
    IoWait {
        shielded: bool,
    },
    AsyncOp {
        op_ptr: *mut c_void,
        shielded: bool,
    },
    NetWait {
        poll_desc: *mut c_void,
        mode: u32,
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
    AtomicLock {
        ticket: Arc<AtomicWaitTicket>,
        shielded: bool,
    },
    SemaphorePermit {
        hold: Arc<PermitHold>,
        shielded: bool,
    },
    SpawnSemaphores {
        semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
        admitted: Arc<AtomicBool>,
    },
    FinalizerQueue,
    FinalizerEpoch {
        target_epoch: u64,
        shielded: bool,
    },
    ChannelWait {
        channel: Arc<ChannelInner>,
        waiter: Arc<ChannelWaiter>,
        is_send: bool,
        deadline_ns: u64,
        timer: Option<TimerHandle>,
        shielded: bool,
    },
}

unsafe impl Send for ActiveWait {}

#[repr(C, align(128))]
pub struct BexTask {
    pub sp: usize,
    pub park_op: u32,
    pub shielded_depth: u32,
    pub park_val0: Value,
    pub park_arg: usize,
    pub park_extra: usize,
    pub boot_fn: usize,
    pub boot_args_ptr: usize,
    pub boot_arg_count: usize,
    pub boot_fp: usize,
    pub boot_out: Value,
    pub boot_receiver: Value,
    pub park_deadline_ns: u64,
    pub boot_type_args_ptr: usize,
    pub boot_type_arg_count: usize,

    pub sched_next: AtomicPtr<u8>,
    pub state_and_gen: AtomicU64,
    pub slab_index: u32,
    pub task_id: AtomicU64,
    pub io_notified: AtomicBool,
    pub has_started: bool,
    pub has_switch_frame: bool,
    pub is_root: bool,
    pub is_finalizer: bool,
    pub in_finalizer_scope: bool,
    pub active_finalizer_epoch: u64,
    pub switch_frame_has_result_value: bool,
    pub gc_nursery_dirty: AtomicU8,
    pub parked_at: u64,
    pub telemetry_state: *mut c_void,
    pub current_worker: *mut c_void,
    pub saved_anchor_head: *mut AnchorSegment,
    pub stack_limit: *mut u8,
    pub stack: Option<BexTaskStack>,
    pub future: Value,
    pub entry: Value,
    pub boot_args: Box<[Value]>,
    pub thrown_value: Value,
    pub thrown_context: Value,
    pub has_exception: u64,
    pub handling_ctx: Value,
    pub transfer_target: Value,
    pub transfer_ctx: Value,
    pub cancel: CancelNode,
    pub held_semaphores: Vec<(Arc<SemaphoreInner>, usize)>,
    pub atomic_lock_depth: u32,
    pub active_wait: ActiveWait,
    pub cached_channel_waiter: Option<Arc<ChannelWaiter>>,
    pub active_async_op: *mut c_void,
    pub next_free: *mut BexTask,
    pub resume: TaskResume,
    pub on_done: Option<Box<dyn FnOnce() + Send>>,
}

unsafe impl Send for BexTask {}
unsafe impl Sync for BexTask {}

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
            boot_args: Box::default(),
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
        }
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
    pub unsafe fn set_switch_frame_result(&mut self, val: Value) {
        unsafe { task_exec::set_switch_frame_result(self, val) }
    }

    #[inline]
    pub unsafe fn set_switch_frame_raw_result(&mut self, r0: usize, r1: usize) {
        unsafe { task_exec::set_switch_frame_raw_result(self, r0, r1) }
    }

    #[cfg(not(stackless))]
    pub fn init_stack(&mut self, stack: BexTaskStack, boot_trampoline_pc: usize) {
        let stack_hi = stack.stack_hi() as usize;
        let stack_limit = stack.stack_limit();
        debug_assert!(stack_hi.is_multiple_of(16));

        let boot_fp = stack_hi - 16;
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
        #[cfg(target_arch = "x86_64")]
        {
            frame.rbx = ptr::from_mut(self) as usize;
            frame.fp_ctrl = (0x1F80u64 << 32) | 0x037Fu64;
        }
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
        self.boot_args = Box::default();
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
    }
}

pub const TASKS_PER_SLAB: usize = 256;

pub const MAX_TASK_SLAB_CHUNKS: usize = 4096;

pub const LOCAL_TASK_CACHE_CAP: usize = 64;

pub const LOCAL_TASK_CACHE_BATCH: usize = 32;

struct CentralFreeList {
    head: *mut BexTask,
    count: usize,
}

unsafe impl Send for CentralFreeList {}

pub struct BexTaskSlab {
    chunks: Box<[AtomicPtr<[BexTask; TASKS_PER_SLAB]>; MAX_TASK_SLAB_CHUNKS]>,
    chunk_count: AtomicUsize,
    central_free: Mutex<CentralFreeList>,
    live_count: AtomicUsize,
}

unsafe impl Send for BexTaskSlab {}
unsafe impl Sync for BexTaskSlab {}

impl BexTaskSlab {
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
        let mut uninit: Box<std::mem::MaybeUninit<[BexTask; TASKS_PER_SLAB]>> = Box::new_uninit();
        let base_ptr = uninit.as_mut_ptr().cast::<BexTask>();
        for i in 0..TASKS_PER_SLAB {
            unsafe {
                ptr::write(
                    base_ptr.add(i),
                    BexTask::new_free(base_idx + u32::try_from(i).unwrap()),
                );
            }
        }
        let chunk: Box<[BexTask; TASKS_PER_SLAB]> = unsafe { uninit.assume_init() };
        let chunk_raw = Box::into_raw(chunk);
        for i in (0..TASKS_PER_SLAB).rev() {
            unsafe {
                let task_ptr = &raw mut (*chunk_raw)[i];
                (*task_ptr).cancel.set_owner_task(task_ptr);
                (*task_ptr).next_free = guard.head;
                guard.head = task_ptr;
            }
        }
        guard.count += TASKS_PER_SLAB;
        self.chunks[chunk_idx].store(chunk_raw, Ordering::Release);
        self.chunk_count.store(chunk_idx + 1, Ordering::Release);
        Some(())
    }

    #[inline]
    unsafe fn activate_slot(&self, task_ptr: *mut BexTask) -> *mut BexTask {
        debug_assert!(!task_ptr.is_null());
        unsafe {
            (*task_ptr).next_free = ptr::null_mut();
            (*task_ptr).task_id.store(0, Ordering::Relaxed);
            let (_, prev_gen) = (*task_ptr).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task_ptr).cancel.activate(next_gen);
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
        unsafe {
            let (_, prev_gen) = (*task).state_and_gen(Ordering::Relaxed);
            let next_gen = prev_gen.wrapping_add(1).max(1);
            (*task).reset_for_reuse();
            (*task)
                .state_and_gen
                .store(pack_state_gen(TASK_FREE, next_gen), Ordering::Release);
        }
        self.live_count.fetch_sub(1, Ordering::Relaxed);
    }

    pub fn try_allocate(&self) -> Option<*mut BexTask> {
        let task_ptr = {
            let mut guard = self.central_free.lock().unwrap();
            if guard.head.is_null() {
                self.grow_chunk_locked(&mut guard)?;
            }
            let ptr = guard.head;
            guard.head = unsafe { (*ptr).next_free };
            guard.count -= 1;
            ptr
        };
        Some(unsafe { self.activate_slot(task_ptr) })
    }

    pub fn allocate(&self) -> *mut BexTask {
        self.try_allocate()
            .expect("BexTaskSlab exhausted (> 1,048,576 concurrent tasks)")
    }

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
                guard.head = unsafe { (*p).next_free };
                unsafe { (*p).next_free = ptr::null_mut() };
                guard.count -= 1;
                local.push(p);
            }
            local.pop()?
        };
        Some(unsafe { self.activate_slot(task_ptr) })
    }

    #[inline]
    pub fn allocate_for_worker(&self, local: &mut Vec<*mut BexTask>) -> *mut BexTask {
        self.try_allocate_for_worker(local)
            .expect("BexTaskSlab exhausted (> 1,048,576 concurrent tasks)")
    }

    pub unsafe fn free(&self, task: *mut BexTask) {
        unsafe { self.deactivate_slot(task) };
        let mut guard = self.central_free.lock().unwrap();
        unsafe { (*task).next_free = guard.head };
        guard.head = task;
        guard.count += 1;
    }

    #[inline]
    pub unsafe fn free_for_worker(&self, local: &mut Vec<*mut BexTask>, task: *mut BexTask) {
        unsafe { self.deactivate_slot(task) };
        if local.len() >= LOCAL_TASK_CACHE_CAP {
            self.spill_worker_cache(local, LOCAL_TASK_CACHE_BATCH);
        }
        local.push(task);
    }

    pub fn spill_worker_cache(&self, local: &mut Vec<*mut BexTask>, count: usize) {
        let take = count.min(local.len());
        if take == 0 {
            return;
        }
        let mut guard = self.central_free.lock().unwrap();
        for _ in 0..take {
            if let Some(p) = local.pop() {
                unsafe { (*p).next_free = guard.head };
                guard.head = p;
                guard.count += 1;
            }
        }
    }

    #[inline]
    pub fn get_by_index(&self, slab_index: u32) -> *mut BexTask {
        let idx = slab_index as usize;
        let chunk_idx = idx >> 8;
        if chunk_idx >= MAX_TASK_SLAB_CHUNKS {
            return ptr::null_mut();
        }
        let chunk_ptr = self.chunks[chunk_idx].load(Ordering::Acquire);
        if chunk_ptr.is_null() {
            return ptr::null_mut();
        }
        let elem_idx = idx & (TASKS_PER_SLAB - 1);
        unsafe { &raw mut (*chunk_ptr)[elem_idx] }
    }

    #[inline]
    pub fn live_count(&self) -> usize {
        self.live_count.load(Ordering::Acquire)
    }

    pub unsafe fn visit_gc_roots(&self, stack_maps: &StackMaps, visitor: &mut dyn RootVisitor) {
        let count = self.chunk_count.load(Ordering::Acquire);
        for c in 0..count {
            let chunk_ptr = self.chunks[c].load(Ordering::Acquire);
            if chunk_ptr.is_null() {
                continue;
            }
            for i in 0..TASKS_PER_SLAB {
                let task = unsafe { &raw mut (*chunk_ptr)[i] };
                let state = unsafe { (*task).state(Ordering::Relaxed) };
                if state == TASK_FREE {
                    continue;
                }
                unsafe { visit_single_task_roots(task, stack_maps, visitor) };
            }
        }
    }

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

unsafe fn visit_single_task_roots(
    task: *mut BexTask,
    stack_maps: &StackMaps,
    visitor: &mut dyn RootVisitor,
) {
    unsafe {
        visitor.visit_value(&raw mut (*task).future, false);
        visitor.visit_value(&raw mut (*task).entry, false);
        for arg in &mut (*task).boot_args {
            visitor.visit_value(ptr::from_mut(arg), false);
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
