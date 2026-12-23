//! Clean-room AOT runtime (`libbex2_runtime.a`) for Cranelift and WebAssembly
//! compiled BAML programs.
//!
//! Depends internally on `bex2_heap_types`, `bex2_heap`, `bex2_abi`, `baml_type`,
//! and `bex2_scheduler` (100% Tokio-free), and exports:
//! - Cross-platform C-ABI allocation, GC, and safepoint/overflow entrypoints ([`alloc_abi`]).
//! - Wait-free `ArrayObject`, epoch seqlock `MapObject`, `SmallString`/`String`/`StringSlice`,
//!   non-moving `BytesObject`, two's-complement `BigIntObject`, equality, type tests,
//!   open-world virtual dispatch, exceptions, and core I/O ([`ops`]).
//! - JSON parsing and serialization with custom BAML hooks ([`json`]).
//! - Packed-executable CLI dispatch and optional C `main` entry (`cli_entry`, stackful
//!   builds only), and the embedding API of the stackless model (`embed`).
//! - The output writer for `print`/`eprintln` ([`output`]).
//! - Static metadata materialization and BEP-092 C-ABI runtime hooks ([`native_abi`], [`static_materialize`]).

#![allow(
    unsafe_code,
    clippy::cast_ptr_alignment,
    clippy::missing_safety_doc,
    clippy::float_cmp
)]

pub mod alloc_abi;
#[cfg(not(stackless))]
pub mod cli_entry;
pub mod dynamic;
#[cfg(stackless)]
pub mod embed;
#[cfg(stackless)]
pub mod embed_json;
pub mod graft;
pub mod json;
pub(crate) mod json_stream;
pub mod native_abi;
pub mod ops;
pub mod output;
pub mod reflect;
pub mod resumable;
pub mod runtime_builtins;
pub mod runtime_compile;
pub mod runtime_symbols;
pub mod static_materialize;
mod telemetry;
#[cfg(not(target_arch = "wasm32"))]
pub mod telemetry_session;

pub use bex2_abi::{OSWorker, Runtime};
pub use bex2_heap::{
    EXTERNAL_BYTES_GC_THRESHOLD, GcStats, Heap, INITIAL_SPACE_SIZE, OWNED_GC_THRESHOLD,
    OnGcCompleteHook, SPACE_PER_LIVE, SafepointCoordinator, StackMaps, read_string_bytes,
    read_string_str,
};
pub use bex2_scheduler::{
    BexScheduler, BexStackArenaPool, BexTask, BexTaskHandle, BexTaskStack, CancelNode,
    ChannelInner, ChannelWaitStatus, ChannelWaiter, DynamicPackageDesc, DynamicPackageSlot,
    ExternalPumpFn, IoPollerOps, NativeAsyncOps, NativeFutureHandle, NativeFutureTask, NetWaitOps,
    PKG_INIT_ERROR, PKG_INIT_RUN, PKG_INIT_SKIP, PKG_INIT_WAIT, PackageInitState, PackageInitTable,
    RunItem, Scheduler, SwitchFrame, TaskIdInner, TelemetryHooks, WaiterNode,
    allocate_dynamic_package_id, baml_rt_arm_native_timer, baml_rt_async_await, baml_rt_await_any,
    baml_rt_await_slow, baml_rt_cancel_native_future, baml_rt_cancel_token_any,
    baml_rt_cancel_token_cancel, baml_rt_cancel_token_is_cancelled, baml_rt_cancel_token_new,
    baml_rt_channel_capacity, baml_rt_channel_close, baml_rt_channel_deadline_ns,
    baml_rt_channel_is_closed, baml_rt_channel_last_status, baml_rt_channel_len,
    baml_rt_channel_new, baml_rt_channel_throw_recv_err, baml_rt_channel_try_recv_fast,
    baml_rt_channel_try_send_fast, baml_rt_channel_wait, baml_rt_channel_wait_unsupported,
    baml_rt_collect_garbage, baml_rt_drop_native_future_handle, baml_rt_future_cancel,
    baml_rt_future_id, baml_rt_future_is_cancelled, baml_rt_future_is_error,
    baml_rt_future_is_result, baml_rt_future_is_settled, baml_rt_future_state, baml_rt_io_wait,
    baml_rt_monotonic_now_ns, baml_rt_net_wait, baml_rt_nf_waker_clone, baml_rt_nf_waker_drop,
    baml_rt_nf_waker_wake, baml_rt_nf_waker_wake_by_ref, baml_rt_os_thread_baml_eq,
    baml_rt_os_thread_baml_hash, baml_rt_os_thread_baml_is_current, baml_rt_os_thread_baml_main,
    baml_rt_os_thread_baml_spawn, baml_rt_permit_release, baml_rt_pkg_init_begin,
    baml_rt_pkg_init_end, baml_rt_register_external_pump, baml_rt_semaphore_active_count,
    baml_rt_semaphore_admit, baml_rt_semaphore_admit_permit, baml_rt_semaphore_admitted,
    baml_rt_semaphore_capacity, baml_rt_semaphore_new, baml_rt_semaphore_queued_count,
    baml_rt_semaphore_release_permit, baml_rt_semaphore_wait_permit, baml_rt_shield_enter,
    baml_rt_shield_exit, baml_rt_sleep, baml_rt_spawn_closure, baml_rt_spawn_closure_typed,
    baml_rt_spawn_native_future, baml_rt_spawn_native_future_on_gate, baml_rt_spawn_plan_direct,
    baml_rt_sync_atomic_wait, baml_rt_sync_enter, baml_rt_sync_exit, baml_rt_sync_held,
    baml_rt_task_id_current, baml_rt_task_id_eq, baml_rt_task_id_hash, baml_rt_task_id_to_string,
    baml_rt_wake_bex_task, baml_rt_yield, register_external_pump, wake_task_from_io,
};
#[cfg(not(stackless))]
pub use bex2_scheduler::{
    BexStackArena, ChaseLevDeque, OSWorkerParker, SchedulerParkState, baml_rt_program_init_once,
    baml_rt_spawn_plan, ensure_package_initialized,
};
pub use static_materialize::{MaterializedProgram, materialize_static_metadata};
