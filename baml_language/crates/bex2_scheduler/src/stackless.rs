#[cfg(target_family = "wasm")]
use std::sync::atomic::AtomicPtr;
use std::{
    ffi::c_void,
    sync::{
        RwLock,
        atomic::{AtomicI32, AtomicU64, Ordering},
    },
};

use bex2_abi::{OSWorker, RtPanic, ValueParts, value_from_parts};
use bex2_heap_types::Value;

use crate::{
    scheduler::BexScheduler,
    task::{
        BexTask, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
        PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_IO_WAIT, PARK_OP_NET_WAIT,
        PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_YIELD,
    },
};

pub const DEFAULT_FUEL: i32 = 10_000;

pub const DEFAULT_TIME_SLICE_NS: u64 = 10_000_000;

pub const DEFAULT_MAX_TURN_POLLS: u32 = 250;

pub const DEFAULT_MAX_TICK_POLLS: u32 = 1_000;

static FUEL_REFILL: AtomicI32 = AtomicI32::new(DEFAULT_FUEL);
static TIME_SLICE_NS: AtomicU64 = AtomicU64::new(DEFAULT_TIME_SLICE_NS);
static MAX_TURN_POLLS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEFAULT_MAX_TURN_POLLS);
static MAX_TICK_POLLS: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(DEFAULT_MAX_TICK_POLLS);

#[derive(Debug, Clone, Copy)]
pub struct StacklessConfig {
    pub fuel: i32,
    pub time_slice_ns: u64,
    pub max_turn_polls: u32,
    pub max_tick_polls: u32,
    pub task_stack_size: usize,
}

impl Default for StacklessConfig {
    fn default() -> Self {
        Self {
            fuel: DEFAULT_FUEL,
            time_slice_ns: DEFAULT_TIME_SLICE_NS,
            max_turn_polls: DEFAULT_MAX_TURN_POLLS,
            max_tick_polls: DEFAULT_MAX_TICK_POLLS,
            task_stack_size: crate::task_stack::DEFAULT_TASK_STACK_USABLE,
        }
    }
}

impl StacklessConfig {
    pub fn apply(&self) {
        FUEL_REFILL.store(self.fuel.max(1), Ordering::Relaxed);
        TIME_SLICE_NS.store(self.time_slice_ns, Ordering::Relaxed);
        MAX_TURN_POLLS.store(self.max_turn_polls, Ordering::Relaxed);
        MAX_TICK_POLLS.store(self.max_tick_polls, Ordering::Relaxed);
        crate::task_stack::set_task_stack_size(self.task_stack_size);
    }
}

#[inline]
pub fn fuel_refill() -> i32 {
    FUEL_REFILL.load(Ordering::Relaxed)
}

#[inline]
pub fn time_slice_ns() -> u64 {
    TIME_SLICE_NS.load(Ordering::Relaxed)
}

#[inline]
pub fn max_turn_polls() -> u32 {
    MAX_TURN_POLLS.load(Ordering::Relaxed)
}

#[inline]
pub fn max_tick_polls() -> u32 {
    MAX_TICK_POLLS.load(Ordering::Relaxed)
}

#[cfg(target_family = "wasm")]
static ACTIVE_WORKER: AtomicPtr<OSWorker> = AtomicPtr::new(std::ptr::null_mut());

#[cfg(not(target_family = "wasm"))]
thread_local! {
    static ACTIVE_WORKER: std::cell::Cell<*mut OSWorker> =
        const { std::cell::Cell::new(std::ptr::null_mut()) };
}

#[inline]
pub fn active_worker() -> *mut OSWorker {
    #[cfg(target_family = "wasm")]
    {
        ACTIVE_WORKER.load(Ordering::Relaxed)
    }
    #[cfg(not(target_family = "wasm"))]
    {
        ACTIVE_WORKER.with(std::cell::Cell::get)
    }
}

pub(crate) struct ActiveWorkerGuard {
    prev: *mut OSWorker,
}

impl ActiveWorkerGuard {
    pub(crate) fn enter(worker: *mut OSWorker) -> Self {
        #[cfg(target_family = "wasm")]
        let prev = ACTIVE_WORKER.swap(worker, Ordering::Relaxed);
        #[cfg(not(target_family = "wasm"))]
        let prev = ACTIVE_WORKER.with(|cell| cell.replace(worker));
        Self { prev }
    }
}

impl Drop for ActiveWorkerGuard {
    fn drop(&mut self) {
        #[cfg(target_family = "wasm")]
        ACTIVE_WORKER.store(self.prev, Ordering::Relaxed);
        #[cfg(not(target_family = "wasm"))]
        ACTIVE_WORKER.with(|cell| cell.set(self.prev));
    }
}

pub type ResumeDispatchFn = unsafe fn(thunk: u32, fp: usize);

static RESUME_DISPATCH: RwLock<Option<ResumeDispatchFn>> = RwLock::new(None);

pub fn set_resume_dispatch(dispatch: Option<ResumeDispatchFn>) {
    *RESUME_DISPATCH
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = dispatch;
}

pub(crate) unsafe fn call_resume_thunk(worker: *mut c_void, thunk: u32, fp: usize) {
    let _ = worker.expose_provenance();
    let registered = *RESUME_DISPATCH
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(dispatch) = registered {
        unsafe { dispatch(thunk, fp) };
        return;
    }
    #[cfg(target_family = "wasm")]
    {
        let f: unsafe extern "C" fn(u32) = unsafe { std::mem::transmute(thunk as usize) };
        #[allow(clippy::cast_possible_truncation)]
        unsafe {
            f((fp | 1) as u32);
        }
    }
    #[cfg(not(target_family = "wasm"))]
    panic!("stackless: no resume dispatcher registered for thunk {thunk}");
}

unsafe fn parkable_task(worker: &mut OSWorker) -> Option<&'static mut BexTask> {
    let task = worker.ext.current_task.cast::<BexTask>();
    if task.is_null() {
        worker.throw_panic(RtPanic::UserPanic(
            "a suspending operation was called outside a task",
        ));
        return None;
    }
    if worker.ext.rust_depth != 0 {
        worker.throw_panic(RtPanic::UserPanic(
            "a suspending operation was called from inside a runtime callback",
        ));
        return None;
    }
    Some(unsafe { &mut *task })
}

unsafe fn park(op: u32, val0: Value, arg: usize, extra: usize) {
    let worker_ptr = active_worker();
    assert!(
        !worker_ptr.is_null(),
        "stackless: suspending operation called outside the driver"
    );
    let worker = unsafe { &mut *worker_ptr };
    let Some(task) = (unsafe { parkable_task(worker) }) else {
        return;
    };
    task.park_op = op;
    task.park_val0 = val0;
    task.park_arg = arg;
    task.park_extra = extra;
    task.sp = worker.top_fp();
    worker.set_suspending();
}

#[inline]
pub(crate) const fn pack_net_wait_extra(mode: u32, shielded: bool) -> usize {
    ((mode & 0x7FFF_FFFF) as usize) | ((shielded as usize) << 31)
}

#[inline]
pub(crate) const fn unpack_net_wait_extra(extra: usize) -> (u32, bool) {
    #[allow(clippy::cast_possible_truncation)]
    ((extra & 0x7FFF_FFFF) as u32, (extra >> 31) & 1 != 0)
}

const DUMMY: ValueParts = ValueParts::from_value(Value::NULL);

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_yield() {
    unsafe { park(PARK_OP_YIELD, Value::NULL, 0, 0) };
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_await_slow(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_AWAIT_SLOW, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_await_any(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_AWAIT_ANY, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sleep(hdr: u64, pay: u64, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_SLEEP, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_atomic_wait(
    hdr: u64,
    pay: u64,
    shielded: usize,
) -> ValueParts {
    unsafe { park(PARK_OP_ATOMIC_WAIT, value_from_parts(hdr, pay), shielded, 0) };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(
    hdr: u64,
    pay: u64,
    shielded: usize,
) -> ValueParts {
    unsafe {
        park(
            PARK_OP_SEMAPHORE_WAIT,
            value_from_parts(hdr, pay),
            shielded,
            0,
        );
    };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_wait(
    val_hdr: u64,
    val_pay: u64,
    ch_pay: usize,
    flags: usize,
    deadline_ns: u64,
) -> ValueParts {
    let worker_ptr = active_worker();
    if !worker_ptr.is_null() {
        let task = unsafe { (&*worker_ptr).ext.current_task.cast::<BexTask>() };
        if !task.is_null() {
            unsafe { (*task).park_deadline_ns = deadline_ns };
        }
    }
    unsafe {
        park(
            PARK_OP_CHANNEL_WAIT,
            value_from_parts(val_hdr, val_pay),
            ch_pay,
            flags,
        );
    };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_collect_garbage(shielded: usize) {
    unsafe { park(PARK_OP_COLLECT_GARBAGE, Value::NULL, shielded, 0) };
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_async_await(op_ptr: usize, shielded: usize) -> ValueParts {
    unsafe { park(PARK_OP_ASYNC_AWAIT, Value::NULL, op_ptr, shielded) };
    DUMMY
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_io_wait(op_ptr: usize, shielded: usize) {
    unsafe { park(PARK_OP_IO_WAIT, Value::NULL, op_ptr, shielded) };
}

#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_net_wait(
    poll_desc: usize,
    mode: u32,
    deadline_ns: u64,
    shielded: usize,
) -> ValueParts {
    let worker_ptr = active_worker();
    if !worker_ptr.is_null() {
        let task = unsafe { (&*worker_ptr).ext.current_task.cast::<BexTask>() };
        if !task.is_null() {
            unsafe { (*task).park_deadline_ns = deadline_ns };
        }
    }
    let extra = pack_net_wait_extra(mode, shielded != 0);
    unsafe { park(PARK_OP_NET_WAIT, Value::NULL, poll_desc, extra) };
    DUMMY
}

pub fn safepoint_or_overflow(worker: &mut OSWorker) -> u8 {
    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }
    if let Some((exc, ctx)) = worker.runtime().stack_overflow_pair() {
        worker.set_exception_with_context(exc, ctx);
    } else {
        worker.throw_panic(RtPanic::StackOverflow("stack overflow"));
    }
    0
}

pub fn safepoint_poll(worker: &mut OSWorker) -> u8 {
    if worker.runtime().safepoint.is_stw_requested() {
        worker.poll_safepoint();
    }
    worker.set_fuel(fuel_refill());
    if worker.ext.rust_depth != 0 {
        return 0;
    }
    let Some(sched) = BexScheduler::from_worker(worker) else {
        return 0;
    };
    u8::from(sched.worker_should_yield(worker))
}

pub unsafe fn call_on_thread_stack(
    _worker: *mut OSWorker,
    run: unsafe extern "C" fn(*mut core::ffi::c_void),
    data: *mut core::ffi::c_void,
) {
    unsafe { run(data) };
}
