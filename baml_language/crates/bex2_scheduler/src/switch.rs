//! Cross-platform `BexTask` context switching (`enter_task` / `return_to_scheduler`)
//! and naked parking stubs enforcing the **zero-Rust-frame invariant** on suspended
//! `BexTaskStack`s.
//!
//! Supported architectures:
//! - `aarch64` (176-byte [`crate::task::SwitchFrame`], `x21` NEVER saved).
//! - `x86_64` `SysV` (80-byte [`crate::task::SwitchFrame`], `r15` NEVER saved).
//! - `x86_64` Windows MSVC (256-byte [`crate::task::SwitchFrame`], `r15` NEVER saved,
//!   NT TEB stack limits swapped via `gs:[0x08]`/`gs:[0x10]`/`gs:[0x1478]`).

use bex2_abi::OSWorker;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::{
    OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET,
};

use crate::task::BexTask;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use crate::task::{
    BEX_TASK_BOOT_ARG_COUNT_OFFSET, BEX_TASK_BOOT_ARGS_PTR_OFFSET, BEX_TASK_BOOT_FN_OFFSET,
    BEX_TASK_BOOT_OUT_OFFSET, BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
    BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET, BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET,
    BEX_TASK_CURRENT_WORKER_OFFSET, BEX_TASK_PARK_ARG_OFFSET, BEX_TASK_PARK_DEADLINE_OFFSET,
    BEX_TASK_PARK_OP_OFFSET, BEX_TASK_PARK_VAL0_HDR_OFFSET, BEX_TASK_SP_OFFSET,
    PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
    PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT,
    PARK_OP_IO_WAIT, PARK_OP_NET_WAIT, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN,
    PARK_OP_YIELD,
};

/// Calls `run(data)` on the stack of the worker's thread, which is larger than
/// that of a task and has a guard page. There `run` cannot call compiled code or
/// suspend.
///
/// # Safety
/// `worker` must be the running one, and `run` must not unwind.
pub unsafe fn call_on_thread_stack(
    worker: *mut OSWorker,
    run: unsafe extern "C" fn(*mut core::ffi::c_void),
    data: *mut core::ffi::c_void,
) {
    unsafe {
        if (&*worker).ext.current_task.is_null() {
            // Not in a task, so this is that stack already.
            run(data);
        } else {
            call_on_scheduler_stack(worker, run, data);
        }
    }
}

/// Cold handler reached from `return_to_scheduler` if compiled code attempts to
/// suspend outside an active `BexTask` (`current_task == null`) or with Rust
/// frames on the task stack (`rust_depth != 0`) (`NB-93`/`NB-94`).
///
/// When `current_task == null && rust_depth == 0` and the embedder opted into
/// [`bex2_abi::PARK_FLAG_INLINE_ERROR`] on this guest worker, records
/// [`bex2_abi::PARK_FLAG_INLINE_PARKED`] and sets a pending zero-alloc
/// exception so the inline call unwinds cleanly instead of aborting the host
/// process. All other invalid park states abort immediately.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
#[cold]
#[inline(never)]
unsafe extern "C" fn baml_rt_park_invalid_state(
    worker: *mut OSWorker,
    current_task: *mut core::ffi::c_void,
    rust_depth: u32,
) {
    use std::io::Write;
    if !worker.is_null() && current_task.is_null() && rust_depth == 0 {
        // SAFETY: `worker` is the running guest worker on this thread.
        let w = unsafe { &mut *worker };
        if (w.ext.park_flags & bex2_abi::PARK_FLAG_INLINE_ERROR) != 0 {
            w.ext.park_flags |= bex2_abi::PARK_FLAG_INLINE_PARKED;
            w.ext.has_exception = 1;
            w.ext.thrown_value = bex2_heap_types::Value::NULL;
            w.ext.thrown_context = bex2_heap_types::Value::NULL;
            return;
        }
    }
    let _ = writeln!(
        std::io::stderr(),
        "FATAL(bex2_scheduler): invalid park state in return_to_scheduler \
         (worker={worker:p}, current_task={current_task:p}, rust_depth={rust_depth})"
    );
    std::process::abort();
}

// ============================================================================
// AArch64 Implementation (176-byte SwitchFrame, x21 NEVER saved)
// ============================================================================

#[cfg(target_arch = "aarch64")]
mod aarch64_impl {
    use core::arch::naked_asm;

    use super::{
        BEX_TASK_BOOT_ARG_COUNT_OFFSET, BEX_TASK_BOOT_ARGS_PTR_OFFSET, BEX_TASK_BOOT_FN_OFFSET,
        BEX_TASK_BOOT_OUT_OFFSET, BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
        BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET, BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET,
        BEX_TASK_CURRENT_WORKER_OFFSET, BEX_TASK_PARK_ARG_OFFSET, BEX_TASK_PARK_DEADLINE_OFFSET,
        BEX_TASK_PARK_OP_OFFSET, BEX_TASK_PARK_VAL0_HDR_OFFSET, BEX_TASK_SP_OFFSET, BexTask,
        OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET,
        OSWorker, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
        PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT,
        PARK_OP_IO_WAIT, PARK_OP_NET_WAIT, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
        PARK_OP_SPAWN_PLAN, PARK_OP_YIELD, baml_rt_park_invalid_state,
    };

    /// Transitions from `worker.scheduler_sp` onto `task.sp`, sets `x21 = worker`,
    /// restores `SwitchFrame`, and resumes `task` via `ldp x29, x16, [sp], #176 ; br x16`.
    /// Returns cleanly on `worker.scheduler_sp` when `task` next invokes a naked
    /// parking stub or completes `baml_rt_task_boot_trampoline`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
        naked_asm!(
            // 1. Save scheduler callee-saved registers on OS thread stack (160B, 16B aligned).
            "sub sp, sp, #160",
            "stp x29, x30, [sp, #0]",
            "stp x19, x20, [sp, #16]",
            "stp x21, x22, [sp, #32]",
            "stp x23, x24, [sp, #48]",
            "stp x25, x26, [sp, #64]",
            "stp x27, x28, [sp, #80]",
            "stp d8, d9, [sp, #96]",
            "stp d10, d11, [sp, #112]",
            "stp d12, d13, [sp, #128]",
            "stp d14, d15, [sp, #144]",

            // 2. Save OS thread `scheduler_sp` in `OSWorkerHeader.scheduler_sp`.
            "mov x9, sp",
            "str x9, [x0, #{SCHED_SP_OFF}]",

            // 3. Pin `x21 = worker` and switch SP to `task.sp`.
            "mov x21, x0",
            "ldr x9, [x1, #{TASK_SP_OFF}]",
            "mov sp, x9",

            // 4. Restore 176-byte `SwitchFrame` (`x21` NEVER restored from SwitchFrame!).
            "ldp x19, x20, [sp, #16]",
            "ldp x22, x23, [sp, #32]",
            "ldp x24, x25, [sp, #48]",
            "ldp x26, x27, [sp, #64]",
            "ldr x28, [sp, #80]",
            "ldp x0, x1, [sp, #88]",
            "ldp d8, d9, [sp, #112]",
            "ldp d10, d11, [sp, #128]",
            "ldp d12, d13, [sp, #144]",
            "ldp d14, d15, [sp, #160]",
            "ldp x29, x16, [sp], #176",
            "br x16",

            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
        );
    }

    /// Calls `run(data)` below `worker.scheduler_sp` while the scheduler waits there
    /// for the task to return, and then goes back to the task's stack.
    #[unsafe(naked)]
    pub unsafe extern "C" fn call_on_scheduler_stack(
        worker: *mut OSWorker,
        run: unsafe extern "C" fn(*mut core::ffi::c_void),
        data: *mut core::ffi::c_void,
    ) {
        naked_asm!(
            "stp x29, x30, [sp, #-16]!",
            "mov x29, sp",
            "ldr x9, [x0, #{SCHED_SP_OFF}]",
            "mov sp, x9",
            "mov x0, x2",
            "blr x1",
            "mov sp, x29",
            "ldp x29, x30, [sp], #16",
            "ret",
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        );
    }

    /// Shared naked tail saving `SwitchFrame`, recording `(park_op, park_val0, park_arg,
    /// park_extra)` on `worker.current_task`, and returning on `worker.scheduler_sp`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn return_to_scheduler() {
        naked_asm!(
            // 1. Push 176-byte `SwitchFrame` onto `task.stack` (`x21` NEVER saved!).
            "sub sp, sp, #176",
            "stp x29, x30, [sp, #0]",
            "stp x19, x20, [sp, #16]",
            "stp x22, x23, [sp, #32]",
            "stp x24, x25, [sp, #48]",
            "stp x26, x27, [sp, #64]",
            "str x28, [sp, #80]",
            "stp xzr, xzr, [sp, #88]",
            "stp d8, d9, [sp, #112]",
            "stp d10, d11, [sp, #128]",
            "stp d12, d13, [sp, #144]",
            "stp d14, d15, [sp, #160]",

            // 2. Hard-trap if `current_task == null || rust_depth != 0` (`NB-93`/`NB-94`).
            "ldr x10, [x21, #{CUR_TASK_OFF}]",
            "ldr w11, [x21, #{RUST_DEPTH_OFF}]",
            "cbz x10, 9f",
            "cbnz w11, 9f",

            // 3. Store `task.sp` and park request onto `worker.current_task`.
            "mov x11, sp",
            "str x11, [x10, #{TASK_SP_OFF}]",
            "str w9, [x10, #{PARK_OP_OFF}]",
            "stp x0, x1, [x10, #{PARK_VAL0_OFF}]",
            "stp x2, x3, [x10, #{PARK_ARG_OFF}]",

            // 4. Switch back to `worker.scheduler_sp`, restore scheduler registers, return.
            "ldr x11, [x21, #{SCHED_SP_OFF}]",
            "mov sp, x11",
            "ldp d14, d15, [sp, #144]",
            "ldp d12, d13, [sp, #128]",
            "ldp d10, d11, [sp, #112]",
            "ldp d8, d9, [sp, #96]",
            "ldp x27, x28, [sp, #80]",
            "ldp x25, x26, [sp, #64]",
            "ldp x23, x24, [sp, #48]",
            "ldp x21, x22, [sp, #32]",
            "ldp x19, x20, [sp, #16]",
            "ldp x29, x30, [sp], #160",
            "ret",

            "9:",
            "mov x0, x21",
            "mov x1, x10",
            "mov w2, w11",
            "bl {park_invalid}",
            // Returned cleanly via `PARK_FLAG_INLINE_ERROR`: pop `SwitchFrame`
            // and return `Value::NULL` so compiled BAML unwinds on `has_exception`.
            "ldp d14, d15, [sp, #160]",
            "ldp d12, d13, [sp, #144]",
            "ldp d10, d11, [sp, #128]",
            "ldp d8, d9, [sp, #112]",
            "ldr x28, [sp, #80]",
            "ldp x26, x27, [sp, #64]",
            "ldp x24, x25, [sp, #48]",
            "ldp x22, x23, [sp, #32]",
            "ldp x19, x20, [sp, #16]",
            "ldp x29, x30, [sp, #0]",
            "add sp, sp, #176",
            "mov x0, xzr",
            "mov x1, xzr",
            "ret",

            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            RUST_DEPTH_OFF = const OS_WORKER_RUST_DEPTH_OFFSET,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            PARK_VAL0_OFF = const BEX_TASK_PARK_VAL0_HDR_OFFSET,
            PARK_ARG_OFF = const BEX_TASK_PARK_ARG_OFFSET,
            park_invalid = sym baml_rt_park_invalid_state,
        );
    }

    /// Pure-assembly root/spawned task boot trampoline (ZERO Rust frames on `task.stack`).
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        naked_asm!(
            // Call `TrampolineFn(worker: x0, args: x1, arg_count: x2, out: x3, type_args: x4, type_arg_count: x5)`.
            "mov x0, x21",
            "ldr x1, [x19, #{BOOT_ARGS_PTR_OFF}]",
            "ldr x2, [x19, #{BOOT_ARG_COUNT_OFF}]",
            "add x3, x19, #{BOOT_OUT_OFF}",
            "ldr x4, [x19, #{BOOT_TA_PTR_OFF}]",
            "ldr x5, [x19, #{BOOT_NTA_OFF}]",
            "ldr x16, [x19, #{BOOT_FN_OFF}]",
            "blr x16",

            // Reload live `*mut OSWorker` from `task.current_worker` (x19) in case a
            // Rust `ProgramInitFn` / `TrampolineFn` restored pre-migration `x21` in its epilogue.
            "ldr x21, [x19, #{CUR_WORKER_OFF}]",
            "mov w9, #{OP_COMPLETE}",
            "str w9, [x19, #{PARK_OP_OFF}]",
            "ldr x11, [x21, #{SCHED_SP_OFF}]",
            "mov sp, x11",
            "ldp d14, d15, [sp, #144]",
            "ldp d12, d13, [sp, #128]",
            "ldp d10, d11, [sp, #112]",
            "ldp d8, d9, [sp, #96]",
            "ldp x27, x28, [sp, #80]",
            "ldp x25, x26, [sp, #64]",
            "ldp x23, x24, [sp, #48]",
            "ldp x21, x22, [sp, #32]",
            "ldp x19, x20, [sp, #16]",
            "ldp x29, x30, [sp], #160",
            "ret",

            BOOT_ARGS_PTR_OFF = const BEX_TASK_BOOT_ARGS_PTR_OFFSET,
            BOOT_ARG_COUNT_OFF = const BEX_TASK_BOOT_ARG_COUNT_OFFSET,
            BOOT_OUT_OFF = const BEX_TASK_BOOT_OUT_OFFSET,
            BOOT_TA_PTR_OFF = const BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET,
            BOOT_NTA_OFF = const BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET,
            BOOT_FN_OFF = const BEX_TASK_BOOT_FN_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            OP_COMPLETE = const PARK_OP_COMPLETE,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        );
    }

    /// Pure-assembly persistent `run_finalizer_queue` finalizer loop trampoline
    /// (ZERO Rust frames on `run_finalizer_queue`'s `BexTaskStack` across every `drop()` call).
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_finalizer_loop_trampoline() {
        naked_asm!(
            "1:",
            "mov x0, xzr",
            "mov x1, xzr",
            "mov x2, xzr",
            "mov x3, xzr",
            "mov w9, #{OP_FINALIZER_NEXT}",
            "bl {ret_sched}",
            // Resumed with `x0 = drop_hook_fn`, `x21 = live worker`, `x19 = run_finalizer_queue`.
            // Reload fresh GC-forwarded `instance_ptr` from `run_finalizer_queue.boot_receiver.payload`.
            "mov x16, x0",
            "mov x0, x21",
            "ldr x1, [x19, #{BOOT_RECV_PAY_OFF}]",
            "blr x16",
            // Reload live `*mut OSWorker` from `run_finalizer_queue.current_worker` in case of migration.
            "ldr x21, [x19, #{CUR_WORKER_OFF}]",
            "b 1b",

            OP_FINALIZER_NEXT = const PARK_OP_FINALIZER_NEXT,
            ret_sched = sym return_to_scheduler,
            BOOT_RECV_PAY_OFF = const BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
        );
    }

    /// Legacy naked stub: `baml_rt_spawn_plan(plan_hdr, plan_pay, packed_slots) -> (fut_hdr, fut_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_spawn_plan(
        _plan_hdr: u64,
        _plan_pay: u64,
        _packed_slots: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_SPAWN_PLAN,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_await_slow(future_hdr, future_pay, shielded_flag) -> (res_hdr, res_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_slow(
        _future_hdr: u64,
        _future_pay: u64,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_AWAIT_SLOW,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_await_any(futures_hdr, futures_pay, shielded_flag) -> (idx_hdr, idx_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_any(
        _futures_hdr: u64,
        _futures_pay: u64,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_AWAIT_ANY,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_sleep(delay_hdr, delay_pay, shielded_flag) -> (null_hdr, null_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_sleep(
        _delay_hdr: u64,
        _delay_pay: u64,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_SLEEP,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Legacy naked stub: `baml_rt_io_wait(op_ptr, shielded_flag)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_io_wait(_op_ptr: usize, _shielded_flag: usize) {
        naked_asm!(
            "mov x2, x0",
            "mov x3, x1",
            "mov x0, xzr",
            "mov x1, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_IO_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Stack-safe naked stub: `baml_rt_async_await(op_ptr, shielded_flag) -> (res_hdr, res_pay)`.
    ///
    /// Switches immediately to `OSWorker.scheduler_sp` (8 MiB OS stack) BEFORE polling
    /// the Rust `Future` in `op_ptr`, keeping `BexTaskStack` 100% free of Rust frames
    /// and re-polling directly on `scheduler_sp` across wakeups until completion/cancel!
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_async_await(_op_ptr: usize, _shielded_flag: usize) {
        naked_asm!(
            "mov x2, x0",
            "mov x3, x1",
            "mov x0, xzr",
            "mov x1, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_ASYNC_AWAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_net_wait(poll_desc, mode, deadline_ns, shielded_flag) -> (status, 0)`.
    ///
    /// Stores `deadline_ns` into `task.park_deadline_ns`, packs `(mode | shielded << 32)`
    /// into `task.park_extra`, stores `poll_desc` into `task.park_arg`, zeroes `park_val0`
    /// (GC-safe), and switches to `OSWorker.scheduler_sp` (`PARK_OP_NET_WAIT`).
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_net_wait(
        _poll_desc: usize,
        _mode: usize,
        _deadline_ns: usize,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "ldr x10, [x21, #{CUR_TASK_OFF}]",
            "cbnz x10, 2f",
            "b {ret_sched}",
            "2:",
            "str x2, [x10, #{PARK_DEADLINE_OFF}]",
            "bfi x1, x3, #32, #32",
            "mov x2, x0",
            "mov x3, x1",
            "mov x0, xzr",
            "mov x1, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            PARK_DEADLINE_OFF = const BEX_TASK_PARK_DEADLINE_OFFSET,
            OP = const PARK_OP_NET_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: cooperative `baml_rt_yield()`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_yield() {
        naked_asm!(
            "mov x0, xzr",
            "mov x1, xzr",
            "mov x2, xzr",
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_YIELD,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_sync_atomic_wait(ticket_hdr, ticket_pay, shielded_flag)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_sync_atomic_wait(
        _ticket_hdr: u64,
        _ticket_pay: u64,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_ATOMIC_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_semaphore_wait_permit(held_hdr, held_pay, shielded_flag)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(
        _held_hdr: u64,
        _held_pay: u64,
        _shielded_flag: usize,
    ) {
        naked_asm!(
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_SEMAPHORE_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_collect_garbage(shielded_flag)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_collect_garbage(_shielded_flag: usize) {
        naked_asm!(
            "mov x2, x0",
            "mov x0, xzr",
            "mov x1, xzr",
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_COLLECT_GARBAGE,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_channel_wait(val_hdr, val_pay, ch_pay, flags, deadline_ns)`.
    ///
    /// Stores `deadline_ns` (`x4`) into `task.park_deadline_ns`, passes `(val_hdr, val_pay)`
    /// in `(x0, x1)` (`park_val0`), `ch_pay` in `x2` (`park_arg`), and `flags` (`bit 0 = is_send`,
    /// `bit 1 = shielded`) in `x3` (`park_extra`), then switches to `OSWorker.scheduler_sp`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_channel_wait(
        _val_hdr: usize,
        _val_pay: usize,
        _ch_pay: usize,
        _flags: usize,
        _deadline_ns: usize,
    ) {
        naked_asm!(
            "ldr x10, [x21, #{CUR_TASK_OFF}]",
            "cbnz x10, 2f",
            "b {ret_sched}",
            "2:",
            "str x4, [x10, #{PARK_DEADLINE_OFF}]",
            "mov w9, #{OP}",
            "b {ret_sched}",
            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            PARK_DEADLINE_OFF = const BEX_TASK_PARK_DEADLINE_OFFSET,
            OP = const PARK_OP_CHANNEL_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }
}

#[cfg(target_arch = "aarch64")]
pub use aarch64_impl::{
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_channel_wait,
    baml_rt_collect_garbage, baml_rt_finalizer_loop_trampoline, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_spawn_plan, baml_rt_sync_atomic_wait,
    baml_rt_task_boot_trampoline, baml_rt_yield, call_on_scheduler_stack, enter_task,
    return_to_scheduler,
};

// ============================================================================
// x86_64 SysV Implementation (80-byte SwitchFrame, r15 NEVER saved)
// ============================================================================

#[cfg(all(target_arch = "x86_64", not(windows)))]
mod x86_64_sysv_impl {
    use core::arch::naked_asm;

    use super::{
        BEX_TASK_BOOT_ARG_COUNT_OFFSET, BEX_TASK_BOOT_ARGS_PTR_OFFSET, BEX_TASK_BOOT_FN_OFFSET,
        BEX_TASK_BOOT_OUT_OFFSET, BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
        BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET, BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET,
        BEX_TASK_CURRENT_WORKER_OFFSET, BEX_TASK_PARK_ARG_OFFSET, BEX_TASK_PARK_DEADLINE_OFFSET,
        BEX_TASK_PARK_OP_OFFSET, BEX_TASK_PARK_VAL0_HDR_OFFSET, BEX_TASK_SP_OFFSET, BexTask,
        OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET,
        OSWorker, PARK_OP_ASYNC_AWAIT, PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW,
        PARK_OP_CHANNEL_WAIT, PARK_OP_COLLECT_GARBAGE, PARK_OP_COMPLETE, PARK_OP_FINALIZER_NEXT,
        PARK_OP_IO_WAIT, PARK_OP_NET_WAIT, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP,
        PARK_OP_SPAWN_PLAN, PARK_OP_YIELD, baml_rt_park_invalid_state,
    };

    /// Transitions from `worker.scheduler_sp` onto `task.sp` (`rdi = worker`, `rsi = task`),
    /// pins `r15 = worker`, restores 80-byte `SwitchFrame`, and resumes `task`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
        naked_asm!(
            // 1. Save scheduler callee-saved registers (64B; entry rsp is 8 mod 16 -> aligned!).
            "sub rsp, 56",
            "mov [rsp + 0], rbp",
            "mov [rsp + 8], rbx",
            "mov [rsp + 16], r12",
            "mov [rsp + 24], r13",
            "mov [rsp + 32], r14",
            "mov [rsp + 40], r15",
            "stmxcsr [rsp + 48]",
            "fnstcw [rsp + 52]",

            // 2. Save OS thread `scheduler_sp` in `OSWorkerHeader.scheduler_sp`.
            "mov [rdi + {SCHED_SP_OFF}], rsp",

            // 3. Pin `r15 = worker` and switch RSP to `task.sp`.
            "mov r15, rdi",
            "mov rsp, [rsi + {TASK_SP_OFF}]",

            // 4. Restore 80-byte `SwitchFrame` (`r15` NEVER restored from SwitchFrame!).
            "mov rbx, [rsp + 0]",
            "mov r12, [rsp + 8]",
            "mov r13, [rsp + 16]",
            "mov r14, [rsp + 24]",
            "mov rax, [rsp + 32]",
            "mov rdx, [rsp + 40]",
            "ldmxcsr [rsp + 52]",
            "fldcw [rsp + 48]",
            "mov rbp, [rsp + 64]",
            "mov rcx, [rsp + 72]",
            "add rsp, 80",
            "jmp rcx",

            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
        );
    }

    /// Calls `run(data)` below `worker.scheduler_sp` while the scheduler waits there
    /// for the task to return, and then goes back to the task's stack.
    #[unsafe(naked)]
    pub unsafe extern "C" fn call_on_scheduler_stack(
        worker: *mut OSWorker,
        run: unsafe extern "C" fn(*mut core::ffi::c_void),
        data: *mut core::ffi::c_void,
    ) {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            // `enter_task` left it aligned to 16 bytes.
            "mov rsp, [rdi + {SCHED_SP_OFF}]",
            "mov rdi, rdx",
            "call rsi",
            "mov rsp, rbp",
            "pop rbp",
            "ret",
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        );
    }

    /// Shared naked tail saving 80-byte `SwitchFrame` (`r15` NEVER saved!) and
    /// returning on `worker.scheduler_sp`.
    ///
    /// Expected inputs on jump:
    /// - `r10d` = `PARK_OP_*`
    /// - `rdi`  = `park_val0.header`
    /// - `rsi`  = `park_val0.payload`
    /// - `rdx`  = `park_arg`
    /// - `rcx`  = `park_extra`
    /// - `r15`  = current `*mut OSWorker`
    /// - `[rsp]` = return address pushed by compiled caller's `call`
    #[unsafe(naked)]
    pub unsafe extern "C" fn return_to_scheduler() {
        naked_asm!(
            // Pop return address (rsp was 8 mod 16 on entry -> 16B aligned after pop).
            "pop r11",
            "sub rsp, 80",
            "mov [rsp + 0], rbx",
            "mov [rsp + 8], r12",
            "mov [rsp + 16], r13",
            "mov [rsp + 24], r14",
            "mov qword ptr [rsp + 32], 0",
            "mov qword ptr [rsp + 40], 0",
            "fnstcw [rsp + 48]",
            "stmxcsr [rsp + 52]",
            "mov [rsp + 64], rbp",
            "mov [rsp + 72], r11",

            // Hard-trap if `current_task == null || rust_depth != 0` (`NB-93`/`NB-94`).
            "mov rax, [r15 + {CUR_TASK_OFF}]",
            "mov r8d, [r15 + {RUST_DEPTH_OFF}]",
            "test rax, rax",
            "jz 9f",
            "test r8d, r8d",
            "jnz 9f",

            // Store `task.sp` and park request onto `worker.current_task`.
            "mov [rax + {TASK_SP_OFF}], rsp",
            "mov [rax + {PARK_OP_OFF}], r10d",
            "mov [rax + {PARK_VAL0_OFF}], rdi",
            "mov [rax + {PARK_VAL0_OFF} + 8], rsi",
            "mov [rax + {PARK_ARG_OFF}], rdx",
            "mov [rax + {PARK_ARG_OFF} + 8], rcx",

            // Switch back to `worker.scheduler_sp`, restore scheduler registers, return.
            "mov rsp, [r15 + {SCHED_SP_OFF}]",
            "ldmxcsr [rsp + 48]",
            "fldcw [rsp + 52]",
            "mov r15, [rsp + 40]",
            "mov r14, [rsp + 32]",
            "mov r13, [rsp + 24]",
            "mov r12, [rsp + 16]",
            "mov rbx, [rsp + 8]",
            "mov rbp, [rsp + 0]",
            "add rsp, 56",
            "ret",

            "9:",
            "mov rdi, r15",
            "mov rsi, rax",
            "mov edx, r8d",
            "call {park_invalid}",
            // Returned cleanly via `PARK_FLAG_INLINE_ERROR`: pop `SwitchFrame`
            // and return `Value::NULL` so compiled BAML unwinds on `has_exception`.
            "ldmxcsr [rsp + 52]",
            "fldcw [rsp + 48]",
            "mov r14, [rsp + 24]",
            "mov r13, [rsp + 16]",
            "mov r12, [rsp + 8]",
            "mov rbx, [rsp + 0]",
            "mov rbp, [rsp + 64]",
            "mov r11, [rsp + 72]",
            "add rsp, 80",
            "xor eax, eax",
            "xor edx, edx",
            "jmp r11",

            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            RUST_DEPTH_OFF = const OS_WORKER_RUST_DEPTH_OFFSET,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            PARK_VAL0_OFF = const BEX_TASK_PARK_VAL0_HDR_OFFSET,
            PARK_ARG_OFF = const BEX_TASK_PARK_ARG_OFFSET,
            park_invalid = sym baml_rt_park_invalid_state,
        );
    }

    /// Pure-assembly task boot trampoline (`rbx` = `*mut BexTask`, `r15` = `*mut OSWorker`).
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        naked_asm!(
            // TrampolineFn(worker: rdi, args: rsi, arg_count: rdx, out: rcx, type_args: r8, type_arg_count: r9)
            "mov rdi, r15",
            "mov rsi, [rbx + {BOOT_ARGS_PTR_OFF}]",
            "mov rdx, [rbx + {BOOT_ARG_COUNT_OFF}]",
            "lea rcx, [rbx + {BOOT_OUT_OFF}]",
            "mov r8, [rbx + {BOOT_TA_PTR_OFF}]",
            "mov r9, [rbx + {BOOT_NTA_OFF}]",
            "mov rax, [rbx + {BOOT_FN_OFF}]",
            "call rax",

            // Reload live `*mut OSWorker` from `task.current_worker` (rbx) in case of migration.
            "mov r15, [rbx + {CUR_WORKER_OFF}]",
            "mov dword ptr [rbx + {PARK_OP_OFF}], {OP_COMPLETE}",
            "mov rsp, [r15 + {SCHED_SP_OFF}]",
            "ldmxcsr [rsp + 48]",
            "fldcw [rsp + 52]",
            "mov r15, [rsp + 40]",
            "mov r14, [rsp + 32]",
            "mov r13, [rsp + 24]",
            "mov r12, [rsp + 16]",
            "mov rbx, [rsp + 8]",
            "mov rbp, [rsp + 0]",
            "add rsp, 56",
            "ret",

            BOOT_ARGS_PTR_OFF = const BEX_TASK_BOOT_ARGS_PTR_OFFSET,
            BOOT_ARG_COUNT_OFF = const BEX_TASK_BOOT_ARG_COUNT_OFFSET,
            BOOT_OUT_OFF = const BEX_TASK_BOOT_OUT_OFFSET,
            BOOT_TA_PTR_OFF = const BEX_TASK_BOOT_TYPE_ARGS_PTR_OFFSET,
            BOOT_NTA_OFF = const BEX_TASK_BOOT_TYPE_ARG_COUNT_OFFSET,
            BOOT_FN_OFF = const BEX_TASK_BOOT_FN_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            OP_COMPLETE = const PARK_OP_COMPLETE,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        );
    }

    /// Pure-assembly persistent `run_finalizer_queue` finalizer loop trampoline
    /// (`rbx = *mut BexTask`, `r15 = *mut OSWorker`, `rbp = rsp = boot_fp`).
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_finalizer_loop_trampoline() {
        naked_asm!(
            "2:",
            "xor edi, edi",
            "xor esi, esi",
            "xor edx, edx",
            "xor ecx, ecx",
            "mov r10d, {OP_FINALIZER_NEXT}",
            "call {ret_sched}",
            // Resumed with `rax = drop_hook_fn`, `r15 = live worker`, `rbx = run_finalizer_queue`, `rsp` 16B aligned.
            "mov rdi, r15",
            "mov rsi, [rbx + {BOOT_RECV_PAY_OFF}]",
            "call rax",
            // Reload live `*mut OSWorker` from `run_finalizer_queue.current_worker` in case of migration.
            "mov r15, [rbx + {CUR_WORKER_OFF}]",
            "jmp 2b",

            OP_FINALIZER_NEXT = const PARK_OP_FINALIZER_NEXT,
            ret_sched = sym return_to_scheduler,
            BOOT_RECV_PAY_OFF = const BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_spawn_plan(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_SPAWN_PLAN,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_slow(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_AWAIT_SLOW,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_any(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_AWAIT_ANY,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_sleep(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_SLEEP,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_io_wait(_: usize, _: usize) {
        naked_asm!(
            "mov rdx, rdi",
            "mov rcx, rsi",
            "xor edi, edi",
            "xor esi, esi",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_IO_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_async_await(_: usize, _: usize) {
        naked_asm!(
            "mov rdx, rdi",
            "mov rcx, rsi",
            "xor edi, edi",
            "xor esi, esi",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_ASYNC_AWAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_net_wait(_: usize, _: usize, _: usize, _: usize) {
        naked_asm!(
            // Inputs: rdi = poll_desc, rsi = mode, rdx = deadline_ns, rcx = shielded
            "mov rax, [r15 + {CUR_TASK_OFF}]",
            "test rax, rax",
            "jz {ret_sched}",
            "mov [rax + {PARK_DEADLINE_OFF}], rdx",
            "shl rcx, 32",
            "mov esi, esi",
            "or rcx, rsi",
            "mov rdx, rdi",
            "xor edi, edi",
            "xor esi, esi",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            PARK_DEADLINE_OFF = const BEX_TASK_PARK_DEADLINE_OFFSET,
            OP = const PARK_OP_NET_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_yield() {
        naked_asm!(
            "xor edi, edi",
            "xor esi, esi",
            "xor edx, edx",
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_YIELD,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_sync_atomic_wait(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_ATOMIC_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(_: usize, _: usize, _: usize) {
        naked_asm!(
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_SEMAPHORE_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_collect_garbage(_: usize) {
        naked_asm!(
            "mov rdx, rdi",
            "xor edi, edi",
            "xor esi, esi",
            "xor ecx, ecx",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            OP = const PARK_OP_COLLECT_GARBAGE,
            ret_sched = sym return_to_scheduler,
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_channel_wait(
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
    ) {
        naked_asm!(
            // Inputs: rdi = val_hdr, rsi = val_pay, rdx = ch_pay, rcx = flags, r8 = deadline_ns
            "mov rax, [r15 + {CUR_TASK_OFF}]",
            "test rax, rax",
            "jz {ret_sched}",
            "mov [rax + {PARK_DEADLINE_OFF}], r8",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            PARK_DEADLINE_OFF = const BEX_TASK_PARK_DEADLINE_OFFSET,
            OP = const PARK_OP_CHANNEL_WAIT,
            ret_sched = sym return_to_scheduler,
        );
    }
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
pub use x86_64_sysv_impl::{
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_channel_wait,
    baml_rt_collect_garbage, baml_rt_finalizer_loop_trampoline, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_spawn_plan, baml_rt_sync_atomic_wait,
    baml_rt_task_boot_trampoline, baml_rt_yield, call_on_scheduler_stack, enter_task,
    return_to_scheduler,
};

// ============================================================================
// x86_64 Windows MSVC & Other Target Stubs
// ============================================================================

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
mod stub_impl {
    use super::{BexTask, OSWorker};

    pub unsafe extern "C" fn enter_task(_worker: *mut OSWorker, _task: *mut BexTask) {
        unimplemented!("bex2_scheduler enter_task not yet implemented on this target");
    }

    /// No tasks with stacks of their own run on this target.
    pub unsafe extern "C" fn call_on_scheduler_stack(
        _worker: *mut OSWorker,
        run: unsafe extern "C" fn(*mut core::ffi::c_void),
        data: *mut core::ffi::c_void,
    ) {
        unsafe { run(data) };
    }

    pub unsafe extern "C" fn return_to_scheduler() {
        unimplemented!("bex2_scheduler return_to_scheduler not yet implemented on this target");
    }

    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        unimplemented!(
            "bex2_scheduler baml_rt_task_boot_trampoline not yet implemented on this target"
        );
    }

    pub unsafe extern "C" fn baml_rt_finalizer_loop_trampoline() {
        unimplemented!(
            "bex2_scheduler baml_rt_finalizer_loop_trampoline not yet implemented on this target"
        );
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_spawn_plan(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_spawn_plan not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_await_slow(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_await_slow not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_await_any(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_await_any not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_sleep(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_sleep not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_io_wait(_: usize, _: usize) {
        unimplemented!("baml_rt_io_wait not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_async_await(_: usize, _: usize) {
        unimplemented!("baml_rt_async_await not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_net_wait(_: usize, _: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_net_wait not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_yield() {
        unimplemented!("baml_rt_yield not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_sync_atomic_wait(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_sync_atomic_wait not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_semaphore_wait_permit not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_collect_garbage(_: usize) {
        unimplemented!("baml_rt_collect_garbage not yet implemented on this target");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_channel_wait(
        _: usize,
        _: usize,
        _: usize,
        _: usize,
        _: usize,
    ) {
        unimplemented!("baml_rt_channel_wait not yet implemented on this target");
    }
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
pub use stub_impl::{
    baml_rt_async_await, baml_rt_await_any, baml_rt_await_slow, baml_rt_channel_wait,
    baml_rt_collect_garbage, baml_rt_finalizer_loop_trampoline, baml_rt_io_wait, baml_rt_net_wait,
    baml_rt_semaphore_wait_permit, baml_rt_sleep, baml_rt_spawn_plan, baml_rt_sync_atomic_wait,
    baml_rt_task_boot_trampoline, baml_rt_yield, call_on_scheduler_stack, enter_task,
    return_to_scheduler,
};
