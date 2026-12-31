#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss
)]

#[cfg(not(stackless))]
mod async_closure;
mod c_api;
#[cfg(not(stackless))]
pub mod deque;
pub mod future;
mod handles;
pub mod os_thread;
pub mod park;
pub mod pkg_init;
mod roots;
pub mod scheduler;
#[cfg(not(stackless))]
pub mod stack;
mod stack_size;
#[cfg(stackless)]
pub mod stackless;
#[cfg(not(stackless))]
mod suspend;
#[cfg(not(stackless))]
pub mod switch;
pub mod sync;
pub(crate) mod sync_primitives;
pub mod task;
pub mod task_report;
#[cfg(stackless)]
pub mod task_stack;

#[cfg(not(stackless))]
pub use async_closure::{
    ASYNC_START_PENDING, ASYNC_START_READY, ASYNC_START_THREW, RustAsyncStartFn,
    RustAsyncStartOutcome, alloc_rust_async_closure, alloc_rust_async_closure_with_params,
    baml_rt_rust_async_closure_trampoline,
};
pub use c_api::*;
#[cfg(not(stackless))]
pub use deque::{ChaseLevDeque, DEQUE_CAPACITY};
pub use future::{
    FutureCallbackFn, StateWord, WaiterNode, WaiterTarget, future_identity_id, future_link_waiter,
    future_mark_observed, future_read_settled, future_register_callback, future_settle,
    future_status, future_unlink_waiter, value_as_future,
};
pub use handles::{extract_delay_nanos, extract_rust_handle_arc, extract_rust_handle_ref};
#[cfg(not(stackless))]
pub use park::{
    GlobalQueue, IDLE_EMPTY, OSWorkerParker, ParkHost, ParkStateSnapshot, SchedulerParkState,
    Watchdog,
};
pub use park::{TimerHandle, TimerHeap, TimerTarget, Timers};
pub use pkg_init::{InitEntry, PackageInitState, PackageInitTable};
pub use roots::{PackageInitId, PackageInitOutcome, RootTaskId, RootTaskOutcome};
#[cfg(stackless)]
pub use scheduler::DriverStatus;
pub use scheduler::{
    BexScheduler, CallableFutureTyFn, DiagnosticWriterFn, ExternalPumpFn, IoPollerOps,
    IoWakeCallbackFn, NATIVE_ASYNC_DONE, NATIVE_ASYNC_THREW, NATIVE_ASYNC_WAIT, NativeAsyncOps,
    Scheduler, SchedulerWakeGate, TaskFailedHook, TelemetryHooks, current_scheduler,
    get_or_init_io_poller, io_poller_state, monotonic_now_ns, register_callable_future_ty_fn,
    register_external_pump, register_io_poller_raw, register_native_async_ops,
    set_diagnostic_writer, wake_task_from_io, with_active_os_worker,
    with_worker_in_native_if_running,
};
#[doc(hidden)]
pub use scheduler::{wait_until, wake_waiting};
#[cfg(not(stackless))]
pub use stack::{
    BexStackArena, BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_BATCH, LOCAL_STACK_CACHE_CAP,
    MAX_POOLED_STACKS, RUNTIME_STACK_RESERVE, STACKS_PER_ARENA, TRIM_BATCH,
    stack_guard_pages_enabled, task_stack_usable_bytes,
};
pub use stack_size::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE};
#[cfg(stackless)]
pub use stackless::{
    StacklessConfig, baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow,
    baml_rt_channel_wait, baml_rt_collect_garbage, baml_rt_semaphore_wait_permit, baml_rt_sleep,
    baml_rt_stack_suspend, baml_rt_sync_atomic_wait, baml_rt_yield, call_on_thread_stack,
};
#[cfg(not(stackless))]
pub use suspend::{bridge_suspend, task_await_future};
#[cfg(not(stackless))]
pub use switch::{
    SWITCHES_STACKS, baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow,
    baml_rt_channel_wait, baml_rt_collect_garbage, baml_rt_finalizer_loop_trampoline,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_sync_atomic_wait,
    baml_rt_task_boot_trampoline, baml_rt_yield, call_on_stack, call_on_thread_stack, enter_task,
    return_to_scheduler,
};
pub use sync::{
    AdmissionTable, CANCEL_INLINE_MAX, CANCEL_SHARD_COUNT, CancelNode, CancelTokenInner,
    ChannelInner, ChannelStatus, ChannelWaiter, Need, PermitDropGuard, SemaphoreInner, TaskIdInner,
    Ticket, WakeList, atomic_key_id, extract_atomic_key_ids, snapshot_array_len_and_storage,
};
#[doc(hidden)]
pub use sync_primitives::FastMutex;
#[cfg(baml_loom)]
pub use sync_primitives::WakeFlag;
#[cfg(baml_loom)]
pub use task::NativeFutureState;
pub use task::{
    ActiveWait, BexTask, BexTaskRef, BexTaskSlab, BootSlots, CHANNEL_WAIT_CLOSED, CHANNEL_WAIT_OK,
    CHANNEL_WAIT_TIMED_OUT, LOCAL_TASK_CACHE_BATCH, LOCAL_TASK_CACHE_CAP, MAX_TASK_SLAB_CHUNKS,
    NativeFutureHandle, NativeFutureTask, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT,
    PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE,
    PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT, PARK_OP_NONE, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
    PARK_OP_YIELD, RUN_ITEM_TAG_NATIVE_FUTURE, RootCall, RootCallEnd, RunItem, SWITCH_FRAME_SIZE,
    SwitchFrame, TASK_DEAD, TASK_FREE, TASK_NOTIFIED, TASK_PARKED, TASK_PARKING, TASK_RUNNABLE,
    TASK_RUNNING, TASKS_PER_SLAB, pack_state_gen, pack_task_handle, set_task_embedder_data,
    task_embedder_data, unpack_state_gen, unpack_task_handle,
};
pub use task_report::{DEADLOCK_MESSAGE, StuckTask, TaskReport, Waiting, WaitsOn};
#[cfg(stackless)]
pub use task_stack::{
    BexStackArenaPool, BexTaskStack, LOCAL_STACK_CACHE_CAP, MIN_TASK_STACK_USABLE,
    set_task_stack_size, task_stack_usable_bytes,
};
