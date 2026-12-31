//! Task switching for `x86_64` Windows (256-byte `SwitchFrame`, `r15` = worker).
//!
//! It differs from the `SysV` version in what the Win64 calling convention asks for:
//! arguments are in `rcx`, `rdx`, `r8` and `r9`, every caller leaves 32 bytes for the
//! callee to spill them, and `rdi`, `rsi` and `xmm6` to `xmm15` are callee-saved. The
//! stack bounds that Windows keeps for each thread are switched in
//! [`crate::windows`].

use core::arch::naked_asm;

#[allow(clippy::wildcard_imports)]
use super::*;

/// What a suspended task keeps on top of its stack. `r15` is not saved.
#[repr(C, align(16))]
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SwitchFrame {
    pub(crate) xmm6_to_15: [[u64; 2]; 10], // +0
    pub(crate) rbx: usize,                 // +160
    pub(crate) rdi: usize,                 // +168
    pub(crate) rsi: usize,                 // +176
    pub(crate) r12: usize,                 // +184
    pub(crate) r13: usize,                 // +192
    pub(crate) r14: usize,                 // +200
    pub(crate) res_hdr: u64,               // +208  rax on resume
    pub(crate) res_pay: u64,               // +216  rdx on resume
    pub(crate) fp_ctrl: u64,               // +224  mxcsr | x87_fcw
    pub(crate) pad: usize,                 // +232
    pub(crate) saved_fp: usize,            // +240  saved rbp
    pub(crate) ret_pc: usize,              // +248  return address
}

pub(crate) const SWITCH_FRAME_SIZE: usize = 256;

const _: () = {
    assert!(size_of::<SwitchFrame>() == SWITCH_FRAME_SIZE);
    assert!(core::mem::align_of::<SwitchFrame>() == 16);
    assert!(offset_of!(SwitchFrame, rbx) == 160);
    assert!(offset_of!(SwitchFrame, r14) == 200);
    assert!(offset_of!(SwitchFrame, res_hdr) == 208);
    assert!(offset_of!(SwitchFrame, res_pay) == 216);
    assert!(offset_of!(SwitchFrame, fp_ctrl) == 224);
    assert!(offset_of!(SwitchFrame, saved_fp) == 240);
    assert!(offset_of!(SwitchFrame, ret_pc) == 248);
};

macro_rules! save_xmm {
    () => {
        "movaps [rsp + 0], xmm6
         movaps [rsp + 16], xmm7
         movaps [rsp + 32], xmm8
         movaps [rsp + 48], xmm9
         movaps [rsp + 64], xmm10
         movaps [rsp + 80], xmm11
         movaps [rsp + 96], xmm12
         movaps [rsp + 112], xmm13
         movaps [rsp + 128], xmm14
         movaps [rsp + 144], xmm15"
    };
}

macro_rules! restore_xmm {
    () => {
        "movaps xmm6, [rsp + 0]
         movaps xmm7, [rsp + 16]
         movaps xmm8, [rsp + 32]
         movaps xmm9, [rsp + 48]
         movaps xmm10, [rsp + 64]
         movaps xmm11, [rsp + 80]
         movaps xmm12, [rsp + 96]
         movaps xmm13, [rsp + 112]
         movaps xmm14, [rsp + 128]
         movaps xmm15, [rsp + 144]"
    };
}

/// Restores the `SwitchFrame` at `rsp` and continues its task, with the result words
/// in `rax` and `rdx`.
macro_rules! resume_switch_frame {
    () => {
        concat!(
            restore_xmm!(),
            "
             mov rbx, [rsp + 160]
             mov rdi, [rsp + 168]
             mov rsi, [rsp + 176]
             mov r12, [rsp + 184]
             mov r13, [rsp + 192]
             mov r14, [rsp + 200]
             mov rax, [rsp + 208]
             mov rdx, [rsp + 216]
             ldmxcsr [rsp + 228]
             fldcw [rsp + 224]
             mov rbp, [rsp + 240]
             mov rcx, [rsp + 248]
             add rsp, 256
             jmp rcx"
        )
    };
}

/// Goes back to the scheduler frame that `enter_task` saved, and returns from that
/// call.
macro_rules! return_from_enter_task {
    () => {
        concat!(
            "mov rsp, [r15 + {SCHED_SP_OFF}]
            ",
            restore_xmm!(),
            "
             mov rbp, [rsp + 160]
             mov rbx, [rsp + 168]
             mov rdi, [rsp + 176]
             mov rsi, [rsp + 184]
             mov r12, [rsp + 192]
             mov r13, [rsp + 200]
             mov r14, [rsp + 208]
             mov r15, [rsp + 216]
             ldmxcsr [rsp + 224]
             fldcw [rsp + 228]
             add rsp, 232
             ret"
        )
    };
}

/// Saves the scheduler's callee-saved registers below `worker.scheduler_sp`, switches
/// to `task.sp` and resumes the task. Returns when the task next parks or completes.
///
/// # Safety
/// `task` must be suspended. Only [`crate::windows::enter_task`] may call this.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn enter_task(worker: *mut OSWorker, task: *mut BexTask) {
    naked_asm!(
        // With the return address this is 240 bytes, so `rsp` ends up aligned.
        "sub rsp, 232",
        save_xmm!(),
        "mov [rsp + 160], rbp",
        "mov [rsp + 168], rbx",
        "mov [rsp + 176], rdi",
        "mov [rsp + 184], rsi",
        "mov [rsp + 192], r12",
        "mov [rsp + 200], r13",
        "mov [rsp + 208], r14",
        "mov [rsp + 216], r15",
        "stmxcsr [rsp + 224]",
        "fnstcw [rsp + 228]",
        "mov [rcx + {SCHED_SP_OFF}], rsp",
        "mov r15, rcx",
        "mov rsp, [rdx + {TASK_SP_OFF}]",
        resume_switch_frame!(),
        SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        TASK_SP_OFF = const offset_of!(BexTask, sp),
    );
}

/// Calls `run(data)` with the stack pointer at `top`, then comes back.
///
/// # Safety
/// As for [`super::call_on_stack`]. The caller has to switch the thread's stack bounds.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn switch_and_call(
    top: *mut u8,
    run: unsafe extern "C" fn(*mut c_void),
    data: *mut c_void,
) {
    naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "lea rsp, [rcx - 32]",
        "mov rcx, r8",
        "call rdx",
        "mov rsp, rbp",
        "pop rbp",
        "ret",
    );
}

/// Shared tail of the parking stubs: saves a `SwitchFrame`, records the request on
/// `worker.current_task`, and returns from `enter_task`.
///
/// Expects `r10d = PARK_OP_*`, `(rcx, rdx) = park_val0`, `r8 = park_arg`,
/// `r9 = park_extra`, `r15 = worker` and the return address at `[rsp]`.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn return_to_scheduler() {
    naked_asm!(
        // Without the return address `rsp` is aligned.
        "pop r11",
        "sub rsp, 256",
        save_xmm!(),
        "mov [rsp + 160], rbx",
        "mov [rsp + 168], rdi",
        "mov [rsp + 176], rsi",
        "mov [rsp + 184], r12",
        "mov [rsp + 192], r13",
        "mov [rsp + 200], r14",
        "mov qword ptr [rsp + 208], 0",
        "mov qword ptr [rsp + 216], 0",
        "fnstcw [rsp + 224]",
        "stmxcsr [rsp + 228]",
        "mov [rsp + 240], rbp",
        "mov [rsp + 248], r11",

        // Trap if `current_task == null || rust_depth != 0` (`NB-93`/`NB-94`).
        "mov rax, [r15 + {CUR_TASK_OFF}]",
        "mov r11d, [r15 + {RUST_DEPTH_OFF}]",
        "test rax, rax",
        "jz 9f",
        "test r11d, r11d",
        "jnz 9f",

        "mov [rax + {TASK_SP_OFF}], rsp",
        "mov [rax + {PARK_OP_OFF}], r10d",
        "mov [rax + {PARK_VAL0_OFF}], rcx",
        "mov [rax + {PARK_VAL0_OFF} + 8], rdx",
        "mov [rax + {PARK_ARG_OFF}], r8",
        "mov [rax + {PARK_ARG_OFF} + 8], r9",
        return_from_enter_task!(),

        "9:",
        "mov rcx, r15",
        "mov rdx, rax",
        "mov r8d, r11d",
        "sub rsp, 32",
        "call {park_invalid}",
        "add rsp, 32",
        // It returns only for `PARK_FLAG_INLINE_ERROR`. The result words are null, and
        // compiled code unwinds on `has_exception`.
        resume_switch_frame!(),

        CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
        RUST_DEPTH_OFF = const OS_WORKER_RUST_DEPTH_OFFSET,
        SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
        TASK_SP_OFF = const offset_of!(BexTask, sp),
        PARK_OP_OFF = const offset_of!(BexTask, park_op),
        PARK_VAL0_OFF = const offset_of!(BexTask, park_val0),
        PARK_ARG_OFF = const offset_of!(BexTask, park_arg),
        park_invalid = sym baml_rt_park_invalid_state,
    );
}

/// First code of every task (`rbx = task`): calls `boot_fn`, then reports
/// `PARK_OP_COMPLETE`.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn baml_rt_task_boot_trampoline() {
    naked_asm!(
        // TrampolineFn(worker, args, arg_count, out, type_args, type_arg_count)
        "sub rsp, 48",
        "mov rcx, r15",
        "mov rdx, [rbx + {BOOT_ARGS_PTR_OFF}]",
        "mov r8, [rbx + {BOOT_ARG_COUNT_OFF}]",
        "lea r9, [rbx + {BOOT_OUT_OFF}]",
        "mov rax, [rbx + {BOOT_TA_PTR_OFF}]",
        "mov [rsp + 32], rax",
        "mov rax, [rbx + {BOOT_NTA_OFF}]",
        "mov [rsp + 40], rax",
        "call qword ptr [rbx + {BOOT_FN_OFF}]",
        // The task may have moved to another worker, and the epilogue of `boot_fn`
        // restored the old one.
        "mov r15, [rbx + {CUR_WORKER_OFF}]",
        "mov dword ptr [rbx + {PARK_OP_OFF}], {OP_COMPLETE}",
        return_from_enter_task!(),

        BOOT_ARGS_PTR_OFF = const offset_of!(BexTask, boot_args_ptr),
        BOOT_ARG_COUNT_OFF = const offset_of!(BexTask, boot_arg_count),
        BOOT_OUT_OFF = const offset_of!(BexTask, boot_out),
        BOOT_TA_PTR_OFF = const offset_of!(BexTask, boot_type_args_ptr),
        BOOT_NTA_OFF = const offset_of!(BexTask, boot_type_arg_count),
        BOOT_FN_OFF = const offset_of!(BexTask, boot_fn),
        CUR_WORKER_OFF = const offset_of!(BexTask, current_worker),
        PARK_OP_OFF = const offset_of!(BexTask, park_op),
        OP_COMPLETE = const PARK_OP_COMPLETE,
        SCHED_SP_OFF = const OS_WORKER_SCHEDULER_SP_OFFSET,
    );
}

/// First code of the finalizer task (`rbx = task`): asks for the next `cleanup`
/// function, calls it, and starts over.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn baml_rt_finalizer_loop_trampoline() {
    naked_asm!(
        "sub rsp, 32",
        "2:",
        "xor ecx, ecx",
        "xor edx, edx",
        "xor r8d, r8d",
        "xor r9d, r9d",
        "mov r10d, {OP_FINALIZER_NEXT}",
        "call {ret_sched}",
        // `rax = cleanup_fn`. The collector keeps `boot_receiver` current.
        "mov rcx, r15",
        "mov rdx, [rbx + {BOOT_RECV_PAY_OFF}]",
        "call rax",
        // As in `baml_rt_task_boot_trampoline`.
        "mov r15, [rbx + {CUR_WORKER_OFF}]",
        "jmp 2b",

        OP_FINALIZER_NEXT = const PARK_OP_FINALIZER_NEXT,
        ret_sched = sym return_to_scheduler,
        BOOT_RECV_PAY_OFF = const offset_of!(BexTask, boot_receiver) + WORD_SIZE,
        CUR_WORKER_OFF = const offset_of!(BexTask, current_worker),
    );
}

macro_rules! layout {
    (value_and_arg) => {
        "xor r9d, r9d"
    };
    (arg_and_extra) => {
        "mov r8, rcx
         mov r9, rdx
         xor ecx, ecx
         xor edx, edx"
    };
    (arg) => {
        "mov r8, rcx
         xor ecx, ecx
         xor edx, edx
         xor r9d, r9d"
    };
    (nothing) => {
        "xor ecx, ecx
         xor edx, edx
         xor r8d, r8d
         xor r9d, r9d"
    };
}

macro_rules! park {
    (all_and_deadline, $op:ident) => {
        naked_asm!(
            "mov rax, [r15 + {CUR_TASK_OFF}]",
            "test rax, rax",
            "jz {ret_sched}",
            // The fifth argument, above the return address and the 32 spill bytes.
            "mov r11, [rsp + 40]",
            "mov [rax + {PARK_DEADLINE_OFF}], r11",
            "mov r10d, {OP}",
            "jmp {ret_sched}",
            CUR_TASK_OFF = const OS_WORKER_CURRENT_TASK_OFFSET,
            PARK_DEADLINE_OFF = const offset_of!(BexTask, park_deadline_ns),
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
