//! Clean-room M:N work-stealing scheduler (`bex2_scheduler`) for the `bex2_*`
//! multi-worker AOT runtime.
//!
//! Depends ONLY on `bex2_heap_types`, `bex2_heap`, and `bex2_abi` (plus `libc` on Unix for
//! slab-mapped stack arenas / `madvise`). Completely Tokio-free and OS-socket-free.
//!
//! Exports:
//! - Slab-mapped [`BexStackArena`] / [`BexStackArenaPool`] and [`BexTaskStack`] ([`stack`]).
//! - Cross-platform [`SwitchFrame`], `enter_task`, `return_to_scheduler`, and
//!   naked parking stubs ([`switch`]).
//! - Lock-free two-level [`BexTaskSlab`], dual [`RunItem`] (`BexTask` + [`NativeFutureTask`]),
//!   and suspended-task GC root scanning ([`task`]).
//! - Lock-free [`bex2_heap_types::FutureObject`] settlement and pooled refcounted
//!   [`WaiterNode`]s with per-`OSWorker` local freelists ([`future`]).
//! - Single-CAS batch-stealing [`ChaseLevDeque`] ([`deque`]).
//! - Unified [`SchedulerParkState`] (`num_searching` + LIFO [`OSWorkerParker`]),
//!   Vyukov intrusive MPSC global queue, and 4-ary timer heaps ([`park`]).
//! - Lazy sharded intrusive [`CancelNode`], explicit [`CancelTokenInner`], `Semaphore`,
//!   and GC-relocation-safe `sync.atomic` locks ([`sync`]).
//! - Unified [`BexScheduler`] (`Scheduler`) with null-default [`IoPollerOps`] plugin
//!   vtable, cooperative preemption, direct-call `spawn`, and stack-safe `baml_rt_async_await`
//!   ([`scheduler`]).

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

#[cfg(not(stackless))]
pub mod deque;
pub mod future;
pub mod os_thread;
pub mod park;
pub mod pkg_init;
pub mod scheduler;
#[cfg(not(stackless))]
pub mod stack;
#[cfg(stackless)]
pub mod stackless;
#[cfg(not(stackless))]
pub mod switch;
pub mod sync;
pub(crate) mod sync_primitives;
pub mod task;
pub mod task_report;
#[cfg(stackless)]
pub mod task_stack;

use std::{ffi::c_void, ptr::NonNull, sync::Arc};

use bex2_abi::{
    FUTURE_PENDING, OSWorker, RtError, RtPanic, array_storage_data_ptr, enum_variant_to_value,
    value_as_raw_ptr, value_from_parts, value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassObject, EnumObject, FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_READY,
    ObjectLayout, ThinPtr, TypeObject, Value,
};
#[cfg(not(stackless))]
pub use deque::{ChaseLevDeque, DEQUE_CAPACITY};
pub use future::{
    AwaitAnyGroup, FutureCallbackFn, LOCAL_WAITER_CACHE_BATCH, LOCAL_WAITER_CACHE_CAP,
    WAITER_KIND_AWAIT_ANY, WAITER_KIND_CALLBACK, WAITER_KIND_SINGLE, WaiterNode, WaiterPool,
    future_identity_id, future_mark_observed, future_read_settled, future_register_callback,
    future_settle, future_settle_with_release, future_status, future_try_push_waiter,
    value_as_future,
};
#[cfg(not(stackless))]
pub use park::{
    IDLE_EMPTY, OSWorkerParker, ParkStateSnapshot, PushIdleOutcome, SchedulerParkState,
    SetPollerParkedOutcome, VyukovMpscQueue,
};
pub use park::{TIMER_SLOT_EXTERNAL, TimerEntry, TimerHandle, TimerHeap, TimerTarget};
#[cfg(not(stackless))]
pub use pkg_init::{
    ASYNC_START_PENDING, ASYNC_START_READY, ASYNC_START_THREW, RustAsyncStartFn,
    RustAsyncStartOutcome, alloc_rust_async_closure, alloc_rust_task_closure,
    baml_rt_program_init_once, baml_rt_rust_async_closure_trampoline,
    baml_rt_rust_closure_trampoline, call_program_init_in_task, ensure_package_initialized,
    task_await_future, task_io_wait, task_program_init_once, task_sleep_ns, task_spawn_simple,
    task_yield,
};
pub use pkg_init::{
    DynamicPackageDesc, DynamicPackageSlot, PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP,
    PKG_INIT_WAIT, PackageInitState, PackageInitTable, RustTaskTrampolineFn,
    allocate_dynamic_package_id, baml_rt_pkg_init_begin, baml_rt_pkg_init_end,
};
#[cfg(not(stackless))]
pub use scheduler::StackfulInitOutcome;
pub use scheduler::{
    BexScheduler, CAbiNativeFutureDropFn, CAbiNativeFuturePollFn, DiagnosticWriterFn,
    ExternalPumpFn, IoPollerOps, IoWakeCallbackFn, NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW,
    NATIVE_ASYNC_WAIT, NativeAsyncOps, NetWaitOps, Scheduler, SchedulerWakeGate, TaskFailedHook,
    TelemetryHooks, WakeGateDropFn, WakeGateWakeFn, baml_rt_arm_native_timer_cancellable,
    baml_rt_cancel_native_future, baml_rt_cancel_native_timer, baml_rt_clone_wake_gate,
    baml_rt_current_wake_gate, baml_rt_drop_native_future_handle, baml_rt_drop_wake_gate,
    baml_rt_nf_waker_clone, baml_rt_nf_waker_drop, baml_rt_nf_waker_wake,
    baml_rt_nf_waker_wake_by_ref, baml_rt_register_external_pump, baml_rt_spawn_native_future,
    baml_rt_spawn_native_future_on_gate, current_scheduler, extract_delay_nanos,
    extract_permit_hold, extract_rust_handle_arc, extract_rust_handle_ref, get_or_init_io_poller,
    io_poller_state, monotonic_now_ns, register_external_pump, register_io_poller,
    register_io_poller_raw, register_native_async_ops, register_net_wait_ops,
    set_diagnostic_writer, wake_bex_task_global, wake_task_from_io, with_active_os_worker,
    with_worker_in_native_if_running,
};
#[cfg(stackless)]
pub use scheduler::{DriverStatus, RootTaskId, RootTaskOutcome};
#[cfg(not(stackless))]
pub use stack::{
    BexStackArena, BexStackArenaPool, BexTaskStack, DEFAULT_TASK_STACK_USABLE,
    LOCAL_STACK_CACHE_BATCH, LOCAL_STACK_CACHE_CAP, MAIN_STACK_USABLE, MAX_POOLED_STACKS,
    RUNTIME_STACK_RESERVE, STACKS_PER_ARENA, StackPool, stack_guard_pages_enabled,
    task_stack_usable_bytes,
};
#[cfg(stackless)]
pub use stackless::{
    StacklessConfig, baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow,
    baml_rt_channel_wait, baml_rt_collect_garbage, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_sync_atomic_wait, baml_rt_yield,
    call_on_thread_stack,
};
#[cfg(not(stackless))]
pub use switch::{
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_channel_wait,
    baml_rt_collect_garbage, baml_rt_finalizer_loop_trampoline, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_spawn_plan, baml_rt_sync_atomic_wait,
    baml_rt_task_boot_trampoline, baml_rt_yield, call_on_thread_stack, enter_task,
    return_to_scheduler,
};
pub use sync::{
    AtomicLockTable, AtomicWaitTicket, CANCEL_INLINE_MAX, CANCEL_SHARD_COUNT, CancelNode,
    CancelTokenInner, ChannelInner, ChannelWaitStatus, ChannelWaiter, FinishCancelOutcome,
    PaddedChildShard, PermitDropGuard, PermitHandle, PermitHold, SemaphoreCoordinator,
    SemaphoreInner, TaskIdInner, TryRecvOutcome, TrySendOutcome, extract_atomic_key_ids,
    instance_identity_id, snapshot_array_len_and_storage,
};
pub use task::{
    ActiveWait, BexTask, BexTaskHandle, BexTaskRef, BexTaskSlab, BootSlots, CHANNEL_WAIT_CLOSED,
    CHANNEL_WAIT_OK, CHANNEL_WAIT_TIMED_OUT, LOCAL_TASK_CACHE_BATCH, LOCAL_TASK_CACHE_CAP,
    MAX_TASK_SLAB_CHUNKS, NET_WAIT_CLOSED, NET_WAIT_READY, NET_WAIT_TIMED_OUT, NativeFutureHandle,
    NativeFutureTask, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY,
    PARK_OP_AWAIT_SLOW, PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE,
    PARK_OP_FINALIZER_NEXT, PARK_OP_IO_WAIT, PARK_OP_NET_WAIT, PARK_OP_NONE,
    PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN, PARK_OP_SPAWN_SIMPLE, PARK_OP_YIELD,
    RUN_ITEM_TAG_NATIVE_FUTURE, RootCall, RootCallEnd, RunItem, SWITCH_FRAME_SIZE, SwitchFrame,
    TASK_DEAD, TASK_FREE, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE, TASK_RUNNING,
    TASKS_PER_SLAB, pack_state_gen, pack_task_handle, set_task_embedder_data, task_embedder_data,
    unpack_state_gen, unpack_task_handle,
};
pub use task_report::{StuckTask, TaskReport, Waiting, WaitsOn};
#[cfg(stackless)]
pub use task_stack::{
    BexStackArenaPool, BexTaskStack, DEFAULT_TASK_STACK_USABLE, LOCAL_STACK_CACHE_CAP,
    MAX_POOLED_STACKS, MIN_TASK_STACK_USABLE, StackPool, TaskStackPool, set_task_stack_size,
    task_stack_usable_bytes,
};

#[inline]
fn raw_class_ptr(cls: *const u8) -> Option<ThinPtr<ClassObject>> {
    NonNull::new(cls.cast_mut().cast::<()>()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

#[inline]
fn raw_enum_ptr(en: *const u8) -> Option<ThinPtr<EnumObject>> {
    NonNull::new(en.cast_mut().cast::<()>()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

// ============================================================================
// C-ABI Exports for Compiled BAML Concurrency Builtins
// ============================================================================

/// Direct C-ABI `spawn { body }` (modifier-free: zero `SwitchFrame` stack switch,
/// zero `baml.spawn.Plan` allocation, zero heap `CancelToken` allocation!).
///
/// Called through a Cranelift anchor stub so `alloc_future_val` is GC-safe on the
/// caller's `BexTaskStack`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_closure(
    worker: *mut OSWorker,
    entry_hdr: u64,
    entry_pay: u64,
    out: *mut Value,
) {
    // SAFETY: Caller guarantees `worker` is valid and anchored.
    let w = unsafe { &mut *worker };
    let entry_val = value_from_parts(entry_hdr, entry_pay);
    let fut = if let Some(sched) = BexScheduler::from_worker(w) {
        // SAFETY: `sched` is alive while `worker` executes; caller is anchored.
        let sched_ptr = std::ptr::from_ref(sched);
        unsafe { (*sched_ptr).spawn_closure_direct(w, entry_val, Value::NULL) }
    } else {
        w.throw_panic(bex2_abi::RtPanic::UserPanic(
            "spawn called without an active BexScheduler",
        ));
        Value::NULL
    };
    if !out.is_null() {
        // SAFETY: Caller passed a valid `out` slot.
        unsafe { *out = fut };
    }
}

/// Direct C-ABI `spawn { body }` carrying the realized `Future<T, E>` `TypeObject`
/// value so `reflect.Type.of_value(fut)` and `fut is Future<T, E>` see exact `<T, E>`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_closure_typed(
    worker: *mut OSWorker,
    entry_hdr: u64,
    entry_pay: u64,
    ty_hdr: u64,
    ty_pay: u64,
    out: *mut Value,
) {
    // SAFETY: Caller guarantees `worker` is valid and anchored.
    let w = unsafe { &mut *worker };
    let entry_val = value_from_parts(entry_hdr, entry_pay);
    let ty_val = value_from_parts(ty_hdr, ty_pay);
    let fut = if let Some(sched) = BexScheduler::from_worker(w) {
        // SAFETY: `sched` is alive while `worker` executes; caller is anchored.
        let sched_ptr = std::ptr::from_ref(sched);
        unsafe { (*sched_ptr).spawn_closure_direct(w, entry_val, ty_val) }
    } else {
        w.throw_panic(RtPanic::UserPanic(
            "spawn called without an active BexScheduler",
        ));
        Value::NULL
    };
    if !out.is_null() {
        // SAFETY: Caller passed a valid `out` slot.
        unsafe { *out = fut };
    }
}

/// Direct C-ABI `Plan`-bearing `spawn` (zero `SwitchFrame` stack switch!).
///
/// Called through a Cranelift anchor stub so `alloc_future_val` is GC-safe on the
/// caller's `BexTaskStack`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_spawn_plan_direct(
    worker: *mut OSWorker,
    plan_hdr: u64,
    plan_pay: u64,
    packed_slots: u64,
    out: *mut Value,
) {
    // SAFETY: Caller guarantees `worker` is valid and anchored.
    let w = unsafe { &mut *worker };
    let plan_val = value_from_parts(plan_hdr, plan_pay);
    let fut = if let Some(sched) = BexScheduler::from_worker(w) {
        // SAFETY: `sched` is alive while `worker` executes; caller is anchored.
        let sched_ptr = std::ptr::from_ref(sched);
        unsafe { (*sched_ptr).spawn_plan_direct(w, plan_val, packed_slots) }
    } else {
        w.throw_panic(RtPanic::UserPanic(
            "spawn called without an active BexScheduler",
        ));
        Value::NULL
    };
    if !out.is_null() {
        // SAFETY: Caller passed a valid `out` slot.
        unsafe { *out = fut };
    }
}

/// Returns the scheduler's monotonic nanosecond clock (`0` allocations).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_monotonic_now_ns() -> u64 {
    monotonic_now_ns()
}

/// Arms a native timer callback (`cb(ctx)`) on `worker`'s [`BexScheduler`] (or the
/// current `OSWorker`'s scheduler when `worker` is null) at monotonic `deadline_ns`
/// (powers `BexHyperTimer` in Stage B).
///
/// Returns `1` if armed, `0` if no active [`BexScheduler`] is available.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_arm_native_timer(
    worker: *mut OSWorker,
    deadline_ns: u64,
    cb: unsafe extern "C" fn(*mut c_void),
    ctx: *mut c_void,
) -> u8 {
    let sched_opt = if !worker.is_null() {
        // SAFETY: Caller guarantees `worker` is valid.
        BexScheduler::from_worker(unsafe { &*worker })
    } else {
        // SAFETY: `CURRENT_WORKER_SLOT` guarantees the scheduler pointer is live on this thread.
        current_scheduler().map(|p| unsafe { &*p })
    };
    let Some(sched) = sched_opt else {
        return 0;
    };
    sched.arm_native_timer(deadline_ns, cb, ctx);
    1
}

/// Wakes a parked (or parking) [`BexTask`] from `bex2_netpoll` outside of
/// `poll_blocking` / `poll_nonblocking` (for example, during concurrent socket `close()`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_wake_bex_task(task: *mut c_void, expected_gen: u32) {
    // SAFETY: Caller guarantees `task` is a non-moving `BexTask` slab pointer.
    unsafe { wake_bex_task_global(task.cast::<BexTask>(), expected_gen) };
}
/// Increments the active `BexTask::shielded_depth` upon entering a `defer` block.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_shield_enter(worker: *mut OSWorker) {
    if worker.is_null() {
        return;
    }
    let task_ptr = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    if !task_ptr.is_null() {
        unsafe {
            (*task_ptr).shielded_depth = (*task_ptr).shielded_depth.saturating_add(1);
        }
    }
}

/// Decrements the active `BexTask::shielded_depth` upon leaving a `defer` block.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_shield_exit(worker: *mut OSWorker) {
    if worker.is_null() {
        return;
    }
    let task_ptr = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    if !task_ptr.is_null() {
        unsafe {
            (*task_ptr).shielded_depth = (*task_ptr).shielded_depth.saturating_sub(1);
        }
    }
}

// ── baml.future.Future<T, E> methods ────────────────────────────────────────

/// `Future.cancel(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_cancel(
    worker: *mut OSWorker,
    fut_hdr: u64,
    fut_pay: u64,
) -> u8 {
    let w = unsafe { &*worker };
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        return 0;
    };
    u8::from(unsafe { sched.cancel_future(fut) })
}

/// `Future.is_settled(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_settled(fut_hdr: u64, fut_pay: u64) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } != FUTURE_PENDING)
}

/// `Future.is_cancelled(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_cancelled(fut_hdr: u64, fut_pay: u64) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_CANCELLED)
}

/// `Future.is_result(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_result(fut_hdr: u64, fut_pay: u64) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_READY)
}

/// `Future.is_error(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_error(fut_hdr: u64, fut_pay: u64) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_ERROR)
}

/// `Future.state(self) -> baml.future.State`.
///
/// Looks up the static `EnumVariantObject` in `state_enum.variants[discriminant]`
/// (`0 = Pending, 1 = Ready, 2 = Error, 3 = Cancelled`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_state(
    _worker: *mut OSWorker,
    state_enum: *const u8,
    fut_hdr: u64,
    fut_pay: u64,
    out: *mut Value,
) {
    let val = value_from_parts(fut_hdr, fut_pay);
    let status = value_as_future(val).map_or(FUTURE_PENDING, |f| unsafe { future_status(f) });
    let result = if let Some(en_ptr) = raw_enum_ptr(state_enum) {
        let variants = unsafe { en_ptr.as_ref().variants() };
        if variants.is_empty() {
            Value::NULL
        } else {
            let idx = usize::try_from(status).unwrap_or(0).min(variants.len() - 1);
            unsafe { enum_variant_to_value(variants[idx]) }
        }
    } else {
        Value::int(status as i64)
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `Future._id(self) -> int`.
///
/// Assigns and returns a permanent, settlement-invariant and GC-relocation-invariant
/// non-zero identity ID stored in `FutureObject::identity_id`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_id(fut_hdr: u64, fut_pay: u64) -> i64 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    i64::from(unsafe { future_identity_id(fut) })
}

// ── baml.spawn.CancelToken methods ──────────────────────────────────────────

/// `CancelToken.new() -> CancelToken` (stored directly in a [`bex2_heap_types::RustInstanceObject`]).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_new(
    worker: *mut OSWorker,
    token_cls: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let inst = w.alloc_rust_arc(raw_class_ptr(token_cls), CancelTokenInner::new());
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.any(tokens: CancelToken[]) -> CancelToken`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_any(
    worker: *mut OSWorker,
    token_cls: *const u8,
    tokens_hdr: u64,
    tokens_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arr_val = value_from_parts(tokens_hdr, tokens_pay);
    let mut parents = Vec::new();
    if unsafe { value_layout(arr_val) } == Some(ObjectLayout::Array) {
        let arr = value_as_raw_ptr(arr_val).cast::<ArrayObject>();
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        if len > 0 {
            let data = unsafe { array_storage_data_ptr(storage.addr().as_ptr().cast::<u8>()) };
            parents.reserve(len);
            for i in 0..len {
                let elem = unsafe { (*data.add(i)).get_relaxed() };
                if let Some(tok) = extract_rust_handle_arc::<CancelTokenInner>(elem) {
                    parents.push(tok);
                }
            }
        }
    }
    let combined = CancelTokenInner::any(&parents);
    let inst = w.alloc_rust_arc(raw_class_ptr(token_cls), combined);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.cancel(self) -> int` (`1` if transitioned, `0` if already cancelled).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_cancel(
    worker: *mut OSWorker,
    token_hdr: u64,
    token_pay: u64,
) -> i64 {
    let w = unsafe { &*worker };
    let val = value_from_parts(token_hdr, token_pay);
    let Some(tok) = extract_rust_handle_arc::<CancelTokenInner>(val) else {
        return 0;
    };
    let transitioned = if let Some(sched) = Scheduler::from_worker(w) {
        sched.fire_cancel_token(&tok)
    } else {
        let mut unused = Vec::new();
        tok.fire(&mut unused)
    };
    i64::from(transitioned)
}

/// `CancelToken.is_cancelled(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_is_cancelled(token_hdr: u64, token_pay: u64) -> u8 {
    let val = value_from_parts(token_hdr, token_pay);
    let Some(tok) = extract_rust_handle_arc::<CancelTokenInner>(val) else {
        return 0;
    };
    u8::from(tok.is_cancelled())
}

// ── baml.sync.Semaphore & Permit methods ────────────────────────────────────

/// `Semaphore.new(capacity: int) -> Semaphore throws baml.errors.InvalidArgument`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_new(
    worker: *mut OSWorker,
    sem_cls: *const u8,
    capacity: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    if capacity <= 0 {
        w.throw_error(RtError::InvalidArgument(
            "Semaphore capacity must be positive",
        ));
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    }

    let cap = usize::try_from(capacity).unwrap_or(usize::MAX);
    let sem = if let Some(sched) = Scheduler::from_worker(w) {
        sched.semaphores.create_semaphore(cap)
    } else {
        SemaphoreInner::new(1, cap)
    };
    let inst = w.alloc_rust_arc(raw_class_ptr(sem_cls), sem);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `Semaphore.capacity(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_capacity(sem_hdr: u64, sem_pay: u64) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.capacity() as i64)
}

/// `Semaphore.active_count(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_active_count(sem_hdr: u64, sem_pay: u64) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.active_count() as i64)
}

/// `Semaphore.queued_count(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_queued_count(sem_hdr: u64, sem_pay: u64) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.queued_count() as i64)
}

/// `Semaphore._admit(self) -> $rust_type`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_admit(
    worker: *mut OSWorker,
    sem_hdr: u64,
    sem_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(sem_hdr, sem_pay);
    let Some(sem) = extract_rust_handle_arc::<SemaphoreInner>(val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let hold = sched.semaphores.admit_single(&sem);
    let handle = w.alloc_rust_handle(None, PermitHandle::Raw(hold));
    if !out.is_null() {
        unsafe { *out = handle };
    }
}

/// `Semaphore._admit(self) -> Permit` (admits or queues on `sem`, returning a `Permit`
/// [`bex2_heap_types::RustInstanceObject`] holding a GC-finalized [`PermitDropGuard`]).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_admit_permit(
    worker: *mut OSWorker,
    permit_cls: *const u8,
    sem_hdr: u64,
    sem_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(sem_hdr, sem_pay);
    let Some(sem) = extract_rust_handle_arc::<SemaphoreInner>(val) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    let hold = sched.semaphores.admit_single(&sem);
    let guard = PermitDropGuard {
        hold,
        coordinator: Arc::clone(&sched.semaphores),
        wake_gate: sched.wake_gate(),
    };
    let inst = w.alloc_rust_handle(raw_class_ptr(permit_cls), PermitHandle::Guarded(guard));
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `baml.sync._admitted(permit: Permit) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_admitted(held_hdr: u64, held_pay: u64) -> u8 {
    extract_permit_hold(value_from_parts(held_hdr, held_pay))
        .map_or(1, |h| u8::from(h.is_admitted()))
}

/// Wraps an admitted semaphore hold in a GC-finalized `Permit` handle.
pub unsafe fn semaphore_permit(w: &mut OSWorker, permit_cls: *const u8, held: Value) -> Value {
    let Some(hold) = extract_permit_hold(held) else {
        return Value::NULL;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        return Value::NULL;
    };
    let guard = PermitDropGuard {
        hold,
        coordinator: Arc::clone(&sched.semaphores),
        wake_gate: sched.wake_gate(),
    };
    w.alloc_rust_handle(raw_class_ptr(permit_cls), PermitHandle::Guarded(guard))
}

/// `baml.sync._release_permit(held: $rust_type) -> void`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_release_permit(
    worker: *mut OSWorker,
    held_hdr: u64,
    held_pay: u64,
) {
    let w = unsafe { &*worker };
    let Some(hold) = extract_permit_hold(value_from_parts(held_hdr, held_pay)) else {
        return;
    };
    if let Some(sched) = Scheduler::from_worker(w) {
        let wakes = sched.semaphores.release_single(&hold);
        for (task, task_gen) in wakes {
            sched.wake_task(task, task_gen);
        }
    }
}

/// `Permit.release(self) -> void`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_permit_release(
    worker: *mut OSWorker,
    permit_hdr: u64,
    permit_pay: u64,
) {
    let w = unsafe { &*worker };
    let Some(hold) = extract_permit_hold(value_from_parts(permit_hdr, permit_pay)) else {
        return;
    };
    if let Some(sched) = Scheduler::from_worker(w) {
        let wakes = sched.semaphores.release_single(&hold);
        for (task, task_gen) in wakes {
            sched.wake_task(task, task_gen);
        }
    }
}

// ── baml.sync.atomic helpers ────────────────────────────────────────────────

/// `baml.sync._held(key)`: returns `key` directly if single instance, or a shallow
/// copy of the array if `key` is an `ArrayObject`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_held(
    worker: *mut OSWorker,
    key_hdr: u64,
    key_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = value_from_parts(key_hdr, key_pay);
    let result = if unsafe { value_layout(key) } == Some(ObjectLayout::Array) {
        let mark = w.root_mark();
        let r_arr = w.push_root(key);
        let arr0 = value_as_raw_ptr(key).cast::<ArrayObject>();
        let (len, _) = unsafe { snapshot_array_len_and_storage(arr0) };
        let elem_ty = unsafe { (*arr0).ty };
        let copy_val = w.alloc_array_val(len, elem_ty);
        let cur_src = w.get_root(r_arr);
        w.pop_roots_to(mark);

        let src_arr = value_as_raw_ptr(cur_src).cast::<ArrayObject>();
        let (src_len, src_storage) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let dst_arr = value_as_raw_ptr(copy_val).cast::<ArrayObject>();
        let copy_len = src_len.min(len);
        if copy_len > 0 {
            let dst_storage = unsafe { (*dst_arr).ptr };
            let src_data =
                unsafe { array_storage_data_ptr(src_storage.addr().as_ptr().cast::<u8>()) };
            let dst_data =
                unsafe { array_storage_data_ptr(dst_storage.addr().as_ptr().cast::<u8>()) };
            let no_gc = w.no_gc();
            for i in 0..copy_len {
                let v = unsafe { (*src_data.add(i)).get_relaxed() };
                w.heap().store_slot(no_gc, unsafe { &*dst_data.add(i) }, v);
            }
            unsafe { (*dst_arr).len = copy_len as u64 };
        }
        copy_val
    } else {
        key
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `baml.sync._enter(held) -> $rust_type?` (returns `Value::NULL` if acquired immediately,
/// else a `RustInstanceObject` wrapping `Arc<AtomicWaitTicket>`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_enter(
    worker: *mut OSWorker,
    key_hdr: u64,
    key_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = value_from_parts(key_hdr, key_pay);
    let task_ptr = w.ext.current_task.cast::<BexTask>();
    let Some(sched) = Scheduler::from_worker(w) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };
    if task_ptr.is_null() {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    }
    let task_gen = unsafe { (*task_ptr).generation(std::sync::atomic::Ordering::Acquire) };
    let ids = extract_atomic_key_ids(
        key,
        &w.runtime().heap,
        sched.atomic_locks.identity_counter(),
    );
    if !ids.is_empty() {
        // Track active atomic lock depth on the `BexTask` so abnormal unwinds clean up
        // via `release_all_for_task`, while normal tasks skip `AtomicLockTable`'s mutex!
        // SAFETY: `task_ptr` is the active `BexTask` exclusively owned by this `OSWorker`.
        #[allow(clippy::cast_possible_truncation)]
        unsafe {
            (*task_ptr).atomic_lock_depth = (*task_ptr)
                .atomic_lock_depth
                .saturating_add(ids.len() as u32);
        }
    }
    let result = match sched.atomic_locks.enter(task_ptr, task_gen, &ids) {
        None => Value::NULL,
        Some(ticket) => w.alloc_rust_arc(None, ticket),
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `baml.sync._exit(held) -> void`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_exit(worker: *mut OSWorker, key_hdr: u64, key_pay: u64) {
    let w = unsafe { &*worker };
    let key = value_from_parts(key_hdr, key_pay);
    let task_ptr = w.ext.current_task.cast::<BexTask>();
    if task_ptr.is_null() {
        return;
    }
    if let Some(sched) = Scheduler::from_worker(w) {
        let task_gen = unsafe { (*task_ptr).generation(std::sync::atomic::Ordering::Acquire) };
        let ids = extract_atomic_key_ids(
            key,
            &w.runtime().heap,
            sched.atomic_locks.identity_counter(),
        );
        if !ids.is_empty() {
            // SAFETY: `task_ptr` is the active `BexTask` exclusively owned by this `OSWorker`.
            #[allow(clippy::cast_possible_truncation)]
            unsafe {
                (*task_ptr).atomic_lock_depth = (*task_ptr)
                    .atomic_lock_depth
                    .saturating_sub(ids.len() as u32);
            }
        }
        let wakes = sched.atomic_locks.exit(task_ptr, task_gen, &ids);
        for (t, g) in wakes {
            sched.wake_task(t, g);
        }
    }
}

// ── baml.sync.Channel<T> methods ────────────────────────────────────────────

/// Extracts `ThinPtr<TypeObject>` from a `type` `Value`.
#[inline]
fn extract_type_object_ptr(val: Value) -> Option<ThinPtr<TypeObject>> {
    if unsafe { value_layout(val) } != Some(ObjectLayout::Type) {
        return None;
    }
    let raw = value_as_raw_ptr(val);
    NonNull::new(raw.cast()).map(|nn| unsafe { ThinPtr::from_addr(nn) })
}

/// Borrows `&ChannelInner` from a `Channel<T>` `Value` without touching `Arc` refcounts.
#[inline]
unsafe fn borrow_channel<'a>(ch_hdr: u64, ch_pay: u64) -> Option<&'a ChannelInner> {
    unsafe {
        extract_rust_handle_ref::<ChannelInner>(
            value_from_parts(ch_hdr, ch_pay),
            bex2_heap_types::arc_payload_vtable_traced::<ChannelInner>(),
        )
    }
}

/// Borrows `&TaskIdInner` from a `TaskId` `Value` without touching `Arc` refcounts.
#[inline]
unsafe fn borrow_task_id<'a>(id_hdr: u64, id_pay: u64) -> Option<&'a TaskIdInner> {
    unsafe {
        extract_rust_handle_ref::<TaskIdInner>(
            value_from_parts(id_hdr, id_pay),
            bex2_heap_types::arc_payload_vtable_cloneable::<TaskIdInner>(),
        )
    }
}

/// Allocates a `Channel<T>` (`capacity < 0` = unbounded, `capacity >= 0` = bounded/rendezvous).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_new(
    worker: *mut OSWorker,
    channel_cls: *const u8,
    capacity: i64,
    ty_hdr: u64,
    ty_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let type_args = [extract_type_object_ptr(value_from_parts(ty_hdr, ty_pay))
        .unwrap_or(w.sentinels().unknown_type)];
    let ch = if capacity < 0 {
        ChannelInner::unbounded()
    } else {
        ChannelInner::bounded(usize::try_from(capacity).unwrap_or(usize::MAX))
    };
    let inst = w.alloc_rust_arc_traced(raw_class_ptr(channel_cls), ch, &type_args);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

#[inline]
fn wake_channel_peers(
    w: &OSWorker,
    wake: Option<(*mut BexTask, u32)>,
    skipped: Vec<(*mut BexTask, u32)>,
) {
    if (wake.is_some() || !skipped.is_empty())
        && let Some(sched) = Scheduler::from_worker(w)
    {
        if let Some((wt, wg)) = wake {
            sched.wake_task(wt, wg);
        }
        for (wt, wg) in skipped {
            sched.wake_task(wt, wg);
        }
    }
}

/// Non-suspending send attempt (`0` = sent, `1` = full/would-block, `2` = closed).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_try_send_fast(
    worker: *mut OSWorker,
    ch_hdr: u64,
    ch_pay: u64,
    val_hdr: u64,
    val_pay: u64,
) -> i64 {
    let w = unsafe { &*worker };
    let Some(ch) = (unsafe { borrow_channel(ch_hdr, ch_pay) }) else {
        return i64::from(CHANNEL_WAIT_CLOSED);
    };
    let val = value_from_parts(val_hdr, val_pay);
    let mut skipped = Vec::new();
    let (status, wake) =
        Scheduler::apply_try_send_outcome(w.heap(), ch, val, ch.try_send(val, &mut skipped));
    wake_channel_peers(w, wake, skipped);
    i64::from(status)
}

/// Non-suspending receive attempt (`0` = received into `*out`, `1` = empty/would-block, `2` = closed).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_try_recv_fast(
    worker: *mut OSWorker,
    ch_hdr: u64,
    ch_pay: u64,
    out: *mut Value,
) -> i64 {
    let w = unsafe { &*worker };
    let Some(ch) = (unsafe { borrow_channel(ch_hdr, ch_pay) }) else {
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return i64::from(CHANNEL_WAIT_CLOSED);
    };
    let mut skipped = Vec::new();
    let (status, val, wake) =
        Scheduler::apply_try_recv_outcome(w.heap(), ch, ch.try_recv(&mut skipped));
    wake_channel_peers(w, wake, skipped);
    if !out.is_null() {
        unsafe { *out = val };
    }
    i64::from(status)
}

/// `Channel.close(self) -> void throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_close(worker: *mut OSWorker, ch_hdr: u64, ch_pay: u64) {
    let w = unsafe { &*worker };
    let Some(ch) = (unsafe { borrow_channel(ch_hdr, ch_pay) }) else {
        return;
    };
    let wakes = ch.close();
    if let Some(sched) = Scheduler::from_worker(w) {
        for (wt, wg) in wakes {
            sched.wake_task(wt, wg);
        }
    }
}

/// `Channel.is_closed(self) -> bool throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_is_closed(ch_hdr: u64, ch_pay: u64) -> u8 {
    unsafe { borrow_channel(ch_hdr, ch_pay) }.map_or(1, |ch| u8::from(ch.is_closed()))
}

/// `Channel.len(self) -> int throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_len(ch_hdr: u64, ch_pay: u64) -> i64 {
    unsafe { borrow_channel(ch_hdr, ch_pay) }.map_or(0, |ch| ch.len() as i64)
}

/// `Channel.capacity(self) -> int? throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_capacity(ch_hdr: u64, ch_pay: u64, out: *mut Value) {
    let res = match unsafe { borrow_channel(ch_hdr, ch_pay) }.and_then(ChannelInner::capacity) {
        Some(cap) => Value::int(cap as i64),
        None => Value::NULL,
    };
    if !out.is_null() {
        unsafe { *out = res };
    }
}

/// Computes the monotonic deadline (ns) from an optional `bigint` nanosecond timeout:
/// `null` -> `u64::MAX` (infinite wait), `<= 0` -> `0` (non-positive), `> 0` -> `now + ns`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_deadline_ns(ns_hdr: u64, ns_pay: u64) -> u64 {
    let val = value_from_parts(ns_hdr, ns_pay);
    if val.is_null() {
        return u64::MAX;
    }
    let delay_ns = extract_delay_nanos(val);
    if delay_ns == 0 {
        return 0;
    }
    monotonic_now_ns()
        .saturating_add(delay_ns)
        .clamp(1, u64::MAX - 1)
}

/// Reads and clears the status (`0 = OK`, `1 = TIMED_OUT`, `2 = CLOSED`) recorded
/// in `current_task.park_arg` immediately after a cold `baml_rt_channel_wait` receive.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_last_status(worker: *mut OSWorker) -> i64 {
    if worker.is_null() {
        return i64::from(CHANNEL_WAIT_OK);
    }
    let task_ptr = unsafe { (*worker).0.ext.current_task.cast::<BexTask>() };
    if task_ptr.is_null() {
        return i64::from(CHANNEL_WAIT_OK);
    }
    let status = unsafe { (*task_ptr).park_arg };
    unsafe { (*task_ptr).park_arg = 0 };
    status as i64
}

/// Cold error-raising helper for `channel_try_recv`, `channel_recv`, and
/// `channel_recv_timeout`. Raises a typed `ChannelClosed`, `ChannelEmpty`, or
/// `baml.errors.Timeout` exception without ever multiplexing status into the
/// payload type `T`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_throw_recv_err(
    worker: *mut OSWorker,
    status: i64,
    closed_cls: *const u8,
    err_cls: *const u8,
    duration_hdr: u64,
    duration_pay: u64,
) {
    let w = unsafe { &mut *worker };
    let duration = value_from_parts(duration_hdr, duration_pay);
    let is_closed = status == i64::from(CHANNEL_WAIT_CLOSED) || err_cls.is_null();
    let raw_cls = if is_closed { closed_cls } else { err_cls };
    let Some(cls) = raw_class_ptr(raw_cls) else {
        w.throw_panic(bex2_abi::RtPanic::Unreachable(
            "missing channel error class metadata",
        ));
        return;
    };
    let mark = w.root_mark();
    let exc = if is_closed || duration.is_null() {
        let msg = w.alloc_string_val(if is_closed {
            "channel is closed"
        } else {
            "channel is empty"
        });
        w.alloc_instance_with_fields(cls, &[msg])
    } else {
        let r_dur = w.push_root(duration);
        let msg = w.alloc_string_val("channel recv timed out");
        let r_msg = w.push_root(msg);
        let tt = w.alloc_string_val("channel_recv");
        let (msg_live, dur_live) = (w.get_root(r_msg), w.get_root(r_dur));
        w.alloc_instance_with_fields(cls, &[msg_live, dur_live, tt])
    };
    w.pop_roots_to(mark);
    w.raise_exception(exc);
}

/// Cold helper raised on targets without green-thread stack switching (Windows x86-64)
/// when a channel `send`/`recv`/`send_timeout`/`recv_timeout` would need to suspend.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_channel_wait_unsupported(worker: *mut OSWorker) {
    let w = unsafe { &mut *worker };
    w.throw_panic(bex2_abi::RtPanic::HostUnavailable {
        resource: "baml.sync.Channel",
        message: "suspending channel waits are not supported on Windows x86-64",
    });
}

// ── baml.spawn.TaskId methods ───────────────────────────────────────────────

/// `TaskId.current() -> TaskId throws never` (lazy monotonic `u64`, cloneable for `deep_copy`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_task_id_current(
    worker: *mut OSWorker,
    task_id_cls: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let task_ptr = w.ext.current_task.cast::<BexTask>();
    let id = if !task_ptr.is_null()
        && let Some(sched) = Scheduler::from_worker(w)
    {
        // SAFETY: `task_ptr` is the currently executing `BexTask` on `worker`.
        unsafe { sched.current_task_id(task_ptr) }
    } else {
        w.direct_task_id()
    };
    let inst = w.alloc_rust_handle_cloneable(raw_class_ptr(task_id_cls), TaskIdInner(id));
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `TaskId.eq(self, other: TaskId) -> bool throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_task_id_eq(a_hdr: u64, a_pay: u64, b_hdr: u64, b_pay: u64) -> u8 {
    let a = unsafe { borrow_task_id(a_hdr, a_pay) };
    let b = unsafe { borrow_task_id(b_hdr, b_pay) };
    u8::from(match (a, b) {
        (Some(x), Some(y)) => x.0 == y.0,
        _ => false,
    })
}

/// `TaskId._hash_bytes(self) -> uint8array` (domain-tagged LE bytes of the inner `u64`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_task_id_hash(
    worker: *mut OSWorker,
    id_hdr: u64,
    id_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let id = unsafe { borrow_task_id(id_hdr, id_pay) }.map_or(0, |t| t.0);
    let mut buf = [0u8; 16];
    buf[..8].copy_from_slice(b"TaskId\0\0");
    buf[8..].copy_from_slice(&id.to_le_bytes());
    let bytes_val = w.alloc_bytes_val(&buf);
    if !out.is_null() {
        unsafe { *out = bytes_val };
    }
}

/// `TaskId.to_string(self) -> string throws never` (renders `"TaskId(<n>)"`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_task_id_to_string(
    worker: *mut OSWorker,
    id_hdr: u64,
    id_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let id = unsafe { borrow_task_id(id_hdr, id_pay) }.map_or(0, |t| t.0);
    let text = format!("TaskId({id})");
    let s = w.alloc_string_val(&text);
    if !out.is_null() {
        unsafe { *out = s };
    }
}

// ── baml.sys.OsThread methods ───────────────────────────────────────────────

/// `baml.sys.OsThread.spawn(name: string? = null, stack_size: int? = null) -> OsThread throws InvalidArgument`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_os_thread_baml_spawn(
    worker: *mut OSWorker,
    os_thread_cls: *const u8,
    name_hdr: u64,
    name_pay: u64,
    stack_hdr: u64,
    stack_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let name_val = value_from_parts(name_hdr, name_pay);
    let stack_val = value_from_parts(stack_hdr, stack_pay);

    let name_opt = if name_val.is_null() {
        None
    } else if let Some(s) = unsafe { bex2_heap::read_string_str(name_val) } {
        Some(s.to_owned())
    } else {
        w.throw_error(RtError::InvalidArgument(
            "OsThread.spawn: name must be a string or null",
        ));
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    let stack_opt = if stack_val.is_null() {
        None
    } else if let Some(sz) = stack_val.as_int() {
        if sz <= 0 {
            w.throw_error(RtError::InvalidArgument(
                "OsThread.spawn: stack_size must be positive",
            ));
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
            return;
        }
        Some(usize::try_from(sz).unwrap_or(usize::MAX))
    } else {
        w.throw_error(RtError::InvalidArgument(
            "OsThread.spawn: stack_size must be an int or null",
        ));
        if !out.is_null() {
            unsafe { *out = Value::NULL };
        }
        return;
    };

    match w.in_native(|| os_thread::spawn_os_thread(name_opt.as_deref(), stack_opt)) {
        Ok(handle) => {
            let inst = w.alloc_rust_arc(raw_class_ptr(os_thread_cls), handle);
            if !out.is_null() {
                unsafe { *out = inst };
            }
        }
        Err(err) => {
            let msg = format!("OsThread.spawn failed: {err}");
            w.throw_error(RtError::InvalidArgument(&msg));
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
        }
    }
}

/// `baml.sys.OsThread.main() -> OsThread throws InvalidArgument`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_os_thread_baml_main(
    worker: *mut OSWorker,
    os_thread_cls: *const u8,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    match os_thread::main_thread() {
        Some(handle) => {
            let inst = w.alloc_rust_arc(raw_class_ptr(os_thread_cls), handle);
            if !out.is_null() {
                unsafe { *out = inst };
            }
        }
        None => {
            w.throw_error(RtError::InvalidArgument(
                "OsThread.main is unavailable in this host environment",
            ));
            if !out.is_null() {
                unsafe { *out = Value::NULL };
            }
        }
    }
}

/// `baml.sys.OsThread.is_current(self) -> bool throws never`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_os_thread_baml_is_current(thread_hdr: u64, thread_pay: u64) -> u8 {
    let val = value_from_parts(thread_hdr, thread_pay);
    let Some(handle) = extract_rust_handle_arc::<os_thread::OsThreadHandle>(val) else {
        return 0;
    };
    u8::from(handle.is_current())
}

/// `baml.sys.OsThread.eq(self, other: OsThread) -> bool throws never` (identity via `Arc::ptr_eq`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_os_thread_baml_eq(
    a_hdr: u64,
    a_pay: u64,
    b_hdr: u64,
    b_pay: u64,
) -> u8 {
    let a = extract_rust_handle_arc::<os_thread::OsThreadHandle>(value_from_parts(a_hdr, a_pay));
    let b = extract_rust_handle_arc::<os_thread::OsThreadHandle>(value_from_parts(b_hdr, b_pay));
    u8::from(matches!((a, b), (Some(x), Some(y)) if Arc::ptr_eq(&x, &y)))
}

/// `baml.sys.OsThread._hash_bytes(self) -> uint8array` (domain-tagged LE bytes of `Arc::as_ptr`).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_os_thread_baml_hash(
    worker: *mut OSWorker,
    thread_hdr: u64,
    thread_pay: u64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = value_from_parts(thread_hdr, thread_pay);
    let addr = extract_rust_handle_arc::<os_thread::OsThreadHandle>(val)
        .map_or(0u64, |h| Arc::as_ptr(&h) as usize as u64);
    let mut buf = [0u8; 16];
    buf[..8].copy_from_slice(b"OsThread");
    buf[8..].copy_from_slice(&addr.to_le_bytes());
    let bytes_val = w.alloc_bytes_val(&buf);
    if !out.is_null() {
        unsafe { *out = bytes_val };
    }
}
