//! The Win64 versions of the naked functions in this crate. See the `aarch64` ones.
//! Every call leaves 32 bytes at `rsp` for the callee.

#[allow(clippy::wildcard_imports)]
use super::*;

#[unsafe(naked)]
pub(super) unsafe extern "C" fn root_init_and_run_entry(
    _worker: *mut c_void,
    _args: *const Value,
    _argc: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _ntypeargs: usize,
) {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "sub rsp, 80",
        // Closed sentinel AnchorSegment at [rbp - 48].
        "mov r10, [rcx + {ANCHOR_HEAD_OFF}]",
        "mov [rbp - 48], r10",
        "mov [rbp - 40], rbp",
        "mov qword ptr [rbp - 32], 0",
        "mov qword ptr [rbp - 24], 0",
        "mov [rbp - 16], rbp",
        "lea r10, [rbp - 48]",
        "mov [rcx + {ANCHOR_HEAD_OFF}], r10",
        "call {rust_impl}",
        "mov r15, rax",
        "mov r10, [rbp - 48]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rsp, rbp",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        rust_impl = sym root_init_and_run_rust,
    );
}

#[unsafe(naked)]
pub(super) unsafe extern "C" fn bridge_suspend(
    _worker: *mut OSWorker,
    _a: u64,
    _b: u64,
    _c: u64,
    _out: *mut Value,
    _stub: *const (),
) -> *mut OSWorker {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "push rbx",
        "push r15",
        "sub rsp, 80",
        "mov rbx, [rbp + 48]",
        "mov rax, [rbp + 56]",
        "mov r15, rcx",
        // Sentinel AnchorSegment at [rsp + 32] with stop_fp = rbp.
        "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
        "mov [rsp + 32], r10",
        "mov [rsp + 40], rbp",
        "mov qword ptr [rsp + 48], 0",
        "mov qword ptr [rsp + 56], 0",
        "mov qword ptr [rsp + 64], 0",
        "lea r10, [rsp + 32]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rcx, rdx",
        "mov rdx, r8",
        "mov r8, r9",
        "call rax",
        "test rbx, rbx",
        "jz 2f",
        "mov [rbx + 0], rax",
        "mov [rbx + 8], rdx",
        "2:",
        "mov r10, [rsp + 32]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rax, r15",
        "add rsp, 80",
        "pop r15",
        "pop rbx",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
    );
}

#[unsafe(naked)]
pub unsafe extern "C" fn rust_closure_trampoline(
    _worker: *mut c_void,
    _args: *const Value,
    _arg_count: usize,
    _out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        //   [rbp - 64 .. -24] = sentinel AnchorSegment S1
        //   [rbp - 24]        = wrote_prev (u32: 0 or 1)
        //   [rbp - 20]        = prev_rust_depth (u32, valid iff prev_head != 0)
        //   [rbp - 16]        = entry_r15
        //   [rbp - 8]         = entry_worker (rcx)
        "sub rsp, 96",
        "mov [rbp - 16], r15",
        "mov [rbp - 8], rcx",
        "mov rax, [rcx + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
        "test rax, rax",
        "jz 2f",
        "mov r11d, dword ptr [rcx + {RUST_DEPTH_OFF}]",
        "mov dword ptr [rbp - 20], r11d",
        "add r11d, 1",
        "mov dword ptr [rcx + {RUST_DEPTH_OFF}], r11d",
        "cmp qword ptr [rax + {SEG_FP_OFF}], 0",
        "jne 2f",
        "lea r11, [rbp + 16]",
        "mov [rax + {SEG_SP_OFF}], r11",
        "mov r11, [rbp + 8]",
        "mov [rax + {SEG_PC_OFF}], r11",
        "mov r11, [rbp + 0]",
        "mov [rax + {SEG_FP_OFF}], r11",
        "mov r10d, 1",
        "2:",
        "mov dword ptr [rbp - 24], r10d",
        "mov [rbp - 64 + {SEG_PREV_OFF}], rax",
        "mov [rbp - 64 + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rbp - 64 + {SEG_SP_OFF}], 0",
        "mov qword ptr [rbp - 64 + {SEG_PC_OFF}], 0",
        "mov [rbp - 64 + {SEG_FP_OFF}], rbp",
        "lea r11, [rbp - 64]",
        "mov [rcx + {ANCHOR_HEAD_OFF}], r11",
        "call {dispatch}",
        "mov r10, [rbp - 64 + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
        "test r10, r10",
        "jz 3f",
        "mov r11d, dword ptr [rbp - 20]",
        "mov dword ptr [rax + {RUST_DEPTH_OFF}], r11d",
        "cmp dword ptr [rbp - 24], 0",
        "je 3f",
        "mov qword ptr [r10 + {SEG_SP_OFF}], 0",
        "mov qword ptr [r10 + {SEG_PC_OFF}], 0",
        "mov qword ptr [r10 + {SEG_FP_OFF}], 0",
        "3:",
        "mov r11, [rbp - 16]",
        "cmp r11, [rbp - 8]",
        "cmove r11, rax",
        "mov r15, r11",
        "mov rsp, rbp",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
        RUST_DEPTH_OFF = const OS_WORKER_RUST_DEPTH_OFFSET,
        SEG_PREV_OFF = const ANCHOR_SEGMENT_PREV_OFFSET,
        SEG_STOP_FP_OFF = const ANCHOR_SEGMENT_STOP_FP_OFFSET,
        SEG_SP_OFF = const ANCHOR_SEGMENT_SP_OFFSET,
        SEG_PC_OFF = const ANCHOR_SEGMENT_PC_OFFSET,
        SEG_FP_OFF = const ANCHOR_SEGMENT_FP_OFFSET,
        dispatch = sym dispatch_rust_closure_trampoline,
    );
}
