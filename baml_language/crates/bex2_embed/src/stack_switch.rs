//! Runs a closure on a dedicated guest stack so host threads with small stacks
//! (e.g. musl 128 KiB or Python/Node worker threads) never overflow while
//! decoding, executing compiled BAML, or encoding.

use std::{
    ffi::c_void,
    panic::{AssertUnwindSafe, catch_unwind},
};

struct Ctx<'a> {
    f: &'a mut dyn FnMut(),
    ok: bool,
}

unsafe extern "C" fn trampoline(arg: *mut c_void) {
    let ctx = unsafe { &mut *arg.cast::<Ctx<'_>>() };
    ctx.ok = catch_unwind(AssertUnwindSafe(|| (ctx.f)())).is_ok();
}

/// Runs `f` on the stack from `stack_lo` up to `stack_top` (16-byte aligned, the
/// high end of a mapping with a guard page below), or on the current stack where
/// [`bex2_scheduler::SWITCHES_STACKS`] is false. Returns `false` if `f` panicked.
///
/// # Safety
/// They must be the bounds of a writable stack large enough for `f`, used
/// by no other thread while `f` runs.
pub unsafe fn run_on_stack(stack_lo: *mut u8, stack_top: *mut u8, f: &mut dyn FnMut()) -> bool {
    let mut ctx = Ctx { f, ok: false };
    // SAFETY: `ctx` outlives the call, and `trampoline` catches panics.
    unsafe {
        bex2_scheduler::call_on_stack(stack_lo, stack_top, trampoline, (&raw mut ctx).cast());
    };
    ctx.ok
}
