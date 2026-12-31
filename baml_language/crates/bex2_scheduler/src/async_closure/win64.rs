use std::ffi::c_void;

use bex2_heap_types::Value;

#[allow(clippy::wildcard_imports)]
use super::*;

/// See the `aarch64` version. The locals are those of the `SysV` version, at `rbp - 96`.
/// Below them are the fifth argument of `dispatch` and the 32 bytes that a Win64 callee
/// may spill its arguments to.
#[unsafe(naked)]
pub(crate) unsafe extern "C" fn baml_rt_rust_async_closure_trampoline(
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
        //   [rbp - 96 .. -56] = sentinel AnchorSegment S1
        //   [rbp - 56]        = wrote_prev (u32: 0 or 1)
        //   [rbp - 52]        = prev_rust_depth (u32)
        //   [rbp - 48]        = entry_r15
        //   [rbp - 40]        = entry_worker (rcx)
        //   [rbp - 32]        = out_ptr (r9)
        //   [rbp - 16]        = outcome.tag
        //   [rbp - 8]         = outcome.op_ptr
        "sub rsp, 144",
        "mov [rbp - 48], r15",
        "mov [rbp - 40], rcx",
        "mov [rbp - 32], r9",
        "mov qword ptr [rbp - 16], 0",
        "mov qword ptr [rbp - 8], 0",
        "mov rax, [rcx + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
        // Always save and increment `rust_depth` around the Rust `start` callback,
        // even when `anchor_head == 0` (root async closure).
        "mov r11d, dword ptr [rcx + {RUST_DEPTH_OFF}]",
        "mov dword ptr [rbp - 52], r11d",
        "add r11d, 1",
        "mov dword ptr [rcx + {RUST_DEPTH_OFF}], r11d",
        "test rax, rax",
        "jz 2f",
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
        "mov dword ptr [rbp - 56], r10d",
        "mov [rbp - 96 + {SEG_PREV_OFF}], rax",
        "mov [rbp - 96 + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rbp - 96 + {SEG_SP_OFF}], 0",
        "mov qword ptr [rbp - 96 + {SEG_PC_OFF}], 0",
        "mov [rbp - 96 + {SEG_FP_OFF}], rbp",
        "lea r11, [rbp - 96]",
        "mov [rcx + {ANCHOR_HEAD_OFF}], r11",
        "lea r11, [rbp - 16]",
        "mov [rsp + 32], r11",
        "call {dispatch}",
        "mov r11d, dword ptr [rbp - 52]",
        "mov dword ptr [rax + {RUST_DEPTH_OFF}], r11d",
        "cmp qword ptr [rbp - 16], {PENDING_TAG}",
        "jne 4f",
        "mov r15, rax",
        "mov rcx, [rbp - 8]",
        "xor edx, edx",
        "call {async_await}",
        "mov r10, [rbp - 32]",
        "test r10, r10",
        "jz 5f",
        "mov [r10 + 0], rax",
        "mov [r10 + 8], rdx",
        "5:",
        // If `baml_rt_async_await` rejected an inline park (`PARK_FLAG_INLINE_PARKED`),
        // drop `op_ptr` so the pending `OpState` is not leaked.
        "mov rcx, r15",
        "mov rdx, [rbp - 8]",
        "call {cleanup_inline_op}",
        "4:",
        "mov r10, [rbp - 96 + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
        "test r10, r10",
        "jz 6f",
        "cmp dword ptr [rbp - 56], 0",
        "je 6f",
        "mov qword ptr [r10 + {SEG_SP_OFF}], 0",
        "mov qword ptr [r10 + {SEG_PC_OFF}], 0",
        "mov qword ptr [r10 + {SEG_FP_OFF}], 0",
        "6:",
        "mov r11, [rbp - 48]",
        "cmp r11, [rbp - 40]",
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
        PENDING_TAG = const ASYNC_START_PENDING,
        dispatch = sym dispatch_rust_async_closure_trampoline,
        async_await = sym crate::switch::baml_rt_async_await,
        cleanup_inline_op = sym cleanup_rejected_inline_async_op,
    );
}
