//! Suspending a task from Rust code that runs on the task's own stack.

#[cfg(all(target_arch = "x86_64", windows))]
mod win64;

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
use bex2_abi::OS_WORKER_ANCHOR_HEAD_OFFSET;
use bex2_abi::{OSWorker, value_to_parts};
use bex2_heap_types::Value;
#[cfg(all(target_arch = "x86_64", windows))]
pub use win64::bridge_suspend;

use crate::switch::baml_rt_await_slow;

/// Calls the suspending runtime function `stub(a, b, c)` with `worker` in the pinned worker
/// register, stores its two-word result in `out` unless `out` is null, and returns the
/// worker the task resumed on. A sentinel `AnchorSegment` covers the Rust frames below.
#[doc(hidden)]
#[cfg(target_arch = "aarch64")]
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
        "sub sp, sp, #80",
        "stp x29, x30, [sp, #0]",
        "stp x19, x21, [sp, #16]",
        "mov x29, sp",
        "mov x19, x4",
        "mov x21, x0",
        // Push sentinel AnchorSegment at [sp, #32..#72] with stop_fp = x29.
        "ldr x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "str x9, [sp, #32]",
        "str x29, [sp, #40]",
        "stp xzr, xzr, [sp, #48]",
        "str xzr, [sp, #64]",
        "add x9, sp, #32",
        "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "mov x0, x1",
        "mov x1, x2",
        "mov x2, x3",
        "blr x5",
        "cbz x19, 1f",
        "stp x0, x1, [x19]",
        "1:",
        // Pop sentinel AnchorSegment from live post-migration x21.
        "ldr x9, [sp, #32]",
        "str x9, [x21, #{ANCHOR_HEAD_OFF}]",
        "mov x0, x21",
        "ldp x19, x21, [sp, #16]",
        "ldp x29, x30, [sp, #0]",
        "add sp, sp, #80",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
    );
}

#[doc(hidden)]
#[cfg(all(target_arch = "x86_64", not(windows)))]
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
        "sub rsp, 48",
        "mov rbx, r8",
        "mov r15, rdi",
        // Push sentinel AnchorSegment at [rsp + 0..+40] with stop_fp = rbp.
        "mov r10, [r15 + {ANCHOR_HEAD_OFF}]",
        "mov [rsp + 0], r10",
        "mov [rsp + 8], rbp",
        "mov qword ptr [rsp + 16], 0",
        "mov qword ptr [rsp + 24], 0",
        "mov qword ptr [rsp + 32], 0",
        "mov [r15 + {ANCHOR_HEAD_OFF}], rsp",
        "mov rdi, rsi",
        "mov rsi, rdx",
        "mov rdx, rcx",
        "call r9",
        "test rbx, rbx",
        "jz 2f",
        "mov [rbx + 0], rax",
        "mov [rbx + 8], rdx",
        "2:",
        // Pop sentinel AnchorSegment from live post-migration r15.
        "mov r10, [rsp + 0]",
        "mov [r15 + {ANCHOR_HEAD_OFF}], r10",
        "mov rax, r15",
        "add rsp, 48",
        "pop r15",
        "pop rbx",
        "pop rbp",
        "ret",
        ANCHOR_HEAD_OFF = const OS_WORKER_ANCHOR_HEAD_OFFSET,
    );
}

#[doc(hidden)]
#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub unsafe fn bridge_suspend(
    worker: *mut OSWorker,
    _a: u64,
    _b: u64,
    _c: u64,
    _out: *mut Value,
    _stub: *const (),
) -> *mut OSWorker {
    worker
}

/// Awaits `future` and returns the worker the task resumed on and the settled value. An
/// error or cancellation is left on that worker as its exception.
pub unsafe fn task_await_future(
    worker: *mut OSWorker,
    future: Value,
    shielded: bool,
) -> (*mut OSWorker, Value) {
    let mut res = Value::NULL;
    let (hdr, pay) = value_to_parts(future);
    let stub = baml_rt_await_slow as *const ();
    // SAFETY: Caller guarantees `worker` runs the current task.
    let worker =
        unsafe { bridge_suspend(worker, hdr, pay, u64::from(shielded), &raw mut res, stub) };
    (worker, res)
}
