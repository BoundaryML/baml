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
mod deque;
mod future;
mod handles;
pub mod os_thread;
#[cfg(not(stackless))]
mod park;
mod pkg_init;
mod roots;
mod scheduler;
#[cfg(not(stackless))]
mod stack;
mod stack_size;
#[cfg(stackless)]
pub mod stackless;
#[cfg(not(stackless))]
mod suspend;
#[cfg(not(stackless))]
mod switch;
mod sync;
mod sync_primitives;
mod task;
mod task_report;
#[cfg(stackless)]
mod task_stack;
mod timers;
#[cfg(all(windows, not(stackless)))]
mod windows;

#[cfg(not(stackless))]
pub use async_closure::{
    RustAsyncStartOutcome, alloc_rust_async_closure, alloc_rust_async_closure_with_params,
    baml_rt_rust_async_closure_trampoline,
};
pub use c_api::*;
pub use future::{
    FutureCallbackFn, future_identity_id, future_mark_observed, future_status, value_as_future,
};
pub use handles::{extract_rust_handle_arc, extract_rust_handle_ref};
pub use pkg_init::InitEntry;
pub use roots::{PackageInitId, PackageInitOutcome, RootTaskId, RootTaskOutcome};
#[cfg(not(stackless))]
pub use scheduler::DeadlockHook;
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
#[cfg(not(stackless))]
pub use stack::BexTaskStack;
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
    baml_rt_channel_wait, baml_rt_collect_garbage, baml_rt_semaphore_wait_permit, baml_rt_sleep,
    baml_rt_sync_atomic_wait, baml_rt_yield, call_on_stack, call_on_thread_stack,
};
pub use sync::{CancelTokenInner, snapshot_array_len_and_storage};
pub use task::{
    BexTask, BexTaskRef, BootSlots, NativeFutureHandle, RootCall, RootCallEnd, RunItem,
    set_task_embedder_data, task_embedder_data,
};
pub use task_report::{DEADLOCK_MESSAGE, StuckTask, TaskReport, Waiting, WaitsOn};
#[cfg(stackless)]
pub use task_stack::BexTaskStack;
pub use timers::TimerHandle;

/// Internals that only the tests of this crate use.
#[doc(hidden)]
pub mod internals {
    #[cfg(baml_loom)]
    pub use crate::sync_primitives::WakeFlag;
    #[cfg(stackless)]
    pub use crate::task_stack::BexStackArenaPool;
    #[cfg(not(stackless))]
    pub use crate::{
        deque::{ChaseLevDeque, DEQUE_CAPACITY},
        park::{
            GlobalQueue, IDLE_EMPTY, OSWorkerParker, ParkHost, ParkStateSnapshot,
            SchedulerParkState, Watchdog,
        },
        stack::{
            BexStackArenaPool, MAX_POOLED_STACKS, RUNTIME_STACK_RESERVE, STACKS_PER_ARENA,
            TRIM_BATCH,
        },
    };
    pub use crate::{
        future::{
            StateWord, WaiterNode, WaiterTarget, future_identity_id, future_link_waiter,
            future_read_settled, future_settle, future_unlink_waiter, link_waiter, settle_waiters,
            unlink_waiter,
        },
        handles::extract_delay_nanos,
        scheduler::{wait_until, wake_waiting},
        stack_size::{DEFAULT_TASK_STACK_USABLE, MAIN_STACK_USABLE},
        sync::{
            AdmissionTable, CANCEL_INLINE_MAX, CancelNode, ChannelInner, Need, SemaphoreInner,
            TaskIdInner, Ticket, atomic_key_id, extract_atomic_key_ids,
        },
        sync_primitives::FastMutex,
        task::{
            BexTaskSlab, CHANNEL_WAIT_CLOSED, CHANNEL_WAIT_OK, CHANNEL_WAIT_TIMED_OUT,
            NativeFutureState, NativeFutureTask, TASK_PARKED, TASK_RUNNABLE, pack_state_gen,
        },
        timers::{TimerHeap, TimerTarget, Timers},
    };
}
