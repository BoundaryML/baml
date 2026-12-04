//! Clean-room M:N work-stealing scheduler (`bex2_scheduler`) for the `bex2_*`
//! multi-worker AOT runtime.
//!
//! Depends ONLY on `bex2_heap_types` and `bex2_heap` (plus `libc` on Unix for
//! guard-paged `mmap`/`mprotect`/`munmap`). Completely Tokio-free and `btel_*`-free.
//!
//! Exports:
//! - Guard-paged [`BexTaskStack`]s and bounded [`StackPool`] ([`stack`]).
//! - Cross-platform [`SwitchFrame`], `enter_task`, `return_to_scheduler`, and
//!   naked parking stubs ([`switch`]).
//! - Non-moving [`BexTask`] slabs and suspended-task GC root scanning ([`task`]).
//! - Lock-free [`bex2_heap_types::FutureObject`] settlement and pooled refcounted
//!   [`WaiterNode`]s ([`future`]).
//! - 256-slot Chase-Lev work-stealing [`ChaseLevDeque`] ([`deque`]).
//! - `CancelToken`, `Semaphore` (with multi-semaphore atomic admission), and
//!   GC-relocation-safe `sync.atomic` locks ([`sync`]).
//! - Lazy `N`-[`OSWorker`] work-stealing [`Scheduler`], timers, and Phase 3
//!   (`bex2_io` / `bex2_telemetry`) plugin hooks ([`scheduler`]).

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

pub mod deque;
pub mod future;
pub mod pkg_init;
pub mod scheduler;
pub mod service;
pub mod stack;
pub mod switch;
pub mod sync;
pub mod task;

use std::{ffi::c_void, sync::Arc};

use bex2_heap::OSWorker;
use bex2_heap_types::{
    layout::{FUTURE_CANCELLED, FUTURE_ERROR, FUTURE_PENDING, FUTURE_READY},
    object::{ArrayObject, ArrayStorageObject, ClassObject, InstanceObject, OwnedObject},
    value::{Value, atomic_load_value_relaxed, atomic_store_value_pub, tag},
};
pub use deque::{ChaseLevDeque, DEQUE_CAPACITY};
pub use future::{
    AwaitAnyGroup, WAITER_KIND_AWAIT_ANY, WAITER_KIND_SINGLE, WaiterNode, WaiterPool,
    future_identity_id, future_mark_observed, future_read_settled, future_settle, future_status,
    future_try_push_waiter, value_as_future,
};
pub use pkg_init::{
    DynamicPackageDesc, DynamicPackageSlot, PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP,
    PKG_INIT_WAIT, PackageInitState, PackageInitTable, RustTaskTrampolineFn,
    allocate_dynamic_package_id, baml_rt_pkg_init_begin, baml_rt_pkg_init_end,
    baml_rt_program_init_once, bex2_rust_closure_trampoline, call_program_init_in_task,
    call_trampoline_in_task, ensure_package_initialized, task_await_future, task_io_wait,
    task_program_init_once, task_sleep_ns, task_spawn_simple, task_yield,
};
pub use scheduler::{
    ExtraRootsFn, SERVICE_WORKER_STACK, Scheduler, SchedulerWakeGate, TaskFailedHook,
    TelemetryHooks, extract_delay_nanos, extract_instance_handle_arc, extract_owned_arc,
    extract_permit_hold, monotonic_now_ns, wake_task_from_io,
};
pub use service::{ServiceCall, ServiceOutcome};
pub use stack::{
    BexTaskStack, DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE, MAX_POOLED_STACKS,
    RUNTIME_STACK_RESERVE, StackPool, task_stack_usable_bytes,
};
pub use switch::{
    baml_rt_await_any, baml_rt_await_slow, baml_rt_io_wait, baml_rt_semaphore_wait_permit,
    baml_rt_sleep, baml_rt_spawn_plan, baml_rt_spawn_simple, baml_rt_sync_atomic_wait,
    baml_rt_yield, bex2_task_boot_trampoline, enter_task, return_to_scheduler,
};
pub use sync::{
    AtomicLockTable, AtomicWaitTicket, CancelTokenInner, PermitDropGuard, PermitHold,
    SemaphoreCoordinator, SemaphoreInner, extract_atomic_key_ids, instance_identity_id,
    snapshot_array_len_and_storage,
};
pub use task::{
    ActiveWait, BexTask, BexTaskSlab, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
    PARK_OP_COMPLETE, PARK_OP_IO_WAIT, PARK_OP_NONE, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
    PARK_OP_SPAWN_PLAN, PARK_OP_SPAWN_SIMPLE, PARK_OP_YIELD, SWITCH_FRAME_SIZE, SwitchFrame,
    TASK_DEAD, TASK_FREE, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE, TASK_RUNNING,
    TASKS_PER_SLAB, pack_state_gen, pack_task_handle, unpack_state_gen, unpack_task_handle,
};

// ============================================================================
// OwnedObject Drop Hooks for Arc-Backed Handles
// ============================================================================

unsafe extern "C" fn drop_boxed_arc<T>(data: *mut c_void) {
    if !data.is_null() {
        unsafe { drop(Box::from_raw(data.cast::<Arc<T>>())) };
    }
}

unsafe extern "C" fn drop_permit_guard(data: *mut c_void) {
    if !data.is_null() {
        let guard = unsafe { Box::from_raw(data.cast::<PermitDropGuard>()) };
        let wakes = guard.coordinator.release_single(&guard.hold);
        // `drop_permit_guard` executes inside `PendingFinalizers::run_native_drops()`
        // AFTER Stop-The-World GC resumes, so waking admitted waiters through
        // `guard.wake_gate` is both deadlock-free and UAF-free even after `Scheduler::drop`.
        for (task, task_gen) in wakes {
            unsafe { guard.wake_gate.wake_task(task, task_gen) };
        }
    }
}

fn alloc_owned_arc<T>(worker: &mut OSWorker, arc: Arc<T>) -> Value {
    let raw = Box::into_raw(Box::new(arc)).cast::<c_void>();
    worker.alloc_owned(raw, Some(drop_boxed_arc::<T>))
}

fn alloc_wrapper_instance(
    worker: &mut OSWorker,
    class: *const ClassObject,
    handle_val: Value,
) -> Value {
    let mark = worker.root_mark();
    let r_handle = worker.push_root(handle_val);
    let inst_val = unsafe { worker.alloc_instance(class) };
    let cur_handle = worker.get_root(r_handle);
    worker.pop_roots_to(mark);

    let inst = inst_val.as_ptr_unchecked().cast::<InstanceObject>();
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    unsafe {
        let slot_count = (*(*inst).class).slot_count();
        if slot_count >= 1 {
            atomic_store_value_pub(slots.add(0), cur_handle);
        }
    }
    inst_val
}

// ============================================================================
// C-ABI Exports for Compiled BAML Concurrency Builtins
// ============================================================================

/// Registers the static `.rodata` [`ClassObject`] for `baml.panics.Cancelled`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_register_cancelled_class(
    worker: *mut OSWorker,
    cls: *const ClassObject,
) {
    if !worker.is_null() && !cls.is_null() {
        unsafe { (*worker).runtime.set_cancelled_class(cls) };
    }
}

/// Increments the active `BexTask::shielded_depth` upon entering a `defer` block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_shield_enter(worker: *mut OSWorker) {
    if worker.is_null() {
        return;
    }
    let task_ptr = unsafe { (*worker).header.current_task.cast::<BexTask>() };
    if !task_ptr.is_null() {
        unsafe {
            (*task_ptr).shielded_depth = (*task_ptr).shielded_depth.saturating_add(1);
        }
    }
}

/// Decrements the active `BexTask::shielded_depth` upon leaving a `defer` block.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_shield_exit(worker: *mut OSWorker) {
    if worker.is_null() {
        return;
    }
    let task_ptr = unsafe { (*worker).header.current_task.cast::<BexTask>() };
    if !task_ptr.is_null() {
        unsafe {
            (*task_ptr).shielded_depth = (*task_ptr).shielded_depth.saturating_sub(1);
        }
    }
}

// ── baml.future.Future<T, E> methods ────────────────────────────────────────

/// `Future.cancel(self) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_cancel(
    worker: *mut OSWorker,
    fut_hdr: usize,
    fut_pay: usize,
) -> u8 {
    let w = unsafe { &*worker };
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    let Some(sched) = Scheduler::from_worker(w) else {
        return 0;
    };
    u8::from(unsafe { sched.cancel_future(fut) })
}

/// `Future.is_settled(self) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_is_settled(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } != FUTURE_PENDING)
}

/// `Future.is_cancelled(self) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_is_cancelled(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_CANCELLED)
}

/// `Future.is_result(self) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_is_result(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_READY)
}

/// `Future.is_error(self) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_is_error(fut_hdr: usize, fut_pay: usize) -> u8 {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    u8::from(unsafe { future_status(fut) } == FUTURE_ERROR)
}

/// `Future.state(self) -> baml.future.State`.
///
/// Looks up the static `EnumVariantObject` in `state_enum_cls.variants_ptr[discriminant]`
/// (`0 = Pending, 1 = Ready, 2 = Error, 3 = Cancelled`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_state(
    _worker: *mut OSWorker,
    state_enum_cls: *const ClassObject,
    fut_hdr: usize,
    fut_pay: usize,
    out: *mut Value,
) {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let status = value_as_future(val).map_or(FUTURE_PENDING, |f| unsafe { future_status(f) });
    let result = if !state_enum_cls.is_null() {
        let count = unsafe { (*state_enum_cls).variant_count };
        let variants = unsafe { (*state_enum_cls).variants_ptr };
        let idx = usize::try_from(status)
            .unwrap_or(0)
            .min(count.saturating_sub(1));
        if !variants.is_null() && idx < count {
            let var_ptr = unsafe { *variants.add(idx) };
            Value::ptr(tag::ENUM_VARIANT, var_ptr.cast::<u8>().cast_mut())
        } else {
            Value::NULL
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
/// non-zero 27-bit identity ID stored in `FutureObject::header` bits `32..58`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_future_id(fut_hdr: usize, fut_pay: usize) -> i64 {
    let val = Value::from_parts(fut_hdr, fut_pay);
    let Some(fut) = value_as_future(val) else {
        return 0;
    };
    i64::from(unsafe { future_identity_id(fut) })
}

// ── baml.spawn.CancelToken methods ──────────────────────────────────────────

/// `CancelToken.new() -> CancelToken`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_cancel_token_new(
    worker: *mut OSWorker,
    token_cls: *const ClassObject,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let handle = alloc_owned_arc(w, CancelTokenInner::new());
    let inst = alloc_wrapper_instance(w, token_cls, handle);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.any(tokens: CancelToken[]) -> CancelToken`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_cancel_token_any(
    worker: *mut OSWorker,
    token_cls: *const ClassObject,
    tokens_hdr: usize,
    tokens_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let arr_val = Value::from_parts(tokens_hdr, tokens_pay);
    let mut parents = Vec::new();
    if arr_val.type_id() == tag::ARRAY && !arr_val.as_ptr_unchecked().is_null() {
        let arr = arr_val.as_ptr_unchecked().cast::<ArrayObject>();
        let (len, storage) = unsafe { snapshot_array_len_and_storage(arr) };
        if len > 0 && !storage.is_null() {
            let data = unsafe { ArrayStorageObject::data_ptr(storage) };
            parents.reserve(len);
            for i in 0..len {
                let elem = unsafe { atomic_load_value_relaxed(data.add(i)) };
                if let Some(tok) = extract_instance_handle_arc::<CancelTokenInner>(elem) {
                    parents.push(tok);
                }
            }
        }
    }
    let combined = CancelTokenInner::any(&parents);
    let handle = alloc_owned_arc(w, combined);
    let inst = alloc_wrapper_instance(w, token_cls, handle);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `CancelToken.cancel(self) -> int` (`1` if transitioned, `0` if already cancelled).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_cancel_token_cancel(
    worker: *mut OSWorker,
    token_hdr: usize,
    token_pay: usize,
) -> i64 {
    let w = unsafe { &*worker };
    let val = Value::from_parts(token_hdr, token_pay);
    let Some(tok) = extract_instance_handle_arc::<CancelTokenInner>(val) else {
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_cancel_token_is_cancelled(
    token_hdr: usize,
    token_pay: usize,
) -> u8 {
    let val = Value::from_parts(token_hdr, token_pay);
    let Some(tok) = extract_instance_handle_arc::<CancelTokenInner>(val) else {
        return 0;
    };
    u8::from(tok.is_cancelled())
}

// ── baml.sync.Semaphore & Permit methods ────────────────────────────────────

/// `Semaphore.new(capacity: int) -> Semaphore throws baml.errors.InvalidArgument`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_new(
    worker: *mut OSWorker,
    sem_cls: *const ClassObject,
    invalid_arg_cls: *const ClassObject,
    capacity: i64,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    if capacity <= 0 {
        if !invalid_arg_cls.is_null() {
            let mark = w.root_mark();
            let err_val = unsafe { w.alloc_instance(invalid_arg_cls) };
            let r_err = w.push_root(err_val);
            let msg = w.alloc_string("Semaphore capacity must be positive");
            let cur_err = w.get_root(r_err);
            w.pop_roots_to(mark);
            let inst = cur_err.as_ptr_unchecked().cast::<InstanceObject>();
            let slots = unsafe { InstanceObject::slots_ptr(inst) };
            unsafe {
                if (*(*inst).class).slot_count() >= 1 {
                    atomic_store_value_pub(slots.add(0), msg);
                }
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
    let handle = alloc_owned_arc(w, sem);
    let inst = alloc_wrapper_instance(w, sem_cls, handle);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `Semaphore.capacity(self) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_capacity(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_instance_handle_arc::<SemaphoreInner>(Value::from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.capacity() as i64)
}

/// `Semaphore.active_count(self) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_active_count(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_instance_handle_arc::<SemaphoreInner>(Value::from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.active_count() as i64)
}

/// `Semaphore.queued_count(self) -> int`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_queued_count(sem_hdr: usize, sem_pay: usize) -> i64 {
    extract_instance_handle_arc::<SemaphoreInner>(Value::from_parts(sem_hdr, sem_pay))
        .map_or(0, |s| s.queued_count() as i64)
}

/// `Semaphore._admit(self) -> $rust_type`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_admit(
    worker: *mut OSWorker,
    sem_hdr: usize,
    sem_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(sem_hdr, sem_pay);
    let Some(sem) = extract_instance_handle_arc::<SemaphoreInner>(val) else {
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
    let owned = alloc_owned_arc(w, hold);
    if !out.is_null() {
        unsafe { *out = owned };
    }
}

/// `Semaphore._admit(self) -> Permit` (admits or queues on `sem`, returning a `Permit`
/// wrapper `InstanceObject` with a GC-finalized [`PermitDropGuard`] in slot 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_admit_permit(
    worker: *mut OSWorker,
    permit_cls: *const ClassObject,
    sem_hdr: usize,
    sem_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let val = Value::from_parts(sem_hdr, sem_pay);
    let Some(sem) = extract_instance_handle_arc::<SemaphoreInner>(val) else {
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
    let guard = Box::new(PermitDropGuard {
        hold,
        coordinator: Arc::clone(&sched.semaphores),
        wake_gate: sched.wake_gate(),
    });
    let owned = w.alloc_owned(
        Box::into_raw(guard).cast::<c_void>(),
        Some(drop_permit_guard),
    );
    let inst = alloc_wrapper_instance(w, permit_cls, owned);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `baml.sync._admitted(permit: Permit) -> bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_admitted(held_hdr: usize, held_pay: usize) -> u8 {
    extract_permit_hold(Value::from_parts(held_hdr, held_pay))
        .map_or(1, |h| u8::from(h.is_admitted()))
}

/// `baml.sync._permit(held: $rust_type) -> Permit`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_permit(
    worker: *mut OSWorker,
    permit_cls: *const ClassObject,
    held_hdr: usize,
    held_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let Some(hold) = extract_owned_arc::<PermitHold>(Value::from_parts(held_hdr, held_pay)) else {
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
    let guard = Box::new(PermitDropGuard {
        hold,
        coordinator: Arc::clone(&sched.semaphores),
        wake_gate: sched.wake_gate(),
    });
    let owned = w.alloc_owned(
        Box::into_raw(guard).cast::<c_void>(),
        Some(drop_permit_guard),
    );
    let inst = alloc_wrapper_instance(w, permit_cls, owned);
    if !out.is_null() {
        unsafe { *out = inst };
    }
}

/// `baml.sync._release_permit(held: $rust_type) -> void`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_semaphore_release_permit(
    worker: *mut OSWorker,
    held_hdr: usize,
    held_pay: usize,
) {
    let w = unsafe { &*worker };
    let Some(hold) = extract_owned_arc::<PermitHold>(Value::from_parts(held_hdr, held_pay)) else {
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_permit_release(
    worker: *mut OSWorker,
    permit_hdr: usize,
    permit_pay: usize,
) {
    let w = unsafe { &*worker };
    let val = Value::from_parts(permit_hdr, permit_pay);
    if val.type_id() != tag::INSTANCE || val.as_ptr_unchecked().is_null() {
        return;
    }
    let inst = val.as_ptr_unchecked().cast::<InstanceObject>();
    let slots = unsafe { InstanceObject::slots_ptr(inst) };
    let owned_val = unsafe { atomic_load_value_relaxed(slots.add(0)) };
    if owned_val.type_id() != tag::OWNED || owned_val.as_ptr_unchecked().is_null() {
        return;
    }
    let owned = owned_val.as_ptr_unchecked().cast::<OwnedObject>();
    let guard_ptr = unsafe { (*owned).data.cast::<PermitDropGuard>() };
    if guard_ptr.is_null() {
        return;
    }
    let hold = unsafe { Arc::clone(&(*guard_ptr).hold) };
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
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_sync_held(
    worker: *mut OSWorker,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = Value::from_parts(key_hdr, key_pay);
    let result = if key.type_id() == tag::ARRAY && !key.as_ptr_unchecked().is_null() {
        let mark = w.root_mark();
        let r_arr = w.push_root(key);
        let arr0 = key.as_ptr_unchecked().cast::<ArrayObject>();
        let (len, _) = unsafe { snapshot_array_len_and_storage(arr0) };
        let elem_ty = unsafe { (*arr0).elem_ty };
        let copy_val = w.alloc_array(len, elem_ty);
        let cur_src = w.get_root(r_arr);
        w.pop_roots_to(mark);

        let src_arr = cur_src.as_ptr_unchecked().cast::<ArrayObject>();
        let (src_len, src_storage) = unsafe { snapshot_array_len_and_storage(src_arr) };
        let dst_arr = copy_val.as_ptr_unchecked().cast::<ArrayObject>();
        let copy_len = src_len.min(len);
        if copy_len > 0 && !src_storage.is_null() && !unsafe { (*dst_arr).storage }.is_null() {
            let src_data = unsafe { ArrayStorageObject::data_ptr(src_storage) };
            let dst_data = unsafe { ArrayStorageObject::data_ptr((*dst_arr).storage) };
            for i in 0..copy_len {
                let v = unsafe { atomic_load_value_relaxed(src_data.add(i)) };
                unsafe { atomic_store_value_pub(dst_data.add(i), v) };
            }
            unsafe { (*dst_arr).len = copy_len };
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
/// else an `OwnedObject` wrapping `Arc<AtomicWaitTicket>`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_sync_enter(
    worker: *mut OSWorker,
    key_hdr: usize,
    key_pay: usize,
    out: *mut Value,
) {
    let w = unsafe { &mut *worker };
    let key = Value::from_parts(key_hdr, key_pay);
    let task_ptr = w.header.current_task.cast::<BexTask>();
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
    let ids = extract_atomic_key_ids(key, &w.runtime.heap, sched.atomic_locks.identity_counter());
    let result = match sched.atomic_locks.enter(task_ptr, task_gen, &ids) {
        None => Value::NULL,
        Some(ticket) => alloc_owned_arc(w, ticket),
    };
    if !out.is_null() {
        unsafe { *out = result };
    }
}

/// `baml.sync._exit(held) -> void`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn baml_rt_sync_exit(worker: *mut OSWorker, key_hdr: usize, key_pay: usize) {
    let w = unsafe { &*worker };
    let key = Value::from_parts(key_hdr, key_pay);
    let task_ptr = w.header.current_task.cast::<BexTask>();
    if task_ptr.is_null() {
        return;
    }
    if let Some(sched) = Scheduler::from_worker(w) {
        let ids =
            extract_atomic_key_ids(key, &w.runtime.heap, sched.atomic_locks.identity_counter());
        let wakes = sched.atomic_locks.exit(task_ptr, &ids);
        for (t, g) in wakes {
            sched.wake_task(t, g);
        }
    }
}
