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
//! - Unified [`SchedulerParkState`] (`nmspinning` + LIFO [`OSWorkerParker`]),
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

pub mod deque;
pub mod future;
pub mod park;
pub mod pkg_init;
pub mod scheduler;
pub mod stack;
pub mod switch;
pub mod sync;
pub(crate) mod sync_primitives;
pub mod task;

use std::{ffi::c_void, ptr::NonNull, sync::Arc};

use bex2_abi::{
    FUTURE_PENDING, OSWorker, array_storage_data_ptr, enum_variant_to_value, instance_slots_ptr,
    value_as_raw_ptr, value_from_parts, value_layout,
};
use bex2_heap_types::{
    ArrayObject, ClassObject, EnumObject, FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_READY,
    InstanceObject, ObjectLayout, ThinPtr, Value,
};
pub use deque::{ChaseLevDeque, DEQUE_CAPACITY};
pub use future::{
    AwaitAnyGroup, LOCAL_WAITER_CACHE_BATCH, LOCAL_WAITER_CACHE_CAP, WAITER_KIND_AWAIT_ANY,
    WAITER_KIND_SINGLE, WaiterNode, WaiterPool, future_identity_id, future_mark_observed,
    future_read_settled, future_settle, future_settle_with_release, future_status,
    future_try_push_waiter, value_as_future,
};
pub use park::{
    IDLE_EMPTY, OSWorkerParker, ParkStateSnapshot, PushIdleOutcome, SchedulerParkState,
    SetPollerParkedOutcome, TimerEntry, TimerHeap, TimerTarget, VyukovMpscQueue,
};
pub use pkg_init::{
    DynamicPackageDesc, DynamicPackageSlot, PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP,
    PKG_INIT_WAIT, PackageInitState, PackageInitTable, RustTaskTrampolineFn,
    alloc_rust_task_closure, allocate_dynamic_package_id, baml_rt_pkg_init_begin,
    baml_rt_pkg_init_end, baml_rt_program_init_once, bex2_rust_closure_trampoline,
    call_program_init_in_task, call_trampoline_in_task, call_typed_trampoline_in_task,
    ensure_package_initialized, task_await_future, task_io_wait, task_program_init_once,
    task_sleep_ns, task_spawn_simple, task_yield,
};
pub use scheduler::{
    BexScheduler, CAbiNativeFutureDropFn, CAbiNativeFuturePollFn, IoPollerOps, IoWakeCallbackFn,
    NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, NativeAsyncOps, NetWaitOps,
    Scheduler, SchedulerWakeGate, TelemetryHooks, bex2_scheduler_cancel_native_future,
    bex2_scheduler_drop_native_future_handle, bex2_scheduler_spawn_native_future,
    current_scheduler, extract_delay_nanos, extract_permit_hold, extract_rust_handle_arc,
    get_or_init_io_poller, io_poller_state, monotonic_now_ns, register_io_poller,
    register_io_poller_raw, register_native_async_ops, register_net_wait_ops, wake_bex_task_global,
    wake_task_from_io,
};
pub use stack::{
    BexStackArena, BexStackArenaPool, BexTaskStack, DEFAULT_TASK_STACK_USABLE,
    LOCAL_STACK_CACHE_BATCH, LOCAL_STACK_CACHE_CAP, MAIN_STACK_USABLE, MAX_POOLED_STACKS,
    RUNTIME_STACK_RESERVE, STACKS_PER_ARENA, StackPool, stack_guard_pages_enabled,
    task_stack_usable_bytes,
};
pub use switch::{
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_spawn_plan, baml_rt_sync_atomic_wait,
    baml_rt_yield, bex2_task_boot_trampoline, enter_task, return_to_scheduler,
};
pub use sync::{
    AtomicLockTable, AtomicWaitTicket, CANCEL_INLINE_MAX, CANCEL_SHARD_COUNT, CancelNode,
    CancelTokenInner, FinishCancelOutcome, PaddedChildShard, PermitDropGuard, PermitHandle,
    PermitHold, SemaphoreCoordinator, SemaphoreInner, extract_atomic_key_ids, instance_identity_id,
    snapshot_array_len_and_storage,
};
pub use task::{
    ActiveWait, BexTask, BexTaskHandle, BexTaskSlab, LOCAL_TASK_CACHE_BATCH, LOCAL_TASK_CACHE_CAP,
    MAX_TASK_SLAB_CHUNKS, NET_WAIT_CLOSED, NET_WAIT_READY, NET_WAIT_TIMED_OUT, NativeFutureHandle,
    NativeFutureTask, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY,
    PARK_OP_AWAIT_SLOW, PARK_OP_COMPLETE, PARK_OP_IO_WAIT, PARK_OP_NET_WAIT, PARK_OP_NONE,
    PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN, PARK_OP_SPAWN_SIMPLE, PARK_OP_YIELD,
    RUN_ITEM_TAG_NATIVE_FUTURE, RunItem, SWITCH_FRAME_SIZE, SwitchFrame, TASK_DEAD, TASK_FREE,
    TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE, TASK_RUNNING, TASKS_PER_SLAB,
    pack_state_gen, pack_task_handle, set_task_embedder_data, task_embedder_data, unpack_state_gen,
    unpack_task_handle,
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
    entry_hdr: usize,
    entry_pay: usize,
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
        w.throw_message("spawn called without an active BexScheduler");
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
    entry_hdr: usize,
    entry_pay: usize,
    ty_hdr: usize,
    ty_pay: usize,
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
        w.throw_message("spawn called without an active BexScheduler");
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
    plan_hdr: usize,
    plan_pay: usize,
    packed_slots: usize,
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
        w.throw_message("spawn called without an active BexScheduler");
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

/// Registers the static [`ClassObject`] for `baml.panics.Cancelled`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_register_cancelled_class(worker: *mut OSWorker, cls: *const u8) {
    if !worker.is_null()
        && let Some(cls_ptr) = raw_class_ptr(cls)
    {
        unsafe { (*worker).runtime().set_cancelled_class(Some(cls_ptr)) };
    }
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
    fut_hdr: usize,
    fut_pay: usize,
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
pub unsafe extern "C" fn baml_rt_future_is_settled(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } != FUTURE_PENDING)
}

/// `Future.is_cancelled(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_cancelled(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_CANCELLED)
}

/// `Future.is_result(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_result(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = value_from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_READY)
}

/// `Future.is_error(self) -> bool`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_future_is_error(fut_hdr: usize, fut_pay: usize) -> u8 {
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
    fut_hdr: usize,
    fut_pay: usize,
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
pub unsafe extern "C" fn baml_rt_future_id(fut_hdr: usize, fut_pay: usize) -> i64 {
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
    let inst = w.alloc_rust_handle(raw_class_ptr(token_cls), CancelTokenInner::new());
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.any(tokens: CancelToken[]) -> CancelToken`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_any(
    worker: *mut OSWorker,
    token_cls: *const u8,
    tokens_hdr: usize,
    tokens_pay: usize,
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
    let inst = w.alloc_rust_handle(raw_class_ptr(token_cls), combined);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.cancel(self) -> int` (`1` if transitioned, `0` if already cancelled).
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_cancel_token_cancel(
    worker: *mut OSWorker,
    token_hdr: usize,
    token_pay: usize,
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
pub unsafe extern "C" fn baml_rt_cancel_token_is_cancelled(
    token_hdr: usize,
    token_pay: usize,
) -> u8 {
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
    invalid_arg_cls: *const u8,
    capacity: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    if capacity <= 0 {
        if let Some(err_cls) = raw_class_ptr(invalid_arg_cls) {
            let mark = w.root_mark();
            let err_val = unsafe { w.alloc_instance_val(err_cls) };
            let r_err = w.push_root(err_val);
            let msg = w.alloc_string_val("Semaphore capacity must be positive");
            let cur_err = w.get_root(r_err);
            w.pop_roots_to(mark);
            let inst_raw = value_as_raw_ptr(cur_err);
            let inst = unsafe {
                ThinPtr::<InstanceObject>::from_addr(NonNull::new_unchecked(inst_raw.cast()))
                    .as_ref()
            };
            let slot_count = usize::from(*inst.type_args()) + usize::from(*inst.fields());
            if slot_count >= 1 {
                let slots = unsafe { instance_slots_ptr(inst_raw) };
                w.heap()
                    .store_slot(w.no_gc(), unsafe { &*slots.add(0) }, msg);
            }
            w.set_exception(cur_err);
        } else {
            w.throw_message("Semaphore capacity must be positive");
        }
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
    let inst = w.alloc_rust_handle(raw_class_ptr(sem_cls), sem);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `Semaphore.capacity(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_capacity(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.capacity() as i64)
}

/// `Semaphore.active_count(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_active_count(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.active_count() as i64)
}

/// `Semaphore.queued_count(self) -> int`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_queued_count(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_rust_handle_arc::<SemaphoreInner>(value_from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.queued_count() as i64)
}

/// `Semaphore._admit(self) -> $rust_type`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_semaphore_admit(
    worker: *mut OSWorker,
    sem_hdr: usize,
    sem_pay: usize,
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
    sem_hdr: usize,
    sem_pay: usize,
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
pub unsafe extern "C" fn baml_rt_semaphore_admitted(held_hdr: usize, held_pay: usize) -> u8 {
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
    held_hdr: usize,
    held_pay: usize,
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
    permit_hdr: usize,
    permit_pay: usize,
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
    key_hdr: usize,
    key_pay: usize,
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
        let copy_val = w.alloc_array_val(len, Some(elem_ty));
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
    key_hdr: usize,
    key_pay: usize,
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
        // Record entered lock IDs on the active `BexTask` so abnormal unwinds clean up
        // via `release_all_for_task`, while normal tasks skip `AtomicLockTable`'s mutex!
        // SAFETY: `task_ptr` is the active `BexTask` exclusively owned by this `OSWorker`.
        unsafe { (*task_ptr).held_atomic_locks.extend_from_slice(&ids) };
    }
    let result = match sched.atomic_locks.enter(task_ptr, task_gen, &ids) {
        None => Value::NULL,
        Some(ticket) => w.alloc_rust_handle(None, ticket),
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `baml.sync._exit(held) -> void`.
#[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
pub unsafe extern "C" fn baml_rt_sync_exit(worker: *mut OSWorker, key_hdr: usize, key_pay: usize) {
    let w = unsafe { &*worker };
    let key = value_from_parts(key_hdr, key_pay);
    let task_ptr = w.ext.current_task.cast::<BexTask>();
    if task_ptr.is_null() {
        return;
    }
    if let Some(sched) = Scheduler::from_worker(w) {
        let ids = extract_atomic_key_ids(
            key,
            &w.runtime().heap,
            sched.atomic_locks.identity_counter(),
        );
        if !ids.is_empty() {
            // SAFETY: `task_ptr` is the active `BexTask` exclusively owned by this `OSWorker`.
            let held = unsafe { &mut (*task_ptr).held_atomic_locks };
            for &id in &ids {
                if let Some(pos) = held.iter().position(|&x| x == id) {
                    held.swap_remove(pos);
                }
            }
        }
        let wakes = sched.atomic_locks.exit(task_ptr, &ids);
        for (t, g) in wakes {
            sched.wake_task(t, g);
        }
    }
}
