#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::float_cmp
)]

pub mod alloc_abi;
pub mod call;
pub mod cli_args;
#[cfg(not(stackless))]
pub mod cli_entry;
pub(crate) mod display;
pub mod dynamic;
#[cfg(stackless)]
pub mod embed;
pub mod graft;
pub mod json;
pub(crate) mod json_decode;
pub(crate) mod json_decode_extras;
pub mod json_encode;
pub mod json_text;
#[cfg(not(target_family = "wasm"))]
mod macro_pipe;
pub mod native_abi;
pub mod ops;
pub mod output;
pub mod owned_value;
pub mod reflect;
pub mod resumable;
pub mod runtime_builtins;
pub mod runtime_compile;
pub mod runtime_symbols;
pub mod slot_ref;
pub mod static_materialize;
pub mod trace;
mod value_walk;

pub use bex2_abi::{OSWorker, Runtime};
pub use bex2_heap::{
    EXTERNAL_BYTES_GC_THRESHOLD, GcStats, Heap, INITIAL_SPACE_SIZE, OWNED_GC_THRESHOLD,
    OnGcCompleteHook, SafepointCoordinator, StackMaps, read_string_bytes, read_string_str,
};
pub use bex2_scheduler::{
    BexScheduler, BexStackArenaPool, BexTask, BexTaskStack, CallableFutureTyFn, CancelNode,
    ChannelInner, ChannelWaitStatus, ChannelWaiter, ExternalPumpFn, IoPollerOps, NativeAsyncOps,
    NativeFutureHandle, NativeFutureTask, NetWaitOps, PackageInitState, PackageInitTable, RunItem,
    Scheduler, SwitchFrame, TaskIdInner, TelemetryHooks, WaiterNode, baml_rt_arm_native_timer,
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_cancel_native_future,
    baml_rt_cancel_token_any, baml_rt_cancel_token_cancel, baml_rt_cancel_token_is_cancelled,
    baml_rt_cancel_token_new, baml_rt_channel_capacity, baml_rt_channel_close,
    baml_rt_channel_deadline_ns, baml_rt_channel_is_closed, baml_rt_channel_last_status,
    baml_rt_channel_len, baml_rt_channel_new, baml_rt_channel_throw_recv_err,
    baml_rt_channel_try_recv_fast, baml_rt_channel_try_send_fast, baml_rt_channel_wait,
    baml_rt_channel_wait_unsupported, baml_rt_collect_garbage, baml_rt_drop_native_future_handle,
    baml_rt_future_cancel, baml_rt_future_failed_unobserved, baml_rt_future_id,
    baml_rt_future_is_cancelled, baml_rt_future_is_error, baml_rt_future_is_result,
    baml_rt_future_is_settled, baml_rt_future_state, baml_rt_global_spawn_closure_typed,
    baml_rt_global_spawn_plan_direct, baml_rt_io_wait, baml_rt_monotonic_now_ns,
    baml_rt_mutex_clone, baml_rt_mutex_lock, baml_rt_mutex_new, baml_rt_mutex_try_lock_fast,
    baml_rt_mutex_unlock, baml_rt_mutex_wait, baml_rt_net_wait, baml_rt_nf_waker_clone,
    baml_rt_nf_waker_drop, baml_rt_nf_waker_wake, baml_rt_nf_waker_wake_by_ref,
    baml_rt_os_thread_baml_eq, baml_rt_os_thread_baml_hash, baml_rt_os_thread_baml_is_current,
    baml_rt_os_thread_baml_main, baml_rt_os_thread_baml_spawn, baml_rt_permit_release,
    baml_rt_register_external_pump, baml_rt_semaphore_active_count, baml_rt_semaphore_admit,
    baml_rt_semaphore_admit_permit, baml_rt_semaphore_admitted, baml_rt_semaphore_capacity,
    baml_rt_semaphore_new, baml_rt_semaphore_queued_count, baml_rt_semaphore_release_permit,
    baml_rt_semaphore_wait_permit, baml_rt_shield_enter, baml_rt_shield_exit, baml_rt_sleep,
    baml_rt_spawn_closure, baml_rt_spawn_closure_typed, baml_rt_spawn_native_future,
    baml_rt_spawn_native_future_on_gate, baml_rt_spawn_plan_direct, baml_rt_task_id_current,
    baml_rt_task_id_eq, baml_rt_task_id_hash, baml_rt_task_id_to_string, baml_rt_wake_bex_task,
    baml_rt_yield, register_callable_future_ty_fn, register_external_pump,
};
#[cfg(not(stackless))]
pub use bex2_scheduler::{
    BexStackArena, ChaseLevDeque, OSWorkerParker, SchedulerParkState, baml_rt_program_init_once,
    baml_rt_spawn_plan,
};
pub use slot_ref::{
    baml_rt_slot_ref_load, baml_rt_slot_ref_new_array_elem, baml_rt_slot_ref_new_cell,
    baml_rt_slot_ref_new_field, baml_rt_slot_ref_new_map_entry, baml_rt_slot_ref_new_mutex,
    baml_rt_slot_ref_store,
};
pub use static_materialize::{MaterializedProgram, materialize_static_metadata};
