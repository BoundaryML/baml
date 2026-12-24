//! Runs a closure on a dedicated guest stack so host threads with small stacks
//! (e.g. musl 128 KiB or Python/Node worker threads) never overflow while
//! decoding, executing compiled BAML, or encoding.

use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
};

/// Runs `f` with the stack pointer at `stack_top` (16-byte aligned, the high
/// end of a mapping with a guard page below). Returns `false` if `f` panicked.
///
/// # Safety
/// `stack_top` must be the top of a writable stack large enough for `f`, used
/// by no other thread while `f` runs.
#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
pub(crate) unsafe fn run_on_stack(stack_top: *mut u8, f: &mut dyn FnMut()) -> bool {
    let mut ctx = Ctx { f, ok: false };
    // SAFETY: `ctx` outlives the call; `trampoline` catches panics so unwinding
    // never crosses the frame-less assembly below.
    unsafe { switch_and_call((&raw mut ctx).cast(), trampoline, stack_top) };
    ctx.ok
}

#[cfg(not(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows)))))]
pub(crate) unsafe fn run_on_stack(_stack_top: *mut u8, f: &mut dyn FnMut()) -> bool {
    catch_unwind(AssertUnwindSafe(f)).is_ok()
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
struct Ctx<'a> {
    f: &'a mut dyn FnMut(),
    ok: bool,
}

#[cfg(any(target_arch = "aarch64", all(target_arch = "x86_64", not(windows))))]
unsafe extern "C" fn trampoline(arg: *mut c_void) {
    let ctx = unsafe { &mut *arg.cast::<Ctx<'_>>() };
    ctx.ok = catch_unwind(AssertUnwindSafe(|| (ctx.f)())).is_ok();
}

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
        "stp x3, x29, [sp, #-16]!",
        "blr x1",
        "ldp x3, x29, [sp], #16",
        "mov sp, x3",
        "ldp x29, x30, [sp], #16",
        "ret",
    );
}

#[cfg(all(target_arch = "x86_64", not(windows)))]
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
