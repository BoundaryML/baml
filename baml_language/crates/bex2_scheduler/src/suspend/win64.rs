//! The Win64 version of [`bridge_suspend`]. See the `aarch64` one.
//! Every call leaves 32 bytes at `rsp` for the callee.

use bex2_abi::{OS_WORKER_ANCHOR_HEAD_OFFSET, OSWorker};
use bex2_heap_types::Value;

#[doc(hidden)]
#[unsafe(naked)]
pub unsafe extern "C" fn bridge_suspend(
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
