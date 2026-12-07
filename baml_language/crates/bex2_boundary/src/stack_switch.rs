//! Runs a closure on another stack.
//!
//! `call_sync` runs a call (argument decoding, the compiled function and
//! result encoding) on the calling host thread. Host threads may have small
//! stacks (128 KiB on musl), so that work runs on a stack the guest worker
//! owns, with the runtime's stack limit set for it. The host stack only holds
//! this module's small frame.
//!
//! Compiled as `crate::stack_switch` on aarch64 (from `lib.rs`) and as
//! `engine::stack_switch_x86` on x86-64 (from `engine.rs`, so the frozen
//! module list stays as it is).

use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Runs `f` with the stack pointer at `stack_top` (16-byte aligned, the high
/// end of a mapping with a guard page below). Returns `false` if `f` panicked.
///
/// # Safety
/// `stack_top` must be the top of a writable stack big enough for `f`, used by
/// no other thread while `f` runs.
pub unsafe fn run_on_stack(stack_top: *mut u8, f: &mut dyn FnMut()) -> bool {
    let mut ctx = Ctx { f, ok: false };
    // SAFETY: `ctx` outlives the call; `trampoline` never unwinds (it catches
    // panics), so no unwinding crosses the frame-less assembly below.
    unsafe { switch_and_call((&raw mut ctx).cast(), trampoline, stack_top) };
    ctx.ok
}

struct Ctx<'a> {
    f: &'a mut dyn FnMut(),
    ok: bool,
}

unsafe extern "C" fn trampoline(arg: *mut c_void) {
    // SAFETY: `arg` is the `Ctx` passed by `run_on_stack`, alive for this call.
    let ctx = unsafe { &mut *arg.cast::<Ctx<'_>>() };
    ctx.ok = catch_unwind(AssertUnwindSafe(|| (ctx.f)())).is_ok();
}

/// `x0` = argument, `x1` = function, `x2` = new stack top. Saves the frame
/// pointer, link register and old stack pointer, calls `x1(x0)` on the new
/// stack, then restores everything.
#[cfg(target_arch = "aarch64")]
#[unsafe(naked)]
unsafe extern "C" fn switch_and_call(
    _arg: *mut c_void,
    _f: unsafe extern "C" fn(*mut c_void),
    _stack_top: *mut u8,
) {
    core::arch::naked_asm!(
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        "mov x3, sp",
        "mov sp, x2",
        // Keep the old stack pointer on the new stack (x3 is caller-saved).
        "stp x3, x29, [sp, #-16]!",
        "blr x1",
        "ldp x3, x29, [sp], #16",
        "mov sp, x3",
        "ldp x29, x30, [sp], #16",
        "ret",
    );
}

/// System V: `rdi` = argument, `rsi` = function, `rdx` = new stack top.
/// Saves the frame pointer and the old stack pointer (on the new stack),
/// calls `rsi(rdi)` with the stack 16-byte aligned at the call, then
/// restores both.
#[cfg(target_arch = "x86_64")]
#[unsafe(naked)]
unsafe extern "C" fn switch_and_call(
    _arg: *mut c_void,
    _f: unsafe extern "C" fn(*mut c_void),
    _stack_top: *mut u8,
) {
    core::arch::naked_asm!(
        "push rbp",
        "mov rbp, rsp",
        "mov rax, rsp",
        "mov rsp, rdx",
        // Old stack pointer and frame pointer on the new stack: 16 bytes,
        // so the stack stays 16-byte aligned for the call.
        "push rax",
        "push rbp",
        "call rsi",
        "pop rbp",
        "pop rax",
        "mov rsp, rax",
        "pop rbp",
        "ret",
    );
}
