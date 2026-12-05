//! Cross-platform `BexTask` context switching (`enter_task` / `return_to_scheduler`)
//! and naked parking stubs enforcing the **zero-Rust-frame invariant** on suspended
//! `BexTaskStack`s.
//!
//! Primary target: `aarch64` (`aarch64-apple-darwin`, `aarch64-unknown-linux-gnu`)
//! with an exact 176-byte [`crate::task::SwitchFrame`] that NEVER saves `x21`
//! (the pinned `*mut OSWorker` register), so suspended `BexTask`s migrate freely
//! across `OSWorker`s.
//!
//! Non-`aarch64` targets retain clean documented `cfg` stubs for follow-on CI parity.

#[cfg(target_arch = "aarch64")]
use baml_heap2_types::{OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET};
use bex2_heap::OSWorker;

use crate::task::BexTask;
#[cfg(target_arch = "aarch64")]
use crate::task::{
    BEX_TASK_BOOT_ARGC_OFFSET, BEX_TASK_BOOT_ARGS_PTR_OFFSET, BEX_TASK_BOOT_FN_OFFSET,
    BEX_TASK_BOOT_OUT_OFFSET, BEX_TASK_CURRENT_WORKER_OFFSET, BEX_TASK_PARK_ARG_OFFSET,
    BEX_TASK_PARK_OP_OFFSET, BEX_TASK_PARK_VAL0_HDR_OFFSET, BEX_TASK_SP_OFFSET,
    PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_COMPLETE, PARK_OP_IO_WAIT,
    PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN, PARK_OP_SPAWN_SIMPLE, PARK_OP_YIELD,
};

// ============================================================================
// AArch64 Implementation (176-byte SwitchFrame, x21 NEVER saved)
// ============================================================================

#[cfg(target_arch = "aarch64")]
mod aarch64_impl {
    use core::arch::naked_asm;

    use super::{
        BEX_TASK_BOOT_ARGC_OFFSET, BEX_TASK_BOOT_ARGS_PTR_OFFSET, BEX_TASK_BOOT_FN_OFFSET,
        BEX_TASK_BOOT_OUT_OFFSET, BEX_TASK_CURRENT_WORKER_OFFSET, BEX_TASK_PARK_ARG_OFFSET,
        BEX_TASK_PARK_OP_OFFSET, BEX_TASK_PARK_VAL0_HDR_OFFSET, BEX_TASK_SP_OFFSET, BexTask,
        OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET, OSWorker,
        PARK_OP_ATOMIC_WAIT, PARK_OP_AWAIT_ANY, PARK_OP_AWAIT_SLOW, PARK_OP_COMPLETE,
        PARK_OP_IO_WAIT, PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_SPAWN_PLAN,
        PARK_OP_SPAWN_SIMPLE, PARK_OP_YIELD,
    };

    /// Transitions from `worker.scheduler_sp` onto `task.sp`, sets `x21 = worker`,
    /// restores `SwitchFrame`, and resumes `task` via `ldp x29, x16, [sp], #176 ; br x16`.
    ///
    /// Returns cleanly on `worker.scheduler_sp` when `task` next invokes a naked
    /// parking stub or completes `bex2_task_boot_trampoline`.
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

    /// Shared naked tail saving `SwitchFrame`, recording `(park_op, park_val0, park_arg,
    /// park_extra)` on `worker.current_task`, and returning on `worker.scheduler_sp`.
    ///
    /// Expected inputs on jump:
    /// - `w9`  = `PARK_OP_*`
    /// - `x0`  = `park_val0.header` (or 0)
    /// - `x1`  = `park_val0.payload` (or 0)
    /// - `x2`  = `park_arg`
    /// - `x3`  = `park_extra`
    /// - `x21` = current `*mut OSWorker`
    /// - `sp`, `x29`, `x30`, `x19..x28`, `d8..d15` untouched from compiled caller.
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

            // 2. Store `task.sp` and park request onto `worker.current_task`.
            "ldr x10, [x21, #{CUR_TASK_OFF}]",
            "mov x11, sp",
            "str x11, [x10, #{TASK_SP_OFF}]",
            "str w9, [x10, #{PARK_OP_OFF}]",
            "stp x0, x1, [x10, #{PARK_VAL0_OFF}]",
            "stp x2, x3, [x10, #{PARK_ARG_OFF}]",

            // 3. Switch back to `worker.scheduler_sp`, restore scheduler registers, return.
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

            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            PARK_VAL0_OFF = const BEX_TASK_PARK_VAL0_HDR_OFFSET,
            PARK_ARG_OFF = const BEX_TASK_PARK_ARG_OFFSET,
        );
    }

    /// Pure-assembly root/spawned task boot trampoline (ZERO Rust frames on `task.stack`).
    ///
    /// Entry state after `enter_task` pops initial `SwitchFrame`:
    /// - `x19` = `*mut BexTask` (callee-saved, non-moving slab pointer)
    /// - `x21` = `*mut OSWorker` (updated across any cross-worker migration!)
    /// - `sp`  = `boot_fp` (`stack_hi - 16`, 16-byte aligned)
    #[unsafe(naked)]
    pub unsafe extern "C" fn bex2_task_boot_trampoline() {
        naked_asm!(
            // Call `TrampolineFn(worker: x0, args: x1, argc: x2, out: x3)`.
            "mov x0, x21",
            "ldr x1, [x19, #{BOOT_ARGS_PTR_OFF}]",
            "ldr x2, [x19, #{BOOT_ARGC_OFF}]",
            "add x3, x19, #{BOOT_OUT_OFF}",
            "ldr x16, [x19, #{BOOT_FN_OFF}]",
            "blr x16",

            // Reload live `*mut OSWorker` from `task.current_worker` (x19) in case a
            // Rust `ProgramInitFn` / `TrampolineFn` restored pre-migration `x21` in its epilogue.
            "ldr x21, [x19, #{CUR_WORKER_OFF}]",
            // Signal `PARK_OP_COMPLETE` on `task` (x19) and switch back to `x21.scheduler_sp`.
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
            BOOT_ARGC_OFF = const BEX_TASK_BOOT_ARGC_OFFSET,
            BOOT_OUT_OFF = const BEX_TASK_BOOT_OUT_OFFSET,
            BOOT_FN_OFF = const BEX_TASK_BOOT_FN_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
            PARK_OP_OFF = const BEX_TASK_PARK_OP_OFFSET,
            OP_COMPLETE = const PARK_OP_COMPLETE,
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        );
    }

    /// Naked stub: `baml_rt_spawn_plan(plan_hdr, plan_pay, packed_slots) -> (fut_hdr, fut_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_spawn_plan(
        _plan_hdr: usize,
        _plan_pay: usize,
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

    /// Naked stub: `baml_rt_spawn_simple(body_hdr, body_pay) -> (fut_hdr, fut_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_spawn_simple(_body_hdr: usize, _body_pay: usize) {
        naked_asm!(
            "mov x2, xzr",
            "mov x3, xzr",
            "mov w9, #{OP}",
            "b {ret_sched}",
            OP = const PARK_OP_SPAWN_SIMPLE,
            ret_sched = sym return_to_scheduler,
        );
    }

    /// Naked stub: `baml_rt_await_slow(future_hdr, future_pay, shielded_flag) -> (res_hdr, res_pay)`.
    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_await_slow(
        _future_hdr: usize,
        _future_pay: usize,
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
        _futures_hdr: usize,
        _futures_pay: usize,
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
        _delay_hdr: usize,
        _delay_pay: usize,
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

    /// Naked stub for Phase 3 (`bex2_io`): `baml_rt_io_wait(op_ptr, shielded_flag)`.
    ///
    /// Note: `op_ptr` is stored in `task.park_arg` (NOT `task.park_val0`, which is
    /// zeroed to `Value::NULL`) so GC never mistakes an off-heap pointer for a `Value`.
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
        _ticket_hdr: usize,
        _ticket_pay: usize,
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
        _held_hdr: usize,
        _held_pay: usize,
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
}

#[cfg(target_arch = "aarch64")]
pub use aarch64_impl::{
    baml_rt_await_any, baml_rt_await_slow, baml_rt_io_wait, baml_rt_semaphore_wait_permit,
    baml_rt_sleep, baml_rt_spawn_plan, baml_rt_spawn_simple, baml_rt_sync_atomic_wait,
    baml_rt_yield, bex2_task_boot_trampoline, enter_task, return_to_scheduler,
};

// ============================================================================
// Non-AArch64 Documented Stubs (Follow-on x86_64 SysV / Windows x64 Parity)
// ============================================================================

#[cfg(not(target_arch = "aarch64"))]
mod stub_impl {
    use super::{BexTask, OSWorker};

    /// Context switch stub for non-`aarch64` targets.
    ///
    /// See `mn-threading-architecture.md` §5.2 for the exact 80-byte x86_64 SysV
    /// and 256-byte Windows x64 MSVC (+ TEB swap) `SwitchFrame` assembly layouts.
    pub unsafe extern "C" fn enter_task(_worker: *mut OSWorker, _task: *mut BexTask) {
        unimplemented!(
            "bex2_scheduler naked enter_task is currently implemented for aarch64; \
             x86_64 SysV (80B SwitchFrame) and Windows x64 MSVC (256B SwitchFrame + TEB swap) \
             follow the layout in task.rs"
        );
    }

    pub unsafe extern "C" fn return_to_scheduler() {
        unimplemented!("bex2_scheduler return_to_scheduler requires aarch64 in this spike");
    }

    pub unsafe extern "C" fn bex2_task_boot_trampoline() {
        unimplemented!("bex2_scheduler bex2_task_boot_trampoline requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_spawn_plan(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_spawn_plan requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_spawn_simple(_: usize, _: usize) {
        unimplemented!("baml_rt_spawn_simple requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_await_slow(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_await_slow requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_await_any(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_await_any requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_sleep(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_sleep requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_io_wait(_: usize, _: usize) {
        unimplemented!("baml_rt_io_wait requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_yield() {
        unimplemented!("baml_rt_yield requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_sync_atomic_wait(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_sync_atomic_wait requires aarch64 in this spike");
    }

    #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
    pub unsafe extern "C" fn baml_rt_semaphore_wait_permit(_: usize, _: usize, _: usize) {
        unimplemented!("baml_rt_semaphore_wait_permit requires aarch64 in this spike");
    }
}

#[cfg(not(target_arch = "aarch64"))]
pub use stub_impl::{
    baml_rt_await_any, baml_rt_await_slow, baml_rt_io_wait, baml_rt_semaphore_wait_permit,
    baml_rt_sleep, baml_rt_spawn_plan, baml_rt_spawn_simple, baml_rt_sync_atomic_wait,
    baml_rt_yield, bex2_task_boot_trampoline, enter_task, return_to_scheduler,
};
