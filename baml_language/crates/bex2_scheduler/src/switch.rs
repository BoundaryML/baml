//! `BexTask` context switching ([`enter_task`] / [`return_to_scheduler`]) and the
//! naked parking stubs, which leave **no Rust frame** on the stack of a suspended
//! task.
//!
//! Supported on `aarch64` and on `x86_64` with the `SysV` ABI. The register that
//! holds the worker (`x21` / `r15`) is never part of a [`crate::task::SwitchFrame`],
//! because a task may resume on another worker.

use core::ffi::c_void;

use bex2_abi::OSWorker;
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::{
    OS_WORKER_CURRENT_TASK_OFFSET, OS_WORKER_RUST_DEPTH_OFFSET, OS_WORKER_SCHEDULER_SP_OFFSET,
};
pub use imp::*;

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
    PARK_OP_SEMAPHORE_WAIT, PARK_OP_SLEEP, PARK_OP_YIELD,
};

/// Whether tasks and embedder guests have stacks of their own on this target.
/// Elsewhere [`call_on_stack`] stays on the stack of its caller.
pub const SWITCHES_STACKS: bool = cfg!(any(
    target_arch = "aarch64",
    all(target_arch = "x86_64", not(windows))
));

/// Calls `run(data)` on the stack of the worker's thread, which is larger than
/// that of a task and has a guard page. There `run` cannot call compiled code or
/// suspend. A nested call stays where it is.
///
/// # Safety
/// `worker` must be the running one, and `run` must not unwind.
pub unsafe fn call_on_thread_stack(
    worker: *mut OSWorker,
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) {
    let here = 0u8;
    let here = (&raw const here).addr();
    unsafe {
        let ext = &(&*worker).ext;
        let task = ext.current_task.cast::<BexTask>();
        // The thread's stack is in use from `scheduler_sp` down when this is not
        // running on the stack of the task.
        let on_task_stack = !task.is_null()
            && (*task).stack.as_ref().is_some_and(|stack| {
                (stack.stack_lo().addr()..stack.stack_hi().addr()).contains(&here)
            });
        if on_task_stack {
            call_on_stack(*ext.scheduler_sp as *mut u8, run, data);
        } else {
            run(data);
        }
    }
}

/// [`call_on_thread_stack`] for a closure. For work whose need for stack grows
/// with a value or a type. A panic in `f` ends the process.
pub(crate) fn on_thread_stack<R>(worker: &mut OSWorker, f: impl FnOnce(&mut OSWorker) -> R) -> R {
    struct Call<F, R> {
        worker: *mut OSWorker,
        f: Option<F>,
        result: Option<R>,
    }
    unsafe extern "C" fn run<F: FnOnce(&mut OSWorker) -> R, R>(call: *mut core::ffi::c_void) {
        // SAFETY: `call` below, which nothing else uses meanwhile.
        let call = unsafe { &mut *call.cast::<Call<F, R>>() };
        let f = call.f.take().expect("this runs once");
        // SAFETY: The caller's exclusive borrow lasts for the whole call.
        call.result = Some(f(unsafe { &mut *call.worker }));
    }
    fn call_on<F: FnOnce(&mut OSWorker) -> R, R>(call: &mut Call<F, R>) {
        let worker = call.worker;
        // SAFETY: `run` takes `call` and cannot unwind.
        unsafe { call_on_thread_stack(worker, run::<F, R>, core::ptr::from_mut(call).cast()) };
    }

    let mut call = Call {
        worker,
        f: Some(f),
        result: None,
    };
    call_on(&mut call);
    call.result.expect("the call ran")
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
    current_task: *mut c_void,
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

/// Defines the parking stubs. Each hands its arguments to the scheduler as a
/// `PARK_OP_*` request, in the way its layout says:
///
/// | Layout | `park_val0` | `park_arg` | `park_extra` |
/// |---|---|---|---|
/// | `value_and_arg` | arguments 1 and 2 | argument 3 | 0 |
/// | `arg_and_extra` | null | argument 1 | argument 2 |
/// | `arg` | null | argument 1 | 0 |
/// | `nothing` | null | 0 | 0 |
/// | `all_and_deadline` | arguments 1 and 2 | argument 3 | argument 4 |
///
/// The last one also stores argument 5 in `park_deadline_ns`. `$body` is the
/// macro that turns a layout and an operation into the body for one target.
macro_rules! park_stubs {
    ($body:ident) => {
        park_stubs! { $body
            /// `(future_hdr, future_pay, shielded) -> (res_hdr, res_pay)`
            baml_rt_await_slow(_: usize, _: usize, _: usize) = value_and_arg, PARK_OP_AWAIT_SLOW;
            /// `(futures_hdr, futures_pay, shielded) -> (idx_hdr, idx_pay)`
            baml_rt_await_any(_: usize, _: usize, _: usize) = value_and_arg, PARK_OP_AWAIT_ANY;
            /// `(delay_hdr, delay_pay, shielded) -> (null_hdr, null_pay)`
            baml_rt_sleep(_: usize, _: usize, _: usize) = value_and_arg, PARK_OP_SLEEP;
            /// `(ticket_hdr, ticket_pay, shielded)`
            baml_rt_sync_atomic_wait(_: usize, _: usize, _: usize) = value_and_arg, PARK_OP_ATOMIC_WAIT;
            /// `(held_hdr, held_pay, shielded)`
            baml_rt_semaphore_wait_permit(_: usize, _: usize, _: usize) = value_and_arg, PARK_OP_SEMAPHORE_WAIT;
            /// `(op_ptr, shielded) -> (res_hdr, res_pay)`
            baml_rt_async_await(_: usize, _: usize) = arg_and_extra, PARK_OP_ASYNC_AWAIT;
            /// `(shielded)`
            baml_rt_collect_garbage(_: usize) = arg, PARK_OP_COLLECT_GARBAGE;
            /// Lets other tasks run.
            baml_rt_yield() = nothing, PARK_OP_YIELD;
            /// `(val_hdr, val_pay, ch_pay, flags, deadline_ns)`, where bit 0 of
            /// `flags` is `is_send` and bit 1 is `shielded`
            baml_rt_channel_wait(_: usize, _: usize, _: usize, _: usize, _: usize) = all_and_deadline, PARK_OP_CHANNEL_WAIT;
        }
    };
    ($body:ident $(
        $(#[$doc:meta])*
        $name:ident($($arg:tt)*) = $layout:ident, $op:ident;
    )*) => {$(
        $(#[$doc])*
        #[cfg_attr(feature = "c_abi", unsafe(no_mangle))]
        #[cfg_attr(
            any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))),
            unsafe(naked)
        )]
        pub unsafe extern "C" fn $name($($arg)*) {
            $body!($layout, $op)
        }
    )*};
}

// AArch64 (176-byte SwitchFrame, x21 = worker)

#[cfg(target_arch = "aarch64")]
mod imp {
    use core::arch::naked_asm;

    #[allow(clippy::wildcard_imports)]
    use super::*;

    /// Restores the `SwitchFrame` at `sp` and continues its task, with the
    /// result words in `x0` and `x1`.
    macro_rules! resume_switch_frame {
        () => {
            "ldp x19, x20, [sp, #16]
             ldp x22, x23, [sp, #32]
             ldp x24, x25, [sp, #48]
             ldp x26, x27, [sp, #64]
             ldr x28, [sp, #80]
             ldp x0, x1, [sp, #88]
             ldp d8, d9, [sp, #112]
             ldp d10, d11, [sp, #128]
             ldp d12, d13, [sp, #144]
             ldp d14, d15, [sp, #160]
             ldp x29, x16, [sp], #176
             br x16"
        };
    }

    /// Goes back to the scheduler frame that `enter_task` saved, and returns from
    /// that call.
    macro_rules! return_from_enter_task {
        () => {
            "ldr x11, [x21, #{SCHED_SP_OFF}]
             mov sp, x11
             ldp d14, d15, [sp, #144]
             ldp d12, d13, [sp, #128]
             ldp d10, d11, [sp, #112]
             ldp d8, d9, [sp, #96]
             ldp x27, x28, [sp, #80]
             ldp x25, x26, [sp, #64]
             ldp x23, x24, [sp, #48]
             ldp x21, x22, [sp, #32]
             ldp x19, x20, [sp, #16]
             ldp x29, x30, [sp], #160
             ret"
        };
    }

    /// Saves the scheduler's callee-saved registers below `worker.scheduler_sp`,
    /// switches to `task.sp` and resumes the task. Returns when the task next
    /// parks or completes.
    #[unsafe(naked)]
    pub unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
        naked_asm!(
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
            "mov x9, sp",
            "str x9, [x0, #{SCHED_SP_OFF}]",
            "mov x21, x0",
            "ldr x9, [x1, #{TASK_SP_OFF}]",
            "mov sp, x9",
            resume_switch_frame!(),
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
        );
    }

    /// Calls `run(data)` with the stack pointer at `top`, then comes back.
    ///
    /// # Safety
    /// `top` must be the 16-byte aligned end of memory that is large enough for
    /// `run` and that nothing else uses meanwhile. `run` must not unwind.
    #[unsafe(naked)]
    pub unsafe extern "C" fn call_on_stack(
        top: *mut u8,
        run: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        naked_asm!(
            "stp x29, x30, [sp, #-16]!",
            "mov x29, sp",
            "mov sp, x0",
            "mov x0, x2",
            "blr x1",
            "mov sp, x29",
            "ldp x29, x30, [sp], #16",
            "ret",
        );
    }

    /// Shared tail of the parking stubs: saves a `SwitchFrame`, records the request
    /// on `worker.current_task`, and returns from `enter_task`.
    ///
    /// Expects `w9 = PARK_OP_*`, `(x0, x1) = park_val0`, `x2 = park_arg`,
    /// `x3 = park_extra` and `x21 = worker`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn return_to_scheduler() {
        naked_asm!(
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

            // Trap if `current_task == null || rust_depth != 0` (`NB-93`/`NB-94`).
            "ldr x10, [x21, #{CUR_TASK_OFF}]",
            "ldr w11, [x21, #{RUST_DEPTH_OFF}]",
            "cbz x10, 9f",
            "cbnz w11, 9f",

            "mov x11, sp",
            "str x11, [x10, #{TASK_SP_OFF}]",
            "str w9, [x10, #{PARK_OP_OFF}]",
            "stp x0, x1, [x10, #{PARK_VAL0_OFF}]",
            "stp x2, x3, [x10, #{PARK_ARG_OFF}]",
            return_from_enter_task!(),

            "9:",
            "mov x0, x21",
            "mov x1, x10",
            "mov w2, w11",
            "bl {park_invalid}",
            // It returns only for `PARK_FLAG_INLINE_ERROR`. The result words are
            // null, and compiled code unwinds on `has_exception`.
            resume_switch_frame!(),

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

    /// First code of every task (`x19 = task`): calls `boot_fn`, then reports
    /// `PARK_OP_COMPLETE`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        naked_asm!(
            // TrampolineFn(worker, args, arg_count, out, type_args, type_arg_count)
            "mov x0, x21",
            "ldr x1, [x19, #{BOOT_ARGS_PTR_OFF}]",
            "ldr x2, [x19, #{BOOT_ARG_COUNT_OFF}]",
            "add x3, x19, #{BOOT_OUT_OFF}",
            "ldr x4, [x19, #{BOOT_TA_PTR_OFF}]",
            "ldr x5, [x19, #{BOOT_NTA_OFF}]",
            "ldr x16, [x19, #{BOOT_FN_OFF}]",
            "blr x16",
            // The task may have moved to another worker, and the epilogue of
            // `boot_fn` restored the old one.
            "ldr x21, [x19, #{CUR_WORKER_OFF}]",
            "mov w9, #{OP_COMPLETE}",
            "str w9, [x19, #{PARK_OP_OFF}]",
            return_from_enter_task!(),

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

    /// First code of the finalizer task (`x19 = task`): asks for the next
    /// `cleanup` function, calls it, and starts over.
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
            // `x0 = cleanup_fn`. The collector keeps `boot_receiver` current.
            "mov x16, x0",
            "mov x0, x21",
            "ldr x1, [x19, #{BOOT_RECV_PAY_OFF}]",
            "blr x16",
            // As in `baml_rt_task_boot_trampoline`.
            "ldr x21, [x19, #{CUR_WORKER_OFF}]",
            "b 1b",

            OP_FINALIZER_NEXT = const PARK_OP_FINALIZER_NEXT,
            ret_sched = sym return_to_scheduler,
            BOOT_RECV_PAY_OFF = const BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
        );
    }

    macro_rules! layout {
        (value_and_arg) => {
            "mov x3, xzr"
        };
        (arg_and_extra) => {
            "mov x2, x0
             mov x3, x1
             mov x0, xzr
             mov x1, xzr"
        };
        (arg) => {
            "mov x2, x0
             mov x0, xzr
             mov x1, xzr
             mov x3, xzr"
        };
        (nothing) => {
            "mov x0, xzr
             mov x1, xzr
             mov x2, xzr
             mov x3, xzr"
        };
    }

    macro_rules! park {
        (all_and_deadline, $op:ident) => {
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
                OP = const $op,
                ret_sched = sym return_to_scheduler,
            )
        };
        ($layout:ident, $op:ident) => {
            naked_asm!(
                layout!($layout),
                "mov w9, #{OP}",
                "b {ret_sched}",
                OP = const $op,
                ret_sched = sym return_to_scheduler,
            )
        };
    }

    park_stubs!(park);
}

// x86_64 SysV (80-byte SwitchFrame, r15 = worker)

#[cfg(all(target_arch = "x86_64", not(windows)))]
mod imp {
    use core::arch::naked_asm;

    #[allow(clippy::wildcard_imports)]
    use super::*;

    /// Restores the `SwitchFrame` at `rsp` and continues its task, with the
    /// result words in `rax` and `rdx`.
    macro_rules! resume_switch_frame {
        () => {
            "mov rbx, [rsp + 0]
             mov r12, [rsp + 8]
             mov r13, [rsp + 16]
             mov r14, [rsp + 24]
             mov rax, [rsp + 32]
             mov rdx, [rsp + 40]
             ldmxcsr [rsp + 52]
             fldcw [rsp + 48]
             mov rbp, [rsp + 64]
             mov rcx, [rsp + 72]
             add rsp, 80
             jmp rcx"
        };
    }

    /// Goes back to the scheduler frame that `enter_task` saved, and returns from
    /// that call.
    macro_rules! return_from_enter_task {
        () => {
            "mov rsp, [r15 + {SCHED_SP_OFF}]
             ldmxcsr [rsp + 48]
             fldcw [rsp + 52]
             mov r15, [rsp + 40]
             mov r14, [rsp + 32]
             mov r13, [rsp + 24]
             mov r12, [rsp + 16]
             mov rbx, [rsp + 8]
             mov rbp, [rsp + 0]
             add rsp, 56
             ret"
        };
    }

    /// Saves the scheduler's callee-saved registers below `worker.scheduler_sp`,
    /// switches to `task.sp` and resumes the task. Returns when the task next
    /// parks or completes.
    #[unsafe(naked)]
    pub unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
        naked_asm!(
            // With the return address this is 64 bytes, so `rsp` ends up aligned.
            "sub rsp, 56",
            "mov [rsp + 0], rbp",
            "mov [rsp + 8], rbx",
            "mov [rsp + 16], r12",
            "mov [rsp + 24], r13",
            "mov [rsp + 32], r14",
            "mov [rsp + 40], r15",
            "stmxcsr [rsp + 48]",
            "fnstcw [rsp + 52]",
            "mov [rdi + {SCHED_SP_OFF}], rsp",
            "mov r15, rdi",
            "mov rsp, [rsi + {TASK_SP_OFF}]",
            resume_switch_frame!(),
            SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
            TASK_SP_OFF = const BEX_TASK_SP_OFFSET,
        );
    }

    /// Calls `run(data)` with the stack pointer at `top`, then comes back.
    ///
    /// # Safety
    /// `top` must be the 16-byte aligned end of memory that is large enough for
    /// `run` and that nothing else uses meanwhile. `run` must not unwind.
    #[unsafe(naked)]
    pub unsafe extern "C" fn call_on_stack(
        top: *mut u8,
        run: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        naked_asm!(
            "push rbp",
            "mov rbp, rsp",
            "mov rsp, rdi",
            "mov rdi, rdx",
            "call rsi",
            "mov rsp, rbp",
            "pop rbp",
            "ret",
        );
    }

    /// Shared tail of the parking stubs: saves a `SwitchFrame`, records the request
    /// on `worker.current_task`, and returns from `enter_task`.
    ///
    /// Expects `r10d = PARK_OP_*`, `(rdi, rsi) = park_val0`, `rdx = park_arg`,
    /// `rcx = park_extra`, `r15 = worker` and the return address at `[rsp]`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn return_to_scheduler() {
        naked_asm!(
            // Without the return address `rsp` is aligned.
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

            // Trap if `current_task == null || rust_depth != 0` (`NB-93`/`NB-94`).
            "mov rax, [r15 + {CUR_TASK_OFF}]",
            "mov r8d, [r15 + {RUST_DEPTH_OFF}]",
            "test rax, rax",
            "jz 9f",
            "test r8d, r8d",
            "jnz 9f",

            "mov [rax + {TASK_SP_OFF}], rsp",
            "mov [rax + {PARK_OP_OFF}], r10d",
            "mov [rax + {PARK_VAL0_OFF}], rdi",
            "mov [rax + {PARK_VAL0_OFF} + 8], rsi",
            "mov [rax + {PARK_ARG_OFF}], rdx",
            "mov [rax + {PARK_ARG_OFF} + 8], rcx",
            return_from_enter_task!(),

            "9:",
            "mov rdi, r15",
            "mov rsi, rax",
            "mov edx, r8d",
            "call {park_invalid}",
            // It returns only for `PARK_FLAG_INLINE_ERROR`. The result words are
            // null, and compiled code unwinds on `has_exception`.
            resume_switch_frame!(),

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

    /// First code of every task (`rbx = task`): calls `boot_fn`, then reports
    /// `PARK_OP_COMPLETE`.
    #[unsafe(naked)]
    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        naked_asm!(
            // TrampolineFn(worker, args, arg_count, out, type_args, type_arg_count)
            "mov rdi, r15",
            "mov rsi, [rbx + {BOOT_ARGS_PTR_OFF}]",
            "mov rdx, [rbx + {BOOT_ARG_COUNT_OFF}]",
            "lea rcx, [rbx + {BOOT_OUT_OFF}]",
            "mov r8, [rbx + {BOOT_TA_PTR_OFF}]",
            "mov r9, [rbx + {BOOT_NTA_OFF}]",
            "mov rax, [rbx + {BOOT_FN_OFF}]",
            "call rax",
            // The task may have moved to another worker, and the epilogue of
            // `boot_fn` restored the old one.
            "mov r15, [rbx + {CUR_WORKER_OFF}]",
            "mov dword ptr [rbx + {PARK_OP_OFF}], {OP_COMPLETE}",
            return_from_enter_task!(),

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

    /// First code of the finalizer task (`rbx = task`): asks for the next
    /// `cleanup` function, calls it, and starts over.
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
            // `rax = cleanup_fn`. The collector keeps `boot_receiver` current.
            "mov rdi, r15",
            "mov rsi, [rbx + {BOOT_RECV_PAY_OFF}]",
            "call rax",
            // As in `baml_rt_task_boot_trampoline`.
            "mov r15, [rbx + {CUR_WORKER_OFF}]",
            "jmp 2b",

            OP_FINALIZER_NEXT = const PARK_OP_FINALIZER_NEXT,
            ret_sched = sym return_to_scheduler,
            BOOT_RECV_PAY_OFF = const BEX_TASK_BOOT_RECEIVER_PAY_OFFSET,
            CUR_WORKER_OFF = const BEX_TASK_CURRENT_WORKER_OFFSET,
        );
    }

    macro_rules! layout {
        (value_and_arg) => {
            "xor ecx, ecx"
        };
        (arg_and_extra) => {
            "mov rdx, rdi
             mov rcx, rsi
             xor edi, edi
             xor esi, esi"
        };
        (arg) => {
            "mov rdx, rdi
             xor edi, edi
             xor esi, esi
             xor ecx, ecx"
        };
        (nothing) => {
            "xor edi, edi
             xor esi, esi
             xor edx, edx
             xor ecx, ecx"
        };
    }

    macro_rules! park {
        (all_and_deadline, $op:ident) => {
            naked_asm!(
                "mov rax, [r15 + {CUR_TASK_OFF}]",
                "test rax, rax",
                "jz {ret_sched}",
                "mov [rax + {PARK_DEADLINE_OFF}], r8",
                "mov r10d, {OP}",
                "jmp {ret_sched}",
                CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
                PARK_DEADLINE_OFF = const BEX_TASK_PARK_DEADLINE_OFFSET,
                OP = const $op,
                ret_sched = sym return_to_scheduler,
            )
        };
        ($layout:ident, $op:ident) => {
            naked_asm!(
                layout!($layout),
                "mov r10d, {OP}",
                "jmp {ret_sched}",
                OP = const $op,
                ret_sched = sym return_to_scheduler,
            )
        };
    }

    park_stubs!(park);
}

// Targets that cannot switch stacks

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
mod imp {
    use super::{BexTask, OSWorker, c_void};

    macro_rules! park {
        ($($ignored:tt)*) => {
            unimplemented!("waiting is not yet implemented on this target")
        };
    }

    pub unsafe extern "C" fn enter_task(_: *mut OSWorker, _: *mut BexTask) {
        park!()
    }

    /// Calls `run(data)` on the current stack.
    ///
    /// # Safety
    /// As for `run`.
    pub unsafe extern "C" fn call_on_stack(
        _top: *mut u8,
        run: unsafe extern "C" fn(*mut c_void),
        data: *mut c_void,
    ) {
        unsafe { run(data) };
    }

    pub unsafe extern "C" fn return_to_scheduler() {
        park!()
    }

    pub unsafe extern "C" fn baml_rt_task_boot_trampoline() {
        park!()
    }

    pub unsafe extern "C" fn baml_rt_finalizer_loop_trampoline() {
        park!()
    }

    park_stubs!(park);
}
