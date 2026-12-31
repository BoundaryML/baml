//! The two-phase async Rust closure trampoline for host callbacks.
use std::{ffi::c_void, ptr::NonNull};

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use bex2_abi::{
    ANCHOR_SEGMENT_FP_OFFSET, ANCHOR_SEGMENT_PC_OFFSET, ANCHOR_SEGMENT_PREV_OFFSET,
    ANCHOR_SEGMENT_SP_OFFSET, ANCHOR_SEGMENT_STOP_FP_OFFSET, OS_WORKER_ANCHOR_HEAD_OFFSET,
    OS_WORKER_RUST_DEPTH_OFFSET,
};
use bex2_abi::{OSWorker, write_out};
use bex2_heap_types::{CalleeLayout, ClosureObject, EntryPoint, Value};

use crate::scheduler::hooks::drop_native_async_op;

pub(crate) const ASYNC_START_READY: u64 = 0;
pub(crate) const ASYNC_START_THREW: u64 = 1;
/// `RustAsyncStartFn` started a `NativeAsyncOp` (`op_ptr`) that the naked
/// trampoline must await via `baml_rt_async_await(op_ptr, 0)` at `rust_depth == 0`.
pub(crate) const ASYNC_START_PENDING: u64 = 2;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RustAsyncStartOutcome {
    pub tag: u64,
    /// When `tag == ASYNC_START_PENDING`, the `*mut c_void` op pointer returned
    /// by `baml_native_rt_async_start`. Otherwise `0`.
    pub op_ptr: usize,
}

impl RustAsyncStartOutcome {
    #[inline]
    pub const fn ready() -> Self {
        Self {
            tag: ASYNC_START_READY,
            op_ptr: 0,
        }
    }

    #[inline]
    pub const fn threw() -> Self {
        Self {
            tag: ASYNC_START_THREW,
            op_ptr: 0,
        }
    }

    #[inline]
    pub fn pending(op_ptr: *mut c_void) -> Self {
        Self {
            tag: ASYNC_START_PENDING,
            op_ptr: op_ptr as usize,
        }
    }
}

/// Start phase of a two-phase async Rust closure. Runs on the task's stack
/// under [`baml_rt_rust_async_closure_trampoline`] (cannot park!). On
/// [`ASYNC_START_PENDING`], the naked trampoline restores `rust_depth` to `0`
/// and invokes `baml_rt_async_await(op_ptr, 0)` with zero Rust frames on the
/// task stack.
pub(crate) type RustAsyncStartFn = unsafe extern "C" fn(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) -> RustAsyncStartOutcome;

/// Allocates a `ClosureObject` backed by a two-phase `RustAsyncStartFn`
/// (stored as an `int` in `captures[0]`) followed by user `captures` in
/// `captures[1..]`.
pub fn alloc_rust_async_closure(
    worker: &mut OSWorker,
    target: RustAsyncStartFn,
    captures: &[Value],
) -> Value {
    alloc_rust_async_closure_with_params(worker, target, captures, &[])
}

/// Allocates a `ClosureObject` backed by a two-phase `RustAsyncStartFn` with
/// explicit `param_layout` (`None` = positional, `Some(name)` = optional kwarg)
/// so indirect `CallValue` dispatch maps named/omitted arguments accurately.
pub fn alloc_rust_async_closure_with_params(
    worker: &mut OSWorker,
    target: RustAsyncStartFn,
    captures: &[Value],
    param_layout: &[Option<String>],
) -> Value {
    let mut all_caps = Vec::with_capacity(1 + captures.len());
    all_caps.push(Value::int(target as usize as i64));
    all_caps.extend_from_slice(captures);
    // SAFETY: `baml_rt_rust_async_closure_trampoline` is a valid function pointer.
    let entry = unsafe {
        EntryPoint::from_ptr(
            NonNull::new(baml_rt_rust_async_closure_trampoline as *const () as *mut u8)
                .expect("non-null async trampoline fn ptr"),
        )
    };
    let func = if param_layout.is_empty() {
        None
    } else {
        let cap_len = u32::try_from(all_caps.len()).expect("closure captures > u32");
        Some(
            worker
                .ext
                .runtime
                .synthetic_closure_fn_with_params(0, cap_len, param_layout),
        )
    };
    // SAFETY: `all_caps` contains valid `Value`s rooted in the newly allocated closure.
    unsafe { worker.alloc_closure_from_values(entry, func, CalleeLayout::EMPTY, &[], &all_caps) }
}

/// Naked two-phase trampoline for [`alloc_rust_async_closure`].
///
/// Calls `dispatch_rust_async_closure_trampoline` with `rust_depth + 1` and a
/// closed sentinel `AnchorSegment`, restores `rust_depth` to its pre-call value
/// (`0`), and if the start phase returned [`ASYNC_START_PENDING`], calls
/// [`crate::switch::baml_rt_async_await`] with zero Rust frames on the stack
/// while keeping the sentinel `AnchorSegment` active so STW GC walks every
/// compiled caller frame cleanly.
#[cfg(target_arch = "aarch64")]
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
        "stp x29, x30, [sp, #-16]!",
        "mov x29, sp",
        // Local stack (96B, 16B aligned):
        //   [sp, #0..#40] = sentinel AnchorSegment S1
        //   [sp, #40]     = wrote_prev (u32: 0 or 1)
        //   [sp, #44]     = prev_rust_depth (u32, valid iff prev_head != 0)
        //   [sp, #48]     = entry_x21
        //   [sp, #56]     = entry_worker (x0)
        //   [sp, #64]     = out_ptr (x3)
        //   [sp, #80]     = outcome.tag
        //   [sp, #88]     = outcome.op_ptr
        "sub sp, sp, #96",
        "stp x21, x0, [sp, #48]",
        "str x3, [sp, #64]",
        "stp xzr, xzr, [sp, #80]",
        "ldr x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "mov w10, wzr",
        // Always save and increment `rust_depth` around the Rust `start` callback,
        // even when `anchor_head == 0` (root async closure), so synchronous BAML
        // reentry from `start` cannot be preempted across live Rust frames.
        "ldr w11, [x0, #{RUST_DEPTH_OFF}]",
        "str w11, [sp, #44]",
        "add w11, w11, #1",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
        "cbz x9, 1f",
        "ldr x11, [x9, #{SEG_FP_OFF}]",
        "cbnz x11, 1f",
        "add x11, x29, #16",
        "ldp x12, x13, [x29, #0]",
        "str x11, [x9, #{SEG_SP_OFF}]",
        "str x13, [x9, #{SEG_PC_OFF}]",
        "str x12, [x9, #{SEG_FP_OFF}]",
        "mov w10, #1",
        "1:",
        "str w10, [sp, #40]",
        "str x9,  [sp, #{SEG_PREV_OFF}]",
        "str x29, [sp, #{SEG_STOP_FP_OFF}]",
        "str xzr, [sp, #{SEG_SP_OFF}]",
        "str xzr, [sp, #{SEG_PC_OFF}]",
        "str x29, [sp, #{SEG_FP_OFF}]",
        "mov x9, sp",
        "str x9, [x0, #{ANCHOR_HEAD_OFF}]",
        "add x4, sp, #80",
        "bl {dispatch}",
        "ldr w11, [sp, #44]",
        "str w11, [x0, #{RUST_DEPTH_OFF}]",
        "ldr x11, [sp, #80]",
        "cmp x11, #{PENDING_TAG}",
        "b.ne 3f",
        "mov x21, x0",
        "ldr x0, [sp, #88]",
        "mov x1, xzr",
        "bl {async_await}",
        "ldr x10, [sp, #64]",
        "cbz x10, 4f",
        "stp x0, x1, [x10]",
        "4:",
        // If `baml_rt_async_await` rejected an inline park (`PARK_FLAG_INLINE_PARKED`),
        // drop `op_ptr` so the pending `OpState` is not leaked.
        "mov x0, x21",
        "ldr x1, [sp, #88]",
        "bl {cleanup_inline_op}",
        "3:",
        "ldr x9,  [sp, #{SEG_PREV_OFF}]",
        "str x9,  [x0, #{ANCHOR_HEAD_OFF}]",
        "cbz x9, 5f",
        "ldr w10, [sp, #40]",
        "cbz w10, 5f",
        "str xzr, [x9, #{SEG_SP_OFF}]",
        "str xzr, [x9, #{SEG_PC_OFF}]",
        "str xzr, [x9, #{SEG_FP_OFF}]",
        "5:",
        "ldp x11, x12, [sp, #48]",
        "cmp x11, x12",
        "csel x21, x0, x11, eq",
        "add sp, sp, #96",
        "ldp x29, x30, [sp], #16",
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

#[cfg(all(target_arch = "x86_64", windows))]
mod win64;
#[cfg(all(target_arch = "x86_64", windows))]
use win64::baml_rt_rust_async_closure_trampoline;

#[cfg(all(target_arch = "x86_64", not(windows)))]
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
        // Local stack (96B, preserves 16B alignment):
        //   [rsp + 0..40] = sentinel AnchorSegment S1
        //   [rsp + 40]    = wrote_prev (u32: 0 or 1)
        //   [rsp + 44]    = prev_rust_depth (u32, valid iff prev_head != 0)
        //   [rsp + 48]    = entry_r15
        //   [rsp + 56]    = entry_worker (rdi)
        //   [rsp + 64]    = out_ptr (rcx)
        //   [rsp + 80]    = outcome.tag
        //   [rsp + 88]    = outcome.op_ptr
        "sub rsp, 96",
        "mov [rsp + 48], r15",
        "mov [rsp + 56], rdi",
        "mov [rsp + 64], rcx",
        "mov qword ptr [rsp + 80], 0",
        "mov qword ptr [rsp + 88], 0",
        "mov rax, [rdi + {ANCHOR_HEAD_OFF}]",
        "xor r10d, r10d",
        // Always save and increment `rust_depth` around the Rust `start` callback,
        // even when `anchor_head == 0` (root async closure).
        "mov r11d, dword ptr [rdi + {RUST_DEPTH_OFF}]",
        "mov dword ptr [rsp + 44], r11d",
        "add r11d, 1",
        "mov dword ptr [rdi + {RUST_DEPTH_OFF}], r11d",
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
        "mov dword ptr [rsp + 40], r10d",
        "mov [rsp + {SEG_PREV_OFF}], rax",
        "mov [rsp + {SEG_STOP_FP_OFF}], rbp",
        "mov qword ptr [rsp + {SEG_SP_OFF}], 0",
        "mov qword ptr [rsp + {SEG_PC_OFF}], 0",
        "mov [rsp + {SEG_FP_OFF}], rbp",
        "mov [rdi + {ANCHOR_HEAD_OFF}], rsp",
        "lea r8, [rsp + 80]",
        "call {dispatch}",
        "mov r11d, dword ptr [rsp + 44]",
        "mov dword ptr [rax + {RUST_DEPTH_OFF}], r11d",
        "cmp qword ptr [rsp + 80], {PENDING_TAG}",
        "jne 4f",
        "mov r15, rax",
        "mov rdi, [rsp + 88]",
        "xor esi, esi",
        "call {async_await}",
        "mov r10, [rsp + 64]",
        "test r10, r10",
        "jz 5f",
        "mov [r10 + 0], rax",
        "mov [r10 + 8], rdx",
        "5:",
        // If `baml_rt_async_await` rejected an inline park (`PARK_FLAG_INLINE_PARKED`),
        // drop `op_ptr` so the pending `OpState` is not leaked.
        "mov rdi, r15",
        "mov rsi, [rsp + 88]",
        "call {cleanup_inline_op}",
        "4:",
        "mov r10, [rsp + {SEG_PREV_OFF}]",
        "mov [rax + {ANCHOR_HEAD_OFF}], r10",
        "test r10, r10",
        "jz 6f",
        "cmp dword ptr [rsp + 40], 0",
        "je 6f",
        "mov qword ptr [r10 + {SEG_SP_OFF}], 0",
        "mov qword ptr [r10 + {SEG_PC_OFF}], 0",
        "mov qword ptr [r10 + {SEG_FP_OFF}], 0",
        "6:",
        "mov r11, [rsp + 48]",
        "cmp r11, [rsp + 56]",
        "cmove r11, rax",
        "mov r15, r11",
        "add rsp, 96",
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

#[cfg(not(any(target_arch = "aarch64", target_arch = "x86_64")))]
pub(crate) unsafe extern "C" fn baml_rt_rust_async_closure_trampoline(
    worker: *mut c_void,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    _type_args: *const Value,
    _type_arg_count: usize,
) {
    // SAFETY: Forwarded from the caller.
    unsafe { start_without_waiting(worker.cast(), args, arg_count, out) };
}

/// The trampoline for targets that cannot suspend the caller. A callback that is not
/// done at once is dropped, and the call raises `HostUnavailable`.
#[cfg(any(test, not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
unsafe fn start_without_waiting(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
) {
    let mut outcome = RustAsyncStartOutcome::ready();
    // SAFETY: Forwarded from the caller.
    unsafe {
        dispatch_rust_async_closure_trampoline(worker, args, arg_count, out, &raw mut outcome);
        if outcome.tag == ASYNC_START_PENDING {
            drop_native_async_op(worker, outcome.op_ptr as *mut c_void);
            (*worker).throw_panic(bex2_abi::RtPanic::HostUnavailable {
                resource: "asynchronous host callback",
                message: "waiting for a host callback is not supported on this target",
            });
        }
    }
}

/// Drops the operation of a callback whose wait was refused, because its caller runs
/// outside a task (`PARK_FLAG_INLINE_PARKED`).
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
unsafe extern "C" fn cleanup_rejected_inline_async_op(
    worker: *mut OSWorker,
    op_ptr: *mut c_void,
) -> *mut OSWorker {
    // SAFETY: the trampoline passes the running worker and the operation it started.
    unsafe {
        if !op_ptr.is_null()
            && ((&(*worker)).ext.park_flags & bex2_abi::PARK_FLAG_INLINE_PARKED) != 0
        {
            drop_native_async_op(worker, op_ptr);
        }
    }
    worker
}

unsafe extern "C" fn dispatch_rust_async_closure_trampoline(
    worker: *mut OSWorker,
    args: *const Value,
    arg_count: usize,
    out: *mut Value,
    out_outcome: *mut RustAsyncStartOutcome,
) -> *mut OSWorker {
    debug_assert!(arg_count > 0);
    // SAFETY: only `alloc_rust_async_closure_with_params` makes closures with this
    // entry point. A closure is its own first argument, and `target` its first capture.
    #[allow(clippy::cast_possible_truncation)]
    let target: RustAsyncStartFn = unsafe {
        let closure = (*args).as_object().cast::<ClosureObject>().as_ref();
        let target = closure.captures()[0].cell.as_ref().value.get_relaxed();
        std::mem::transmute(target.as_int().expect("a function address") as usize)
    };
    let outcome = unsafe { target(worker, args, arg_count, out) };
    unsafe { write_out(out_outcome, outcome) };
    worker
}

#[cfg(test)]
mod tests {
    use std::{
        ptr,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use bex2_abi::Runtime;
    use bex2_heap::StackMaps;

    use super::*;
    use crate::{NATIVE_ASYNC_DONE, NativeAsyncOps, register_native_async_ops};

    static DROPPED: AtomicUsize = AtomicUsize::new(0);

    unsafe extern "C" fn start_pending(
        _worker: *mut OSWorker,
        _args: *const Value,
        _arg_count: usize,
        _out: *mut Value,
    ) -> RustAsyncStartOutcome {
        RustAsyncStartOutcome {
            tag: ASYNC_START_PENDING,
            op_ptr: 0x40,
        }
    }

    unsafe extern "C" fn poll(_: *mut OSWorker, _: *mut c_void, _: *mut Value) -> u64 {
        NATIVE_ASYNC_DONE
    }

    unsafe extern "C" fn drop_op(_: *mut OSWorker, op_ptr: *mut c_void) {
        DROPPED.fetch_add(op_ptr.addr(), Ordering::SeqCst);
    }

    #[test]
    fn a_callback_that_cannot_wait_is_dropped_and_raises() {
        static OPS: NativeAsyncOps = NativeAsyncOps { poll, drop_op };
        unsafe { register_native_async_ops(&raw const OPS) };
        let runtime = Runtime::new(0, StackMaps::empty(), ptr::null());
        let mut worker = OSWorker::new(runtime);
        let closure = alloc_rust_async_closure(&mut worker, start_pending, &[]);
        let mut out = Value::NULL;
        unsafe { start_without_waiting(&raw mut *worker, &raw const closure, 1, &raw mut out) };
        assert!(worker.has_exception());
        assert_eq!(DROPPED.load(Ordering::SeqCst), 0x40);
    }
}
